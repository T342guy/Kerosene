// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What the world sounds like: feet on floors, and props knocking into things.

mod common;

use kerosene_engine::engine::{Engine, EngineConfig};
use kerosene_engine::input::InputState;
use kerosene_math::{Angles, Vec3};

const TICK: f32 = 1.0 / 64.0;

fn in_the_room() -> Engine {
    let mut engine = common::stock(&EngineConfig::default());
    engine.load_scene("kerosene_room").unwrap();
    still(&mut engine, 64);
    engine
}

/// Where each sound that started during `ticks` was, and on which tick.
fn heard(engine: &mut Engine, ticks: usize, input: &InputState) -> Vec<(usize, Vec3)> {
    let mut out = Vec::new();
    for tick in 0..ticks {
        let before: Vec<Vec3> = engine.audio.tracked_voices().map(|v| v.0).collect();
        engine.tick(TICK, input);
        let new = engine.audio.tracked_voices().map(|v| v.0);
        out.extend(new.filter(|at| !before.contains(at)).map(|at| (tick, at)));
    }
    out
}

fn still(engine: &mut Engine, ticks: usize) -> Vec<(usize, Vec3)> {
    heard(engine, ticks, &InputState::default())
}

#[test]
fn running_sounds_like_running_and_standing_sounds_like_nothing() {
    let mut engine = in_the_room();
    assert_eq!(still(&mut engine, 64), vec![]);

    let run = InputState {
        forward: 1.0,
        // Round in a circle, so as not to run out of room.
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    let mut steps = Vec::new();
    for turn in 0..128 {
        let input = InputState {
            view_angles: Angles::new(0.0, turn as f32 * 4.0, 0.0),
            ..run
        };
        steps.extend(heard(&mut engine, 1, &input));
    }
    // Two seconds at a run: three or four to the second, as legs go.
    assert!((5..=8).contains(&steps.len()), "{steps:?}");
}

#[test]
fn a_jump_is_heard_when_it_lands() {
    let mut engine = in_the_room();
    let jump = InputState {
        jump: true,
        ..Default::default()
    };
    assert_eq!(heard(&mut engine, 1, &jump), vec![]);
    let landing = still(&mut engine, 64);
    assert_eq!(landing.len(), 1, "{landing:?}");
    assert!(landing[0].0 > 30, "not before it is down: {landing:?}");
}

#[test]
fn a_dropped_crate_is_heard_when_it_lands_and_not_when_it_lies_there() {
    let mut engine = in_the_room();
    let at = engine.player.movement.origin + Vec3::new(70.0, 0.0, 90.0);
    let id = engine.spawn_prop("props/crate", at);
    let sounds = still(&mut engine, 192);
    // The landing, and perhaps a corner coming down after it.
    assert!((1..=3).contains(&sounds.len()), "{sounds:?}");
    assert!(sounds[0].0 > 10, "it has to fall first: {sounds:?}");
    let lies = engine.entities.get(id).unwrap().origin;
    assert!((sounds[0].1 - lies).length() < 60.0, "{sounds:?}, {lies}");
    assert_eq!(still(&mut engine, 64), vec![]);

    // And a game can say that only harder knocks than that are heard.
    engine.console.execute_user("phys_impact_min_speed 5000");
    engine.spawn_prop("props/crate", at + Vec3::Z * 40.0);
    assert_eq!(still(&mut engine, 128), vec![]);
}

#[test]
fn every_surface_has_steps_and_knocks_to_play() {
    use kerosene_asset::SurfaceProperty as S;
    let mut vfs = kerosene_vfs::Vfs::new();
    kerosene_engine::base::mount(&mut vfs);
    let exists = |name: String| vfs.exists(&format!("sound/{name}.kaud"));
    for surface in [
        "default", "concrete", "metal", "wood", "dirt", "grass", "glass", "water", "snow",
        "carpet", "jelly",
    ] {
        let surface = S::parse(surface);
        let like = |make: &dyn Fn(&S) -> String| {
            let mut next = Some(surface.clone());
            while let Some(s) = next {
                if exists(make(&s)) {
                    return Some(s);
                }
                next = s.sounds_like();
            }
            None
        };
        for n in 0..4 {
            let found = like(&|s| s.footstep_sound(n)).expect("a footstep");
            assert_eq!(like(&|s| s.footstep_sound(0)), Some(found), "all four");
        }
        for n in 0..3 {
            let found = like(&|s| s.impact_sound(n)).expect("a knock");
            assert_eq!(like(&|s| s.impact_sound(0)), Some(found), "all three");
        }
    }
}
