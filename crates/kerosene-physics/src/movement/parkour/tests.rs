// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;
use crate::movement::player_move;
use crate::world::BoxWorld;
use kerosene_math::Angles;

const TICK: f32 = 1.0 / 64.0;

fn everything() -> MoveParams {
    MoveParams {
        parkour: ParkourParams {
            wallrun: true,
            air_jumps: 1,
            slide: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A floor, and a wall along X on the left of someone running that way.
fn beside_a_wall() -> BoxWorld {
    BoxWorld::new().with_floor().solid(
        Vec3::new(-4096.0, 18.0, 0.0),
        Vec3::new(4096.0, 60.0, 512.0),
    )
}

/// Standing at the origin with `speed` along X.
fn running(speed: f32) -> MoveState {
    MoveState {
        velocity: Vec3::X * speed,
        on_ground: true,
        ..Default::default()
    }
}

fn ahead() -> MoveInput {
    MoveInput {
        forward: 1.0,
        ..Default::default()
    }
}

/// A tick with jump pressed, and then `input` until `until` says so. The
/// ticks that took, or `None` if it never happened.
fn until(
    state: &mut MoveState,
    input: &MoveInput,
    params: &MoveParams,
    world: &BoxWorld,
    mut until: impl FnMut(&MoveState, &MoveResult) -> bool,
) -> Option<usize> {
    (0..640).find(|_| {
        let result = player_move(state, input, params, world, TICK);
        until(state, &result)
    })
}

fn press_jump(state: &mut MoveState, params: &MoveParams, world: &BoxWorld) -> MoveResult {
    player_move(state, &MoveInput::default(), params, world, TICK);
    let jump = MoveInput {
        jump: true,
        ..ahead()
    };
    player_move(state, &jump, params, world, TICK)
}

/// Running along the wall, a tick after taking hold of it.
fn on_the_wall(speed: f32, params: &MoveParams, world: &BoxWorld) -> MoveState {
    let mut state = running(speed);
    assert!(press_jump(&mut state, params, world).jumped);
    until(&mut state, &ahead(), params, world, |_, r| {
        r.wallrun_started
    })
    .expect("took hold of the wall");
    state
}

#[test]
fn nobody_does_any_of_it_unless_it_is_turned_on() {
    let (params, world) = (MoveParams::default(), beside_a_wall());
    let mut state = running(320.0);
    assert!(press_jump(&mut state, &params, &world).jumped);
    let again = press_jump(&mut state, &params, &world);
    assert!(!again.air_jumped && !again.jumped);
    until(&mut state, &ahead(), &params, &world, |s, r| {
        assert!(!r.wallrun_started);
        s.on_ground
    })
    .unwrap();

    let duck = MoveInput {
        duck: true,
        ..ahead()
    };
    let mut state = running(320.0);
    let result = player_move(&mut state, &duck, &params, &world, TICK);
    assert!(!result.slide_started && state.ground_speed() < 320.0);
}

#[test]
fn a_wallrun_lasts_its_time_and_then_lets_go_for_good() {
    let (params, world) = (everything(), beside_a_wall());
    let mut state = on_the_wall(320.0, &params, &world);
    assert_eq!(state.parkour.wall, Some(Vec3::NEG_Y));
    let (from, mut highest) = (state.origin, 0.0f32);

    let ticks = until(&mut state, &ahead(), &params, &world, |s, _| {
        highest = highest.max(s.origin.z);
        // Touching it all the way along.
        assert!((s.origin.y - 2.0).abs() < 0.1, "{}", s.origin);
        s.parkour.wall.is_none()
    })
    .unwrap();
    let seconds = ticks as f32 * TICK;
    assert!((1.7..1.8).contains(&seconds), "{seconds}");
    // Up to speed, and well along.
    assert!((state.ground_speed() - 400.0).abs() < 1.0);
    assert!(state.origin.x - from.x > 600.0);
    // It rises, and comes down a little before it is over.
    let (rise, end) = (highest - from.z, state.origin.z - from.z);
    assert!((50.0..90.0).contains(&rise), "{rise}");
    assert!((10.0..rise).contains(&end), "{end} of {rise}");

    // Still beside it and still pushing, all the way to the ground.
    until(&mut state, &ahead(), &params, &world, |s, r| {
        assert!(!r.wallrun_started, "the same wall again");
        s.on_ground
    })
    .unwrap();
    assert!(press_jump(&mut state, &params, &world).jumped);
    until(&mut state, &ahead(), &params, &world, |_, r| {
        r.wallrun_started
    })
    .expect("having landed, it can be run on again");
}

#[test]
fn a_wallrun_takes_no_speed_from_someone_faster() {
    let (params, world) = (everything(), beside_a_wall());
    let mut state = on_the_wall(700.0, &params, &world);
    let before = state.ground_speed();
    assert!(before > 600.0);
    for _ in 0..64 {
        player_move(&mut state, &ahead(), &params, &world, TICK);
    }
    assert!(state.parkour.wall.is_some());
    assert!((state.ground_speed() - before).abs() < 1.0, "{state:?}");
}

#[test]
fn letting_go_of_the_key_or_ducking_or_the_wall_ending_ends_it() {
    let (params, world) = (everything(), beside_a_wall());
    let duck = MoveInput {
        duck: true,
        ..ahead()
    };
    for input in [MoveInput::default(), duck] {
        let mut state = on_the_wall(320.0, &params, &world);
        player_move(&mut state, &input, &params, &world, TICK);
        assert_eq!(state.parkour.wall, None);
    }

    let short = BoxWorld::new()
        .with_floor()
        .solid(Vec3::new(-4096.0, 18.0, 0.0), Vec3::new(500.0, 60.0, 512.0));
    let mut state = on_the_wall(320.0, &params, &short);
    until(&mut state, &ahead(), &params, &short, |s, _| {
        s.parkour.wall.is_none()
    })
    .unwrap();
    assert!((500.0..530.0).contains(&state.origin.x), "{}", state.origin);
    assert!(state.ground_speed() > 395.0, "and keeps the speed");
}

#[test]
fn a_kerb_a_staircase_and_a_slow_walk_are_not_wallruns() {
    let params = everything();
    let kerb = BoxWorld::new()
        .with_floor()
        .solid(Vec3::new(-4096.0, 18.0, 0.0), Vec3::new(4096.0, 60.0, 40.0));
    // A step down, off the end of a platform beside the wall.
    let steps = beside_a_wall().solid(Vec3::new(-400.0, -200.0, 0.0), Vec3::new(64.0, 20.0, 18.0));
    for (world, speed, height) in [
        (kerb, 320.0, 0.0),
        (steps, 320.0, 18.0),
        (beside_a_wall(), 118.0, 0.0),
    ] {
        let mut state = running(speed);
        state.origin.z = height;
        if height == 0.0 {
            press_jump(&mut state, &params, &world);
        }
        let input = MoveInput {
            forward: speed / params.max_speed,
            ..Default::default()
        };
        for _ in 0..96 {
            let result = player_move(&mut state, &input, &params, &world, TICK);
            assert!(!result.wallrun_started, "{speed} at {height}: {state:?}");
        }
    }
}

#[test]
fn jumping_off_a_wall_crosses_to_the_one_facing_and_back() {
    let params = everything();
    let world = beside_a_wall().solid(
        Vec3::new(-4096.0, -240.0, 0.0),
        Vec3::new(4096.0, -200.0, 512.0),
    );
    let mut state = on_the_wall(400.0, &params, &world);
    let jump = MoveInput {
        jump: true,
        ..ahead()
    };
    for facing in [Vec3::Y, Vec3::NEG_Y, Vec3::Y] {
        player_move(&mut state, &ahead(), &params, &world, TICK);
        let along = state.velocity.x;
        let result = player_move(&mut state, &jump, &params, &world, TICK);
        assert!(result.wall_jumped && !result.air_jumped && !result.jumped);
        assert!((state.velocity.x - along).abs() < 1.0, "{state:?}");
        assert!(state.velocity.y.abs() > 255.0 && state.velocity.z > 250.0);
        until(&mut state, &ahead(), &params, &world, |_, r| {
            r.wallrun_started
        })
        .expect("reached the other side");
        assert_eq!(state.parkour.wall, Some(facing));
    }
}

#[test]
fn a_second_jump_is_as_high_again_and_there_is_no_third() {
    let (params, world) = (everything(), BoxWorld::new().with_floor());
    let mut state = running(0.0);
    assert!(press_jump(&mut state, &params, &world).jumped);
    // Holding the key is one jump.
    let held = MoveInput {
        jump: true,
        ..Default::default()
    };
    until(&mut state, &held, &params, &world, |s, r| {
        assert!(!r.air_jumped);
        s.velocity.z <= 0.0
    })
    .unwrap();
    assert!(press_jump(&mut state, &params, &world).air_jumped);
    let mut highest = 0.0f32;
    assert!(!press_jump(&mut state, &params, &world).air_jumped);
    until(&mut state, &ahead(), &params, &world, |s, _| {
        highest = highest.max(s.origin.z);
        s.on_ground
    })
    .unwrap();
    assert!((105.0..116.0).contains(&highest), "{highest}");

    // Landing gives it back, and so does a wall.
    press_jump(&mut state, &params, &world);
    assert!(press_jump(&mut state, &params, &world).air_jumped);
    let wall = beside_a_wall();
    let mut state = running(320.0);
    press_jump(&mut state, &params, &wall);
    assert!(press_jump(&mut state, &params, &wall).air_jumped);
    until(&mut state, &ahead(), &params, &wall, |_, r| {
        r.wallrun_started
    })
    .unwrap();
    assert_eq!(state.parkour.air_jumps_used, 0);
}

#[test]
fn a_second_jump_turns_without_adding_speed() {
    let (params, world) = (everything(), BoxWorld::new().with_floor());
    let mut state = running(500.0);
    press_jump(&mut state, &params, &world);
    player_move(&mut state, &MoveInput::default(), &params, &world, TICK);
    let before = state.ground_speed();
    let right = MoveInput {
        side: 1.0,
        jump: true,
        ..Default::default()
    };
    assert!(player_move(&mut state, &right, &params, &world, TICK).air_jumped);
    assert!(state.velocity.y < -120.0, "{state:?}");
    assert!(state.ground_speed() < before + 2.0, "{state:?}");
}

fn ducking() -> MoveInput {
    MoveInput {
        duck: true,
        ..ahead()
    }
}

#[test]
fn a_slide_starts_fast_and_slows_to_a_crouch() {
    let (params, world) = (everything(), BoxWorld::new().with_floor());
    let mut state = running(320.0);
    let result = player_move(&mut state, &ducking(), &params, &world, TICK);
    assert!(result.slide_started && state.parkour.sliding && state.ducked);
    assert!((460.0..=470.0).contains(&state.ground_speed()), "{state:?}");

    let ticks = until(&mut state, &ducking(), &params, &world, |s, _| {
        !s.parkour.sliding
    })
    .unwrap();
    let seconds = ticks as f32 * TICK;
    assert!((1.7..2.1).contains(&seconds), "{seconds}");
    assert!((450.0..600.0).contains(&state.origin.x), "{}", state.origin);
    for _ in 0..64 {
        player_move(&mut state, &ducking(), &params, &world, TICK);
    }
    let crouch = params.max_speed * params.duck_speed_scale;
    assert!((state.ground_speed() - crouch).abs() < 2.0, "{state:?}");
}

#[test]
fn a_slide_keeps_its_speed_when_jumped_out_of_and_gives_none_too_often() {
    let (params, world) = (everything(), BoxWorld::new().with_floor());
    let mut state = running(320.0);
    player_move(&mut state, &ducking(), &params, &world, TICK);
    let sliding = state.ground_speed();
    let jump = MoveInput {
        jump: true,
        ..ducking()
    };
    assert!(player_move(&mut state, &jump, &params, &world, TICK).jumped);
    assert!(state.ground_speed() > sliding - 1.0);

    // Down again inside two seconds: another slide, and no faster for it.
    let mut again = false;
    until(&mut state, &ducking(), &params, &world, |s, r| {
        again |= r.slide_started;
        s.on_ground && again
    })
    .expect("landing ducked at speed is a slide");
    assert!(state.ground_speed() <= sliding, "{state:?}");

    // And someone faster than the boost goes to is left alone.
    let mut state = running(700.0);
    let result = player_move(&mut state, &ducking(), &params, &world, TICK);
    assert!(result.slide_started);
    assert!((690.0..=700.0).contains(&state.ground_speed()));
    assert_eq!(state.parkour.slide_cooldown, 0.0, "nothing was given");
}

#[test]
fn a_slide_runs_away_downhill_and_dies_uphill() {
    let params = everything();
    let after = |slope: Vec3| {
        let mut state = running(400.0);
        state.ducked = true;
        state.ground_normal = slope.normalize();
        state.parkour.slide_cooldown = 9.0;
        for _ in 0..64 {
            let result = &mut MoveResult::default();
            slide(&mut state, &ducking(), &params, TICK, result);
        }
        state.velocity.x
    };
    // A slope of about fifteen degrees, and a second of it.
    let (down, flat, up) = (
        after(Vec3::new(0.27, 0.0, 1.0)),
        after(Vec3::Z),
        after(Vec3::new(-0.27, 0.0, 1.0)),
    );
    assert!(down > 350.0 && down > flat + 100.0, "{down} {flat} {up}");
    assert!((flat - 400.0 * (-0.6f32).exp()).abs() < 5.0, "{flat}");
    assert!(up < 160.0, "{up}");
}

#[test]
fn a_slide_can_be_steered_but_not_pushed() {
    let (params, world) = (everything(), BoxWorld::new().with_floor());
    let mut state = running(400.0);
    let mut before = f32::INFINITY;
    for tick in 0..48 {
        let input = MoveInput {
            side: -1.0,
            forward: 0.0,
            duck: true,
            view_angles: Angles::new(0.0, tick as f32 * 1.5, 0.0),
            ..Default::default()
        };
        player_move(&mut state, &input, &params, &world, TICK);
        assert!(state.ground_speed() <= before, "{state:?}");
        before = state.ground_speed();
    }
    let turned = state.velocity.y.atan2(state.velocity.x).to_degrees();
    assert!(turned > 50.0, "{turned}");
}

#[test]
fn a_slide_goes_under_a_beam_with_the_eyes_below_it() {
    // A beam forty units up, six hundred long and not far off: the eyes are
    // still on their way down when it arrives.
    let world = BoxWorld::new()
        .with_floor()
        .solid(Vec3::new(50.0, -64.0, 40.0), Vec3::new(650.0, 64.0, 60.0));
    let params = everything();
    let mut state = running(400.0);
    let mut lowest = f32::INFINITY;
    // Letting go of duck underneath does not stand the player up in it.
    until(&mut state, &ahead(), &params, &world, |_, _| true);
    for tick in 0..128 {
        let input = if tick < 20 { ducking() } else { ahead() };
        player_move(&mut state, &input, &params, &world, TICK);
        let eye = state.eye_position();
        if (50.0..650.0).contains(&eye.x) {
            assert!(eye.z <= 36.1, "tick {tick}: the eye is in the beam: {eye}");
            assert!(state.ducked);
        }
        lowest = lowest.min(state.view_height);
    }
    assert_eq!(lowest, 28.0);
}
