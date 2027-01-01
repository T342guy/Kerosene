// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Umbra -- the Kerosene visibility compiler.
//!
//! Reads a compiled `.kscene_c`, works out which parts of its open space can
//! see which, and writes that back into it.
//!
//! This is the second of the four compile stages:
//!
//! ```text
//! cleave     map.kmap      ->  map.kscene_c
//! umbra      map.kscene_c  ->  with visibility   <- you are here
//! resonance  map.kscene_c  ->  with acoustics
//! radiance   map.kscene_c  ->  with lighting
//! ```
//!
//! A level runs without it, drawing whatever is in front of the camera and
//! hearing everything in reach. With it, what is behind a wall costs nothing.
//!
//! This is a library that the unified toolset invokes as the `umbra`
//! subcommand.

pub mod sight;

use anyhow::{Context, Result};
use clap::Parser;
use kerosene_world::World;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "umbra",
    version,
    about = "Work out what can be seen from where in a compiled .kscene_c"
)]
struct Args {
    /// The .kscene_c to add visibility to, modified in place.
    map: PathBuf,

    /// Report what would happen without writing anything.
    #[arg(long)]
    dry_run: bool,
}

/// Entry point for the `umbra` subcommand of the unified toolset.
pub fn run(args: Vec<String>) -> Result<()> {
    let args = Args::parse_from(std::iter::once("umbra".to_string()).chain(args));
    let started = Instant::now();

    let mut world =
        World::load(&args.map).with_context(|| format!("loading {}", args.map.display()))?;
    let count = world.cells.clusters.len();
    println!("umbra: {} ({count} areas)", args.map.display());
    if count == 0 {
        println!("  nothing to do: there is no open space to see across");
        return Ok(());
    }

    let sight = sight::look(&world);
    // The headline number: how much of the level an average place can see.
    // Lower is better, and it is the single best predictor of framerate.
    let average = sight.average();
    println!(
        "  {average:.1} areas seen from the average one ({:.0}% culled), by {} lines of sight",
        100.0 * (1.0 - average / count as f64),
        sight.lines
    );
    world.visibility = sight.encode();

    if args.dry_run {
        println!(
            "  dry run: nothing written ({:.2}s)",
            started.elapsed().as_secs_f32()
        );
        return Ok(());
    }
    let size = world
        .save(&args.map)
        .with_context(|| format!("writing {}", args.map.display()))?;
    println!(
        "  wrote {} ({:.1} KiB) in {:.2}s",
        args.map.display(),
        size as f64 / 1024.0,
        started.elapsed().as_secs_f32()
    );
    Ok(())
}
