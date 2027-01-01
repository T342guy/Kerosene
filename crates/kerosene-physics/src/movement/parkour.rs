// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Moves Source never had: running along walls, jumping again in the air, and
//! sliding.
//!
//! Every one is off until [`ParkourParams`] asks for it, and while they are
//! off movement is exactly what it was: nothing here runs.
//!
//! They keep to the rule the rest of the movement does, which is that speed is
//! the player's to keep. A wallrun and a slide bring someone slow up to a
//! speed and take nothing from someone faster, and a jump out of either leaves
//! with all of it, so the moves chain.

use super::{
    CollisionWorld, MoveInput, MoveParams, MoveResult, MoveState, air_accelerate, wish_direction,
};
use kerosene_math::Vec3;
use kerosene_world::contents;

/// How near a wall has to be to start running along it, in units.
const GRAB_REACH: f32 = 4.0;
/// How far it may bend away before a run loses it.
const HOLD_REACH: f32 = 10.0;
/// How much air there has to be underfoot to start: more than the tallest
/// step, so walking downstairs beside a wall is not a wallrun.
const CLEARANCE: f32 = 24.0;
/// The part of the body that has to have wall beside it, above the feet. Not
/// all of it: a kerb is not a wall, and neither is a lintel.
const WALL_FROM: f32 = 24.0;
const WALL_TO: f32 = 56.0;

/// Which of the moves are allowed, and how they feel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParkourParams {
    /// Run along walls: jump at one with some speed along it, and keep
    /// pushing that way.
    pub wallrun: bool,
    /// The longest one wallrun lasts, in seconds.
    pub wallrun_time: f32,
    /// The speed a wallrun works up to. Anyone faster stays faster.
    pub wallrun_speed: f32,
    /// The least speed along a wall that will start a run on it.
    pub wallrun_min_speed: f32,
    /// How much of gravity is felt by the end of a wallrun. None is felt at
    /// the start, so a run rises, levels off and sinks.
    pub wallrun_gravity: f32,
    /// The most upward speed a wallrun starts with. Someone rising faster
    /// takes hold once they have slowed to it.
    pub wallrun_lift: f32,
    /// Upward speed of a jump off a wall.
    pub wall_jump_impulse: f32,
    /// Speed away from the wall of a jump off it.
    pub wall_jump_push: f32,
    /// Jumps in the air between one landing and the next. Taking hold of a
    /// wall gives them back as well.
    pub air_jumps: u32,
    /// Upward speed of a jump in the air.
    pub air_jump_impulse: f32,
    /// Slide: duck while running.
    pub slide: bool,
    /// Speed ducking into a slide adds.
    pub slide_boost: f32,
    /// The speed that boost stops at. Anyone faster gets none, and keeps what
    /// they have.
    pub slide_speed: f32,
    /// Seconds from one boost to the next. Sliding again sooner works, and
    /// gives no speed.
    pub slide_cooldown: f32,
    /// How quickly a slide slows, per second: a slide's `friction`.
    pub slide_friction: f32,
    /// The least speed a slide starts at.
    pub slide_min_speed: f32,
    /// The speed a slide ends at, and crouching takes over.
    pub slide_end_speed: f32,
}

impl Default for ParkourParams {
    fn default() -> Self {
        ParkourParams {
            wallrun: false,
            wallrun_time: 1.75,
            wallrun_speed: 400.0,
            wallrun_min_speed: 200.0,
            wallrun_gravity: 0.3,
            wallrun_lift: 90.0,
            // sqrt(2 * 800 * 50), as `jump_impulse` is for its height.
            wall_jump_impulse: 282.843,
            wall_jump_push: 260.0,
            air_jumps: 0,
            air_jump_impulse: 301.993,
            slide: false,
            slide_boost: 150.0,
            slide_speed: 560.0,
            slide_cooldown: 2.0,
            slide_friction: 0.6,
            slide_min_speed: 250.0,
            slide_end_speed: 150.0,
        }
    }
}

/// Where the player is in these moves, carried between ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParkourState {
    /// The wall being run along, as the direction it faces: toward the player.
    pub wall: Option<Vec3>,
    /// How long this wallrun has lasted, in seconds.
    pub wall_time: f32,
    /// The last wall run along, which cannot be run along again until the
    /// player has landed or been on another.
    last_wall: Option<Wall>,
    /// Jumps made in the air since landing or taking hold of a wall.
    pub air_jumps_used: u32,
    /// Sliding along the ground.
    pub sliding: bool,
    /// Seconds until a slide gives speed again.
    pub slide_cooldown: f32,
}

/// A wall, told from another by the plane it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wall {
    normal: Vec3,
    /// How far out along `normal` the player is when touching it.
    offset: f32,
    /// How far off it they are now.
    gap: f32,
}

impl Wall {
    fn is(&self, other: &Wall) -> bool {
        self.normal.dot(other.normal) > 0.99 && (self.offset - other.offset).abs() < 2.0
    }
}

impl ParkourState {
    /// On the ground, a ladder or in water: everything is given back.
    pub(super) fn touch_down(&mut self) {
        self.wall = None;
        self.last_wall = None;
        self.air_jumps_used = 0;
    }
}

/// A press of jump with nothing underfoot.
pub(super) fn jump_in_the_air(
    state: &mut MoveState,
    input: &MoveInput,
    params: &MoveParams,
    result: &mut MoveResult,
) {
    let p = &params.parkour;
    if let Some(normal) = state.parkour.wall.take() {
        state.velocity += normal * p.wall_jump_push;
        state.velocity.z = p.wall_jump_impulse;
        result.wall_jumped = true;
    } else if state.parkour.air_jumps_used < p.air_jumps {
        state.parkour.air_jumps_used += 1;
        // A second jump turns the player as well as lifting them: it is the
        // one chance to change course in the air. It gives speed only to
        // someone who has less than they would on foot.
        let (wish, _) = wish_direction(state, input, params);
        let speed = state.ground_speed().max(params.max_speed);
        let mut level = state.velocity.truncate() + wish.truncate() * params.max_speed * 0.5;
        level = level.clamp_length_max(speed);
        state.velocity = level.extend(state.velocity.z.max(p.air_jump_impulse));
        result.air_jumped = true;
    } else {
        return;
    }
    state.jump_held = true;
}

/// One tick on the ground as a slide. `false` if it is not one, and the
/// player's feet are as usual.
pub(super) fn slide(
    state: &mut MoveState,
    input: &MoveInput,
    params: &MoveParams,
    dt: f32,
    result: &mut MoveResult,
) -> bool {
    let p = &params.parkour;
    let speed = state.ground_speed();
    if state.parkour.sliding {
        state.parkour.sliding = state.ducked && speed >= p.slide_end_speed;
    } else if p.slide && state.ducked && speed >= p.slide_min_speed.max(1.0) {
        // Ducked and this fast is someone who was running, or has just come
        // down: crouching never gets there.
        state.parkour.sliding = true;
        result.slide_started = true;
        if state.parkour.slide_cooldown <= 0.0 && speed < p.slide_speed {
            state.parkour.slide_cooldown = p.slide_cooldown;
            state.velocity *= (speed + p.slide_boost).min(p.slide_speed) / speed;
        }
    }
    if !state.parkour.sliding {
        return false;
    }

    // Downhill is faster and uphill is slower, by what gravity does along
    // the slope.
    let slope = state.ground_normal;
    state.velocity += Vec3::new(slope.x, slope.y, 0.0) * params.gravity * slope.z * dt;
    state.velocity *= (1.0 - p.slide_friction * dt).max(0.0);

    // It can be steered and not pushed.
    let before = state.ground_speed();
    let (wish, _) = wish_direction(state, input, params);
    air_accelerate(
        state,
        wish,
        params.max_speed,
        params.air_accelerate,
        params,
        dt,
    );
    let after = state.ground_speed();
    if after > before {
        state.velocity *= before / after;
    }
    true
}

/// Work out one tick of running along a wall, if there is one to run along.
/// `false` if there is not, and the player is in the air as usual.
pub(super) fn wallrun(
    state: &mut MoveState,
    input: &MoveInput,
    params: &MoveParams,
    world: &dyn CollisionWorld,
    dt: f32,
    result: &mut MoveResult,
) -> bool {
    let p = &params.parkour;
    if !p.wallrun {
        return false;
    }
    let on = state.parkour.wall;
    state.parkour.wall = None;
    if state.ducked || (on.is_some() && state.parkour.wall_time >= p.wallrun_time) {
        return false;
    }
    let (wish, _) = wish_direction(state, input, params);
    let Some(wall) = find_wall(state, world, on) else {
        return false;
    };
    let level = Vec3::new(state.velocity.x, state.velocity.y, 0.0);
    let along = level - wall.normal * level.dot(wall.normal);
    let speed = along.length();
    let least = if on.is_some() { 0.5 } else { 1.0 } * p.wallrun_min_speed;
    if speed < least.max(1.0) || wish.dot(along / speed) < 0.1 {
        return false;
    }
    if on.is_none() {
        let again = state.parkour.last_wall.is_some_and(|last| last.is(&wall));
        if again || state.velocity.z > p.wallrun_lift || near_the_ground(state, world) {
            return false;
        }
        state.parkour.wall_time = 0.0;
        state.parkour.air_jumps_used = 0;
        state.velocity.z = state.velocity.z.max(0.0);
        result.wallrun_started = true;
    }
    state.parkour.wall = Some(wall.normal);
    state.parkour.last_wall = Some(wall);
    state.parkour.wall_time += dt;

    let faster = (speed + params.max_speed * dt).min(p.wallrun_speed);
    let run = along * (speed.max(faster) / speed);
    // In toward the wall by as much as it has bent away, which the move
    // that follows stops at the wall itself.
    let hold = wall.normal * (wall.gap / dt).min(p.wallrun_speed * 0.5);
    let tired = (state.parkour.wall_time / p.wallrun_time.max(dt)).min(1.0);
    let fall = params.gravity * p.wallrun_gravity * tired * dt;
    state.velocity = run - hold + Vec3::Z * (state.velocity.z - fall);
    true
}

/// The wall beside the player: the one they are `on`, or else the nearer of
/// those to the left and right of where they are going.
fn find_wall(state: &MoveState, world: &dyn CollisionWorld, on: Option<Vec3>) -> Option<Wall> {
    let level = Vec3::new(state.velocity.x, state.velocity.y, 0.0);
    let left = Vec3::Z.cross(level).try_normalize()?;
    let reach = |toward: Vec3, reach: f32| probe(state, world, toward, reach);
    match on {
        // The side it is on first, since a wall that curves in meets that
        // side before it meets the last place it faced from.
        Some(normal) => {
            let toward = if left.dot(normal) < 0.0 { left } else { -left };
            reach(toward, HOLD_REACH).or_else(|| reach(-normal, HOLD_REACH))
        }
        None => match (reach(left, GRAB_REACH), reach(-left, GRAB_REACH)) {
            (Some(a), Some(b)) => Some(if a.gap <= b.gap { a } else { b }),
            (a, b) => a.or(b),
        },
    }
}

fn probe(state: &MoveState, world: &dyn CollisionWorld, toward: Vec3, reach: f32) -> Option<Wall> {
    let hull = state.hull();
    let trace = world.trace_hull(
        state.origin,
        state.origin + toward * reach,
        hull.mins.with_z(WALL_FROM),
        hull.maxs.with_z(WALL_TO),
        contents::MASK_PLAYER_SOLID,
    );
    let plane = trace
        .plane
        .filter(|_| trace.fraction < 1.0 && !trace.start_solid)?;
    // Upright, or near enough, and facing the player.
    let normal = plane.normal.with_z(0.0).try_normalize()?;
    (plane.normal.z.abs() < 0.1 && normal.dot(toward) < -0.5).then(|| Wall {
        normal,
        offset: trace.endpos.dot(normal),
        gap: trace.fraction * reach * -normal.dot(toward),
    })
}

fn near_the_ground(state: &MoveState, world: &dyn CollisionWorld) -> bool {
    let hull = state.hull();
    let trace = world.trace_hull(
        state.origin,
        state.origin - Vec3::Z * CLEARANCE,
        hull.mins,
        hull.maxs,
        contents::MASK_PLAYER_SOLID,
    );
    trace.fraction < 1.0
}

#[cfg(test)]
mod tests;
