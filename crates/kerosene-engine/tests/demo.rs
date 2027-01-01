// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Recording a game and playing it back: the same game has to come out,
//! whatever the machine playing it is like.

mod common;

use kerosene_engine::demo::{Demo, demo_path};
use kerosene_engine::engine::{Engine, EngineConfig};
use kerosene_engine::input::InputState;
use kerosene_engine::launch::{LaunchOptions, launch};
use kerosene_math::{Angles, Vec3};

const TICK: f32 = 1.0 / 64.0;

/// The base content's room, in an engine with somewhere to keep demos.
fn in_the_room(name: &str) -> (Engine, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("kerosene-demo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    (engine, dir)
}

/// Frames of `dt` seconds until `ticks` have gone by, with `input` asked what
/// is held for each.
fn run(
    engine: &mut Engine,
    dt: f32,
    ticks: usize,
    mut input: impl FnMut(&mut Engine, usize) -> InputState,
) {
    let mut done = 0;
    while done < ticks {
        let held = input(engine, done);
        done += engine.frame(dt, &held);
    }
}

/// Somebody at the keyboard: running about, turning, jumping, dropping crates
/// in their own way and throwing them.
fn somebody(engine: &mut Engine, tick: usize) -> InputState {
    let t = tick as f32;
    for (when, line) in [
        (10, "sv_cheats 1"),
        (40, "phys_spawn props/crate"),
        (55, "phys_spawn props/crate"),
        (70, "phys_spawn props/crate"),
        (130, "sv_gravity 300; phys_spawn props/crate"),
        (200, "volume 0.3"),
    ] {
        if tick == when {
            engine.console.execute_user(line);
        }
    }
    InputState {
        forward: if tick % 90 < 70 { 1.0 } else { -1.0 },
        side: if tick % 50 < 20 { 1.0 } else { 0.0 },
        jump: tick % 80 > 75,
        duck: (150..180).contains(&tick),
        use_key: tick % 60 > 50,
        attack: tick % 120 > 115,
        view_angles: Angles::new(20.0 * (t * 0.05).sin(), t * 1.3, 0.0).clamped_view(),
        ..Default::default()
    }
}

/// Record `somebody` for `ticks` under the name `run`, and say how the game
/// stood at the end.
fn record(engine: &mut Engine, ticks: usize) -> (u64, Vec3) {
    engine.record_demo("run", Some("kerosene_room")).unwrap();
    run(engine, TICK, ticks, somebody);
    let end = (engine.state_fingerprint(), engine.player.movement.origin);
    engine.stop_demo();
    end
}

fn play(engine: &mut Engine, dt: f32) {
    engine.play_demo("run").unwrap();
    let mut frames = 0;
    while engine.playing_demo() {
        engine.frame(dt, &InputState::default());
        frames += 1;
        assert!(frames < 100_000, "the demo never ended");
    }
}

#[test]
fn a_demo_comes_out_the_same_however_fast_it_is_played() {
    let (mut engine, dir) = in_the_room("same");
    let (end, origin) = record(&mut engine, 400);
    assert!(origin.distance(Vec3::new(96.0, 256.0, 16.0)) > 30.0);
    assert!(
        engine.physics().prop_count() >= 4,
        "the crates were spawned"
    );

    // One tick a frame, several a frame, and several frames a tick, in the
    // engine that recorded it and in one that has never run.
    for dt in [TICK, 0.05, 0.004] {
        play(&mut engine, dt);
        let result = engine.demo_result().unwrap().clone();
        assert!(result.same(), "{result:?} at {dt}");
        assert_eq!(result.length, 400);
        assert_eq!(engine.state_fingerprint(), end, "at {dt}");
    }
    let mut fresh = common::stock(&EngineConfig::default().with_content(dir.clone()));
    play(&mut fresh, 0.01);
    assert!(fresh.demo_result().unwrap().same());
    assert_eq!(fresh.state_fingerprint(), end);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn props_made_and_removed_together_settle_the_same_way_every_time() {
    // A heap of crates, all gone in one tick, and another heap where it was.
    // The order the first lot goes in decides which places in the solver the
    // second lot gets, and so how it falls.
    let heap = |engine: &mut Engine| {
        for i in 0..24 {
            let at = Vec3::new(300.0 + (i % 3) as f32 * 9.0, 250.0, 40.0 + i as f32 * 20.0);
            engine.spawn_prop("props/crate", at);
        }
    };
    let (mut engine, dir) = in_the_room("heap");
    let mut ends = Vec::new();
    for _ in 0..6 {
        engine.load_scene("kerosene_room").unwrap();
        heap(&mut engine);
        run(&mut engine, TICK, 60, |_, _| InputState::default());
        for id in engine.entities.find_by_class("prop_physics") {
            engine.entities.remove(id);
        }
        run(&mut engine, TICK, 1, |_, _| InputState::default());
        heap(&mut engine);
        run(&mut engine, TICK, 120, |_, _| InputState::default());
        ends.push(engine.state_fingerprint());
    }
    assert!(ends.iter().all(|e| *e == ends[0]), "{ends:x?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_player_has_no_say_while_a_demo_plays_and_gets_their_settings_back() {
    let (mut engine, dir) = in_the_room("locked");
    record(&mut engine, 200);
    engine.console.execute("sv_cheats 0; sv_gravity 650");
    engine.console.execute("volume 0.9");

    engine.play_demo("run").unwrap();
    while engine.playing_demo() {
        // Holding a key, turning the mouse, and typing.
        engine.input.view_angles = Angles::new(0.0, 123.0, 0.0);
        engine.input.held.back = true;
        engine.console.execute_user("sv_gravity 1");
        let held = engine.input.state();
        engine.frame(0.02, &held);
    }
    assert!(engine.demo_result().unwrap().same());
    assert_eq!(engine.console.float("sv_gravity"), 650.0);
    assert!(!engine.console.bool("sv_cheats"));
    // Their volume is nothing to do with it, though the recording changed
    // it after the 200th tick.
    assert_eq!(engine.console.float("volume"), 0.9);

    // And it is their game now.
    engine.console.execute_user("sv_gravity 1");
    assert_eq!(engine.console.float("sv_gravity"), 1.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_demo_that_does_not_come_out_the_same_says_when_it_went_wrong() {
    let (mut engine, dir) = in_the_room("differs");
    record(&mut engine, 300);
    let file = dir.join(demo_path("run"));
    let mut demo = Demo::from_bytes(&std::fs::read(&file).unwrap()).unwrap();
    demo.ticks[150].input.forward = 0.0;
    std::fs::write(&file, demo.to_bytes()).unwrap();

    play(&mut engine, TICK);
    let result = engine.demo_result().unwrap();
    assert!(!result.same());
    assert_eq!(result.differs_at, Some(192), "the first check after 150");

    // From the command line, where that is a failure.
    let launched = || {
        launch(
            common::Stock,
            LaunchOptions::new("Demo test", "1.0").args([
                "--portable",
                "--content",
                dir.to_str().unwrap(),
                "--playdemo",
                "run",
            ]),
        )
    };
    let said = launched().unwrap_err().to_string();
    assert!(said.contains("around tick 192"), "{said}");
    demo.ticks[150].input.forward = 1.0;
    std::fs::write(&file, demo.to_bytes()).unwrap();
    launched().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_recording_ends_with_its_map() {
    let (mut engine, dir) = in_the_room("map-change");
    engine.load_scene("kerosene_room").unwrap();
    engine.console.execute_user("record run");
    run(&mut engine, TICK, 100, somebody);
    assert!(engine.recording_demo());
    engine.console.execute_user("map kerosene_room");
    // Two ticks to a frame: the map is asked for in the first, and would
    // only be changed after the second.
    engine.frame(TICK * 2.0, &InputState::default());
    assert!(!engine.recording_demo());

    let demo = Demo::from_bytes(&std::fs::read(dir.join(demo_path("run"))).unwrap()).unwrap();
    assert_eq!(demo.map, "kerosene_room");
    play(&mut engine, 0.03);
    assert!(engine.demo_result().unwrap().same());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_cannot_be_recorded_or_played_says_why() {
    let (mut engine, dir) = in_the_room("errors");
    let said = |r: anyhow::Result<()>| format!("{:#}", r.unwrap_err());
    assert!(said(engine.record_demo("run", None)).contains("no map"));
    assert!(said(engine.record_demo("../run", None)).contains("not a demo name"));
    assert!(said(engine.play_demo("run")).contains("no demo named"));

    std::fs::create_dir_all(dir.join("demo")).unwrap();
    std::fs::write(dir.join(demo_path("run")), b"junk").unwrap();
    assert!(said(engine.play_demo("run")).contains("not a demo"));

    // A map that will not load does not leave a demo waiting for it.
    engine.record_demo("run", Some("nowhere")).unwrap();
    engine.frame(TICK, &InputState::default());
    assert!(!engine.recording_demo());
    let _ = std::fs::remove_dir_all(&dir);
}
