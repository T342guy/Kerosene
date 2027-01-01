// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Collision against the world *and* the things moving through it.
//!
//! The world itself never moves, so it is one tree. Brush entities -- doors,
//! platforms, switchable walls -- do: each is a model of its own, with a small
//! tree of its own, traced in its own space wherever it has got to. Props are
//! traced as the solver has them.

use crate::physics::{PhysicsProps, Solid};
use kerosene_entity::EntityWorld;
use kerosene_math::{Aabb, Pose, Vec3};
use kerosene_physics::CollisionWorld;
use kerosene_world::{Sweep, Trace, World, contents};

/// One brush model that is not part of the static world.
#[derive(Clone, Copy, Debug)]
pub struct Mover {
    pub model: usize,
    /// Where the model is.
    pub pose: Pose,
    /// The box around it in its own space, so a trace that comes nowhere
    /// near is not run against its solids.
    pub bounds: Aabb,
}

/// The world model plus every solid brush entity currently in it.
pub struct LevelCollision<'a> {
    world: &'a World,
    movers: Vec<Mover>,
}

impl<'a> LevelCollision<'a> {
    /// Gather the solid brush entities from an entity world.
    ///
    /// Triggers are excluded: they are brush models, but a player walks
    /// through them by definition.
    pub fn new(world: &'a World, entities: &EntityWorld) -> LevelCollision<'a> {
        let mut movers = Vec::new();
        for entity in entities.iter() {
            let Some(model) = entity.brush_model else {
                continue;
            };
            // Model 0 is the world, already traced directly.
            if model == 0 {
                continue;
            }

            let class = entity.classname.as_str();
            if crate::engine::is_trigger_class(class) {
                continue;
            }
            if class.eq_ignore_ascii_case("illusionary") {
                continue;
            }
            // A disabled brush is not there.
            if entities.is_disabled(entity.id) {
                continue;
            }

            movers.push(Mover {
                model,
                pose: Pose::new(entity.origin, entity.angles),
                bounds: world.models.get(model).map_or(Aabb::EMPTY, |m| m.bounds()),
            });
        }
        LevelCollision { world, movers }
    }

    pub fn mover_count(&self) -> usize {
        self.movers.len()
    }

    /// Trace against the world and every mover, keeping the nearest hit.
    ///
    /// A mover is traced in its *own* space: the ray goes in through the
    /// inverse of its pose and the plane it hits comes back out through the
    /// rotation. That is what lets a brush model turn at all, since its tree
    /// was built once, at compile time, in that space.
    ///
    /// The hull stays axis aligned on the way in, which for a turned model is
    /// an approximation -- a box rotated into local space is not a box. It is
    /// the same approximation Source makes, and it is the right one: the
    /// alternative is a swept-OBB test costing far more than the error, and
    /// the error is bounded by how far a 32-unit hull's corners move.
    pub fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        let mut best = self.world.trace_box(start, end, mins, maxs, mask);

        for mover in &self.movers {
            let (from, to) = (mover.pose.to_local(start), mover.pose.to_local(end));
            // Everywhere the box goes, and a unit over: a trace stops a
            // little short of what it hits, and is not to be ruled out for it.
            let swept = Aabb::new(from.min(to) + mins, from.max(to) + maxs).expanded(1.0);
            if !swept.intersects(&mover.bounds) {
                continue;
            }
            let hit = self
                .world
                .trace_model(mover.model, from, to, mins, maxs, mask);
            if hit.start_solid {
                best.start_solid = true;
            }
            if hit.fraction < best.fraction {
                best.fraction = hit.fraction;
                best.plane = hit.plane;
                // The plane came out of the model's space and has to be put
                // back into the world's, or the player would slide along the
                // direction the surface faced before it moved. Both halves:
                // the normal turns, and the distance shifts by how far the
                // turned normal reaches to the model's origin.
                best.plane = hit.plane.map(|plane| {
                    let normal = mover.pose.direction_to_world(plane.normal);
                    kerosene_math::Plane::new(normal, plane.dist + normal.dot(mover.pose.origin))
                });
                best.contents = hit.contents;
                best.surface_flags = hit.surface_flags;
                best.material = hit.material;
                best.model = mover.model;
                best.endpos = start + (end - start) * hit.fraction;
            }
        }

        best
    }
}

impl CollisionWorld for LevelCollision<'_> {
    fn trace_hull(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        self.trace(start, end, mins, maxs, mask)
    }

    fn contents_at(&self, point: Vec3) -> u32 {
        let mut out = self.world.contents_at(point);
        // A point inside a mover picks up its contents too, so standing in a
        // moving water brush still reads as water -- and so a ladder,
        // which is a brush entity that nothing collides with, is found at all.
        for mover in &self.movers {
            let local = mover.pose.to_local(point);
            if mover.bounds.contains_point(local) {
                out |= self.world.model_contents_at(mover.model, local)
                    & (contents::MASK_PLAYER_SOLID | contents::MASK_VOLUMES);
            }
        }
        out
    }
}

/// The world, brush entities *and* props, as one trace target for the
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
        world: &'a World,
        entities: &EntityWorld,
        props: &'a PhysicsProps,
    ) -> PlayerCollision<'a> {
        PlayerCollision {
            level: LevelCollision::new(world, entities),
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
