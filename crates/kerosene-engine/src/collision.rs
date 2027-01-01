// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Collision against the world *and* the things moving through it.
//!
//! The world model is static, so tracing against it is a tree walk. Brush
//! entities -- doors, platforms, switchable walls -- are not: they are
//! separate models that move, which is precisely why the compiler keeps them
//! out of the world tree. Nothing re-splits the BSP when a door opens.
//!
//! The cost is that they have to be traced separately and the nearest hit
//! taken. Each is a handful of brushes, so this is cheap, and it is the reason
//! a door can move at all.

use kerosene_bsp::{Bsp, Trace, contents};
use kerosene_entity::EntityWorld;
use kerosene_math::{Aabb, Plane, Pose, Vec3};
use kerosene_physics::CollisionWorld;

use crate::physics::PhysicsProps;

/// One brush model that is not part of the static world.
#[derive(Clone, Copy, Debug)]
pub struct Mover {
    pub model: usize,
    /// Where the model has got to, relative to where it was compiled.
    pub pose: Pose,
    /// The box around it in its own space, so a trace that comes nowhere
    /// near is not run against its brushes.
    pub bounds: Aabb,
}

/// The world model plus every solid brush entity currently in it.
pub struct LevelCollision<'a> {
    bsp: &'a Bsp,
    movers: Vec<Mover>,
}

impl<'a> LevelCollision<'a> {
    /// Gather the solid brush entities from an entity world.
    ///
    /// Triggers are excluded: they are brush models, but a player walks
    /// through them by definition. A `detail` is not: it stays out of the
    /// tree so it does not cut visibility, which leaves tracing it here as
    /// the only thing that makes it solid.
    pub fn new(bsp: &'a Bsp, entities: &EntityWorld) -> LevelCollision<'a> {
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

            // The same function the renderer's poses come from, so a turned
            // door blocks exactly where it is drawn.
            let pose = crate::engine::brush_pose(Some(bsp), model, entity.origin, entity.angles);
            movers.push(Mover {
                model,
                pose,
                bounds: bsp.models.get(model).map_or(Aabb::EMPTY, |m| m.bounds()),
            });
        }
        LevelCollision { bsp, movers }
    }

    pub fn mover_count(&self) -> usize {
        self.movers.len()
    }

    /// Trace against the world and every mover, keeping the nearest hit.
    ///
    /// A mover is traced in its *own* space: the ray goes in through the
    /// inverse of its pose and the plane it hits comes back out through the
    /// rotation. That is what lets a brush model turn at all, since the BSP
    /// nodes it is made of were built once, at compile time, in that space.
    ///
    /// The hull stays axis aligned on the way in, which for a turned model is
    /// an approximation -- a box rotated into local space is not a box. It is
    /// the same approximation Source makes, and it is the right one: the
    /// alternative is a swept-OBB test costing far more than the error, and
    /// the error is bounded by how far a 32-unit hull's corners move.
    pub fn trace(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        let mut best = self.bsp.trace_box(start, end, mins, maxs, mask);

        for mover in &self.movers {
            let (from, to) = (mover.pose.to_local(start), mover.pose.to_local(end));
            // Everywhere the box goes, and a unit over: a trace stops a
            // little short of what it hits, and is not to be ruled out for it.
            let swept = Aabb::new(from.min(to) + mins, from.max(to) + maxs).expanded(1.0);
            if !swept.intersects(&mover.bounds) {
                continue;
            }
            let hit = self
                .bsp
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
                best.texture_index = hit.texture_index;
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
        let mut out = self.bsp.point_contents_brushes(point);
        // A point inside a mover picks up its contents too, so standing in a
        // moving water brush still reads as water -- and so a ladder,
        // which is a brush entity that nothing collides with, is found at all.
        for mover in &self.movers {
            let local = mover.pose.to_local(point);
            let Some(model) = self.bsp.models.get(mover.model) else {
                continue;
            };
            if model.bounds().contains_point(local) {
                let trace = self.bsp.trace_model(
                    mover.model,
                    local,
                    local,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    contents::MASK_PLAYER_SOLID | contents::MASK_VOLUMES,
                );
                if trace.start_solid {
                    out |= trace.contents;
                }
            }
        }
        out
    }
}

/// The world, brush entities *and* physics props, as one trace target for the
/// player's movement.
///
/// The BSP and its moving brush models are traced first (through
/// [`LevelCollision`]); then every physics prop's axis-aligned box is swept
/// against, and whichever hit is nearest wins. A prop that a player just
/// kicked across the room blocks them the same tick the simulation moved it.
pub struct PlayerCollision<'a> {
    level: LevelCollision<'a>,
    /// The prop boxes as they stood when this was built -- once per tick,
    /// not once per trace. A tick's move issues dozens of traces, and each
    /// used to ask the rigid world for every box afresh.
    prop_boxes: Vec<Aabb>,
}

impl<'a> PlayerCollision<'a> {
    pub fn new(
        bsp: &'a Bsp,
        entities: &EntityWorld,
        props: &'a PhysicsProps,
    ) -> PlayerCollision<'a> {
        PlayerCollision {
            level: LevelCollision::new(bsp, entities),
            prop_boxes: props.prop_aabbs(),
        }
    }

    /// Sweep the player hull against the prop boxes, keeping the nearest hit.
    fn trace_props(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3) -> Trace {
        let mut best = Trace::miss(end);
        best.all_solid = false;
        let half = Vec3::new(
            (-mins.x).max(maxs.x),
            (-mins.y).max(maxs.y),
            (-mins.z).max(maxs.z),
        );
        for prop in &self.prop_boxes {
            // Minkowski expansion: grow the prop box by the hull and sweep a
            // point, exactly as the BSP tracer does for brushes.
            let expanded = prop.expanded_by(half);
            if let Some((fraction, normal)) =
                kerosene_physics::sweep_point_vs_box(start, end, expanded.min, expanded.max)
                && fraction < best.fraction
            {
                best.fraction = fraction;
                best.plane = Some(Plane::new(
                    normal,
                    normal.dot(start + (end - start) * fraction),
                ));
                best.contents = contents::SOLID;
            }
            let inside = (0..3).all(|i| start[i] > expanded.min[i] && start[i] < expanded.max[i]);
            if inside {
                best.start_solid = true;
                best.contents |= contents::SOLID;
            }
        }
        best.endpos = if best.fraction >= 1.0 {
            end
        } else {
            start + (end - start) * best.fraction
        };
        best
    }
}

impl CollisionWorld for PlayerCollision<'_> {
    fn trace_hull(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        // Props are solid, so they only matter when the mask asks for solid.
        let prop = if mask & contents::SOLID != 0 {
            self.trace_props(start, end, mins, maxs)
        } else {
            Trace::miss(end)
        };

        let mut best = self.level.trace(start, end, mins, maxs, mask);
        if prop.start_solid {
            best.start_solid = true;
        }
        if prop.fraction < best.fraction {
            best.fraction = prop.fraction;
            best.plane = prop.plane;
            best.contents = prop.contents;
            best.endpos = start + (end - start) * prop.fraction;
        }
        best
    }

    fn contents_at(&self, point: Vec3) -> u32 {
        let mut out = self.level.contents_at(point);
        // Standing inside a prop reads as solid, which is mostly moot (the
        // trace already stops you there) but keeps `contents_at` honest.
        for prop in &self.prop_boxes {
            if prop.contains_point(point) {
                out |= contents::SOLID;
            }
        }
        out
    }
}
