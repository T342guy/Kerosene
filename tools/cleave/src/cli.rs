// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The command-line surface of Cleave, exposed as a `run` the unified
//! toolset calls for the `cleave` subcommand.
//!
//! ```text
//! kerosene-tools cleave map.kmap [-o out.kscene_c] [--content DIR] [--dry-run] [-v]
//! ```

use crate::compile::{Options, UNKNOWN_TEXTURE, compile};
use crate::{classes, prefabs};
use anyhow::{Context, Result};
use clap::Parser;
use kerosene_map::Map;
use kerosene_math::{Aabb, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "cleave",
    version,
    about = "Compile the shapes of a .kmap into a .kscene_c"
)]
struct Args {
    /// The .kmap file to compile.
    map: PathBuf,

    /// Where to write the .kscene_c. Defaults to the input path with the extension changed.
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Keep the surfaces that only face the outside of the level. For debugging.
    #[arg(long)]
    keep_outside: bool,

    /// Report what would happen without writing anything.
    #[arg(long)]
    dry_run: bool,

    /// Say how long each stage took.
    #[arg(short, long)]
    verbose: bool,

    /// The content tree whose compiled textures size the map's faces.
    /// Found from the map's project file when not given.
    #[arg(long)]
    content: Option<PathBuf>,

    /// Compile only what is at least partly inside this box, walled off:
    /// "minx miny minz maxx maxy maxz". The map's own cordon is used when
    /// it is active and this is not given.
    #[arg(long, allow_hyphen_values = true)]
    cordon: Option<String>,

    /// Ignore the cordon the map carries.
    #[arg(long)]
    no_cordon: bool,
}

/// Parse `"minx miny minz maxx maxy maxz"`.
fn parse_cordon(text: &str) -> Result<Aabb> {
    let nums: Vec<f32> = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f32>())
        .collect::<std::result::Result<_, _>>()
        .with_context(|| format!("--cordon {text:?}: six numbers are needed"))?;
    let &[ax, ay, az, bx, by, bz] = &nums[..] else {
        anyhow::bail!(
            "--cordon {text:?}: six numbers are needed, got {}",
            nums.len()
        );
    };
    let (a, b) = (Vec3::new(ax, ay, az), Vec3::new(bx, by, bz));
    Ok(Aabb::new(a.min(b), a.max(b)))
}

/// Read a scene's source.
fn read(path: &Path) -> Result<Map> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Map::parse(&text).with_context(|| format!("parsing {}", path.display()))
}

/// Structural problems are worth reporting all at once: a designer would
/// rather fix five shapes in one pass than five compiles.
fn check(map: &Map) -> Result<()> {
    let problems = map.validate();
    for p in &problems {
        println!("  error: {p}");
    }
    anyhow::ensure!(
        problems.is_empty(),
        "{} shape or entity problems must be fixed first",
        problems.len()
    );
    Ok(())
}

/// Entry point for the `cleave` subcommand of the unified toolset.
pub fn run(args: Vec<String>) -> Result<()> {
    run_for(args, &[])
}

/// [`run`], for a game with classes of its own: `schema` is their `.kdef`
/// text.
pub fn run_for(args: Vec<String>, schema: &[&str]) -> Result<()> {
    let args = Args::parse_from(std::iter::once("cleave".to_string()).chain(args));
    let started = Instant::now();

    let map = read(&args.map)?;
    println!(
        "cleave: {} ({} shapes, {} entities)",
        args.map.display(),
        map.solid_count() + map.all_meshes().count(),
        map.entities.len()
    );

    check(&map)?;

    let content = kerosene_vfs::root::find(args.content.as_deref(), Some(&args.map));
    // Prefabs are named from the folder levels are in.
    let beside = args.map.parent().unwrap_or(Path::new("")).to_path_buf();
    let (maps, classes) = match &content {
        Some(found) => (
            found.root.join("maps"),
            classes::load_with(&found.root, schema),
        ),
        None => (beside.clone(), classes::load_with(&beside, schema)),
    };
    for e in &classes.errors {
        println!("  warning: {e}");
    }
    let classes = classes.schema;
    let expanded = prefabs::expand(&map, &classes, |name| {
        let path = maps.join(format!("{name}.{}", kerosene_vfs::ext::MAP));
        let prefab = read(&path).map_err(|e| format!("{e:#}"))?;
        check(&prefab).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(prefab)
    })?;
    if !expanded.scenes.is_empty() {
        println!(
            "  prefabs   {} baked in: {}",
            expanded.scenes.len(),
            expanded.scenes.join(", ")
        );
    }
    let map = expanded.map;
    let textures = match &content {
        Some(found) => crate::textures::of_map(&map, &found.root),
        None => {
            let (w, h) = UNKNOWN_TEXTURE.size;
            println!(
                "  warning: no content tree found for {}; faces will be scaled as if every \
                 texture were {w}x{h} (pass --content, or put the map in a project)",
                args.map.display(),
            );
            HashMap::new()
        }
    };
    let cordon = match &args.cordon {
        Some(text) => Some(parse_cordon(text)?),
        None if args.no_cordon => None,
        None => map.cordon.as_ref().filter(|c| c.active).map(|c| c.bounds),
    };
    if let Some(b) = cordon {
        println!(
            "  cordon: {} {} {} to {} {} {}",
            b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z
        );
    }

    let output = compile(
        &map,
        &Options {
            textures,
            cordon,
            keep_outside: args.keep_outside,
            classes,
        },
    )?;
    for w in &output.warnings {
        match w.id {
            0 => println!("  warning: {}", w.message),
            id => match expanded.from.get(&id) {
                Some((scene, id)) => {
                    println!("  warning: {scene}, shape {id}: {}", w.message)
                }
                None => println!("  warning: shape {id}: {}", w.message),
            },
        }
    }

    let s = &output.stats;
    println!(
        "  shapes    {} ({} solid and convex; the rest collide as {} triangles)",
        s.shapes, s.convex, s.solid_triangles
    );
    println!(
        "  hidden    {} faces inside other shapes removed, and {} that face outside",
        s.hidden, s.outside
    );
    println!(
        "  space     {} areas, measured every {} units{}",
        s.clusters,
        s.voxel,
        if s.open {
            "; the level is open, so its outside is kept"
        } else {
            ""
        }
    );
    println!(
        "  output    {} surfaces, {} triangles in {} chunks",
        s.surfaces, s.triangles, s.chunks
    );
    let streamed: Vec<&str> = output
        .world
        .sections
        .iter()
        .skip(1)
        .map(|x| x.name.as_str())
        .collect();
    if !streamed.is_empty() {
        println!(
            "  sections  {} streamed: {}",
            streamed.len(),
            streamed.join(", ")
        );
    }
    println!(
        "  walkmap   {} walkable faces",
        output.world.walk.faces.len()
    );
    if args.verbose {
        for (stage, seconds) in &s.stages {
            println!("    {stage:<10} {seconds:.3}s");
        }
    }

    if args.dry_run {
        println!(
            "  dry run: nothing written ({:.2}s)",
            started.elapsed().as_secs_f32()
        );
        return Ok(());
    }
    let out_path = args
        .output
        .clone()
        .unwrap_or_else(|| args.map.with_extension(kerosene_vfs::ext::SCENE_COMPILED));
    let size = output
        .world
        .save(&out_path)
        .with_context(|| format!("writing {}", out_path.display()))?;
    println!(
        "  wrote {} ({:.1} KiB) in {:.2}s",
        out_path.display(),
        size as f64 / 1024.0,
        started.elapsed().as_secs_f32()
    );
    Ok(())
}
