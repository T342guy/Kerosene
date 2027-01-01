// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Measure the engine: `cargo xtask bench`.
//!
//! Each level is built with the real compilers, loaded, played for two
//! thousand ticks, traced against, and -- where there is a display, or
//! something standing in for one -- drawn. The numbers go in a file, so two
//! versions of the engine can be told apart by something other than memory.
//!
//! ```text
//! cargo xtask bench [--out FILE] [--compare FILE] [--no-build] [--no-frames]
//!                   [--content DIR --map NAME [--exe FILE]]
//! ```
//!
//! With no map named it measures the base content's room, and a level of two
//! hundred rooms it generates. `KEROSENE_BENCH_WRAPPER` is put in front of
//! the windowed runs: `gamescope --backend headless -W 1920 -H 1080 --` draws
//! them with no window on the desktop.

use anyhow::{Context, Result, bail};
use kerosene_engine::engine::{Engine, EngineConfig};
use kerosene_engine::input::InputState;
use kerosene_engine::{Game, LevelCollision};
use kerosene_map::{Entity, Map, Solid};
use kerosene_math::{Aabb, Vec3};
use kerosene_physics::CollisionWorld;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TICKS: usize = 2048;
const TRACES: usize = 200_000;
const LOADS: usize = 5;
/// Seconds of drawing to measure, and frames to let things settle first.
const SECONDS: u32 = 8;
const SETTLE: usize = 400;

struct Level {
    name: String,
    /// Where its `.kmap` is.
    source: PathBuf,
    /// Searched in order.
    content: Vec<PathBuf>,
    exe: PathBuf,
}

#[derive(Default)]
struct Options {
    out: Option<PathBuf>,
    compare: Option<PathBuf>,
    no_frames: bool,
    no_build: bool,
    content: Option<PathBuf>,
    map: Option<String>,
    exe: Option<PathBuf>,
}

fn options() -> Result<Options> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--out" => options.out = Some(value()?.into()),
            "--compare" => options.compare = Some(value()?.into()),
            "--content" => options.content = Some(value()?.into()),
            "--map" => options.map = Some(value()?),
            "--exe" => options.exe = Some(value()?.into()),
            "--no-frames" => options.no_frames = true,
            "--no-build" => options.no_build = true,
            other => bail!("unknown option {other:?}"),
        }
    }
    Ok(options)
}

struct Stock;

impl Game for Stock {
    fn classes(&self, registry: &mut kerosene_entity::ClassRegistry) {
        kerosene_game::register(registry);
    }
}

fn main() -> Result<()> {
    let options = options()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .context("this crate is two directories into the repository")?;
    let work = root.join("target/bench/content");
    std::fs::create_dir_all(work.join("maps"))?;
    let runtime = options.exe.clone().unwrap_or_else(|| {
        root.join("target/release/kerosene")
            .with_extension(std::env::consts::EXE_EXTENSION)
    });

    let levels = match &options.map {
        Some(name) => {
            let content = options
                .content
                .clone()
                .context("--map needs the --content it is in")?;
            let source = content.join(format!("maps/{name}.kmap"));
            // Built beside the others, so the game's own copy is left be.
            let copy = work.join(format!("maps/{name}.kmap"));
            std::fs::copy(&source, &copy)
                .with_context(|| format!("copying {}", source.display()))?;
            vec![Level {
                name: name.clone(),
                source: copy,
                content: vec![work.clone(), content],
                exe: runtime,
            }]
        }
        None => {
            let content = root.join("content");
            let room = work.join("maps/kerosene_room.kmap");
            std::fs::copy(content.join("maps/kerosene_room.kmap"), &room)?;
            let rooms = work.join("maps/rooms.kmap");
            std::fs::write(&rooms, rooms_map(20, 10).to_text())?;
            [("kerosene_room", room), ("rooms", rooms)]
                .map(|(name, source)| Level {
                    name: name.into(),
                    source,
                    content: vec![work.clone(), content.clone()],
                    exe: runtime.clone(),
                })
                .into()
        }
    };

    let mut results = serde_json::Map::new();
    for level in &levels {
        println!("== {}", level.name);
        // Before it is played, when it is built at all: what is played is
        // what this builds.
        let built = match options.no_build {
            true => None,
            false => Some(build(level)?),
        };
        let mut result = play(level)?;
        if let Some(built) = built {
            result["build_s"] = built;
        }
        if !options.no_frames {
            match draw(level) {
                Ok(frames) => result["frames"] = frames,
                Err(e) => println!("  not drawn: {e:#}"),
            }
        }
        results.insert(level.name.clone(), result);
    }

    let before = match &options.compare {
        Some(file) => serde_json::from_str(
            &std::fs::read_to_string(file)
                .with_context(|| format!("reading {}", file.display()))?,
        )?,
        None => Value::Null,
    };
    for (name, result) in &results {
        println!("\n{name}");
        report(result, &before[name.as_str()], "");
    }
    if let Some(out) = &options.out {
        std::fs::write(
            out,
            serde_json::to_string_pretty(&Value::Object(results))? + "\n",
        )?;
        println!("\nwrote {}", out.display());
    }
    Ok(())
}

/// Every number, one to a line, beside what it was before.
fn report(now: &Value, before: &Value, prefix: &str) {
    let Some(fields) = now.as_object() else {
        return;
    };
    for (key, value) in fields {
        let name = format!("{prefix}{key}");
        let was = &before[key.as_str()];
        match (value.as_f64(), was.as_f64()) {
            (Some(n), Some(w)) if w != 0.0 => {
                let change = (n / w - 1.0) * 100.0;
                println!("  {name:<28} {n:>12.3}  was {w:>12.3}  {change:>+7.1}%");
            }
            (Some(n), _) => println!("  {name:<28} {n:>12.3}"),
            _ => report(value, was, &format!("{name}.")),
        }
    }
}

/// Seconds in each compiler.
fn build(level: &Level) -> Result<Value> {
    let tools = std::env::current_exe()?
        .ancestors()
        .nth(2)
        .context("examples are built under target/release")?
        .join("kerosene-tools")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let content = level.content.last().context("a level has content")?;
    let stages = kerosene_vfs::toolchain::MapStages::new(&level.source, content);
    let mut out = serde_json::Map::new();
    for (stage, args) in stages.commands() {
        let started = Instant::now();
        let output = Command::new(&tools).arg(stage).args(&args).output()?;
        if !output.status.success() {
            bail!(
                "{stage} failed:\n{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        out.insert(stage.into(), json!(started.elapsed().as_secs_f64()));
    }
    let size = std::fs::metadata(stages.compiled())?.len();
    println!("  built, {:.0} KiB", size as f64 / 1024.0);
    Ok(Value::Object(out))
}

fn play(level: &Level) -> Result<Value> {
    let mut config = EngineConfig::default()
        .with_audio(false)
        .with_user_dir(None);
    config.content_paths = level.content.clone();
    for dir in &level.content {
        for file in std::fs::read_dir(dir)?.flatten() {
            if kerosene_vfs::ext::is(&file.path(), kerosene_vfs::ext::ARCHIVE) {
                config.archives.push(file.path());
            }
        }
    }
    let mut engine = Engine::with_game(&config, Box::new(Stock));

    let mut loads = Vec::new();
    for _ in 0..LOADS {
        let started = Instant::now();
        engine.load_map(&level.name)?;
        loads.push(started.elapsed());
    }

    // Forward, and slowly round, so the run covers ground.
    let interval = engine.tick_interval();
    let mut ticks = Vec::with_capacity(TICKS);
    for n in 0..TICKS {
        let mut input = InputState {
            forward: 1.0,
            jump: n % 97 == 0,
            ..Default::default()
        };
        input.view_angles.yaw = (n as f32 * 0.7) % 360.0;
        let started = Instant::now();
        engine.tick(interval, &input);
        ticks.push(started.elapsed());
    }

    let (hulls, rays) = traces(&engine)?;
    Ok(json!({
        "load_ms": ms(median(&mut loads)),
        "tick_us": ms(median(&mut ticks)) * 1000.0,
        "tick_p99_us": ms(ticks[TICKS * 99 / 100]) * 1000.0,
        "hull_traces_per_ms": hulls,
        "ray_traces_per_ms": rays,
        "memory_mb": kerosene_engine::memory_mb(),
    }))
}

/// Sweeps of the player's box, and rays, around everything in the level: how
/// many a millisecond each.
fn traces(engine: &Engine) -> Result<(f64, f64)> {
    let level = engine.level().context("the level is loaded")?;
    let world = LevelCollision::new(&level.world, &engine.entities);
    let around: Vec<Vec3> = engine.entities.iter().map(|e| e.origin).collect();
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let moves: Vec<(Vec3, Vec3)> = (0..TRACES)
        .map(|n| {
            let from = around[n % around.len()] + dice.within(64.0);
            (from, dice.within(1.0))
        })
        .collect();
    let (mins, maxs) = (Vec3::new(-16.0, -16.0, 0.0), Vec3::new(16.0, 16.0, 72.0));
    let mask = kerosene_world::contents::MASK_PLAYER_SOLID;

    let rate = |reach: f32, mins: Vec3, maxs: Vec3| {
        let mut hits = 0;
        let started = Instant::now();
        for (from, way) in &moves {
            let trace = world.trace_hull(*from, *from + *way * reach, mins, maxs, mask);
            hits += usize::from(trace.fraction < 1.0);
        }
        let rate = TRACES as f64 / ms(started.elapsed());
        assert!(hits > 0, "nothing was hit, so nothing was measured");
        rate
    };
    // A tick's walking, and across a room.
    Ok((rate(16.0, mins, maxs), rate(1024.0, Vec3::ZERO, Vec3::ZERO)))
}

/// Frame times, from the runtime's own `bench`.
fn draw(level: &Level) -> Result<Value> {
    let work = &level.content[0];
    let file = work.join("bench/frames.json");
    let _ = std::fs::remove_file(&file);

    let mut words = std::env::var("KEROSENE_BENCH_WRAPPER").unwrap_or_default();
    words.push(' ');
    let mut words: Vec<String> = words.split_whitespace().map(String::from).collect();
    words.push(level.exe.display().to_string());
    for dir in &level.content {
        words.extend(["--content".into(), dir.display().to_string()]);
    }
    words.extend(["--portable", "-w", "1920", "-h", "1080"].map(String::from));
    words.extend(["+volume", "0", "+r_vsync", "0", "+fps_max", "0"].map(String::from));
    words.extend(["+map".into(), level.name.clone()]);
    words.extend(std::iter::repeat_n("+wait".to_string(), SETTLE));
    words.extend(["+bench".into(), SECONDS.to_string()]);
    words.extend(["frames", "quit"].map(String::from));

    let mut child = Command::new(&words[0])
        .args(&words[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("running {}", words[0]))?;
    let started = Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() > Duration::from_secs(u64::from(SECONDS) * 8) {
            child.kill()?;
            bail!("it did not finish");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let text = std::fs::read_to_string(&file).context("it left no result")?;
    let result: Value = serde_json::from_str(&text)?;
    Ok(json!({
        "frame_ms": result["frame_ms"]["median"],
        "frame_p99_ms": result["frame_ms"]["p99"],
        "cpu_ms": result["cpu_ms"]["median"],
        "gpu_ms": result["gpu_ms"]["median"],
        "draw_calls": result["draw_calls"],
        "triangles": result["triangles"],
        "memory_mb": result["memory_mb"],
        "gpu_memory_mb": result["gpu_memory_mb"],
    }))
}

fn ms(t: Duration) -> f64 {
    t.as_secs_f64() * 1000.0
}

/// The middle of them, leaving them sorted.
fn median(times: &mut [Duration]) -> Duration {
    times.sort();
    times[times.len() / 2]
}

/// xorshift: the same throws every run.
struct Dice(u64);

impl Dice {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }

    fn within(&mut self, reach: f32) -> Vec3 {
        Vec3::new(self.unit(), self.unit(), self.unit()) * (2.0 * reach) - Vec3::splat(reach)
    }
}

/// A grid of rooms with doorways between them, each lit and furnished: the
/// shape of an indoor level, and as much of it as anyone would build.
fn rooms_map(wide: i32, deep: i32) -> Map {
    const ROOM: f32 = 512.0;
    const WALL: f32 = 16.0;
    const TALL: f32 = 256.0;
    let mut map = Map::new();
    let block = |map: &mut Map, lo: [f32; 3], hi: [f32; 3], material: &str| {
        map.add_world_solid(Solid::cube(
            Aabb::new(Vec3::from(lo), Vec3::from(hi)),
            material,
        ));
    };

    for x in 0..=wide {
        for y in 0..=deep {
            let (x0, y0) = (x as f32 * ROOM, y as f32 * ROOM);
            // The wall on this room's low side, each way: whole round the
            // outside, and with a doorway within.
            for across in [false, true] {
                let (cell, last) = if across { (y, deep) } else { (x, wide) };
                let (along, count) = if across { (x, wide) } else { (y, deep) };
                if along == count {
                    continue;
                }
                let from = if across { x0 } else { y0 };
                let at = if across { y0 } else { x0 };
                let mut wall = |a: f32, b: f32, low: f32, high: f32| {
                    let (t0, t1) = (at - WALL / 2.0, at + WALL / 2.0);
                    let (lo, hi) = if across {
                        ([a, t0, low], [b, t1, high])
                    } else {
                        ([t0, a, low], [t1, b, high])
                    };
                    block(&mut map, lo, hi, "dev/wall");
                };
                if cell == 0 || cell == last || (x * 7 + y * 3) % 5 == 0 {
                    wall(from, from + ROOM, 0.0, TALL);
                } else {
                    let (a, b) = (from + ROOM / 2.0 - 64.0, from + ROOM / 2.0 + 64.0);
                    wall(from, a, 0.0, TALL);
                    wall(b, from + ROOM, 0.0, TALL);
                    wall(a, b, 128.0, TALL);
                }
            }
            if x == wide || y == deep {
                continue;
            }
            let (x1, y1) = (x0 + ROOM, y0 + ROOM);
            block(&mut map, [x0, y0, -WALL], [x1, y1, 0.0], "dev/floor");
            block(
                &mut map,
                [x0, y0, TALL],
                [x1, y1, TALL + WALL],
                "dev/ceiling",
            );
            for (px, py) in [(128.0, 128.0), (384.0, 384.0)] {
                let (px, py) = (x0 + px, y0 + py);
                block(
                    &mut map,
                    [px - 16.0, py - 16.0, 0.0],
                    [px + 16.0, py + 16.0, TALL],
                    "dev/grey",
                );
            }
            for step in 0..4 {
                let s = step as f32 * 16.0;
                block(
                    &mut map,
                    [x0 + 320.0 + s, y0 + 64.0, 0.0],
                    [x0 + 336.0 + s, y0 + 160.0, 16.0 + s],
                    "dev/orange",
                );
            }

            let mut entity = |class: &str, at: [f32; 3], keys: &[(&str, &str)]| {
                let entity: &mut Entity = map.add_entity(class);
                entity.set_origin(Vec3::from(at));
                for (key, value) in keys {
                    entity.set(key, *value);
                }
            };
            let colour =
                ["255 240 220 360", "200 220 255 360", "255 200 160 360"][((x + y) % 3) as usize];
            entity(
                "light",
                [x0 + 256.0, y0 + 256.0, 208.0],
                &[("_light", colour)],
            );
            for (n, (px, py)) in [(96.0, 400.0), (420.0, 250.0), (200.0, 90.0)]
                .into_iter()
                .enumerate()
            {
                let class = if (x + y * 2 + n as i32) % 4 == 0 {
                    "prop_physics"
                } else {
                    "prop_static"
                };
                entity(class, [x0 + px, y0 + py, 20.0], &[("model", "props/crate")]);
            }
            if (x, y) == (wide / 2, deep / 2) {
                entity("info_player_start", [x0 + 256.0, y0 + 200.0, 8.0], &[]);
            }
        }
    }
    map
}
