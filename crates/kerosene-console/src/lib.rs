// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The console: convars, concommands, and the command buffer.
//!
//! Source's defining trait is that nearly every knob in the engine is a
//! `ConVar` and nearly every action is a `ConCommand`, so the same string
//! typed at a console, bound to a key, written in a `.cfg`, or sent by the
//! server all take the identical path. Kerosene keeps that, because the
//! tools depend on it: Chisel drives a live engine by pushing console text at
//! it, and the compilers read their tuning from the same convar table.
//!
//! ```
//! # use kerosene_console::{Console, ConVarFlags};
//! let mut con = Console::new();
//! con.register_cvar("sv_gravity", "800", ConVarFlags::REPLICATED, "World gravity in units/s^2.");
//! con.execute("sv_gravity 600");
//! assert_eq!(con.float("sv_gravity"), 600.0);
//! ```
//!
//! Ordering matters and is preserved: text goes into a buffer and is drained
//! once per frame, so a `.cfg` that sets twenty convars applies as one atomic
//! batch rather than bleeding across frames.

// Everything public is documented: this crate is part of `kerosene`'s
// stable API. See src/docs/versioning.md.
#![warn(missing_docs)]

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

pub mod dialog;
pub mod logging;
pub mod overlay;
mod tokenize;
pub use logging::{LogRelay, install as install_logger, install_crash_handler};
pub use overlay::ConsoleUi;
pub use tokenize::{split_commands, tokenize};

/// Behavioural flags on a convar. Combine with `|`.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct ConVarFlags(pub u32);

impl ConVarFlags {
    /// No flags: an ordinary convar.
    pub const NONE: ConVarFlags = ConVarFlags(0);
    /// Written to `config.cfg` on shutdown and restored on start.
    pub const ARCHIVE: ConVarFlags = ConVarFlags(1 << 0);
    /// Refuses to change unless `sv_cheats` is on.
    pub const CHEAT: ConVarFlags = ConVarFlags(1 << 1);
    /// Server pushes its value to every client; clients may not set it.
    pub const REPLICATED: ConVarFlags = ConVarFlags(1 << 2);
    /// Changing it announces the change to all players.
    pub const NOTIFY: ConVarFlags = ConVarFlags(1 << 3);
    /// Part of the client's identity, sent to the server on connect.
    pub const USERINFO: ConVarFlags = ConVarFlags(1 << 4);
    /// Hidden from `cvarlist` and autocomplete.
    pub const HIDDEN: ConVarFlags = ConVarFlags(1 << 5);
    /// Only meaningful in a developer build.
    pub const DEVELOPMENT: ConVarFlags = ConVarFlags(1 << 6);
    /// The server is allowed to run this on a client.
    pub const SERVER_CAN_EXECUTE: ConVarFlags = ConVarFlags(1 << 7);
    /// Nothing to do with how the game plays out: left out of a recorded
    /// demo, and allowed while one is playing. An archived convar is a
    /// person's own setting, and is taken to have it unless it is
    /// [`REPLICATED`](Self::REPLICATED).
    pub const DONT_RECORD: ConVarFlags = ConVarFlags(1 << 8);

    /// Whether every flag in `other` is set.
    #[inline]
    pub fn contains(self, other: ConVarFlags) -> bool {
        self.0 & other.0 == other.0
    }

    /// The flags set, by name, comma separated: what `help` shows.
    pub fn describe(self) -> String {
        let mut parts = Vec::new();
        for (flag, name) in [
            (Self::ARCHIVE, "archive"),
            (Self::CHEAT, "cheat"),
            (Self::REPLICATED, "replicated"),
            (Self::NOTIFY, "notify"),
            (Self::USERINFO, "userinfo"),
            (Self::HIDDEN, "hidden"),
            (Self::DEVELOPMENT, "development"),
            (Self::SERVER_CAN_EXECUTE, "server_can_execute"),
            (Self::DONT_RECORD, "dont_record"),
        ] {
            if self.contains(flag) {
                parts.push(name);
            }
        }
        parts.join(", ")
    }
}

impl std::ops::BitOr for ConVarFlags {
    type Output = ConVarFlags;
    fn bitor(self, o: ConVarFlags) -> ConVarFlags {
        ConVarFlags(self.0 | o.0)
    }
}

/// A single console variable.
///
/// The parsed forms are cached rather than reparsed per read, because convars
/// are read inside hot loops (`sv_gravity` every physics tick, `r_drawworld`
/// every frame) and `str::parse` in those loops is not free.
#[derive(Clone)]
pub struct ConVar {
    /// What it is called: `sv_gravity`.
    pub name: String,
    /// One line saying what it does.
    pub help: String,
    /// How it behaves: archived, a cheat, hidden.
    pub flags: ConVarFlags,
    /// The value it starts with, and `revert` goes back to.
    pub default: String,
    value: String,
    float: f32,
    int: i32,
    /// The lowest value it takes, if it is clamped.
    pub min: Option<f32>,
    /// The highest value it takes, if it is clamped.
    pub max: Option<f32>,
}

impl ConVar {
    /// Its value as written.
    pub fn string(&self) -> &str {
        &self.value
    }
    /// Its value as a number; 0 for text that is not one.
    pub fn float(&self) -> f32 {
        self.float
    }
    /// Its value as a whole number, truncated.
    pub fn int(&self) -> i32 {
        self.int
    }
    /// Whether it is non-zero.
    pub fn bool(&self) -> bool {
        self.int != 0
    }
    /// Whether it holds its default.
    pub fn is_default(&self) -> bool {
        self.value == self.default
    }

    /// Whether the game's course depends on it, rather than what one person
    /// sees, hears or prefers. See [`ConVarFlags::DONT_RECORD`].
    pub fn is_the_games(&self) -> bool {
        let personal = self.flags.contains(ConVarFlags::ARCHIVE)
            && !self.flags.contains(ConVarFlags::REPLICATED);
        !personal && !self.flags.contains(ConVarFlags::DONT_RECORD)
    }

    fn apply(&mut self, raw: &str) {
        let mut f: f32 = raw.trim().parse().unwrap_or(0.0);
        let clamped = {
            let mut v = f;
            if let Some(lo) = self.min {
                v = v.max(lo);
            }
            if let Some(hi) = self.max {
                v = v.min(hi);
            }
            v
        };
        // `inf` and `nan` parse as numbers, and no range holds them: a
        // clamped convar refuses them and keeps what it had.
        if !f.is_finite() && (self.min.is_some() || self.max.is_some()) {
            return;
        }
        // Only rewrite the string when clamping actually moved the value, so
        // that a non-numeric convar (a map name, a player name) keeps its text.
        if clamped != f && f.is_finite() {
            f = clamped;
            self.value = format!("{f}");
        } else {
            self.value = raw.to_string();
        }
        self.float = f;
        self.int = f as i32;
    }
}

/// Arguments to a concommand. `argv[0]` is the command name itself.
#[derive(Clone, Debug)]
pub struct Args {
    /// The words, split the way the console splits them: quotes keep a
    /// phrase together.
    pub argv: Vec<String>,
    /// Everything after the command name, verbatim -- what `say` wants.
    pub rest: String,
}

impl Args {
    /// How many words, the command's own name included.
    pub fn count(&self) -> usize {
        self.argv.len()
    }
    /// Word `i`; `get(0)` is the command's name, `get(1)` its first argument.
    pub fn get(&self, i: usize) -> Option<&str> {
        self.argv.get(i).map(|s| s.as_str())
    }
    /// The command's name.
    pub fn name(&self) -> &str {
        self.argv.first().map(|s| s.as_str()).unwrap_or("")
    }
    /// Word `i` as a number, if it is one.
    pub fn float(&self, i: usize) -> Option<f32> {
        self.get(i)?.parse().ok()
    }
    /// Word `i` as a whole number, if it is a number; a fraction is truncated.
    pub fn int(&self, i: usize) -> Option<i32> {
        self.get(i)?
            .parse()
            .ok()
            .or_else(|| self.get(i)?.parse::<f32>().ok().map(|f| f as i32))
    }
}

/// `text` less its first word, which may be quoted, and the space after it.
fn after_first_word(text: &str) -> &str {
    let text = text.trim_start();
    let end = match text.strip_prefix('"') {
        Some(quoted) => quoted.find('"').map_or(text.len(), |i| i + 2),
        None => text.find(char::is_whitespace).unwrap_or(text.len()),
    };
    text[end..].trim()
}

/// A concommand handler. Takes the console so commands can read convars,
/// print, and enqueue further commands.
pub type CommandFn = Arc<dyn Fn(&mut Console, &Args) + Send + Sync>;

/// Offers what a command's argument could be, given what has been typed of
/// it: map names for `map`, convar names for `revert`. See
/// [`Console::register_completer`].
pub type CompleteFn = Arc<dyn Fn(&Console, &str) -> Vec<String> + Send + Sync>;

/// How many lines of history are kept, here and in the file a host keeps
/// them in between sessions.
pub const MAX_HISTORY: usize = 200;

/// Called after a convar's value changes.
pub type ChangeFn = Arc<dyn Fn(&mut Console, &str, &str) + Send + Sync>;

/// A console command: a name, and what runs when it is typed.
#[derive(Clone)]
pub struct ConCommand {
    /// What is typed to run it.
    pub name: String,
    /// One line saying what it does.
    pub help: String,
    /// How it behaves: a cheat, hidden.
    pub flags: ConVarFlags,
    /// What runs.
    pub func: CommandFn,
}

/// Severity of a console line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    /// What was typed, repeated back.
    Echo,
    /// Ordinary output.
    Info,
    /// Something worth noticing.
    Warning,
    /// Something went wrong.
    Error,
    /// Shown only while `developer` is on.
    Developer,
}

/// One line of scrollback.
#[derive(Clone, Debug)]
pub struct LogLine {
    /// How it is shown.
    pub level: LogLevel,
    /// What it says.
    pub text: String,
}

/// How many lines of scrollback the console keeps.
const MAX_LOG_LINES: usize = 4096;

/// What runs an `exec` of a config file: given a name, hands back its text.
///
/// Shared and thread-safe because the console is reachable from wherever the
/// host puts it, and the handler outlives any one command.
type ExecHandler = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The console itself: convar table, command table, buffer and log.
pub struct Console {
    cvars: HashMap<String, ConVar>,
    change_callbacks: HashMap<String, Vec<ChangeFn>>,
    commands: HashMap<String, ConCommand>,
    aliases: HashMap<String, String>,
    /// Commands to run, and whether a person gave each.
    buffer: VecDeque<(String, bool)>,
    log: VecDeque<LogLine>,
    history: Vec<String>,
    /// Set by the `wait` command; blocks the rest of the buffer until the
    /// next [`Console::run_buffered`].
    waiting: bool,
    /// How many more runs of the buffer `wait` holds back.
    wait_frames: u32,
    /// How many commands `wait` has put back at the front of the buffer, which
    /// is where the next of them goes: the rest of an alias comes before the
    /// rest of the config that used it.
    put_back: usize,
    /// Whether what is running now came from a person -- typed, or a key --
    /// rather than from the game.
    by_hand: bool,
    /// The commands people have given that the game's course depends on, while
    /// something wants to know.
    given: Option<Vec<String>>,
    /// Whether those commands are refused instead.
    locked: bool,
    /// Reads a config file by name. Wired to the VFS by the engine, left
    /// unset in tools that have no filesystem of their own.
    exec_handler: Option<ExecHandler>,
    /// Depth guard: an `exec` that execs itself, or an alias that names
    /// itself, would otherwise spin forever.
    exec_depth: u32,
    /// Things commands have asked the host to do.
    ///
    /// A command only ever gets `&mut Console` -- deliberately, because that
    /// is what lets the same string work from a key binding, a config file
    /// and the command line. Anything needing more than the console (loading
    /// a map, running a script, quitting) leaves a request here and the host
    /// picks it up once a frame. A queue rather than a slot because two
    /// requests in one config file must both survive.
    requests: VecDeque<(String, String)>,
    /// What each command's arguments can be, for tab completion.
    completers: HashMap<String, CompleteFn>,
}

/// A request a command left for the host.
pub mod requests {
    /// Load a map. The payload is its name.
    pub const MAP: &str = "map";
    /// Exit.
    pub const QUIT: &str = "quit";
    /// Evaluate script source. The payload is the source.
    pub const SCRIPT: &str = "script";
    /// Load a script file by name.
    pub const SCRIPT_FILE: &str = "script_file";
    /// Forget every loaded script and load them again.
    pub const SCRIPT_RELOAD: &str = "script_reload";
    /// Play a sound by name.
    pub const PLAY_SOUND: &str = "play_sound";
    /// Stop every sound.
    pub const STOP_SOUND: &str = "stop_sound";
    /// Reopen the audio device and forget every loaded sound.
    pub const SOUND_RESTART: &str = "sound_restart";
    /// Open or close the console. Owned by the host, not the engine: a
    /// dedicated server has a console and no window to draw one in.
    pub const TOGGLE_CONSOLE: &str = "toggle_console";
    /// Spawn a physics prop at the player's position, for testing.
    pub const PHYS_SPAWN: &str = "phys_spawn";
    /// Print rigid-body simulation counts.
    pub const PHYS_STATS: &str = "phys_stats";
    /// Bind a key. The payload is `<key> <command...>`. Owned by the host,
    /// which is where the keyboard is.
    pub const BIND: &str = "bind";
    /// Unbind a key. The payload is the key.
    pub const UNBIND: &str = "unbind";
    /// Print every binding.
    pub const BIND_LIST: &str = "bindlist";
    /// Remove every binding, ahead of a config that sets them all.
    pub const UNBIND_ALL: &str = "unbindall";
}

const MAX_EXEC_DEPTH: u32 = 16;

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    /// A console with the built-in commands (`echo`, `exec`, `alias`,
    /// `help`...) and nothing else.
    pub fn new() -> Self {
        let mut con = Console {
            cvars: HashMap::new(),
            change_callbacks: HashMap::new(),
            commands: HashMap::new(),
            aliases: HashMap::new(),
            buffer: VecDeque::new(),
            log: VecDeque::new(),
            history: Vec::new(),
            waiting: false,
            wait_frames: 0,
            put_back: 0,
            by_hand: false,
            given: None,
            locked: false,
            exec_handler: None,
            exec_depth: 0,
            requests: VecDeque::new(),
            completers: HashMap::new(),
        };
        con.register_builtins();
        con
    }

    // ---- registration ----------------------------------------------------

    /// Register a convar with a default, flags and a line of help. Registering
    /// a name again replaces it.
    pub fn register_cvar(
        &mut self,
        name: &str,
        default: &str,
        flags: ConVarFlags,
        help: &str,
    ) -> &mut Self {
        let mut cv = ConVar {
            name: name.to_string(),
            help: help.to_string(),
            flags,
            default: default.to_string(),
            value: String::new(),
            float: 0.0,
            int: 0,
            min: None,
            max: None,
        };
        cv.apply(default);
        self.cvars.insert(name.to_string(), cv);
        self
    }

    /// Register a convar clamped to `[min, max]`.
    pub fn register_cvar_ranged(
        &mut self,
        name: &str,
        default: &str,
        min: Option<f32>,
        max: Option<f32>,
        flags: ConVarFlags,
        help: &str,
    ) -> &mut Self {
        self.register_cvar(name, default, flags, help);
        if let Some(cv) = self.cvars.get_mut(name) {
            cv.min = min;
            cv.max = max;
            let raw = cv.value.clone();
            cv.apply(&raw);
        }
        self
    }

    /// Register a command: `func` runs with the console and the words typed.
    pub fn register_command(
        &mut self,
        name: &str,
        flags: ConVarFlags,
        help: &str,
        func: impl Fn(&mut Console, &Args) + Send + Sync + 'static,
    ) -> &mut Self {
        self.commands.insert(
            name.to_string(),
            ConCommand {
                name: name.to_string(),
                help: help.to_string(),
                flags,
                func: Arc::new(func),
            },
        );
        self
    }

    /// Run `f` with the console, the convar's name and its old value, after
    /// the convar changes.
    pub fn on_change(
        &mut self,
        name: &str,
        f: impl Fn(&mut Console, &str, &str) + Send + Sync + 'static,
    ) {
        self.change_callbacks
            .entry(name.to_string())
            .or_default()
            .push(Arc::new(f));
    }

    /// What `exec <file>` reads: `f` is given the file's name and returns its
    /// text, or `None` when there is no such file.
    pub fn set_exec_handler(&mut self, f: impl Fn(&str) -> Option<String> + Send + Sync + 'static) {
        self.exec_handler = Some(Arc::new(f));
    }

    // ---- reading ---------------------------------------------------------

    /// A convar by name.
    pub fn cvar(&self, name: &str) -> Option<&ConVar> {
        self.cvars.get(name)
    }
    /// Whether a convar of this name is registered.
    pub fn has_cvar(&self, name: &str) -> bool {
        self.cvars.contains_key(name)
    }
    /// Whether a command of this name is registered.
    pub fn has_command(&self, name: &str) -> bool {
        self.commands.contains_key(name)
    }

    /// Convar value as a float, or `0.0` if it does not exist.
    ///
    /// Reads deliberately do not panic on a missing convar: subsystems query
    /// convars owned by other subsystems that may not have registered yet.
    pub fn float(&self, name: &str) -> f32 {
        self.cvars.get(name).map_or(0.0, |c| c.float)
    }
    /// Convar value as a whole number, or `0` if it does not exist.
    pub fn int(&self, name: &str) -> i32 {
        self.cvars.get(name).map_or(0, |c| c.int)
    }
    /// Whether a convar is non-zero; `false` if it does not exist.
    pub fn bool(&self, name: &str) -> bool {
        self.cvars.get(name).is_some_and(|c| c.int != 0)
    }
    /// Convar value as written, or empty if it does not exist.
    pub fn string(&self, name: &str) -> &str {
        self.cvars.get(name).map_or("", |c| c.value.as_str())
    }

    /// Every convar, in no order.
    pub fn cvars(&self) -> impl Iterator<Item = &ConVar> {
        self.cvars.values()
    }
    /// Every command, in no order.
    pub fn commands(&self) -> impl Iterator<Item = &ConCommand> {
        self.commands.values()
    }

    /// Convars whose value differs from their default and that are marked
    /// [`ConVarFlags::ARCHIVE`] -- exactly what belongs in `config.cfg`.
    pub fn archived(&self) -> Vec<(&str, &str)> {
        let mut out: Vec<_> = self
            .cvars
            .values()
            .filter(|c| c.flags.contains(ConVarFlags::ARCHIVE) && !c.is_default())
            .map(|c| (c.name.as_str(), c.value.as_str()))
            .collect();
        out.sort_by_key(|(n, _)| *n);
        out
    }

    /// How many names there are to complete against.
    ///
    /// Worth stating out loud when the console opens: the difference between
    /// "this thing accepts nothing" and "this thing accepts two hundred
    /// things, here is how to search them" is the whole of whether anyone
    /// uses it.
    pub fn name_count(&self) -> usize {
        self.complete("").len()
    }

    /// Names matching a prefix, for tab completion. Commands and convars
    /// together, sorted, hidden ones omitted.
    pub fn complete(&self, prefix: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .cvars
            .values()
            .filter(|c| !c.flags.contains(ConVarFlags::HIDDEN))
            .map(|c| c.name.clone())
            .chain(self.commands.values().map(|c| c.name.clone()))
            .chain(self.aliases.keys().cloned())
            .filter(|n| n.starts_with(prefix))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Say what `command`'s argument can be, for tab completion: the
    /// function is given what has been typed of the argument and returns
    /// every value it could become. Only the first argument completes.
    pub fn register_completer(
        &mut self,
        command: &str,
        f: impl Fn(&Console, &str) -> Vec<String> + Send + Sync + 'static,
    ) -> &mut Self {
        self.completers.insert(command.to_string(), Arc::new(f));
        self
    }

    /// Whole lines a partly typed line could become: the command's name
    /// while it is the only word, and then its argument, where the command
    /// has a completer. Sorted, each a line to put back in the input.
    pub fn complete_line(&self, line: &str) -> Vec<String> {
        let line = line.trim_start();
        let Some((command, argument)) = line.split_once(char::is_whitespace) else {
            return self.complete(line);
        };
        let argument = argument.trim_start();
        if argument.contains(char::is_whitespace) {
            return Vec::new();
        }
        let Some(completer) = self.completers.get(command) else {
            return Vec::new();
        };
        let mut out: Vec<String> = completer(self, argument)
            .into_iter()
            .filter(|v| v.starts_with(argument))
            .map(|v| format!("{command} {v}"))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Every convar's name, hidden ones left out: a completer for commands
    /// that take one.
    pub fn convar_names(&self) -> Vec<String> {
        self.cvars
            .values()
            .filter(|c| !c.flags.contains(ConVarFlags::HIDDEN))
            .map(|c| c.name.clone())
            .collect()
    }

    /// Replace the history, oldest first: what a host read back from the
    /// last session. Only the newest [`MAX_HISTORY`] lines are kept.
    pub fn set_history(&mut self, lines: Vec<String>) {
        let skip = lines.len().saturating_sub(MAX_HISTORY);
        self.history = lines.into_iter().skip(skip).collect();
    }

    // ---- writing ---------------------------------------------------------

    /// Set a convar, running its change callbacks. Bypasses cheat protection;
    /// this is the path engine code uses, not the path user input takes.
    pub fn set(&mut self, name: &str, value: &str) {
        let old = match self.cvars.get_mut(name) {
            Some(cv) => {
                let old = cv.value.clone();
                cv.apply(value);
                if cv.value == old {
                    return;
                }
                old
            }
            None => {
                self.warn(format!("set: unknown convar '{name}'"));
                return;
            }
        };
        // Turning cheats off takes back what they did, as Source does: a
        // noclip left on would otherwise outlive the permission for it.
        if name == "sv_cheats" && !self.bool("sv_cheats") {
            let cheats: Vec<(String, String)> = self
                .cvars
                .values()
                .filter(|c| c.flags.contains(ConVarFlags::CHEAT) && !c.is_default())
                .map(|c| (c.name.clone(), c.default.clone()))
                .collect();
            for (cheat, default) in cheats {
                self.set(&cheat, &default);
            }
        }
        // Callbacks are cloned out first: they take `&mut Console`, and the
        // map they live in belongs to that same Console.
        if let Some(cbs) = self.change_callbacks.get(name).cloned() {
            for cb in cbs {
                cb(self, name, &old);
            }
        }
    }

    /// Set a convar to a number.
    pub fn set_float(&mut self, name: &str, v: f32) {
        self.set(name, &v.to_string());
    }
    /// Set a convar to `1` or `0`.
    pub fn set_bool(&mut self, name: &str, v: bool) {
        self.set(name, if v { "1" } else { "0" });
    }

    // ---- logging ---------------------------------------------------------

    /// Print a line of ordinary output.
    pub fn print(&mut self, text: impl Into<String>) {
        self.log_line(LogLevel::Info, text.into());
    }
    /// Print a line as typed input, repeated back.
    pub fn echo(&mut self, text: impl Into<String>) {
        self.log_line(LogLevel::Echo, text.into());
    }
    /// Print a warning.
    pub fn warn(&mut self, text: impl Into<String>) {
        self.log_line(LogLevel::Warning, text.into());
    }
    /// Print an error.
    pub fn error(&mut self, text: impl Into<String>) {
        self.log_line(LogLevel::Error, text.into());
    }

    /// Developer-only output; suppressed unless `developer` is non-zero.
    pub fn developer(&mut self, text: impl Into<String>) {
        if self.int("developer") > 0 {
            self.log_line(LogLevel::Developer, text.into());
        }
    }

    fn log_line(&mut self, level: LogLevel, text: String) {
        // Named rather than left to the module path, which is
        // `kerosene_console` here and something else inside the published
        // `kerosene` crate: the relay recognises its own echo by this.
        const TARGET: &str = logging::CONSOLE_TARGET;
        match level {
            LogLevel::Error => log::error!(target: TARGET, "{text}"),
            LogLevel::Warning => log::warn!(target: TARGET, "{text}"),
            LogLevel::Developer => log::debug!(target: TARGET, "{text}"),
            _ => log::info!(target: TARGET, "{text}"),
        }
        self.log.push_back(LogLine { level, text });
        while self.log.len() > MAX_LOG_LINES {
            self.log.pop_front();
        }
    }

    /// Take everything the global logger has queued and put it in the
    /// scrollback. Called once a frame by the engine.
    ///
    /// This is what makes the rest of the engine visible from inside the
    /// game: without it, anything logged through the `log` crate went only to
    /// a terminal, and the console -- the one place anyone would look --
    /// showed nothing.
    pub fn drain_log_relay(&mut self, relay: &LogRelay) {
        let (lines, dropped) = relay.take();
        for line in lines {
            self.log.push_back(line);
            while self.log.len() > MAX_LOG_LINES {
                self.log.pop_front();
            }
        }
        if dropped > 0 {
            self.log_line(
                LogLevel::Warning,
                format!("{dropped} log lines dropped: something is logging faster than a frame"),
            );
        }
    }

    // ---- host requests ---------------------------------------------------

    /// Ask the host to do something the console cannot do itself.
    pub fn request(&mut self, kind: &str, payload: impl Into<String>) {
        self.requests.push_back((kind.to_string(), payload.into()));
    }

    /// Take everything commands have asked the host for.
    pub fn take_requests(&mut self) -> Vec<(String, String)> {
        self.requests.drain(..).collect()
    }

    /// How many requests are waiting to be taken.
    pub fn pending_requests(&self) -> usize {
        self.requests.len()
    }

    /// The scrollback, oldest first.
    pub fn log(&self) -> impl Iterator<Item = &LogLine> {
        self.log.iter()
    }
    /// How many lines of scrollback there are.
    pub fn log_len(&self) -> usize {
        self.log.len()
    }
    /// Empty the scrollback: `clear`.
    pub fn clear_log(&mut self) {
        self.log.clear();
    }
    /// Every line typed this session, oldest first.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    // ---- execution -------------------------------------------------------

    /// Queue text for execution on the next [`Console::run_buffered`].
    pub fn enqueue(&mut self, text: impl Into<String>) {
        for cmd in split_commands(&text.into()) {
            self.buffer.push_back((cmd, false));
        }
    }

    /// Queue text at the *front* of the buffer, ahead of whatever was
    /// already waiting -- for a host that wants a command to run before
    /// the rest of this frame's queue.
    pub fn enqueue_front(&mut self, text: impl Into<String>) {
        for cmd in split_commands(&text.into()).into_iter().rev() {
            self.buffer.push_front((cmd, false));
        }
    }

    /// Run everything currently buffered, stopping early at a `wait`.
    pub fn run_buffered(&mut self) {
        if self.wait_frames > 0 {
            self.wait_frames -= 1;
            return;
        }
        while !self.waiting {
            let Some((cmd, by_hand)) = self.buffer.pop_front() else {
                break;
            };
            self.by_hand = by_hand;
            self.execute_single(&cmd);
        }
        self.by_hand = false;
        self.waiting = false;
    }

    /// Execute text immediately, up to a `wait`: what follows one goes to the
    /// front of the buffer.
    pub fn execute(&mut self, text: &str) {
        self.execute_nested(text);
        self.waiting = false;
    }

    /// [`Console::execute`] for a config or an alias, where a `wait` holds up
    /// whatever ran it too.
    fn execute_nested(&mut self, text: &str) {
        let mut commands = split_commands(text).into_iter();
        while !self.waiting {
            let Some(cmd) = commands.next() else {
                return;
            };
            self.execute_single(&cmd);
        }
        for cmd in commands {
            self.buffer.insert(self.put_back, (cmd, self.by_hand));
            self.put_back += 1;
        }
    }

    /// Execute a line the way user input arrives: recorded in history, and
    /// with cheat protection enforced.
    pub fn execute_user(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) != Some(trimmed) {
            self.history.push(trimmed.to_string());
            if self.history.len() > MAX_HISTORY {
                self.history.remove(0);
            }
        }
        self.echo(format!("] {trimmed}"));
        self.by_hand = true;
        self.execute(trimmed);
        self.by_hand = false;
    }

    /// Start or stop keeping the commands people give that the game's course
    /// depends on: not a volume, not a screenshot, but a cheat, a weapon
    /// switch, a door fired by hand. An alias or a config counts as what it
    /// ran. What recording a demo needs; see [`Console::take_given`].
    pub fn keep_given(&mut self, on: bool) {
        self.given = on.then(Vec::new);
    }

    /// The commands given since the last call, in order, each a line that
    /// [`execute`](Console::execute) does over again.
    pub fn take_given(&mut self) -> Vec<String> {
        self.given.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Refuse the commands [`keep_given`](Console::keep_given) would keep: a
    /// demo is playing, and they would make it something that never happened.
    /// What the game itself runs is not affected.
    pub fn lock_given(&mut self, on: bool) {
        self.locked = on;
    }

    /// Whether a command that changes the game may go ahead, keeping it if
    /// somebody wants to know.
    fn may_give(&mut self, line: &str) -> bool {
        if !self.by_hand {
            return true;
        }
        if self.locked {
            self.warn(format!("a demo is playing: `{line}` has to wait for it"));
            return false;
        }
        if let Some(given) = &mut self.given {
            given.push(line.to_string());
        }
        true
    }

    /// Every convar the game's course depends on that is not at its default,
    /// sorted by name.
    pub fn game_convars(&self) -> Vec<(String, String)> {
        let mut out: Vec<_> = self
            .cvars
            .values()
            .filter(|c| c.is_the_games() && !c.is_default())
            .map(|c| (c.name.clone(), c.value.clone()))
            .collect();
        out.sort();
        out
    }

    /// Put every convar the game's course depends on where `values` has it,
    /// and at its default if it is not there. Returns what
    /// [`game_convars`](Console::game_convars) said before, to put back.
    pub fn set_game_convars(&mut self, values: &[(String, String)]) -> Vec<(String, String)> {
        let before = self.game_convars();
        // `sv_cheats` first: turning it off takes the cheats with it.
        let mut names: Vec<String> = self
            .cvars
            .values()
            .filter(|c| c.is_the_games())
            .map(|c| c.name.clone())
            .collect();
        names.sort_by_key(|n| (n != "sv_cheats", n.clone()));
        for name in names {
            let value = match values.iter().find(|(n, _)| *n == name) {
                Some((_, value)) => value.clone(),
                None => self.cvars[&name].default.clone(),
            };
            self.set(&name, &value);
        }
        before
    }

    /// Add flags to a command or a convar that is already registered.
    pub fn add_flags(&mut self, name: &str, flags: ConVarFlags) {
        if let Some(command) = self.commands.get_mut(name) {
            command.flags = command.flags | flags;
        }
        if let Some(cvar) = self.cvars.get_mut(name) {
            cvar.flags = cvar.flags | flags;
        }
    }

    fn execute_single(&mut self, line: &str) {
        let argv = tokenize(line);
        if argv.is_empty() {
            return;
        }
        let name = argv[0].clone();
        let rest = line[line.find(&name).map_or(0, |i| i + name.len())..]
            .trim()
            .to_string();
        let args = Args { argv, rest };

        if let Some(cmd) = self.commands.get(&name).cloned() {
            if cmd.flags.contains(ConVarFlags::CHEAT) && !self.cheats_enabled() {
                self.warn(format!(
                    "{name} is cheat-protected; set sv_cheats 1 to use it"
                ));
                return;
            }
            // What a command of the game's does is the command's doing and not
            // the person's. What `exec` or `toggle` does is still theirs.
            let by_hand = self.by_hand;
            if !cmd.flags.contains(ConVarFlags::DONT_RECORD) {
                if !self.may_give(line) {
                    return;
                }
                self.by_hand = false;
            }
            (cmd.func)(self, &args);
            self.by_hand = by_hand;
            return;
        }

        if let Some(expansion) = self.aliases.get(&name).cloned() {
            // Expanded in place rather than pushed onto the buffer, so that
            // `lowgrav; sv_gravity 500` runs in the order it was written and
            // an alias inside an exec'd config runs where its line is. The
            // depth guard is what stops `alias a a` -- or `a` and `b` that
            // name each other -- from expanding forever.
            if self.exec_depth >= MAX_EXEC_DEPTH {
                self.error(format!(
                    "alias: '{name}' expands deeper than {MAX_EXEC_DEPTH} levels; is it recursive?"
                ));
                return;
            }
            self.exec_depth += 1;
            self.execute_nested(&expansion);
            self.exec_depth -= 1;
            return;
        }

        if self.cvars.contains_key(&name) {
            if args.count() == 1 {
                let cv = &self.cvars[&name];
                let (value, default, help) =
                    (cv.value.clone(), cv.default.clone(), cv.help.clone());
                self.print(format!("\"{name}\" = \"{value}\" (default \"{default}\")"));
                if !help.is_empty() {
                    self.print(format!(" - {help}"));
                }
                return;
            }
            // Everything after the name, so `name "two words"` sets both words.
            let value = if args.count() == 2 {
                args.argv[1].clone()
            } else {
                args.rest.clone()
            };
            self.set_as_user(&name, &value);
            return;
        }

        self.warn(format!("unknown command '{name}'"));
    }

    /// Whether cheat-protected convars and commands are currently usable.
    pub fn cheats_enabled(&self) -> bool {
        // A missing sv_cheats means nobody registered the game rules yet --
        // in a tool, not a running server. Tools are not cheating.
        !self.has_cvar("sv_cheats") || self.bool("sv_cheats")
    }

    /// Set a convar on a player's say-so -- typed, `toggle`, `revert` -- with
    /// cheat protection held. Returns whether it was set.
    fn set_as_user(&mut self, name: &str, value: &str) -> bool {
        let Some(cv) = self.cvars.get(name) else {
            self.warn(format!("unknown convar '{name}'"));
            return false;
        };
        if cv.flags.contains(ConVarFlags::CHEAT) && !self.cheats_enabled() {
            self.warn(format!(
                "{name} is cheat-protected; set sv_cheats 1 to change it"
            ));
            return false;
        }
        if cv.is_the_games() && !self.may_give(&format!("{name} \"{value}\"")) {
            return false;
        }
        self.set(name, value);
        true
    }

    fn register_builtins(&mut self) {
        self.register_cvar(
            "developer",
            "0",
            ConVarFlags::DONT_RECORD,
            "Verbosity of developer output.",
        );

        self.register_command(
            "echo",
            ConVarFlags::DONT_RECORD,
            "Print text to the console.",
            |con, args| {
                let text = args.argv[1..].join(" ");
                con.echo(text);
            },
        );

        self.register_command(
            "wait",
            ConVarFlags::DONT_RECORD,
            "Hold the commands after this one for a frame, or for several: wait [frames]",
            |con, args| {
                let frames = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(1);
                con.waiting = frames > 0;
                con.wait_frames = u32::saturating_sub(frames, 1);
                con.put_back = 0;
            },
        );

        self.register_command(
            "clear",
            ConVarFlags::DONT_RECORD,
            "Clear the console scrollback.",
            |con, _| {
                con.clear_log();
            },
        );

        self.register_command(
            "alias",
            ConVarFlags::DONT_RECORD,
            "Define or list command aliases.",
            |con, args| {
                if args.count() < 2 {
                    let list: Vec<String> = con
                        .aliases
                        .iter()
                        .map(|(k, v)| format!("{k} : {v}"))
                        .collect();
                    for line in list {
                        con.print(line);
                    }
                    return;
                }
                let name = args.argv[1].clone();
                if args.count() == 2 {
                    con.aliases.remove(&name);
                    return;
                }
                // `alias go "a; b"` -- one quoted body -- is the usual form,
                // and its quotes come off so it runs as two commands. Written
                // unquoted, the body is kept as typed, so a quoted argument
                // inside it (`alias hi echo "one; two"`) stays one.
                let body = if args.count() == 3 {
                    args.argv[2].clone()
                } else {
                    after_first_word(&args.rest).to_string()
                };
                con.aliases.insert(name, body);
            },
        );

        self.register_command(
            "toggle",
            ConVarFlags::DONT_RECORD,
            "Flip a convar between 0 and non-zero.",
            |con, args| {
                let Some(name) = args.get(1).map(str::to_string) else {
                    con.warn("usage: toggle <convar>");
                    return;
                };
                let v = con.bool(&name);
                con.set_as_user(&name, if v { "0" } else { "1" });
            },
        );
        self.register_completer("toggle", |con, _| con.convar_names());

        self.register_command(
            "revert",
            ConVarFlags::DONT_RECORD,
            "Put a convar back to its default: revert <convar>",
            |con, args| {
                let Some(name) = args.get(1).map(str::to_string) else {
                    con.warn("usage: revert <convar>");
                    return;
                };
                let Some(default) = con.cvars.get(&name).map(|c| c.default.clone()) else {
                    con.warn(format!("unknown convar '{name}'"));
                    return;
                };
                if con.set_as_user(&name, &default) {
                    con.print(format!("\"{name}\" = \"{default}\""));
                }
            },
        );
        self.register_completer("revert", |con, _| con.convar_names());

        self.register_command(
            "incrementvar",
            ConVarFlags::DONT_RECORD,
            "incrementvar <convar> <min> <max> <delta>",
            |con, args| {
                let (Some(name), Some(min), Some(max), Some(delta)) = (
                    args.get(1).map(str::to_string),
                    args.float(2),
                    args.float(3),
                    args.float(4),
                ) else {
                    con.warn("usage: incrementvar <convar> <min> <max> <delta>");
                    return;
                };
                let mut v = con.float(&name) + delta;
                // Wrap rather than clamp, so a key bound to this cycles.
                if v > max {
                    v = min;
                }
                if v < min {
                    v = max;
                }
                con.set_as_user(&name, &v.to_string());
            },
        );
        self.register_completer("incrementvar", |con, _| con.convar_names());

        self.register_command(
            "exec",
            ConVarFlags::DONT_RECORD,
            "Run a config file.",
            |con, args| {
                let Some(name) = args.get(1).map(str::to_string) else {
                    con.warn("usage: exec <file.cfg>");
                    return;
                };
                if con.exec_depth >= MAX_EXEC_DEPTH {
                    con.error(format!(
                        "exec: refusing to nest deeper than {MAX_EXEC_DEPTH} ({name})"
                    ));
                    return;
                }
                let Some(handler) = con.exec_handler.clone() else {
                    con.warn("exec: no filesystem is attached to this console");
                    return;
                };
                match handler(&name) {
                    Some(text) => {
                        con.exec_depth += 1;
                        con.execute_nested(&text);
                        con.exec_depth -= 1;
                    }
                    None => con.warn(format!("exec: '{name}' not found")),
                }
            },
        );

        self.register_command(
            "find",
            ConVarFlags::DONT_RECORD,
            "Search convars and commands by substring.",
            |con, args| {
                let Some(needle) = args.get(1).map(str::to_lowercase) else {
                    con.warn("usage: find <substring>");
                    return;
                };
                let mut lines: Vec<String> = Vec::new();
                for cv in con.cvars.values() {
                    if cv.flags.contains(ConVarFlags::HIDDEN) {
                        continue;
                    }
                    if cv.name.to_lowercase().contains(&needle)
                        || cv.help.to_lowercase().contains(&needle)
                    {
                        lines.push(format!("{} = \"{}\" - {}", cv.name, cv.value, cv.help));
                    }
                }
                for c in con.commands.values() {
                    if c.name.to_lowercase().contains(&needle)
                        || c.help.to_lowercase().contains(&needle)
                    {
                        lines.push(format!("{} (command) - {}", c.name, c.help));
                    }
                }
                lines.sort();
                if lines.is_empty() {
                    con.print(format!("no matches for '{needle}'"));
                }
                for l in lines {
                    con.print(l);
                }
            },
        );

        self.register_command(
            "cvarlist",
            ConVarFlags::DONT_RECORD,
            "List every convar.",
            |con, _| {
                let mut lines: Vec<String> = con
                    .cvars
                    .values()
                    .filter(|c| !c.flags.contains(ConVarFlags::HIDDEN))
                    .map(|c| {
                        let flags = c.flags.describe();
                        let suffix = if flags.is_empty() {
                            String::new()
                        } else {
                            format!(" [{flags}]")
                        };
                        format!("{} = \"{}\"{suffix} - {}", c.name, c.value, c.help)
                    })
                    .collect();
                lines.sort();
                let n = lines.len();
                for l in lines {
                    con.print(l);
                }
                con.print(format!("{n} convars"));
            },
        );

        self.register_command(
            "cmdlist",
            ConVarFlags::DONT_RECORD,
            "List every command.",
            |con, _| {
                let mut lines: Vec<String> = con
                    .commands
                    .values()
                    .filter(|c| !c.flags.contains(ConVarFlags::HIDDEN))
                    .map(|c| {
                        let flags = c.flags.describe();
                        let suffix = if flags.is_empty() {
                            String::new()
                        } else {
                            format!(" [{flags}]")
                        };
                        format!("{} (command){suffix} - {}", c.name, c.help)
                    })
                    .collect();
                lines.sort();
                let n = lines.len();
                for l in lines {
                    con.print(l);
                }
                con.print(format!("{n} commands"));
            },
        );

        self.register_command(
            "help",
            ConVarFlags::DONT_RECORD,
            "Show help for a convar or command.",
            |con, args| {
                let Some(name) = args.get(1).map(str::to_string) else {
                    con.print("usage: help <name>. Try 'find <substring>' or 'cvarlist'.");
                    return;
                };
                if let Some(cv) = con.cvars.get(&name) {
                    let msg = format!(
                        "{} = \"{}\" (default \"{}\")\n  {}",
                        cv.name, cv.value, cv.default, cv.help
                    );
                    con.print(msg);
                } else if let Some(c) = con.commands.get(&name) {
                    let msg = format!("{} (command)\n  {}", c.name, c.help);
                    con.print(msg);
                } else {
                    con.warn(format!("no convar or command named '{name}'"));
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn con() -> Console {
        let mut c = Console::new();
        c.register_cvar(
            "sv_cheats",
            "0",
            ConVarFlags::NOTIFY,
            "Allow cheat commands.",
        );
        c.register_cvar("sv_gravity", "800", ConVarFlags::REPLICATED, "Gravity.");
        c
    }

    #[test]
    fn setting_a_convar_from_text() {
        let mut c = con();
        c.execute("sv_gravity 600");
        assert_eq!(c.float("sv_gravity"), 600.0);
        assert_eq!(c.int("sv_gravity"), 600);
        assert_eq!(c.string("sv_gravity"), "600");
    }

    #[test]
    fn multiple_commands_split_on_semicolons_and_newlines() {
        let mut c = con();
        c.execute("sv_gravity 100; sv_cheats 1\nsv_gravity 200");
        assert_eq!(c.float("sv_gravity"), 200.0);
        assert!(c.bool("sv_cheats"));
    }

    #[test]
    fn semicolons_inside_quotes_do_not_split() {
        let mut c = con();
        c.register_cvar("hostname", "server", ConVarFlags::NONE, "");
        c.execute(r#"hostname "a; b""#);
        assert_eq!(c.string("hostname"), "a; b");
    }

    #[test]
    fn cheat_protection_blocks_then_allows() {
        let mut c = con();
        c.register_cvar("sv_noclip", "0", ConVarFlags::CHEAT, "");
        c.execute("sv_noclip 1");
        assert!(
            !c.bool("sv_noclip"),
            "cheat convar must not change with sv_cheats off"
        );
        c.execute("sv_cheats 1; sv_noclip 1");
        assert!(c.bool("sv_noclip"));
    }

    #[test]
    fn engine_set_bypasses_cheat_protection() {
        // Engine code is trusted; only the text path is gated.
        let mut c = con();
        c.register_cvar("sv_noclip", "0", ConVarFlags::CHEAT, "");
        c.set("sv_noclip", "1");
        assert!(c.bool("sv_noclip"));
    }

    #[test]
    fn ranges_clamp() {
        let mut c = Console::new();
        c.register_cvar_ranged(
            "volume",
            "0.5",
            Some(0.0),
            Some(1.0),
            ConVarFlags::ARCHIVE,
            "",
        );
        c.execute("volume 5");
        assert_eq!(c.float("volume"), 1.0);
        c.execute("volume -3");
        assert_eq!(c.float("volume"), 0.0);
    }

    #[test]
    fn a_ranged_convar_refuses_what_is_not_a_finite_number() {
        let mut c = Console::new();
        c.register_cvar_ranged(
            "volume",
            "0.5",
            Some(0.0),
            Some(1.0),
            ConVarFlags::ARCHIVE,
            "",
        );
        for bad in ["nan", "inf", "-infinity"] {
            c.execute(&format!("volume {bad}"));
            assert_eq!(c.float("volume"), 0.5, "{bad}");
        }
    }

    #[test]
    fn an_alias_keeps_the_quotes_inside_its_body() {
        let mut c = con();
        c.execute(r#"alias hi echo "one; two""#);
        c.execute("hi");
        assert!(c.log().any(|l| l.text == "one; two"));
        assert!(!c.log().any(|l| l.text.contains("unknown")));
        // The usual form: one quoted body, run as two commands.
        c.execute(r#"alias both "sv_gravity 1; sv_gravity 2""#);
        c.execute("both");
        assert_eq!(c.float("sv_gravity"), 2.0);
    }

    #[test]
    fn non_numeric_convars_keep_their_text() {
        let mut c = Console::new();
        c.register_cvar("map", "kerosene_room", ConVarFlags::NONE, "");
        c.execute("map kero_arena");
        assert_eq!(c.string("map"), "kero_arena");
    }

    #[test]
    fn wait_holds_what_follows_it_for_as_many_frames_as_it_says() {
        let mut c = con();
        c.enqueue("sv_gravity 100; wait 3; sv_gravity 200; wait 0; sv_gravity 300");
        for _ in 0..3 {
            c.run_buffered();
            assert_eq!(c.float("sv_gravity"), 100.0);
        }
        c.run_buffered();
        assert_eq!(c.float("sv_gravity"), 300.0, "and no frames is no wait");
    }

    #[test]
    fn wait_works_inside_a_config_and_an_alias() {
        let mut c = con();
        c.register_cvar("trail", "", ConVarFlags::NONE, "");
        c.register_command("mark", ConVarFlags::NONE, "", |con, args| {
            let trail = format!("{}{}", con.string("trail"), args.get(1).unwrap_or(""));
            con.set("trail", &trail);
        });
        c.set_exec_handler(|name| {
            (name == "demo.cfg").then(|| "mark b\nstep\nmark e\nwait\nmark f".to_string())
        });
        c.execute("alias step \"mark c; wait; mark d\"");
        c.enqueue("mark a; exec demo.cfg; mark g");

        // Each wait holds up everything that led to it, and it all goes on
        // in the order it was written.
        for so_far in ["abc", "abcde", "abcdefg"] {
            c.run_buffered();
            assert_eq!(c.string("trail"), so_far);
        }
    }

    /// A console with something of everything a person might type.
    fn con_for_demos() -> Console {
        let mut c = con();
        c.register_cvar("volume", "1", ConVarFlags::ARCHIVE, "");
        let both = ConVarFlags::ARCHIVE | ConVarFlags::REPLICATED;
        c.register_cvar("sv_stream", "1", both, "");
        c.register_command("slot2", ConVarFlags::NONE, "", |con, _| {
            con.execute("sv_gravity 1");
            con.enqueue("sv_gravity 2");
        });
        c.register_command("screenshot", ConVarFlags::DONT_RECORD, "", |_, _| {});
        c.set_exec_handler(|_| Some("slot2\nvolume 0.5\nstep".to_string()));
        c.execute("alias step \"sv_gravity 5; wait; slot2\"");
        c
    }

    #[test]
    fn the_commands_kept_are_the_ones_that_change_the_game() {
        let mut c = con_for_demos();
        c.execute_user("slot2");
        assert!(c.take_given().is_empty(), "nobody asked yet");
        c.run_buffered();

        c.keep_given(true);
        // The player's own business, and looking at a convar.
        c.execute_user("volume 0.2; screenshot; sv_gravity; echo hello; nonsense");
        assert!(c.take_given().is_empty());
        // What the command itself runs follows from it.
        c.execute_user("slot2; sv_stream 0");
        c.run_buffered();
        assert_eq!(c.take_given(), ["slot2", "sv_stream \"0\""]);
        // What the game runs is the game's.
        c.execute("sv_gravity 7");
        c.enqueue("slot2");
        c.run_buffered();
        assert!(c.take_given().is_empty());
        // `toggle` and the rest are kept as what they came to.
        c.execute_user("toggle sv_stream; toggle volume");
        assert_eq!(c.take_given(), ["sv_stream \"1\""]);
        // So is a config, and an alias inside it, and what its `wait` left
        // for the next frame.
        c.execute_user("exec any.cfg");
        assert_eq!(c.take_given(), ["slot2", "sv_gravity \"5\""]);
        c.run_buffered();
        assert_eq!(c.take_given(), ["slot2"]);
    }

    #[test]
    fn a_locked_console_refuses_what_it_would_have_kept() {
        let mut c = con_for_demos();
        c.lock_given(true);
        c.execute_user("sv_gravity 123; slot2; volume 0.2");
        assert_eq!(c.float("sv_gravity"), 800.0);
        assert_eq!(c.float("volume"), 0.2);
        c.execute("sv_gravity 456");
        assert_eq!(c.float("sv_gravity"), 456.0, "the game still can");
        c.lock_given(false);
        c.execute_user("sv_gravity 123");
        assert_eq!(c.float("sv_gravity"), 123.0);
    }

    #[test]
    fn game_convars_can_be_swapped_for_others_and_put_back() {
        let mut c = con_for_demos();
        c.register_cvar("sv_cheats", "0", ConVarFlags::NONE, "");
        c.register_cvar("noclip", "0", ConVarFlags::CHEAT, "");
        c.execute("sv_gravity 300; volume 0.2");
        let theirs = [
            ("noclip".to_string(), "1".to_string()),
            ("sv_cheats".to_string(), "1".to_string()),
        ];
        let mine = c.set_game_convars(&theirs);
        assert_eq!(c.float("sv_gravity"), 800.0, "theirs was at its default");
        assert_eq!(c.game_convars(), theirs);
        assert_eq!(c.float("volume"), 0.2, "not theirs to change");

        c.set_game_convars(&mine);
        assert_eq!(c.float("sv_gravity"), 300.0);
        assert!(!c.bool("noclip") && !c.bool("sv_cheats"));
    }

    #[test]
    fn a_wait_typed_by_hand_holds_up_only_its_own_line() {
        let mut c = con();
        c.execute("wait; sv_gravity 1");
        c.execute("sv_gravity 2; sv_gravity 3");
        assert_eq!(c.float("sv_gravity"), 3.0);
        c.run_buffered();
        assert_eq!(c.float("sv_gravity"), 1.0);
    }

    #[test]
    fn wait_defers_the_rest_of_the_buffer() {
        let mut c = con();
        c.enqueue("sv_gravity 100; wait; sv_gravity 200");
        c.run_buffered();
        assert_eq!(
            c.float("sv_gravity"),
            100.0,
            "the post-wait command must not have run yet"
        );
        c.run_buffered();
        assert_eq!(c.float("sv_gravity"), 200.0);
    }

    #[test]
    fn change_callbacks_fire_once_per_real_change() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let hits = Arc::new(AtomicU32::new(0));
        let h = hits.clone();
        let mut c = con();
        c.on_change("sv_gravity", move |_, _, _| {
            h.fetch_add(1, Ordering::SeqCst);
        });
        c.execute("sv_gravity 600");
        c.execute("sv_gravity 600"); // no-op, must not fire
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn change_callback_sees_the_old_value() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(String::new()));
        let s = seen.clone();
        let mut c = con();
        c.on_change("sv_gravity", move |_, _, old| {
            *s.lock().unwrap() = old.to_string();
        });
        c.execute("sv_gravity 600");
        assert_eq!(&*seen.lock().unwrap(), "800");
    }

    #[test]
    fn toggling_a_cheat_is_still_cheating() {
        let mut c = con();
        c.register_cvar("sv_noclip", "0", ConVarFlags::CHEAT, "");
        c.execute("toggle sv_noclip; incrementvar sv_noclip 0 1 1");
        assert!(!c.bool("sv_noclip"));
        c.execute("sv_cheats 1; toggle sv_noclip");
        assert!(c.bool("sv_noclip"));
        // And turning cheats off takes it back.
        c.execute("sv_cheats 0");
        assert!(!c.bool("sv_noclip"));
    }

    #[test]
    fn revert_puts_a_convar_back() {
        let mut c = con();
        c.execute("sv_gravity 100");
        c.execute("revert sv_gravity");
        assert_eq!(c.float("sv_gravity"), 800.0);
        c.execute("revert nothing_here");
        assert!(c.log().any(|l| l.text.contains("unknown convar")));
    }

    #[test]
    fn arguments_complete_where_a_command_says_how() {
        let mut c = con();
        c.register_command("map", ConVarFlags::NONE, "", |_, _| {});
        c.register_completer("map", |_, _| {
            vec!["arena".into(), "atrium".into(), "bunker".into()]
        });
        assert_eq!(c.complete_line("ma"), ["map"]);
        assert_eq!(c.complete_line("map a"), ["map arena", "map atrium"]);
        assert_eq!(c.complete_line("map b"), ["map bunker"]);
        assert!(c.complete_line("map arena extra").is_empty());
        assert_eq!(c.complete_line("revert sv_g"), ["revert sv_gravity"]);
        assert!(
            c.complete_line("echo x").is_empty(),
            "no completer, no guess"
        );
    }

    #[test]
    fn history_is_capped_and_can_be_restored() {
        let mut c = con();
        c.set_history((0..MAX_HISTORY + 10).map(|i| format!("echo {i}")).collect());
        assert_eq!(c.history().len(), MAX_HISTORY);
        assert_eq!(c.history()[0], "echo 10", "the oldest go");
        c.execute_user("echo new");
        assert_eq!(c.history().len(), MAX_HISTORY);
        assert_eq!(c.history().last().unwrap(), "echo new");
    }

    #[test]
    fn aliases_expand() {
        let mut c = con();
        c.execute("alias lowgrav sv_gravity 200");
        c.enqueue("lowgrav");
        c.run_buffered();
        assert_eq!(c.float("sv_gravity"), 200.0);
    }

    #[test]
    fn a_self_referential_alias_terminates() {
        let mut c = con();
        c.execute("alias a b");
        c.execute("alias b a");
        c.enqueue("a");
        c.run_buffered();
        c.execute("a");
        assert!(c.log().any(|l| l.text.contains("recursive")));
    }

    #[test]
    fn aliases_run_in_order_with_what_follows_them() {
        let mut c = con();
        c.execute("alias lowgrav sv_gravity 200");
        c.execute("lowgrav; sv_gravity 500");
        assert_eq!(c.float("sv_gravity"), 500.0);
    }

    #[test]
    fn exec_runs_config_text_before_queued_commands() {
        let mut c = con();
        c.set_exec_handler(|name| (name == "autoexec.cfg").then(|| "sv_gravity 42".to_string()));
        c.execute("exec autoexec.cfg");
        assert_eq!(c.float("sv_gravity"), 42.0);
    }

    #[test]
    fn self_referential_exec_terminates() {
        let mut c = con();
        c.set_exec_handler(|_| Some("exec loop.cfg".to_string()));
        c.execute("exec loop.cfg"); // must return rather than hang
        assert!(c.log().any(|l| l.level == LogLevel::Error));
    }

    #[test]
    fn unknown_command_warns_rather_than_panicking() {
        let mut c = con();
        c.execute("thiscommanddoesnotexist 1 2 3");
        assert!(c.log().any(|l| l.level == LogLevel::Warning));
    }

    #[test]
    fn archived_lists_only_changed_archive_convars() {
        let mut c = Console::new();
        c.register_cvar("volume", "0.5", ConVarFlags::ARCHIVE, "");
        c.register_cvar("name", "player", ConVarFlags::ARCHIVE, "");
        c.register_cvar("temp", "1", ConVarFlags::NONE, "");
        c.execute("volume 0.8; temp 9");
        assert_eq!(c.archived(), vec![("volume", "0.8")]);
    }

    #[test]
    fn completion_is_sorted_and_hides_hidden() {
        let mut c = Console::new();
        c.register_cvar("r_draw", "1", ConVarFlags::NONE, "");
        c.register_cvar("r_drawworld", "1", ConVarFlags::NONE, "");
        c.register_cvar("r_secret", "1", ConVarFlags::HIDDEN, "");
        let got = c.complete("r_");
        assert_eq!(got, vec!["r_draw", "r_drawworld"]);
    }

    #[test]
    fn commands_can_queue_more_commands() {
        let mut c = con();
        c.register_command("chain", ConVarFlags::NONE, "", |con, _| {
            con.enqueue_front("sv_gravity 333");
        });
        c.enqueue("chain");
        c.run_buffered();
        assert_eq!(c.float("sv_gravity"), 333.0);
    }

    #[test]
    fn cmdlist_lists_commands_but_cvarlist_does_not() {
        let mut c = con();
        c.register_command("phys_spawn", ConVarFlags::CHEAT, "Spawn a cube.", |_, _| {});

        c.execute("cmdlist");
        let commands: String = c.log().map(|l| l.text.as_str()).collect();
        assert!(commands.contains("phys_spawn (command)"), "{commands}");

        c.clear_log();
        c.execute("cvarlist");
        let cvars: String = c.log().map(|l| l.text.as_str()).collect();
        assert!(
            !cvars.contains("phys_spawn"),
            "commands do not belong in cvarlist: {cvars}"
        );
    }
}
