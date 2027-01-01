// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Cleave -- the Kerosene geometry compiler, as a library.
//!
//! Turns the shapes of a level into what the engine draws and collides with.
//! The command-line tool is a thin wrapper over [`compile()`]. Exposing the
//! compile as a library is what lets other crates -- Chisel, and the engine's
//! own integration tests -- build a level without shelling out to a binary and
//! without a temporary file in between.

pub mod charts;
pub mod classes;
mod cli;
pub mod compile;
pub mod faces;
pub mod hidden;
pub mod material;
pub mod prefabs;
pub mod sections;
pub mod shape;
pub mod space;
pub mod textures;

pub use cli::{run, run_for};
pub use compile::{Error, Options, Output, Stats, Texture, compile};

/// Something a designer should be told about, which does not stop a compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// The shape it is about, or 0 for none in particular.
    pub id: u32,
    pub message: String,
}
