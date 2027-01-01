// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Sweeping a box at solids that have been turned.
//!
//! A ray can be taken into a turned model's own space and traced there. A box
//! cannot: it stays square to the world, whatever the model does, and in the
//! model's space it is a box on its corner, which the planes the compiler put
//! round each solid are not for. So the few solids the box goes near are
//! turned instead, and kept for the next sweep that comes by.

use super::{BEVEL, Collision, NO_TREE, Sweep, TRIANGLE, Trace, Triangle, Work};
use kerosene_math::{Aabb, Plane, Pose, Vec3, Winding};
use std::collections::HashMap;

/// Solids of one model as they are in the world while it is at one pose. Good
/// for as long as it does not move.
#[derive(Debug, Default)]
pub struct Turned {
    solids: Collision,
    /// Where each item of the model's tree is in `solids`.
    made: HashMap<u32, u32>,
}

impl Collision {
    /// Sweep a box at the model whose tree is at `root`, placed at `pose`.
    /// Everything but `root` is in the world's space.
    pub fn trace_turned(
        &self,
        root: u32,
        pose: &Pose,
        sweep: &Sweep,
        turned: &mut Turned,
    ) -> Trace {
        // The box around the whole sweep, seen from the model.
        let middle = (sweep.mins + sweep.maxs) * 0.5;
        let reach = Aabb::new(sweep.mins - middle, sweep.maxs - middle).expanded(1.0);
        let across = Pose::new(Vec3::ZERO, pose.angles);
        let inverse = across.locate(Pose::IDENTITY);
        let reach = inverse.bounds_of(reach);
        let from = pose.to_local(sweep.start + middle);
        let to = pose.to_local(sweep.end + middle);
        let path = Aabb::new(from.min(to) + reach.min, from.max(to) + reach.max);

        let mut items = Vec::new();
        self.visit_box(root, &path, |item| {
            items.push(match turned.made.get(&item) {
                Some(&made) => made,
                None => {
                    let made = self.turn(item, pose, &mut turned.solids);
                    turned.made.insert(item, made);
                    made
                }
            });
        });
        let mut work = Work::new(&turned.solids, sweep);
        for item in items {
            work.test(item);
        }
        let mut trace = work.trace;
        if trace.fraction < 1.0 {
            trace.endpos = sweep.start + (sweep.end - sweep.start) * trace.fraction;
        }
        trace
    }

    /// Put a turned copy of one solid into `out`, and say which it is.
    fn turn(&self, item: u32, pose: &Pose, out: &mut Collision) -> u32 {
        if item & TRIANGLE != 0 {
            let t = &self.triangles[(item & !TRIANGLE) as usize];
            let (a, b, c) = self.corners(t);
            let first = out.points.len() as u32;
            out.points
                .extend([a, b, c].map(|p| pose.to_world(p).to_array()));
            out.triangles.push(Triangle {
                points: [first, first + 1, first + 2],
                normal: pose
                    .direction_to_world(Vec3::from_array(t.normal))
                    .to_array(),
                ..*t
            });
            return (out.triangles.len() as u32 - 1) | TRIANGLE;
        }
        let hull = &self.hulls[item as usize];
        let sides: Vec<(Plane, u32)> = self
            .hull_planes(hull)
            .iter()
            .filter(|p| p.material & BEVEL == 0)
            .map(|p| (Plane::new(Vec3::from_array(p.normal), p.dist), p.material))
            .collect();
        let planes: Vec<Plane> = sides.iter().map(|(p, _)| *p).collect();
        let (mut corners, mut edges): (Vec<Vec3>, Vec<(Vec3, Vec3)>) = Default::default();
        for face in Winding::faces_of(&planes).iter().flatten() {
            let points: Vec<Vec3> = face.points.iter().map(|p| pose.to_world(*p)).collect();
            for (i, &p) in points.iter().enumerate() {
                if corners.iter().all(|q| q.distance_squared(p) > 0.01) {
                    corners.push(p);
                }
                let q = points[(i + 1) % points.len()];
                // Once, and not again from the face on the other side.
                let same = |(a, b): &(Vec3, Vec3)| {
                    a.distance_squared(q) < 0.01 && b.distance_squared(p) < 0.01
                };
                if !edges.iter().any(same) {
                    edges.push((p, q));
                }
            }
        }
        let faces: Vec<(Plane, u32)> = sides
            .into_iter()
            .map(|(p, material)| {
                let normal = pose.direction_to_world(p.normal);
                let plane = Plane::new(normal, p.dist + normal.dot(pose.origin));
                (plane, material)
            })
            .collect();
        out.add_hull(&faces, &corners, &edges, hull.contents, hull.section)
    }

    /// Every item that might be in a box.
    fn visit_box(&self, root: u32, within: &Aabb, mut visit: impl FnMut(u32)) {
        let mut stack = vec![root];
        while let Some(index) = stack.pop() {
            let Some(node) = self.nodes.get(index as usize).filter(|_| index != NO_TREE) else {
                continue;
            };
            let bounds = Aabb::new(Vec3::from_array(node.mins), Vec3::from_array(node.maxs));
            if !bounds.intersects(within) {
                continue;
            }
            if node.count == 0 {
                stack.extend([node.first, index + 1]);
                continue;
            }
            let first = node.first as usize;
            for &item in &self.items[first..first + node.count as usize] {
                visit(item);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contents::SOLID;
    use crate::{Model, World};
    use kerosene_math::{Angles, DIST_EPSILON};

    fn world(fill: impl FnOnce(&mut Collision) -> (Vec<u32>, Vec<u32>)) -> World {
        let mut world = World::default();
        let (hulls, triangles) = fill(&mut world.collision);
        let tree = world.collision.build_tree(&hulls, &triangles);
        world.models.push(Model {
            tree,
            ..Default::default()
        });
        world
    }

    fn box_from(x: f32) -> Sweep {
        Sweep {
            start: Vec3::new(x, 0.0, 0.0),
            end: Vec3::ZERO,
            mins: Vec3::new(-16.0, -16.0, 0.0),
            maxs: Vec3::new(16.0, 16.0, 72.0),
            mask: SOLID,
        }
    }

    #[test]
    fn a_box_meets_the_corner_of_a_turned_block_where_it_is() {
        let size = Aabb::new(Vec3::splat(-32.0), Vec3::splat(32.0));
        let w = world(|c| (vec![c.add_box(size, 7, SOLID)], vec![]));
        let pose = Pose::new(Vec3::new(10.0, 0.0, 0.0), Angles::new(0.0, 45.0, 0.0));
        let mut turned = Turned::default();
        let t = w.trace_placed(0, &pose, &box_from(200.0), &mut turned);
        // The corner points straight at it, half a diagonal out.
        let corner = 10.0 + 32.0 * std::f32::consts::SQRT_2;
        let gap = t.endpos.x - 16.0 - corner;
        assert!((gap - DIST_EPSILON).abs() < 0.01, "{gap}");
        assert_eq!(t.material, Some(7));
        let plane = t.plane.unwrap();
        assert!((plane.normal - Vec3::X).length() < 1e-3, "{plane:?}");
        assert!((plane.dist - corner).abs() < 0.01);

        // To the side of the corner, along its face, it is past it.
        let mut beside = box_from(200.0);
        beside.start.y = 70.0;
        beside.end.y = 70.0;
        let t = w.trace_placed(0, &pose, &beside, &mut turned);
        assert!(!t.hit(), "{t:?}");
        assert_eq!(turned.made.len(), 1, "turned once, for both");
    }

    /// Anything swept at a block that was turned stops where it stops at a
    /// block that was built that way.
    #[test]
    fn a_turned_solid_is_the_same_as_one_built_turned() {
        let pose = Pose::new(Vec3::new(5.0, -3.0, 20.0), Angles::new(20.0, 30.0, 50.0));
        let size = Aabb::new(Vec3::new(-40.0, -10.0, -25.0), Vec3::new(40.0, 10.0, 25.0));
        let c = size.corners();
        let quads = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let triangles: Vec<([u32; 3], u32)> = quads
            .iter()
            .flat_map(|&[a, b, c, d]| [([a, b, c], 0), ([a, c, d], 0)])
            .collect();
        let mesh = |points: [Vec3; 8]| {
            world(|w| (vec![], w.add_mesh(&points, &triangles, SOLID, 0).collect()))
        };
        let solid = world(|c| (vec![c.add_box(size, 0, SOLID)], vec![]));
        let (hollow, built) = (mesh(c), mesh(c.map(|p| pose.to_world(p))));
        let mut made = (Turned::default(), Turned::default());
        let mut hits = 0;
        for i in 0..400u32 {
            let at = |k: u32| (i.wrapping_mul(k) % 997) as f32 / 997.0 * 300.0 - 150.0;
            let sweep = Sweep {
                start: Vec3::new(at(331), at(577), 160.0),
                end: Vec3::new(at(113), at(709), -120.0),
                ..box_from(0.0)
            };
            let want = built.trace_model(0, sweep.start, sweep.end, sweep.mins, sweep.maxs, SOLID);
            let a = solid.trace_placed(0, &pose, &sweep, &mut made.0);
            let b = hollow.trace_placed(0, &pose, &sweep, &mut made.1);
            hits += u32::from(want.hit());
            for got in [a, b] {
                let off = (got.fraction - want.fraction).abs() * 300.0;
                assert!(off < 0.15, "{i}: {got:?} is not {want:?}");
            }
        }
        assert!(hits > 100, "{hits}");
    }
}
