// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Demos: a game as it was played, to watch again.
//!
//! A demo does not hold what happened. It holds what a person did -- each
//! tick's input, and the console commands they gave -- and playing it is
//! playing the game again with that in place of the keyboard. So a demo is
//! small, it can be watched with other settings, and it is a test: if the
//! game no longer comes out the same, something it depends on changed.
//!
//! That works because a tick depends on nothing but the one before it. The
//! dice are seeded by the map, nothing reads the clock on the wall, and the
//! props are simulated in the same order every time. A recording starts by
//! loading the map again, so that there is no "before" to store.
//!
//! Every second of the recording carries a fingerprint of the game, and the
//! end does too, so a playback that goes wrong says where it began to. What
//! makes one go wrong is a changed map, changed game code, or a processor
//! whose arithmetic rounds differently: a demo belongs to the build that
//! made it.
//!
//! | Command | |
//! |---|---|
//! | `record <name> [map]` | Load the map again and record from its start |
//! | `stop` | Stop recording, or playing |
//! | `playdemo <name>` | Watch one |
//! | `demos` | List them |
//!
//! `mygame --playdemo <name>` plays one with no window and fails if it did
//! not come out the same, which is a recorded playthrough as a test.
//!
//! Two things are not in a demo. Commands run by a menu's buttons are not
//! (one that loads a map ends the recording, as any level change does), and
//! neither is anything a game changes from [`Game::frame`](crate::Game::frame)
//! rather than from a tick, since frames come as fast as they are drawn.

use crate::engine::Engine;
use crate::input::InputState;
use crate::save::valid_name;
use anyhow::{Context, Result, bail};
use kerosene_console::{ConVarFlags, Console};
use kerosene_math::Angles;
use kerosene_resource::bytes::{Reader, Writer};
use std::collections::BTreeSet;

/// Where demos go, under the first writable search path.
pub const DEMO_DIR: &str = "demo";
/// A demo file's extension.
pub const EXTENSION: &str = "kdem";
/// The layout this engine writes, and the only one it reads: a demo belongs
/// to the build that made it, so an old layout is of no use to a new one.
pub const FORMAT: u32 = 1;

const MAGIC: u32 = u32::from_le_bytes(*b"KDEM");

/// How many ticks go by between two fingerprints: a second's worth.
const CHECK_EVERY: usize = 64;

/// Console requests this module answers.
mod requests {
    pub const RECORD: &str = "record";
    pub const STOP: &str = "stop";
    pub const PLAY: &str = "playdemo";
    pub const LIST: &str = "demos";
}

/// What a person did in one tick.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DemoTick {
    /// How they moved and looked.
    pub input: InputState,
    /// The game's own held actions that were down. See
    /// [`InputSystem::action_held`](crate::InputSystem::action_held).
    pub actions: BTreeSet<String>,
    /// The console commands they gave since the tick before, in order.
    pub commands: Vec<String>,
    /// The scenes whose files had been read since the tick before, which was
    /// up to the disk and not to them. See [`crate::scenes`].
    pub arrived: Vec<String>,
}

/// A recorded game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Demo {
    /// The map it was played on.
    pub map: String,
    /// A fingerprint of the map's file, to say so if it has changed since.
    pub map_hash: u64,
    /// The engine version that recorded it.
    pub engine: String,
    /// The convars that were not at their defaults, of those the game's
    /// course depends on.
    pub convars: Vec<(String, String)>,
    /// What [`Game::save`](crate::Game::save) said as the recording started,
    /// as JSON.
    pub game: String,
    /// Every tick, in order.
    pub ticks: Vec<DemoTick>,
    /// A fingerprint of the game after every second.
    pub checks: Vec<u64>,
    /// The fingerprint after the last tick.
    pub end: u64,
}

// What a tick's first byte says follows it.
const MOVED: u32 = 1 << 8;
const LOOKED: u32 = 1 << 9;
const ACTED: u32 = 1 << 10;
const SPOKE: u32 = 1 << 11;
const ARRIVED: u32 = 1 << 12;

/// The buttons of an input, one bit each.
fn buttons(input: &InputState) -> u32 {
    [
        input.jump,
        input.duck,
        input.attack,
        input.use_key,
        input.walk,
    ]
    .iter()
    .enumerate()
    .fold(0, |bits, (i, &down)| bits | (u32::from(down) << i))
}

impl Demo {
    /// How long it is, in ticks.
    pub fn len(&self) -> usize {
        self.ticks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ticks.is_empty()
    }

    /// The demo as a file. Each tick is written as what changed since the one
    /// before, so a minute is a few dozen kilobytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u32(MAGIC).u32(FORMAT).str(&self.engine);
        w.str(&self.map).u64(self.map_hash);
        w.u32(self.convars.len() as u32);
        for (name, value) in &self.convars {
            w.str(name).str(value);
        }
        w.str(&self.game);

        w.u32(self.ticks.len() as u32);
        let mut last = DemoTick::default();
        for tick in &self.ticks {
            let (now, then) = (&tick.input, &last.input);
            // By their bits: the two zeros are equal, and are not the same.
            let bits_of = |v: [f32; 3]| v.map(f32::to_bits);
            let axes = [now.forward, now.side, now.up];
            let moved = bits_of(axes) != bits_of([then.forward, then.side, then.up]);
            let a = now.view_angles;
            let looks = |a: Angles| bits_of([a.pitch, a.yaw, a.roll]);
            let looked = looks(a) != looks(then.view_angles);
            let mut bits = buttons(now);
            for (set, bit) in [
                (moved, MOVED),
                (looked, LOOKED),
                (tick.actions != last.actions, ACTED),
                (!tick.commands.is_empty(), SPOKE),
                (!tick.arrived.is_empty(), ARRIVED),
            ] {
                bits |= if set { bit } else { 0 };
            }
            w.u32(bits);
            if bits & MOVED != 0 {
                axes.iter().for_each(|v| _ = w.f32(*v));
            }
            if bits & LOOKED != 0 {
                w.f32(a.pitch).f32(a.yaw).f32(a.roll);
            }
            if bits & ACTED != 0 {
                w.strs(&tick.actions.iter().collect::<Vec<_>>());
            }
            if bits & SPOKE != 0 {
                w.strs(&tick.commands);
            }
            if bits & ARRIVED != 0 {
                w.strs(&tick.arrived);
            }
            last.clone_from(tick);
        }
        w.u32(self.checks.len() as u32);
        self.checks.iter().for_each(|c| _ = w.u64(*c));
        w.u64(self.end);
        w.finish()
    }

    /// Read what [`Demo::to_bytes`] wrote.
    pub fn from_bytes(bytes: &[u8]) -> Result<Demo> {
        let mut r = Reader::new(bytes);
        if r.u32().ok() != Some(MAGIC) {
            bail!("not a demo");
        }
        let format = r.u32()?;
        let engine = r.str()?.to_string();
        if format != FORMAT {
            bail!(
                "recorded by Kerosene {engine}, in format {format}; this one plays format {FORMAT}"
            );
        }
        let mut demo = Demo {
            engine,
            map: r.str()?.to_string(),
            map_hash: r.u64()?,
            ..Default::default()
        };
        for _ in 0..r.u32()? {
            let name = r.str()?.to_string();
            demo.convars.push((name, r.str()?.to_string()));
        }
        demo.game = r.str()?.to_string();

        let mut tick = DemoTick::default();
        for _ in 0..r.u32()? {
            let bits = r.u32()?;
            let down = |i: u32| bits & (1 << i) != 0;
            tick.input.jump = down(0);
            tick.input.duck = down(1);
            tick.input.attack = down(2);
            tick.input.use_key = down(3);
            tick.input.walk = down(4);
            if bits & MOVED != 0 {
                tick.input.forward = r.f32()?;
                tick.input.side = r.f32()?;
                tick.input.up = r.f32()?;
            }
            if bits & LOOKED != 0 {
                tick.input.view_angles = Angles::new(r.f32()?, r.f32()?, r.f32()?);
            }
            if bits & ACTED != 0 {
                tick.actions = r.strs()?.into_iter().map(str::to_string).collect();
            }
            tick.commands.clear();
            if bits & SPOKE != 0 {
                tick.commands = r.strs()?.into_iter().map(str::to_string).collect();
            }
            tick.arrived.clear();
            if bits & ARRIVED != 0 {
                tick.arrived = r.strs()?.into_iter().map(str::to_string).collect();
            }
            demo.ticks.push(tick.clone());
        }
        for _ in 0..r.u32()? {
            demo.checks.push(r.u64()?);
        }
        demo.end = r.u64()?;
        Ok(demo)
    }

    /// The fingerprint recorded after `tick` ticks, if there is one.
    fn check_after(&self, tick: usize) -> Option<u64> {
        if tick == self.ticks.len() {
            return Some(self.end);
        }
        tick.is_multiple_of(CHECK_EVERY)
            .then(|| self.checks.get(tick / CHECK_EVERY - 1).copied())
            .flatten()
    }
}

/// How a playback went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoResult {
    /// The demo's name.
    pub name: String,
    /// How many ticks were played.
    pub played: usize,
    /// How many there are.
    pub length: usize,
    /// The first tick at which the game was found not to be as recorded. It
    /// went wrong there or in the second before.
    pub differs_at: Option<usize>,
}

impl DemoResult {
    /// Whether it was played to its end and came out as it was recorded.
    pub fn same(&self) -> bool {
        self.played == self.length && self.differs_at.is_none()
    }
}

/// A demo being watched.
pub(crate) struct Playback {
    name: String,
    demo: Demo,
    /// The next tick to play.
    at: usize,
    /// Which way the player faced in the last two ticks.
    view: (Angles, Angles),
    differs_at: Option<usize>,
    /// The convars to put back afterwards.
    mine: Vec<(String, String)>,
}

/// What demos are doing.
#[derive(Default)]
pub(crate) enum State {
    #[default]
    Idle,
    /// The map is being loaded to record on.
    Starting {
        name: String,
        map: String,
    },
    Recording {
        name: String,
        demo: Demo,
    },
    /// The map is being loaded to play on.
    Loading(Box<Playback>),
    Playing(Box<Playback>),
}

/// Where a demo of this name lives in the file system.
pub fn demo_path(name: &str) -> String {
    format!("{DEMO_DIR}/{name}.{EXTENSION}")
}

/// FNV-1a, a word at a time.
struct Fingerprint(u64);

impl Fingerprint {
    fn new() -> Self {
        Fingerprint(0xcbf2_9ce4_8422_2325)
    }

    fn u64(&mut self, v: u64) -> &mut Self {
        self.0 = (self.0 ^ v).wrapping_mul(0x0100_0000_01b3).rotate_left(23);
        self
    }

    fn f32s(&mut self, v: impl Into<[f32; 3]>) -> &mut Self {
        for x in v.into() {
            self.u64(u64::from(x.to_bits()));
        }
        self
    }

    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        v.iter().for_each(|b| _ = self.u64(u64::from(*b)));
        self
    }
}

impl Engine {
    /// A number that stands for the state of the game: where the player and
    /// every entity is, what the player has left, the dice. Two games that
    /// went the same way have the same one.
    pub fn state_fingerprint(&self) -> u64 {
        let mut h = Fingerprint::new();
        let angles = |a: Angles| [a.pitch, a.yaw, a.roll];
        h.u64(self.tick_count).u64(self.rng.state());
        h.u64(u64::from(self.time.to_bits()));
        let p = &self.player;
        h.f32s(p.movement.origin).f32s(p.movement.velocity);
        h.f32s(angles(p.view_angles));
        h.u64(u64::from(p.health.to_bits()));
        h.u64(u64::from(p.movement.on_ground) | u64::from(p.movement.ducked) << 1);
        for e in self.entities.iter() {
            // Not its generation, which says how many times this engine has used
            // the place, and that is no business of this game's.
            h.u64(u64::from(e.id.index));
            h.bytes(e.classname.as_bytes());
            h.f32s(e.origin).f32s(angles(e.angles));
        }
        h.0
    }

    /// Load `map` -- or with `None`, the map that is running -- again, and
    /// record from its start until [`stop_demo`](Engine::stop_demo), the map
    /// changes, or the game ends. The load is at the start of the next frame.
    pub fn record_demo(&mut self, name: &str, map: Option<&str>) -> Result<()> {
        if !valid_name(name) {
            bail!("`{name}` is not a demo name: letters, digits, `_`, `-` and `.`, up to 64");
        }
        let Some(map) = map.or(self.scene_name()).map(str::to_string) else {
            bail!("no map is running; say which to record on");
        };
        self.stop_demo();
        self.request_scene(&map);
        self.demo = State::Starting {
            name: name.to_string(),
            map,
        };
        Ok(())
    }

    /// Play the demo called `name` from the start of the next frame: on its
    /// map, with its settings. Whatever the player does meanwhile is ignored,
    /// and afterwards they have the game, where the demo left it.
    pub fn play_demo(&mut self, name: &str) -> Result<()> {
        if !valid_name(name) {
            bail!("`{name}` is not a demo name");
        }
        let bytes = self.vfs.read_optional(&demo_path(name))?;
        let bytes = bytes.with_context(|| format!("no demo named `{name}`"))?;
        let demo = Demo::from_bytes(&bytes).with_context(|| format!("demo `{name}`"))?;
        self.play_demo_data(name, demo)
    }

    /// [`play_demo`](Engine::play_demo), for a demo a game keeps somewhere of
    /// its own.
    pub fn play_demo_data(&mut self, name: &str, demo: Demo) -> Result<()> {
        if demo.is_empty() {
            bail!("demo `{name}` has nothing in it");
        }
        let map = self.vfs.read(&crate::engine::map_path(&demo.map));
        let map = map.with_context(|| format!("demo `{name}` is of {}", demo.map))?;
        self.stop_demo();
        if Fingerprint::new().bytes(&map).0 != demo.map_hash {
            self.console.warn(format!(
                "playdemo: {} has changed since `{name}` was recorded; it may not come out the same",
                demo.map
            ));
        }
        self.request_scene(&demo.map);
        // Before the load, because what spawns may ask.
        let mine = self.console.set_game_convars(&demo.convars);
        self.console.lock_given(true);
        self.demo = State::Loading(Box::new(Playback {
            name: name.to_string(),
            demo,
            at: 0,
            view: Default::default(),
            differs_at: None,
            mine,
        }));
        Ok(())
    }

    /// Stop recording, and write what there is; or stop playing, and give the
    /// player the game.
    pub fn stop_demo(&mut self) {
        match std::mem::take(&mut self.demo) {
            State::Idle | State::Starting { .. } => {}
            State::Recording { name, demo } => self.keep_recording(&name, &demo),
            State::Loading(playback) | State::Playing(playback) => self.end_playback(*playback),
        }
    }

    /// Whether a demo is being recorded.
    pub fn recording_demo(&self) -> bool {
        matches!(self.demo, State::Starting { .. } | State::Recording { .. })
    }

    /// Whether a demo is being played.
    pub fn playing_demo(&self) -> bool {
        matches!(self.demo, State::Loading(_) | State::Playing(_))
    }

    /// How the last playback went, once it is over.
    pub fn demo_result(&self) -> Option<&DemoResult> {
        self.demo_result.as_ref()
    }

    /// Every demo on disk, by name.
    pub fn list_demos(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .vfs
            .list(DEMO_DIR, Some(EXTENSION))
            .iter()
            .filter_map(|path| {
                let name = path.strip_prefix(DEMO_DIR)?.strip_prefix('/')?;
                Some(name.strip_suffix(&format!(".{EXTENSION}"))?.to_string())
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn keep_recording(&mut self, name: &str, demo: &Demo) {
        self.console.keep_given(false);
        let seconds = demo.len() as f32 * self.tick_interval();
        match self.vfs.write(&demo_path(name), &demo.to_bytes()) {
            Ok(path) => self
                .console
                .print(format!("recorded {seconds:.1} s to {}", path.display())),
            Err(e) => self.console.error(format!("record: {e}")),
        }
    }

    fn end_playback(&mut self, playback: Playback) {
        self.console.lock_given(false);
        self.console.set_game_convars(&playback.mine);
        self.input.release_all();
        let result = DemoResult {
            name: playback.name,
            played: playback.at,
            length: playback.demo.len(),
            differs_at: playback.differs_at,
        };
        let DemoResult {
            name,
            played,
            length,
            ..
        } = &result;
        match result.differs_at {
            Some(tick) => self.console.warn(format!(
                "demo {name}: not as it was recorded, from around tick {tick} of {length}"
            )),
            None if played < length => self
                .console
                .print(format!("demo {name}: stopped at tick {played} of {length}")),
            None => self.console.print(format!(
                "demo {name}: finished, {length} ticks, as it was recorded"
            )),
        }
        self.demo_result = Some(result);
    }

    /// The level is about to go: a demo does not outlast it.
    pub(crate) fn demo_level_leaving(&mut self) {
        if matches!(self.demo, State::Recording { .. } | State::Playing(_)) {
            self.stop_demo();
        }
    }

    /// A level has been loaded: the one a demo was waiting for, if one was.
    /// `fresh` is whether it is the map's own start and not a saved game.
    pub(crate) fn demo_level_loaded(&mut self, fresh: bool) {
        let Some(map) = self.scene_name().map(str::to_string) else {
            return;
        };
        match std::mem::take(&mut self.demo) {
            State::Starting { name, map: wanted } if fresh && map == wanted => {
                let file = self.vfs.read(&crate::engine::map_path(&map));
                let game = self.with_game_mut(|game, engine| game.save(engine));
                let demo = Demo {
                    map,
                    map_hash: Fingerprint::new().bytes(&file.unwrap_or_default()).0,
                    engine: crate::VERSION.to_string(),
                    convars: self.console.game_convars(),
                    game: game.unwrap_or_default().to_string(),
                    end: self.state_fingerprint(),
                    ..Default::default()
                };
                self.console.keep_given(true);
                self.console
                    .print(format!("recording {name}; `stop` ends it"));
                self.demo = State::Recording { name, demo };
            }
            State::Loading(mut playback) if fresh && map == playback.demo.map => {
                match serde_json::from_str(&playback.demo.game) {
                    Ok(serde_json::Value::Null) | Err(_) => {}
                    Ok(saved) => {
                        self.with_game_mut(|game, engine| game.load(engine, &saved));
                    }
                }
                let facing = self.player.view_angles;
                playback.view = (facing, facing);
                self.console.print(format!("playing {}", playback.name));
                self.demo = State::Playing(playback);
            }
            // Something else was loaded in its place.
            other => {
                self.demo = other;
                self.stop_demo();
                return;
            }
        }
        // Left over from before the load, where the demo cannot see it.
        self.player.use_held = false;
        self.player.attack_held = false;
        self.player.step_index = 0;
    }

    /// The input this tick runs on: what the host gave, unless a demo is
    /// playing. Called before anything else in a tick.
    pub(crate) fn demo_begin_tick(&mut self, input: &InputState) -> InputState {
        // What was asked for since the last tick happens before this one,
        // rather than at the end of whichever frame it was asked in: how many
        // ticks a frame has is a matter of how fast the machine is.
        let due = match &self.demo {
            State::Playing(playback) => {
                let tick = playback.demo.ticks.get(playback.at);
                Some(tick.map(|t| t.arrived.clone()).unwrap_or_default())
            }
            _ => None,
        };
        let arrived = self.receive_scenes(due.as_deref());
        self.settle_requests();
        match &mut self.demo {
            State::Recording { demo, .. } => {
                demo.ticks.push(DemoTick {
                    input: *input,
                    actions: self.input.actions().clone(),
                    commands: self.console.take_given(),
                    arrived,
                });
                self.console.run_buffered();
                self.settle_requests();
                *input
            }
            State::Playing(playback) => {
                let Some(tick) = playback.demo.ticks.get(playback.at).cloned() else {
                    return *input;
                };
                playback.view = (playback.view.1, tick.input.view_angles);
                self.input.set_actions(tick.actions);
                self.input.view_angles = tick.input.view_angles;
                for command in tick.commands {
                    self.console.execute(&command);
                }
                self.console.run_buffered();
                self.settle_requests();
                tick.input
            }
            _ => *input,
        }
    }

    /// The tick is over: take its fingerprint, or compare it.
    pub(crate) fn demo_end_tick(&mut self) {
        if !matches!(self.demo, State::Recording { .. } | State::Playing(_)) {
            return;
        }
        // The level goes at the next frame, which for a fast machine is this
        // tick and for a slow one is a few away. The demo ends here for both.
        let leaving = self.has_pending_scene();
        let now = self.state_fingerprint();
        let over = match &mut self.demo {
            State::Recording { demo, .. } => {
                demo.end = now;
                if demo.ticks.len().is_multiple_of(CHECK_EVERY) {
                    demo.checks.push(now);
                }
                leaving
            }
            State::Playing(playback) => {
                playback.at += 1;
                let at = playback.at;
                if playback.differs_at.is_none()
                    && playback.demo.check_after(at).is_some_and(|c| c != now)
                {
                    playback.differs_at = Some(at);
                }
                leaving || at >= playback.demo.len()
            }
            _ => false,
        };
        if over {
            self.stop_demo();
        }
    }

    /// Which way the player of a demo is facing, `alpha` of the way through
    /// this tick. `None` when there is no demo, and it is the mouse's to say.
    pub(crate) fn demo_view(&self, alpha: f32) -> Option<Angles> {
        match &self.demo {
            State::Playing(playback) => Some(playback.view.0.slerp(playback.view.1, alpha)),
            _ => None,
        }
    }

    /// Handle one of this module's console requests. `false` if it is not
    /// one.
    pub(crate) fn demo_console_request(&mut self, kind: &str, payload: &str) -> bool {
        let mut words = payload.split_whitespace();
        let name = words.next();
        match (kind, name) {
            (requests::RECORD, Some(name)) => {
                if let Err(e) = self.record_demo(name, words.next()) {
                    self.console.error(format!("record: {e:#}"));
                }
            }
            (requests::RECORD, None) => self.console.warn("usage: record <name> [map]"),
            (requests::PLAY, Some(name)) => {
                if let Err(e) = self.play_demo(name) {
                    self.console.error(format!("playdemo: {e:#}"));
                }
            }
            (requests::PLAY, None) => self.console.warn("usage: playdemo <name>"),
            (requests::STOP, _) => {
                if matches!(self.demo, State::Idle) {
                    self.console.print("no demo is being recorded or played");
                }
                self.stop_demo();
            }
            (requests::LIST, _) => {
                let demos = self.list_demos();
                if demos.is_empty() {
                    self.console.print("no demos");
                }
                for name in demos {
                    self.console.print(format!("  {name}"));
                }
            }
            _ => return false,
        }
        true
    }
}

/// Commands that are about this machine or this person, and not about the
/// game.
const LOCAL_COMMANDS: &[&str] = &[
    "bind",
    "bindlist",
    "changelevel",
    "condump",
    "disconnect",
    "exit",
    "host_writeconfig",
    "load",
    "map",
    "maps",
    "mem",
    "newgame",
    "pause",
    "phys_stats",
    "play",
    "quickload",
    "quicksave",
    "quit",
    "restart",
    "save",
    "saves",
    "screenshot",
    "snd_restart",
    "stopsound",
    "toggleconsole",
    "unbind",
    "unbindall",
    "version",
];

/// What begins the name of a convar that is about what is seen and heard.
const LOCAL_CONVARS: &[&str] = &["cl_", "host_", "m_", "map_", "mat_", "r_", "snd_", "ui_"];

pub(crate) fn register(console: &mut Console) {
    for (name, help) in [
        (
            requests::RECORD,
            "Load the map again and record a demo from its start: record <name> [map]",
        ),
        (requests::STOP, "Stop recording or playing a demo."),
        (requests::PLAY, "Watch a demo: playdemo <name>"),
        (requests::LIST, "List the demos there are."),
    ] {
        console.register_command(name, ConVarFlags::DONT_RECORD, help, move |con, args| {
            con.request(name, args.rest.clone())
        });
    }
}

/// Mark what a demo has no business with. Once everything of the engine's is
/// registered, and before the game's is: that is all the game's to say.
pub(crate) fn mark_local(console: &mut Console) {
    let local = console
        .convar_names()
        .into_iter()
        .filter(|name| LOCAL_CONVARS.iter().any(|p| name.starts_with(p)));
    for name in local.chain(LOCAL_COMMANDS.iter().map(|c| c.to_string())) {
        console.add_flags(&name, ConVarFlags::DONT_RECORD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Demo {
        let mut ticks = vec![DemoTick::default(); 200];
        for (i, t) in ticks.iter_mut().enumerate() {
            t.input.forward = if i > 20 { 1.0 } else { 0.0 };
            t.input.side = if i % 50 < 10 { -1.0 } else { 0.0 };
            t.input.jump = i % 30 == 0;
            t.input.walk = i % 7 == 0;
            t.input.view_angles.yaw = (i as f32 * 0.37).sin() * 90.0;
            if (60..90).contains(&i) {
                t.actions.insert("zoom".into());
            }
        }
        ticks[40].commands = vec!["slot2".into(), "sv_gravity \"200\"".into()];
        ticks[41].arrived = vec!["prefabs/gate".into()];
        Demo {
            map: "arena".into(),
            map_hash: 77,
            engine: "1.2.3".into(),
            convars: vec![("sv_cheats".into(), "1".into())],
            game: "{\"ammo\":3}".into(),
            ticks,
            checks: vec![1, 2, 3],
            end: 4,
        }
    }

    #[test]
    fn a_demo_reads_back_as_it_was_written() {
        let demo = sample();
        let bytes = demo.to_bytes();
        assert_eq!(Demo::from_bytes(&bytes).unwrap(), demo);
        // What stays the same is not written again.
        assert!(bytes.len() < demo.len() * 24, "{} bytes", bytes.len());
    }

    /// The two zeros are equal and are not the same: a player pushed by one
    /// has a velocity that is the other's in all but its sign, and the
    /// fingerprint sees the sign.
    #[test]
    fn a_zero_keeps_its_sign() {
        let mut demo = sample();
        demo.ticks = vec![DemoTick::default(); 2];
        demo.ticks[1].input.side = -0.0;
        demo.ticks[1].input.view_angles.pitch = -0.0;
        let back = Demo::from_bytes(&demo.to_bytes()).unwrap();
        let bits = |demo: &Demo| {
            let input = &demo.ticks[1].input;
            [input.side, input.view_angles.pitch].map(f32::to_bits)
        };
        assert_eq!(bits(&back), bits(&demo));
    }

    #[test]
    fn a_damaged_demo_is_refused_and_says_so() {
        let bytes = sample().to_bytes();
        for cut in [0, 3, 7, 40, bytes.len() / 2, bytes.len() - 1] {
            assert!(Demo::from_bytes(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        assert!(Demo::from_bytes(b"not a demo at all").is_err());

        let mut newer = bytes.clone();
        newer[4] = 9;
        let said = Demo::from_bytes(&newer).unwrap_err().to_string();
        assert!(
            said.contains("1.2.3") && said.contains("format 9"),
            "{said}"
        );
    }

    #[test]
    fn fingerprints_are_looked_up_by_the_second_and_at_the_end() {
        let demo = sample();
        assert_eq!(demo.check_after(63), None);
        assert_eq!(demo.check_after(64), Some(1));
        assert_eq!(demo.check_after(192), Some(3));
        assert_eq!(demo.check_after(200), Some(4));
    }

    #[test]
    fn every_command_called_local_is_one() {
        let engine = Engine::new(&crate::EngineConfig::default());
        for name in LOCAL_COMMANDS {
            let found = engine.console.complete(name);
            assert!(found.iter().any(|n| n == name), "no command `{name}`");
        }
    }
}
