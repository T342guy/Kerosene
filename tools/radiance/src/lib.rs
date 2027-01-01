// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Radiance -- the Kerosene lighting compiler.
//!
//! Reads a compiled `.kscene_c`, bakes static lighting onto every surface, and
//! writes the result back. This is the last compile stage:
//!
//! ```text
//! cleave     map.kscene    ->  map.kscene_c
//! umbra      map.kscene_c  ->  with visibility
//! resonance  map.kscene_c  ->  with acoustics
//! radiance   map.kscene_c  ->  with lighting     <- you are here
//! ```
//!
//! Lighting is authored as entities in the map -- `light`, `light_spot`,
//! `light_environment` -- so a designer changes it in the editor rather than
//! in a separate file. The open space is lit as well as the surfaces around
//! it, for whatever moves through it. Reflection probes (`env_cubemap`) are baked here too,
//! after the lightmaps, since what a probe records is the lit world.
//!
//! This is a library that the unified toolset invokes as the `radiance`
//! subcommand.

pub mod light;
pub mod lights;
pub mod probes;
pub mod props;
pub mod space;
pub mod surfaces;

use anyhow::{Context, Result};
use clap::Parser;
use kerosene_vfs::Vfs;
use kerosene_world::{World, cubemaps::MAX_PROBES};
use light::BakeOptions;
use lights::LightSet;
use props::Props;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "radiance",
    version,
    about = "Bake static lighting into a compiled .kscene_c"
)]
struct Args {
    /// The .kscene_c to light, modified in place.
    map: PathBuf,

    /// The content tree holding the models that cast shadows. Found from the
    /// map's project when not given.
    #[arg(long)]
    content: Option<PathBuf>,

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

    let mut world =
        World::load(&args.map).with_context(|| format!("loading {}", args.map.display()))?;
    let entities = world
        .entities_kv()
        .with_context(|| format!("reading the entities of {}", args.map.display()))?;
    if world.is_prefab() {
        println!("radiance: {}", args.map.display());
        println!("  nothing to do: this is a prefab, and is lit where it is put");
        return Ok(());
    }
    let lights = LightSet::from_kv(&entities);
    println!(
        "radiance: {} ({} surfaces, {} lights)",
        args.map.display(),
        world.charts.len(),
        lights.lights.len()
    );
    if world.visibility.is_empty() {
        println!("  note: no visibility, so every lamp is asked about everywhere; run umbra first");
    }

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

    let mut props = match kerosene_vfs::root::find(args.content.as_deref(), Some(&args.map)) {
        Some(found) => Props::read(&entities, &Vfs::of_content(&found.root)),
        None => Props::default(),
    };
    if props.count > 0 {
        println!("  {} static props cast shadows", props.count);
    }
    for name in &props.missing {
        println!("  warning: no model {name}, so it casts no shadow");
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

    let stats = light::bake(&mut world, &lights, &mut props, &options);
    println!(
        "  {} surfaces lit; {} chunks are never lit (sky and water)",
        stats.surfaces, stats.chunks_unlit
    );
    println!(
        "  {} luxels at {}x supersampling, on {} pages",
        stats.luxels,
        options.supersample,
        world.lightmaps.len()
    );
    if options.bounces > 0 {
        println!(
            "  {} places gathered bounced light, {} bounce(s)",
            stats.gathered, options.bounces
        );
    }

    println!("  {} points lit in the open space", stats.points);

    // Probes last: they photograph the lighting just baked. A map with none
    // has any stale ones from an earlier compile cleared, so deleting the
    // last env_cubemap does what it looks like it does.
    let origins = probes::probe_origins(&entities);
    if origins.is_empty() {
        world.cubemaps = None;
    } else {
        // The sky on the atlas's scale, the same colour Radiance lit the
        // map's sky surfaces with.
        let sky = lights.sky_color * options.scale / 255.0;
        let (cubemaps, probe_stats) = probes::bake(&world, &origins, args.cubemap_size, sky);
        println!(
            "  {} cubemap probe(s) at {}x{} a face",
            probe_stats.probes, args.cubemap_size, args.cubemap_size
        );
        if origins.len() > MAX_PROBES {
            println!(
                "  warning: {} env_cubemaps, but only the first {} are used in game; \
                 remove some, or the rest reflect a probe somewhere else",
                origins.len(),
                MAX_PROBES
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
                "  note: {} probe texel(s) saw something that is not lit (a door?), drawn black",
                probe_stats.unresolved
            );
        }
        world.cubemaps = Some(cubemaps);
    }
    probes::assign(&mut world);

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
