// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What lights each thing that is not part of a level: the light around it,
//! out of the light grid of the scene it is in, and the cubemap it reflects.

use super::*;
use kerosene_entity::{EntityId, SceneId};
use kerosene_math::Vec3;
use kerosene_math::light::Around;
use kerosene_render::NO_PROBE;

/// Something that is drawn, and is lit by what is around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Thing {
    Entity(EntityId),
    /// A model of a scene that has no light of its own: a prefab.
    Piece(SceneId, usize),
}

/// How far a thing goes before the probe it reflects is chosen again. Probes
/// are metres apart, so a foot late is not seen.
const PROBE_STEP: f32 = 16.0;
/// How far one goes before asking again which points of the light grid it can
/// see. A wall is rarely thinner.
const LOOK_STEP: f32 = 8.0;
/// One that has gone further than this since the last frame did not go there:
/// it was put there.
const JUMP: f32 = 128.0;
/// How fast light catches up with a thing, a second. Going past the end of a
/// wall changes which points it can see all at once, and should not show.
const CATCH_UP: f32 = 10.0;

/// What lit each thing last frame, which is most of what lights it in this
/// one: finding out means tracing lines, and most things are where they were.
#[derive(Default)]
pub(super) struct SurroundingsCache {
    things: HashMap<Thing, Entry>,
    /// The frame being drawn, by number, and the time in the game.
    frame: u64,
    now: f32,
}

struct Entry {
    at: Vec3,
    /// What it is lit by, and what it should be and is on the way to.
    shown: Surroundings,
    light: Around,
    probe_at: Vec3,
    seen: Option<Seen>,
    frame: u64,
    now: f32,
}

/// Which points of which scene's light grid were in sight, and from where in
/// that scene.
#[derive(Clone, Copy)]
struct Seen {
    scene: SceneId,
    square: [i32; 3],
    points: u8,
    from: Vec3,
}

impl SurroundingsCache {
    /// Begin a frame, at a time in the game.
    pub(super) fn begin(&mut self, now: f32) {
        self.frame += 1;
        self.now = now;
        // What was not drawn in the last one is gone, or as good as new when
        // it comes back. Looked for now and then: it costs as much as a frame.
        if self.frame.is_multiple_of(64) {
            let last = self.frame - 1;
            self.things.retain(|_, e| e.frame >= last);
        }
    }

    /// What lights `thing`, the middle of which is now at `at`.
    pub(super) fn of(&mut self, thing: Thing, at: Vec3, engine: &Engine) -> Surroundings {
        let (frame, now) = (self.frame, self.now);
        // Nothing to go on for one that was not there a moment ago.
        let before = self.things.get_mut(&thing);
        let Some(e) = before.filter(|e| e.at.distance(at) < JUMP && now >= e.now) else {
            let (light, seen) = light(engine, at, None);
            let shown = Surroundings {
                light,
                probe: probe(engine, at),
            };
            let entry = Entry {
                at,
                shown,
                light,
                probe_at: at,
                seen,
                frame,
                now,
            };
            self.things.insert(thing, entry);
            return shown;
        };
        if at != e.at {
            (e.light, e.seen) = light(engine, at, e.seen);
            e.at = at;
            if at.distance(e.probe_at) >= PROBE_STEP {
                (e.shown.probe, e.probe_at) = (probe(engine, at), at);
            }
        }
        if e.shown.light != e.light {
            let by = 1.0 - (-CATCH_UP * (now - e.now)).exp();
            e.shown.light = e.shown.light.lerp(e.light, by);
        }
        (e.frame, e.now) = (frame, now);
        e.shown
    }

    pub(super) fn clear(&mut self) {
        self.things.clear();
    }
}

/// The probe to reflect at a place: the nearest that can be seen from there,
/// chosen the way a surface of the level chooses.
fn probe(engine: &Engine, at: Vec3) -> u32 {
    let level = engine.scenes.main();
    level.map_or(NO_PROBE, |level| level.world.probe_for(at))
}

/// The light at a place, from whichever scene it is in the open space of: the
/// first with a point in sight, and failing that the first with any near.
/// `last` is what was in sight a moment ago, which is not asked again until
/// the place has moved.
fn light(engine: &Engine, at: Vec3, last: Option<Seen>) -> (Around, Option<Seen>) {
    let mut found = None;
    for scene in engine.scenes() {
        let Some(grid) = &scene.world.lightgrid else {
            continue;
        };
        let pose = scene.pose(&engine.entities);
        let from = pose.to_local(at);
        let Some(corners) = grid.around(from) else {
            continue;
        };
        let same = |s: &Seen| {
            s.scene == scene.id && s.square == corners.square && s.from.distance(from) < LOOK_STEP
        };
        let seen = last.filter(same).unwrap_or_else(|| Seen {
            scene: scene.id,
            square: corners.square,
            points: scene.world.sees_corners(from, &corners),
            from,
        });
        if seen.points == 0 && found.is_some() {
            continue;
        }
        let light = grid.mix(&corners, seen.points);
        found = Some((light.turned(|way| pose.direction_to_world(way)), Some(seen)));
        if seen.points != 0 {
            break;
        }
    }
    found.unwrap_or_else(|| (Surroundings::default().light, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_world::{LightGrid, LightPoint, World};

    /// An engine with one scene that has no walls: light from +X that is as
    /// bright as x is far, in hundreds.
    fn engine() -> Engine {
        let grid = LightGrid::pack(Vec3::ZERO, 64.0, [2, 1, 1], |[x, ..]| {
            let light = Around::from_one(Vec3::X, Vec3::splat(x as f32 * 0.64));
            LightPoint::new(light, Vec3::ZERO)
        });
        let world = World {
            lightgrid: Some(grid),
            models: vec![Default::default()],
            ..Default::default()
        };
        let mut engine = Engine::new(&EngineConfig::default());
        engine.scenes = world.into();
        engine
    }

    const CRATE: Thing = Thing::Piece(SceneId(0), 7);

    fn facing_it(s: Surroundings) -> f32 {
        s.light.on(Vec3::X).x
    }

    #[test]
    fn a_thing_is_lit_by_where_it_is_and_light_catches_up_with_it() {
        let engine = engine();
        let mut cache = SurroundingsCache::default();
        let at = |x: f32| Vec3::new(x, 50.0, 50.0);
        cache.begin(1.0);
        let first = facing_it(cache.of(CRATE, at(100.0), &engine));
        assert!((first - 1.0).abs() < 0.02, "{first}");
        // It goes on, and a moment later most of the change is still to come.
        cache.begin(1.01);
        let soon = facing_it(cache.of(CRATE, at(200.0), &engine));
        assert!(soon > first && soon < 1.3, "{soon}");
        // Standing still there, it gets there.
        for i in 0..100 {
            cache.begin(1.02 + i as f32 * 0.01);
            cache.of(CRATE, at(200.0), &engine);
        }
        cache.begin(2.1);
        let then = facing_it(cache.of(CRATE, at(200.0), &engine));
        assert!((then - 2.0).abs() < 0.02, "{then}");
        // Put somewhere else, it is lit as it is there at once.
        cache.begin(2.11);
        let put = facing_it(cache.of(CRATE, at(400.0), &engine));
        assert!((put - 4.0).abs() < 0.04, "{put}");
    }

    #[test]
    fn a_probe_is_chosen_again_only_once_the_thing_has_gone_somewhere() {
        let cubemaps = kerosene_world::Cubemaps {
            face_size: 1,
            probes: [0.0, 40.0]
                .map(|x| kerosene_world::Probe {
                    origin: Vec3::new(x, 0.0, 0.0),
                    texels: vec![0; 6],
                })
                .into(),
        };
        let mut engine = Engine::new(&EngineConfig::default());
        engine.scenes = World {
            cubemaps: Some(cubemaps),
            ..Default::default()
        }
        .into();
        let mut cache = SurroundingsCache::default();
        let mut at = |x: f32| {
            cache.begin(0.0);
            cache.of(CRATE, Vec3::new(x, 0.0, 0.0), &engine).probe
        };
        assert_eq!(at(10.0), 0);
        // Nearer the second by now, but hardly any way from where it was.
        assert_eq!(at(24.0), 0);
        assert_eq!(at(27.0), 1);
        assert_eq!(at(12.0), 1);
    }

    #[test]
    fn out_of_every_scene_there_is_still_light() {
        let engine = engine();
        let mut cache = SurroundingsCache::default();
        cache.begin(0.0);
        let out = cache.of(CRATE, Vec3::splat(9000.0), &engine);
        assert_eq!(out, Surroundings::default());
        assert_eq!(out.probe, NO_PROBE);
    }

    #[test]
    fn what_is_gone_is_forgotten() {
        let engine = engine();
        let mut cache = SurroundingsCache::default();
        cache.begin(0.0);
        cache.of(CRATE, Vec3::ZERO, &engine);
        cache.of(Thing::Piece(SceneId(0), 1), Vec3::ZERO, &engine);
        for _ in 0..200 {
            cache.begin(0.0);
            cache.of(CRATE, Vec3::ZERO, &engine);
        }
        assert_eq!(cache.things.len(), 1);
    }
}
