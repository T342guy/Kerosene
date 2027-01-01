// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! A prop as something to walk into, or to shoot.

use super::Shape;
use kerosene_math::{Aabb, Plane, Quat, Vec3};
use kerosene_world::{Collision, Sweep, Trace, contents};
use std::sync::{Arc, OnceLock};

/// A prop's shape where the prop is. The player and a bullet meet the same
/// one the simulation does: a barrel is round and a crate on its corner
/// leans.
pub(crate) struct Solid {
    shape: Arc<Shape>,
    position: Vec3,
    rotation: Quat,
    /// The box around it.
    pub bounds: Aabb,
    /// The shape in the world, and the root of its tree. Made the first time
    /// something comes near, which for most props in a tick is never.
    hull: OnceLock<(Collision, u32)>,
}

impl Solid {
    pub(super) fn new(shape: Arc<Shape>, position: Vec3, rotation: Quat) -> Solid {
        Solid {
            bounds: Aabb::from_points(&shape.corners(position, rotation)),
            shape,
            position,
            rotation,
            hull: OnceLock::new(),
        }
    }

    /// Sweep a box at it. `None` if it goes nowhere near.
    ///
    /// A sweep that starts inside says so and is not stopped. Props move of
    /// themselves, and one that has ended up in the player has to let them
    /// walk out of it.
    pub fn trace(&self, sweep: &Sweep) -> Option<Trace> {
        let path = Aabb::new(
            sweep.start.min(sweep.end) + sweep.mins,
            sweep.start.max(sweep.end) + sweep.maxs,
        );
        // A unit over: a sweep stops a little short of what it meets.
        if !path.expanded(1.0).intersects(&self.bounds) {
            return None;
        }
        let (hull, root) = self.hull.get_or_init(|| self.build());
        let trace = hull.trace(*root, sweep);
        Some(match trace.start_solid {
            true => Trace {
                start_solid: true,
                contents: trace.contents,
                ..Trace::miss(sweep.end)
            },
            false => trace,
        })
    }

    /// Whether a point is inside it.
    pub fn contains(&self, point: Vec3) -> bool {
        self.bounds.contains_point(point) && {
            let (hull, root) = self.hull.get_or_init(|| self.build());
            hull.contents_at(*root, point) != 0
        }
    }

    fn build(&self) -> (Collision, u32) {
        let corners = self.shape.corners(self.position, self.rotation);
        let edges: Vec<(Vec3, Vec3)> = self.shape.edges(self.position, self.rotation);
        let faces: Vec<(Plane, u32)> = match &self.shape.hull {
            Some(hull) => hull
                .faces()
                .iter()
                .map(|face| {
                    let normal = self.rotation * face.normal;
                    (normal, face.dist + normal.dot(self.position))
                })
                .map(|(normal, dist)| (Plane::new(normal, dist), 0))
                .collect(),
            None => [Vec3::X, Vec3::Y, Vec3::Z]
                .into_iter()
                .flat_map(|axis| [axis, -axis])
                .map(|side| {
                    let normal = self.rotation * side;
                    let out = side.abs().dot(self.shape.half_extent);
                    (Plane::new(normal, normal.dot(self.position) + out), 0)
                })
                .collect(),
        };
        let mut collision = Collision::default();
        let hull = collision.add_hull(&faces, &corners, &edges, contents::SOLID, 0);
        let root = collision.build_tree(&[hull], &[]);
        (collision, root)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{barrel, cube_shape};
    use super::*;
    use kerosene_math::DIST_EPSILON;

    fn sweep(from: Vec3, to: Vec3, half: f32) -> Sweep {
        Sweep {
            start: from,
            end: to,
            mins: Vec3::splat(-half),
            maxs: Vec3::splat(half),
            mask: contents::SOLID,
        }
    }

    #[test]
    fn a_crate_on_its_corner_is_a_diamond_and_not_the_box_around_it() {
        let turned = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let solid = Solid::new(cube_shape(), Vec3::new(100.0, 0.0, 0.0), turned);
        let tip = 8.0 * std::f32::consts::SQRT_2;
        assert!((solid.bounds.size().x - tip * 2.0).abs() < 0.01);

        // Straight at the tip.
        let hit = solid.trace(&sweep(Vec3::ZERO, Vec3::X * 200.0, 0.0));
        let at = hit.expect("it is in the way").endpos.x;
        assert!((at - (100.0 - tip)).abs() < 0.1, "{at}");
        // Through the corner of the box around it, where there is no crate.
        let beside = Vec3::new(0.0, tip - 2.0, 0.0);
        let past = Vec3::new(100.0 - 5.0, tip - 2.0, 0.0);
        let hit = solid.trace(&sweep(beside, past, 0.0));
        assert_eq!(hit.expect("it is near").fraction, 1.0);
        assert!(!solid.contains(past));
        assert!(solid.contains(Vec3::new(100.0, tip - 2.0, 0.0)));
    }

    #[test]
    fn a_person_walks_up_to_the_side_of_a_barrel() {
        // Lying along X, 32 across: at the height of its middle it reaches 16
        // out, and near the top much less.
        let shape = Arc::new(Shape::of(&barrel()));
        let solid = Solid::new(shape, Vec3::ZERO, Quat::IDENTITY);
        let met = |z: f32| {
            let from = Vec3::new(0.0, 64.0, z);
            let hit = solid.trace(&sweep(from, Vec3::new(0.0, 0.0, z), 1.0));
            hit.expect("it is in the way").endpos.y - 1.0
        };
        assert!((met(0.0) - 16.0).abs() < 0.5, "{}", met(0.0));
        assert!(met(13.0) < 14.0, "{}", met(13.0));
    }

    #[test]
    fn what_has_ended_up_in_somebody_lets_them_out() {
        let solid = Solid::new(cube_shape(), Vec3::ZERO, Quat::IDENTITY);
        let hit = solid.trace(&sweep(Vec3::ZERO, Vec3::X * 64.0, 4.0));
        let hit = hit.expect("it is there");
        assert!(hit.start_solid);
        assert_eq!(hit.fraction, 1.0);
        // And is there again once they are.
        let back = solid.trace(&sweep(Vec3::X * 64.0, Vec3::ZERO, 4.0));
        let at = back.expect("it is there").endpos.x;
        assert!((at - 12.0 - DIST_EPSILON).abs() < 0.01, "{at}");
    }
}
