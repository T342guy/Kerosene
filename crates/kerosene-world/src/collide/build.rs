// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Putting solids in: what the compiler, and a test, makes a world out of.

use super::{BEVEL, Collision, Hull, HullPlane, Triangle, bevels, triangle_flags};
use kerosene_math::{Aabb, Plane, Vec3};
use std::collections::HashMap;

/// How far an edge can bend outwards and still be a seam: about a degree.
const SEAM_BEND: f32 = 0.02;

impl Collision {
    /// Add a closed convex solid, given its faces with their materials, its
    /// corners, and its edges. Returns its index.
    pub fn add_hull(
        &mut self,
        faces: &[(Plane, u32)],
        points: &[Vec3],
        edges: &[(Vec3, Vec3)],
        contents: u32,
        section: u32,
    ) -> u32 {
        let bounds = Aabb::from_points(points);
        let first_plane = self.planes.len() as u32;
        let planes: Vec<Plane> = faces.iter().map(|(p, _)| *p).collect();
        self.planes
            .extend(faces.iter().map(|(p, material)| HullPlane {
                normal: p.normal.to_array(),
                dist: p.dist,
                material: *material,
            }));
        for bevel in bevels(&planes, points, edges) {
            // It sounds and sparks like the face it is closest to being.
            let like = faces.iter().max_by(|(a, _), (b, _)| {
                let near = |p: &Plane| p.normal.dot(bevel.normal);
                near(a).total_cmp(&near(b))
            });
            self.planes.push(HullPlane {
                normal: bevel.normal.to_array(),
                dist: bevel.dist,
                material: like.map_or(0, |(_, m)| *m) | BEVEL,
            });
        }
        self.hulls.push(Hull {
            mins: bounds.min.to_array(),
            first_plane,
            maxs: bounds.max.to_array(),
            plane_count: self.planes.len() as u32 - first_plane,
            contents,
            section,
        });
        self.hulls.len() as u32 - 1
    }

    /// Add a box.
    pub fn add_box(&mut self, bounds: Aabb, material: u32, contents: u32) -> u32 {
        let (lo, hi) = (bounds.min, bounds.max);
        let faces: Vec<(Plane, u32)> = [Vec3::X, Vec3::Y, Vec3::Z]
            .into_iter()
            .flat_map(|n| [Plane::new(n, n.dot(hi)), Plane::new(-n, -n.dot(lo))])
            .map(|p| (p, material))
            .collect();
        // Every edge of a box runs along a side of a box, so there are no
        // bevels to find.
        self.add_hull(&faces, &bounds.corners(), &[], contents, 0)
    }

    /// Add a mesh that is not convex, or not closed: triangles, each with its
    /// material, counter-clockwise from the front. Returns their indices.
    pub fn add_mesh(
        &mut self,
        points: &[Vec3],
        triangles: &[([u32; 3], u32)],
        contents: u32,
        section: u32,
    ) -> std::ops::Range<u32> {
        let first = self.triangles.len() as u32;
        let base = self.points.len() as u32;
        let mesh = self.triangles.last().map_or(0, |t| t.mesh + 1);
        self.points.extend(points.iter().map(|p| p.to_array()));

        // Corners in the same place are the same corner, whether or not the
        // mesh says so.
        let mut places: HashMap<[i32; 3], u32> = HashMap::new();
        let welded: Vec<u32> = points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let key = (*p * 32.0).round().to_array().map(|v| v as i32);
                *places.entry(key).or_insert(i as u32)
            })
            .collect();
        let normal = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| points[i as usize]);
            (b - a).cross(c - a).normalize_or_zero()
        };

        // Each edge by the way round it is walked: a neighbour walks it the
        // other way.
        let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (i, (t, _)) in triangles.iter().enumerate() {
            for e in 0..3 {
                let (a, b) = (welded[t[e] as usize], welded[t[(e + 1) % 3] as usize]);
                edges.entry((a, b)).or_default().push(i);
            }
        }
        let closed = edges.iter().all(|((a, b), one)| {
            edges
                .get(&(*b, *a))
                .is_some_and(|two| two.len() == one.len())
        });

        for (t, material) in triangles {
            let n = normal(t);
            let mut flags = if closed { 0 } else { triangle_flags::OPEN };
            for e in 0..3 {
                let at = points[t[e] as usize];
                let (a, b) = (welded[t[e] as usize], welded[t[(e + 1) % 3] as usize]);
                let Some([other]) = edges.get(&(b, a)).map(Vec::as_slice) else {
                    continue;
                };
                // The neighbour's far corner, and whether it is below this
                // triangle's plane.
                let far = triangles[*other]
                    .0
                    .map(|i| points[i as usize] - at)
                    .into_iter()
                    .max_by(|p, q| n.dot(*p).abs().total_cmp(&n.dot(*q).abs()))
                    .unwrap_or_default();
                if n.dot(far) >= -SEAM_BEND * far.length() {
                    flags |= 1 << e;
                }
            }
            self.triangles.push(Triangle {
                points: t.map(|i| base + i),
                normal: n.to_array(),
                contents,
                material: *material as u16,
                section: section as u16,
                mesh,
                flags,
            });
        }
        first..self.triangles.len() as u32
    }
}
