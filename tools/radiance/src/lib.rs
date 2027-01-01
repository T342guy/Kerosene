// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Radiance -- the Kerosene lighting compiler.
//!
//! Reads a compiled `.kbsp`, bakes static lighting into every face, and writes
//! the result back. This is the third and last compile stage, mirroring
//! Source's `vrad`:
//!
//! ```text
//! cleave   map.kmap   ->  map.kbsp + map.kprt
//! umbra    map.kbsp   ->  map.kbsp with visibility
//! radiance map.kbsp   ->  map.kbsp with lighting        <- you are here
//! ```
//!
//! Lighting is authored as entities in the map -- `light`, `light_spot`,
//! `light_environment` -- so a designer changes it in the editor rather than
//! in a separate file. Reflection probes (`env_cubemap`) are baked here too,
//! after the lightmaps, since what a probe records is the lit world.
//!
//! This is a library that the unified toolset invokes as the `radiance`
//! subcommand.

pub mod bake;
pub mod light;
pub mod lights;
pub mod probes;
pub mod surfaces;

use anyhow::{Context, Result};
use bake::BakeOptions;
use clap::Parser;
use kerosene_bsp::Bsp;
use lights::LightSet;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "radiance",
    version,
    about = "Bake static lighting into a compiled .kbsp"
)]
struct Args {
    /// The .kbsp to light, modified in place.
    map: PathBuf,

    /// Samples per luxel per axis. Higher softens shadow edges at a
    /// quadratic cost.
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..=8))]
    samples: u32,

    /// How many times light bounces off surfaces. 0 is direct light only.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(0..=8))]
    bounces: u32,

    /// Overall exposure multiplier.
    #[arg(long, default_value_t = 1.0)]
    scale: f32,

    /// Multiplier on the ambient term alone.
    #[arg(long, default_value_t = 1.0)]
    ambient_scale: f32,

    /// Texels along one edge of each cubemap probe face.
    #[arg(long, default_value_t = probes::DEFAULT_FACE_SIZE, value_parser = clap::value_parser!(u32).range(4..=256))]
    cubemap_size: u32,

    /// Fast preview: one sample per luxel, no bounces.
    #[arg(long)]
    fast: bool,

    /// Report what would happen without writing anything.
    #[arg(long)]
    dry_run: bool,
}

/// Entry point for the `radiance` subcommand of the unified toolset.
pub fn run(args: Vec<String>) -> Result<()> {
    let args = Args::parse_from(std::iter::once("radiance".to_string()).chain(args));
    let started = Instant::now();

    let mut bsp =
        Bsp::load(&args.map).with_context(|| format!("loading {}", args.map.display()))?;

    let lights = LightSet::from_bsp(&bsp);
    println!(
        "radiance: {} ({} faces, {} lights)",
        args.map.display(),
        bsp.faces.len(),
        lights.lights.len()
    );

    if lights.is_empty() {
        // Worth saying plainly: a map with no lights compiles fine and is
        // then pitch black, which looks like a broken renderer.
        println!("  warning: this map has no light entities, so it will render black.");
        println!("  Add a 'light' entity, or a 'light_environment' for sun and sky.");
    }
    if lights.has_sun {
        let c = lights.sky_color;
        println!("  sky emits {:.0} {:.0} {:.0}", c.x, c.y, c.z);
    } else {
        println!("  note: no light_environment, so sky surfaces emit nothing");
    }

    let options = if args.fast {
        BakeOptions {
            supersample: 1,
            bounces: 0,
            scale: args.scale,
            ambient_scale: args.ambient_scale,
        }
    } else {
        BakeOptions {
            supersample: args.samples,
            bounces: args.bounces,
            scale: args.scale,
            ambient_scale: args.ambient_scale,
        }
    };

    let stats = bake::bake(&mut bsp, &lights, &options);

    println!(
        "  {} faces lit, {} unlit (sky, nodraw or tool surfaces)",
        stats.faces_lit, stats.faces_unlit
    );
    println!(
        "  {} luxels at {}x supersampling",
        stats.luxels, options.supersample
    );
    if options.bounces > 0 {
        println!(
            "  {} bounce patches over {} bounce(s)",
            stats.bounce_patches, options.bounces
        );
    }
    println!(
        "  lighting lump {:.1} KiB",
        (stats.luxels * 4) as f64 / 1024.0
    );

    // Probes last: they photograph the lighting just baked. A map with none
    // has any stale ones from an earlier compile cleared, so deleting the
    // last env_cubemap does what it looks like it does.
    let origins = bsp
        .entities_kv()
        .map(|kv| probes::probe_origins(&kv))
        .unwrap_or_default();
    if origins.is_empty() {
        bsp.cubemaps = None;
    } else {
        // The sky on the atlas's scale, the same colour Radiance lit the
        // map's sky surfaces with.
        let sky = lights.sky_color * options.scale / 255.0;
        let (cubemaps, probe_stats) = probes::bake(&bsp, &origins, args.cubemap_size, sky);
        println!(
            "  {} cubemap probe(s) at {}x{} a face",
            probe_stats.probes, args.cubemap_size, args.cubemap_size
        );
        if origins.len() > kerosene_bsp::cubemaps::MAX_PROBES {
            println!(
                "  warning: {} env_cubemaps, but only the first {} are used in game; \
                 remove some, or the rest reflect a probe somewhere else",
                origins.len(),
                kerosene_bsp::cubemaps::MAX_PROBES
            );
        }
        if probe_stats.buried > 0 {
            println!(
                "  warning: {} env_cubemap(s) inside a wall see nothing; move them into the room",
                probe_stats.buried
            );
        }
        if probe_stats.unresolved > 0 {
            println!(
                "  note: {} probe texel(s) saw something with no world face (a brush entity?), drawn black",
                probe_stats.unresolved
            );
        }
        bsp.cubemaps = Some(cubemaps);
    }

    if args.dry_run {
        println!(
            "  dry run: nothing written ({:.2}s)",
            started.elapsed().as_secs_f32()
        );
        return Ok(());
    }

    let size = bsp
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
