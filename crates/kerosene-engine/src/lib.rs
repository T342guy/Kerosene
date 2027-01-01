// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The engine: the host that ties every other crate together.
//!
//! ```text
//!   kerosene-vfs  ->  content            kerosene-console -> convars and commands
//!   kerosene-world -> the compiled map   kerosene-entity  -> entities and their I/O
//!   kerosene-physics -> how you move     kerosene-render  -> what you see
//!   your [`Game`]    -> what things do
//! ```
//!
//! The engine has no game of its own. A game is a type implementing
//! [`Game`], handed to [`Engine::with_game`] or [`host::run_with`]; the
//! sample game in `kerosene-game` is one such type and the engine is built
//! and tested without it.
//!
//! The split that matters most is between [`engine::Engine`] and [`host`].
//! `Engine` is the whole simulation and needs no display: a dedicated server
//! runs exactly it. `host` adds a window, a GPU and an input device on top.
//! Being unable to start a server without a GPU would be a serious mistake in
//! an engine meant to host multiplayer games, so the boundary is enforced by
//! `Engine` simply not knowing what a surface is.

/// Kerosene's version: the `kerosene` crate's, which every engine crate
/// shares. A game's own version is its own; see
/// [`launch::LaunchOptions::new`].
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod acoustics;
pub mod animation;
pub mod audio;
pub mod base;
pub mod collision;
pub mod console_ui;
pub mod debug_draw;
pub mod demo;
pub mod engine;
pub mod frontend;
pub mod game;
mod gameplay;
pub mod host;
mod hotload;
pub mod input;
pub mod launch;
pub mod lights;
pub mod nav;
pub mod physics;
pub mod platform;
pub mod save;
pub mod scenes;
pub mod scripting;
pub mod streaming;
pub mod trace;
pub mod triggers;
pub mod ui;
pub mod view;

pub use collision::{LevelCollision, Mover};
pub use engine::{Engine, EngineConfig, PlayerState};
pub use game::Game;
pub use input::{HeldActions, InputState, InputSystem};
pub use scenes::{Scene, Scenes};
pub use trace::TraceHit;

/// Megabytes of memory the process is holding, where the system says: Linux,
/// so far. For measuring, never for deciding anything.
#[doc(hidden)]
pub fn memory_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let kib: f64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib * 1024.0 / 1e6)
}
