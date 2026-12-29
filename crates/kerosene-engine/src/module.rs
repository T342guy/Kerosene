// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Game modules: redistributable crates of game code.
//!
//! A [`Game`] is one game's own code. A [`GameModule`] is code that more
//! than one game wants -- a universal NPC brain, an inventory, a dialogue
//! system -- packaged as a crate that a game adds to its `Cargo.toml` and
//! names in [`Game::game_modules`]. It can do what a game can: register
//! entity classes, read and change the engine on the tick, answer console and
//! entity requests, keep something in the save.
//!
//! # Loading order
//!
//! Everything comes up in one order, and goes down in the reverse:
//!
//! 1. **the engine**: its own parts, and its worker threads;
//! 2. **the modules**: each after the modules it [`requires`](GameModule::requires),
//!    otherwise in the order the game listed them;
//! 3. **the game**.
//!
//! A hook that every layer can hear -- `setup`, `map_loaded`, `pre_tick`,
//! `tick` -- reaches the modules in that order and then the game, so the game
//! sees what its modules did this tick and may overrule it. A class
//! registered later replaces an earlier one of the same name, so a game's
//! replaces its modules', which is how a game reskins one. `shutdown` runs the other way: the game, then the modules,
//! last-loaded first.
//!
//! Allocations a module makes inside its hooks are counted under its name
//! (see `kerosene::lifecycle::mem`), so `mem` shows what each module costs,
//! and `mem warn <MiB> <module>` holds one to a budget.
//!
//! # Writing one
//!
//! ```
//! use kerosene_engine::engine::{Engine, EngineConfig};
//! use kerosene_engine::game::Game;
//! use kerosene_engine::module::GameModule;
//! use kerosene_entity::{ClassDef, ClassRegistry};
//!
//! /// What `npc-brain`'s crate exports: a type, and nothing else needed.
//! struct NpcBrain;
//!
//! impl GameModule for NpcBrain {
//!     fn name(&self) -> &'static str { "npc-brain" }
//!     fn version(&self) -> &'static str { env!("CARGO_PKG_VERSION") }
//!     fn classes(&self, registry: &mut ClassRegistry) {
//!         registry.register(ClassDef::new("npc_brain_agent"));
//!     }
//! }
//!
//! /// And what a game does to use it.
//! struct MyGame;
//!
//! impl Game for MyGame {
//!     fn game_modules(&self) -> Vec<Box<dyn GameModule>> {
//!         vec![Box::new(NpcBrain)]
//!     }
//! }
//!
//! let engine = Engine::with_game(&EngineConfig::default(), Box::new(MyGame));
//! assert!(engine.entities.registry.is_registered("npc_brain_agent"));
//! assert_eq!(engine.game_modules(), [("npc-brain".to_string(), env!("CARGO_PKG_VERSION").to_string())]);
//! ```
//!
//! A module crate that has entity classes for the editor exports their
//! `.kdef` text as a `pub const SCHEMA: &str`; the game adds it to the list
//! its tools binary is given (`.schema(&[MYGAME, npc_brain::SCHEMA])`).

use crate::engine::Engine;
use crate::game::Game;
use crate::input::InputState;
use kerosene_entity::{ClassRegistry, HostRequest};
use kerosene_lifecycle::mem;

/// A package of game code a game loads. Every method but
/// [`name`](Self::name) has a do-nothing default. See the
/// [module docs](self).
#[allow(unused_variables)]
pub trait GameModule: 'static {
    /// A short, lowercase, unique name: `npc-brain`. It is the module's
    /// memory tag, its key in the save, and what other modules
    /// [`require`](Self::requires) it by.
    fn name(&self) -> &'static str;

    /// The module's version, for `modules` and bug reports: usually
    /// `env!("CARGO_PKG_VERSION")`.
    fn version(&self) -> &'static str {
        ""
    }

    /// The names of modules this one needs loaded first. A module whose
    /// requirement is missing, or that is part of a cycle, is not loaded, and
    /// the engine says why in the log.
    fn requires(&self) -> &'static [&'static str] {
        &[]
    }

    /// The entity classes this module provides. Asked once, before the
    /// game's own [`Game::classes`], so the game can replace one.
    fn classes(&self, registry: &mut ClassRegistry) {}

    /// Background services this module runs: threads and pools, through the
    /// lifecycle [`Module`](kerosene_lifecycle::Module)'s `Ctx`, never
    /// `std::thread`. They start after the engine's and stop before it.
    fn services(&self) -> Vec<Box<dyn kerosene_lifecycle::Module>> {
        Vec::new()
    }

    /// The engine exists and no map is loaded; see [`Game::setup`]. Register
    /// commands and convars here.
    fn setup(&mut self, engine: &mut Engine) {}

    /// A map has loaded; see [`Game::map_loaded`].
    fn map_loaded(&mut self, engine: &mut Engine) {}

    /// The current map is about to go; see [`Game::map_unloading`].
    fn map_unloading(&mut self, engine: &mut Engine) {}

    /// The start of a tick, before the player moves; see [`Game::pre_tick`].
    fn pre_tick(&mut self, engine: &mut Engine, input: &InputState, dt: f32) {}

    /// The middle of a tick; see [`Game::tick`].
    fn tick(&mut self, engine: &mut Engine, input: &InputState, dt: f32) {}

    /// Every frame, paused or not; see [`Game::frame`].
    fn frame(&mut self, engine: &mut Engine, real_dt: f32) {}

    /// An entity left a request. Return `true` when it was this module's.
    /// Name request kinds after the module (`npc-brain.alert`) so they never
    /// meet another's.
    fn entity_request(&mut self, engine: &mut Engine, request: &HostRequest) -> bool {
        false
    }

    /// A console command left a request. Return `true` when it was this
    /// module's.
    fn console_request(&mut self, engine: &mut Engine, kind: &str, payload: &str) -> bool {
        false
    }

    /// What this module keeps in a saved game, kept under its name.
    /// `Null`, the default, keeps nothing.
    fn save(&mut self, engine: &mut Engine) -> serde_json::Value {
        serde_json::Value::Null
    }

    /// Take back what [`save`](Self::save) returned. Not called when
    /// nothing was saved.
    fn load(&mut self, engine: &mut Engine, data: &serde_json::Value) {}

    /// The engine is exiting; see [`Game::shutdown`].
    fn shutdown(&mut self, engine: &mut Engine) {}
}

/// Why a module was not loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleError {
    /// Two modules share a name; the later is dropped.
    Duplicate(&'static str),
    /// `module` requires `missing`, which the game did not list.
    Missing {
        /// The module that could not load.
        module: &'static str,
        /// What it needs.
        missing: &'static str,
    },
    /// `module` is part of a requirement cycle, or requires something that is.
    Cycle(&'static str),
}

impl std::fmt::Display for ModuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Duplicate(m) => write!(f, "module `{m}` is listed twice"),
            Self::Missing { module, missing } => {
                write!(
                    f,
                    "module `{module}` requires `{missing}`, which is not loaded"
                )
            }
            Self::Cycle(m) => write!(f, "module `{m}` is in a requirement cycle"),
        }
    }
}

impl std::error::Error for ModuleError {}

/// Put `modules` in loading order: each after what it requires, otherwise as
/// listed. Modules that cannot load are left out, with the reason.
pub fn resolve(modules: Vec<Box<dyn GameModule>>) -> (Vec<Box<dyn GameModule>>, Vec<ModuleError>) {
    let mut errors = Vec::new();
    let mut pending: Vec<Option<Box<dyn GameModule>>> = Vec::new();
    for module in modules {
        let name = module.name();
        if pending.iter().flatten().any(|m| m.name() == name) {
            errors.push(ModuleError::Duplicate(name));
        } else {
            pending.push(Some(module));
        }
    }

    // A module whose requirement was dropped is dropped too, so repeat until
    // nothing more falls out.
    loop {
        let names: Vec<&'static str> = pending.iter().flatten().map(|m| m.name()).collect();
        let mut dropped = false;
        for slot in &mut pending {
            let Some(module) = slot else { continue };
            if let Some(&missing) = module.requires().iter().find(|r| !names.contains(r)) {
                errors.push(ModuleError::Missing {
                    module: module.name(),
                    missing,
                });
                *slot = None;
                dropped = true;
            }
        }
        if !dropped {
            break;
        }
    }

    // Take the earliest-listed module that has everything it requires
    // already loaded, until none is. What is left is a cycle.
    let mut ordered: Vec<Box<dyn GameModule>> = Vec::new();
    while let Some(slot) = pending.iter_mut().find(|slot| {
        slot.as_ref().is_some_and(|m| {
            m.requires()
                .iter()
                .all(|r| ordered.iter().any(|o| o.name() == *r))
        })
    }) {
        ordered.extend(slot.take());
    }
    errors.extend(
        pending
            .iter()
            .flatten()
            .map(|m| ModuleError::Cycle(m.name())),
    );
    (ordered, errors)
}

/// One loaded module and the memory tag its hooks run under.
struct Loaded {
    module: Box<dyn GameModule>,
    tag: mem::Tag,
}

impl Loaded {
    fn new(module: Box<dyn GameModule>) -> Self {
        let tag = mem::tag(module.name());
        Self { module, tag }
    }
}

/// The key a module-bearing save keeps the game's own data under; see
/// [`Host::save`].
const SAVE_GAME: &str = "__game";
/// And the modules' data, by name.
const SAVE_MODULES: &str = "__modules";

/// A game and the modules loaded beneath it, which the engine runs as one
/// [`Game`]. Made by the engine when [`Game::game_modules`] is not empty.
pub(crate) struct Host {
    modules: Vec<Loaded>,
    game: Box<dyn Game>,
}

impl Host {
    /// Resolve `game`'s modules and wrap it, or give it back untouched when
    /// it has none that can load. Also returns what loaded, as
    /// `(name, version)`.
    pub(crate) fn wrap(game: Box<dyn Game>) -> (Box<dyn Game>, Vec<(String, String)>) {
        let wanted = game.game_modules();
        if wanted.is_empty() {
            return (game, Vec::new());
        }
        let (ordered, errors) = resolve(wanted);
        for error in errors {
            log::error!("{error}");
        }
        if ordered.is_empty() {
            return (game, Vec::new());
        }
        let names = ordered
            .iter()
            .map(|m| (m.name().to_string(), m.version().to_string()))
            .collect();
        let host = Host {
            modules: ordered.into_iter().map(Loaded::new).collect(),
            game,
        };
        (Box::new(host), names)
    }
}

macro_rules! each {
    ($self:ident, $m:ident => $call:expr) => {
        for loaded in &mut $self.modules {
            let _scope = mem::scope(loaded.tag);
            let $m = &mut loaded.module;
            $call;
        }
    };
}

impl Game for Host {
    fn classes(&self, registry: &mut ClassRegistry) {
        for loaded in &self.modules {
            let _scope = mem::scope(loaded.tag);
            loaded.module.classes(registry);
        }
        self.game.classes(registry);
    }

    fn game_modules(&self) -> Vec<Box<dyn GameModule>> {
        Vec::new()
    }

    fn modules(&self) -> Vec<Box<dyn kerosene_lifecycle::Module>> {
        let mut services: Vec<_> = self
            .modules
            .iter()
            .flat_map(|l| l.module.services())
            .collect();
        services.extend(self.game.modules());
        services
    }

    fn schema(&self) -> &'static str {
        self.game.schema()
    }

    fn setup(&mut self, engine: &mut Engine) {
        each!(self, m => m.setup(engine));
        self.game.setup(engine);
    }

    fn map_loaded(&mut self, engine: &mut Engine) {
        each!(self, m => m.map_loaded(engine));
        self.game.map_loaded(engine);
    }

    fn pre_tick(&mut self, engine: &mut Engine, input: &InputState, dt: f32) {
        each!(self, m => m.pre_tick(engine, input, dt));
        self.game.pre_tick(engine, input, dt);
    }

    fn tick(&mut self, engine: &mut Engine, input: &InputState, dt: f32) {
        each!(self, m => m.tick(engine, input, dt));
        self.game.tick(engine, input, dt);
    }

    fn frame(&mut self, engine: &mut Engine, real_dt: f32) {
        each!(self, m => m.frame(engine, real_dt));
        self.game.frame(engine, real_dt);
    }

    fn entity_request(&mut self, engine: &mut Engine, request: &HostRequest) -> bool {
        for loaded in &mut self.modules {
            let _scope = mem::scope(loaded.tag);
            if loaded.module.entity_request(engine, request) {
                return true;
            }
        }
        self.game.entity_request(engine, request)
    }

    fn console_request(&mut self, engine: &mut Engine, kind: &str, payload: &str) -> bool {
        for loaded in &mut self.modules {
            let _scope = mem::scope(loaded.tag);
            if loaded.module.console_request(engine, kind, payload) {
                return true;
            }
        }
        self.game.console_request(engine, kind, payload)
    }

    fn map_unloading(&mut self, engine: &mut Engine) {
        self.game.map_unloading(engine);
        for loaded in self.modules.iter_mut().rev() {
            let _scope = mem::scope(loaded.tag);
            loaded.module.map_unloading(engine);
        }
    }

    /// Without modules' data this is the game's own value, unchanged. With
    /// any, `{"__game": ..., "__modules": {name: ...}}`; [`load`](Self::load)
    /// takes either shape.
    fn save(&mut self, engine: &mut Engine) -> serde_json::Value {
        let game = self.game.save(engine);
        let mut kept = serde_json::Map::new();
        for loaded in &mut self.modules {
            let _scope = mem::scope(loaded.tag);
            let value = loaded.module.save(engine);
            if !value.is_null() {
                kept.insert(loaded.module.name().to_string(), value);
            }
        }
        if kept.is_empty() {
            return game;
        }
        serde_json::json!({ SAVE_GAME: game, SAVE_MODULES: kept })
    }

    fn load(&mut self, engine: &mut Engine, data: &serde_json::Value) {
        let Some(kept) = data.get(SAVE_MODULES).and_then(|m| m.as_object()) else {
            self.game.load(engine, data);
            return;
        };
        for loaded in &mut self.modules {
            if let Some(value) = kept.get(loaded.module.name()) {
                let _scope = mem::scope(loaded.tag);
                loaded.module.load(engine, value);
            }
        }
        if let Some(game) = data.get(SAVE_GAME).filter(|g| !g.is_null()) {
            self.game.load(engine, game);
        }
    }

    fn shutdown(&mut self, engine: &mut Engine) {
        self.game.shutdown(engine);
        for loaded in self.modules.iter_mut().rev() {
            let _scope = mem::scope(loaded.tag);
            loaded.module.shutdown(engine);
        }
    }

    // Everything below belongs to the game alone.

    fn wants_ui(&self) -> bool {
        self.game.wants_ui()
    }

    fn ui(&mut self, engine: &mut Engine, ctx: &egui::Context) {
        self.game.ui(engine, ctx);
    }

    fn ui_event(&mut self, engine: &mut Engine, name: &str, data: &str, source: &str) {
        self.game.ui_event(engine, name, data, source);
    }

    fn platform_event(&mut self, engine: &mut Engine, event: &kerosene_platform::PlatformEvent) {
        self.game.platform_event(engine, event);
    }

    fn player_damaged(&mut self, engine: &mut Engine, amount: f32, reason: &str) -> f32 {
        self.game.player_damaged(engine, amount, reason)
    }

    fn player_died(&mut self, engine: &mut Engine, reason: &str) -> bool {
        self.game.player_died(engine, reason)
    }

    fn player_spawned(&mut self, engine: &mut Engine) {
        self.game.player_spawned(engine);
    }

    fn can_save(&mut self, engine: &mut Engine) -> Result<(), String> {
        self.game.can_save(engine)
    }
}

impl Engine {
    /// The game modules that loaded, as `(name, version)`, in loading order.
    pub fn game_modules(&self) -> &[(String, String)] {
        &self.loaded_modules
    }
}

#[cfg(test)]
mod tests;
