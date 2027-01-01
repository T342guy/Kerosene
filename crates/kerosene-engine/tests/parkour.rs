// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Wallruns, air jumps and slides in a running engine, each by its convar,
//! and what the camera and the ears make of them.

mod common;

use kerosene_engine::engine::{Engine, EngineConfig};
use kerosene_engine::input::InputState;
use kerosene_math::{Angles, Vec3};
use kerosene_physics::MoveResult;

const TICK: f32 = 1.0 / 64.0;

/// Running north in the base content's room, a little off its west wall, with
/// these convars.
fn beside_the_wall(convars: &str) -> Engine {
    let mut engine = common::stock(&EngineConfig::default());
    engine.load_scene("kerosene_room").unwrap();
    engine.console.execute_user(convars);
    // The wall itself, found rather than known.
    let chest = engine.player.movement.origin + Vec3::Z * 40.0;
    let to = |way: Vec3| engine.trace_ray(chest, chest + way * 4000.0).unwrap();
    let (west, south) = (to(Vec3::NEG_X).pos, to(Vec3::NEG_Y).pos);
    let start = Vec3::new(west.x + 17.0, south.y + 40.0, 1.0);
    engine.teleport_player(start, Some(Angles::new(0.0, 90.0, 0.0)));
    ticks(&mut engine, 12, &ahead());
    engine
}

fn ahead() -> InputState {
    InputState {
        forward: 1.0,
        view_angles: Angles::new(0.0, 90.0, 0.0),
        ..Default::default()
    }
}

fn ticks(engine: &mut Engine, n: usize, input: &InputState) -> Vec<MoveResult> {
    (0..n)
        .map(|_| {
            engine.tick(TICK, input);
            engine.player.moved
        })
        .collect()
}

fn jump(engine: &mut Engine) -> MoveResult {
    let input = InputState {
        jump: true,
        ..ahead()
    };
    ticks(engine, 1, &input)[0]
}

#[test]
fn a_wallrun_leans_the_view_away_and_is_heard() {
    let mut engine = beside_the_wall("sv_wallrun 1");
    assert!(jump(&mut engine).jumped);
    let air = ticks(&mut engine, 24, &ahead());
    assert!(air.iter().any(|r| r.wallrun_started));
    assert_eq!(engine.player.movement.parkour.wall, Some(Vec3::X));
    let steps = engine.audio.tracked_count();
    ticks(&mut engine, 24, &ahead());
    assert!(engine.audio.tracked_count() > steps, "steps on the wall");

    // The wall is on the left, so the head goes to the right.
    let (_, angles, _) = engine.view_camera(0.0);
    assert!((6.0..=9.0).contains(&angles.roll), "{angles:?}");
    assert_eq!(engine.player.view_angles.roll, 0.0, "the aim does not lean");
    ticks(&mut engine, 192, &InputState::default());
    assert_eq!(engine.view_camera(1.0).1.roll, 0.0);
}

#[test]
fn the_moves_are_off_until_their_convars_turn_them_on() {
    let duck = InputState {
        duck: true,
        ..ahead()
    };
    let did = |convars: &str| {
        let mut engine = beside_the_wall(convars);
        jump(&mut engine);
        let mut all = ticks(&mut engine, 4, &ahead());
        all.push(jump(&mut engine));
        all.extend(ticks(&mut engine, 40, &ahead()));
        let mut engine = beside_the_wall(convars);
        all.extend(ticks(&mut engine, 4, &duck));
        (
            all.iter().any(|r| r.wallrun_started),
            all.iter().any(|r| r.air_jumped),
            all.iter().any(|r| r.slide_started),
        )
    };
    assert_eq!(did(""), (false, false, false));
    assert_eq!(did("sv_wallrun 1"), (true, false, false));
    assert!(did("sv_airjumps 1").1);
    assert_eq!(did("sv_slide 1"), (false, false, true));
}

#[test]
fn ducking_lowers_the_view_smoothly_between_ticks() {
    let mut engine = beside_the_wall("");
    let duck = InputState {
        duck: true,
        ..Default::default()
    };
    ticks(&mut engine, 64, &InputState::default());
    let mut last = engine.view_camera(1.0).0.z;
    let stood = last;
    for _ in 0..12 {
        engine.tick(TICK, &duck);
        for alpha in [0.0, 0.5, 1.0] {
            let eye = engine.view_camera(alpha).0.z;
            assert!((-0.01..=2.0).contains(&(last - eye)), "{last} to {eye}");
            last = eye;
        }
    }
    assert!((stood - last - 36.0).abs() < 0.01, "{stood} to {last}");
}
