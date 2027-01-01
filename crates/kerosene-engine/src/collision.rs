// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Collision against the world *and* the things moving through it.
//!
//! The scene the game is in never moves, so it is one tree, traced as it is.
//! Everything else made of geometry can be anywhere: a door, a platform, a
//! switchable wall, the whole of a scene that was added. Each is a model with a
//! small tree of its own, traced wherever it has got to. Props are traced as
//! the solver has them.

use crate::physics::{PhysicsProps, Solid};
use crate::scenes::Scenes;
use kerosene_entity::{EntityId, EntityWorld, SceneId};
use kerosene_math::{Aabb, Pose, Vec3};
use kerosene_physics::CollisionWorld;
use kerosene_world::{Sweep, Trace, Turned, World, contents};
use std::cell::RefCell;

/// Something solid that is not the scene the game is in.
pub struct Mover<'a> {
    /// What holds its geometry, and the names of the materials it is made of.
    pub world: &'a World,
    /// The scene that is.
    pub scene: SceneId,
    /// Which of its models this is. 0 is the scene itself, where it was put.
    pub model: usize,
    /// The entity that is made of it. `None` for a scene itself.
    pub entity: Option<EntityId>,
    /// Where it is.
    pub pose: Pose,
    /// The box around it there, so a trace that comes nowhere near is not run
    /// against its solids.
    pub bounds: Aabb,
    turned: RefCell<Turned>,
}

impl<'a> Mover<'a> {
    fn new(
        world: &'a World,
        scene: SceneId,
        model: usize,
        entity: Option<EntityId>,
        pose: Pose,
    ) -> Mover<'a> {
        let bounds = world.models.get(model).map_or(Aabb::EMPTY, |m| m.bounds());
        Mover {
            world,
            scene,
            model,
            entity,
            bounds: pose.bounds_of(bounds),
            pose,
            turned: RefCell::default(),
        }
    }

    /// Sweep a box at it, with everything in the world's space. `None` if it
    /// goes nowhere near.
    pub fn trace(&self, sweep: &Sweep) -> Option<Trace> {
        // Everywhere the box goes, and a unit over: a trace stops a little
        // short of what it hits, and is not to be ruled out for it.
        let (from, to) = (sweep.start, sweep.end);
        let swept = Aabb::new(from.min(to) + sweep.mins, from.max(to) + sweep.maxs);
        if !swept.expanded(1.0).intersects(&self.bounds) {
            return None;
        }
        let turned = &mut self.turned.borrow_mut();
        Some(
            self.world
                .trace_placed(self.model, &self.pose, sweep, turned),
        )
    }
}

/// The scene the game is in, and everything solid made of geometry that is
/// in it: doors, platforms, scenes that were added.
#[derive(Default)]
pub struct LevelCollision<'a> {
    world: Option<&'a World>,
    movers: Vec<Mover<'a>>,
}

impl<'a> LevelCollision<'a> {
    /// Gather what there is to hit, where it is now.
    ///
    /// Triggers are left out: they are made of geometry, but a player walks
    /// through them by definition.
    pub fn new(scenes: &'a Scenes, entities: &EntityWorld) -> LevelCollision<'a> {
        let added = scenes
            .added()
            .map(|s| Mover::new(&s.world, s.id, 0, None, s.pose(entities)));
        let solid = entities
            .iter()
            .filter(|e| is_solid(entities, e))
            .filter_map(|e| {
                // Model 0 is a scene itself, and here already.
                let model = e.scene_model.filter(|&m| m != 0)?;
                let world = &scenes.get(e.scene)?.world;
                Some(Mover::new(world, e.scene, model, Some(e.id), e.pose()))
            });
        LevelCollision {
            world: scenes.main().map(|s| &*s.world),
            movers: added.chain(solid).collect(),
        }
    }

    /// What can move, and is solid.
    pub fn movers(&self) -> &[Mover<'a>] {
        &self.movers
    }

    /// Trace against the world and every mover, keeping the nearest hit.
    pub fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        self.trace_on(start, end, mins, maxs, mask).0
    }

    /// [`LevelCollision::trace`], and what was hit: `None` for the scene the
    /// game is in, and for nothing at all. A material a trace gives the index
    /// of is one of that scene's.
    pub fn trace_on(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> (Trace, Option<&Mover<'a>>) {
        let sweep = Sweep {
            start,
            end,
            mins,
            maxs,
            mask,
        };
        let mut best = match self.world {
            Some(world) => world.trace_box(start, end, mins, maxs, mask),
            None => Trace::miss(end),
        };
        let mut on = None;
        for mover in &self.movers {
            let Some(hit) = mover.trace(&sweep) else {
                continue;
            };
            let start_solid = best.start_solid || hit.start_solid;
            if hit.fraction < best.fraction {
                best = Trace {
                    all_solid: best.all_solid,
                    ..hit
                };
                on = Some(mover);
            }
            best.start_solid = start_solid;
        }
        (best, on)
    }

    /// The name of the material a trace of the world met.
    pub fn material_of(&self, trace: &Trace, on: Option<&Mover<'a>>) -> &'a str {
        let world = on.map(|mover| mover.world).or(self.world);
        match (world, trace.material) {
            (Some(world), Some(material)) => world.material_name(material),
            _ => "",
        }
    }
}

/// Whether an entity made of geometry can be walked into.
fn is_solid(entities: &EntityWorld, e: &kerosene_entity::Entity) -> bool {
    e.scene_model.is_some()
        && !crate::engine::is_trigger_class(&e.classname)
        && !e.classname.eq_ignore_ascii_case("illusionary")
        // One that is switched off is not there.
        && !entities.is_disabled(e.id)
}

impl CollisionWorld for LevelCollision<'_> {
    fn trace_hull(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        self.trace(start, end, mins, maxs, mask)
    }

    fn contents_at(&self, point: Vec3) -> u32 {
        let mut out = self.world.map_or(0, |world| world.contents_at(point));
        // A point inside a mover picks up its contents too, so standing in
        // moving water still reads as water -- and so a ladder, which nothing
        // collides with, is found at all.
        for mover in &self.movers {
            if mover.bounds.contains_point(point) {
                let local = mover.pose.to_local(point);
                out |= mover.world.model_contents_at(mover.model, local)
                    & (contents::MASK_PLAYER_SOLID | contents::MASK_VOLUMES);
            }
        }
        out
    }
}

/// The world, what moves through it *and* props, as one trace target for the
/// player's movement.
///
/// A prop that a player just kicked across the room blocks them the same tick
/// the simulation moved it.
pub struct PlayerCollision<'a> {
    level: LevelCollision<'a>,
    /// The props as they stood when this was built -- once per tick, not once
    /// per trace: a tick's move makes dozens.
    moving: Vec<Solid>,
    still: Vec<&'a Solid>,
}

impl<'a> PlayerCollision<'a> {
    pub fn new(
        scenes: &'a Scenes,
        entities: &EntityWorld,
        props: &'a PhysicsProps,
    ) -> PlayerCollision<'a> {
        PlayerCollision {
            level: LevelCollision::new(scenes, entities),
            moving: props.solids(),
            still: props.static_solids().collect(),
        }
    }

    fn props(&self) -> impl Iterator<Item = &Solid> {
        self.moving.iter().chain(self.still.iter().copied())
    }
}

impl CollisionWorld for PlayerCollision<'_> {
    fn trace_hull(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        let mut best = self.level.trace(start, end, mins, maxs, mask);
        // Props are solid, so they only matter when the mask asks for solid.
        if mask & contents::SOLID == 0 {
            return best;
        }
        let sweep = Sweep {
            start,
            end,
            mins,
            maxs,
            mask,
        };
        for hit in self.props().filter_map(|prop| prop.trace(&sweep)) {
            let start_solid = best.start_solid || hit.start_solid;
            if hit.fraction < best.fraction {
                best = Trace {
                    all_solid: best.all_solid,
                    ..hit
                };
            }
            best.start_solid = start_solid;
        }
        best
    }

    fn contents_at(&self, point: Vec3) -> u32 {
        let inside = self.props().any(|prop| prop.contains(point));
        self.level.contents_at(point) | if inside { contents::SOLID } else { 0 }
    }
}
