// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The surfaces that are drawn, from the pieces that are left.
//!
//! * Large ones are cut along one grid over the whole world, so that no single
//!   surface is in sight of half the level.
//! * Corners that should meet are made to, exactly. Where one surface's corner
//!   falls partway along another's edge, that edge gets a corner there too:
//!   two edges that only nearly agree leave pinholes of sky between them.
//! * Each corner gets the normal the curve it is on has there.

use super::shape::Shape;
use kerosene_math::{Plane, Vec3, Winding};
use rayon::prelude::*;
use std::collections::HashMap;

/// Surfaces are cut along multiples of this.
pub const TILE: f32 = 1024.0;

/// Corners closer than this are one corner. Well under what shows, and well
/// over what a chain of cuts leaves behind.
const WELD: f32 = 0.05;

/// A drawn surface: flat, convex, and clockwise from the front.
#[derive(Clone, Debug)]
pub struct Fragment {
    /// Into the shapes.
    pub shape: u32,
    /// Into that shape's pieces.
    pub piece: u32,
    pub points: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// Which corner each point is, the same for every surface that meets
    /// there.
    pub corners: Vec<u32>,
    /// The clusters it faces.
    pub cells: Vec<u16>,
}

/// Cut what is left of every drawn piece into fragments.
pub fn collect(shapes: &[Shape]) -> Vec<Fragment> {
    shapes
        .par_iter()
        .enumerate()
        .flat_map_iter(|(s, shape)| {
            shape.pieces.iter().enumerate().flat_map(move |(p, piece)| {
                let drawn = shape.looks[piece.look].drawn;
                piece
                    .fragments
                    .iter()
                    .filter(move |_| drawn)
                    // Something that moves is one thing wherever it goes.
                    .flat_map(move |f| match shape.slot {
                        0 => tiles(f),
                        _ => vec![f.clone()],
                    })
                    .map(move |w| Fragment {
                        shape: s as u32,
                        piece: p as u32,
                        normals: match &piece.normals {
                            None => vec![piece.plane.normal; w.points.len()],
                            Some(normals) => w
                                .points
                                .iter()
                                .map(|&at| {
                                    blend(&piece.winding.points, normals, at)
                                        .normalize_or(piece.plane.normal)
                                })
                                .collect(),
                        },
                        points: w.points,
                        corners: Vec::new(),
                        cells: Vec::new(),
                    })
            })
        })
        .collect()
}

/// A winding cut along the grid.
fn tiles(w: &Winding) -> Vec<Winding> {
    let mut out = vec![w.clone()];
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        let bounds = w.bounds();
        let (lo, hi) = (axis.dot(bounds.min), axis.dot(bounds.max));
        let mut line = (lo / TILE).floor() * TILE + TILE;
        while line < hi {
            let plane = Plane::new(axis, line);
            out = out
                .into_iter()
                .flat_map(|w| {
                    let (front, back) = w.split(&plane, 0.5);
                    [front, back].into_iter().flatten()
                })
                .filter(|w| !w.is_tiny())
                .collect();
            line += TILE;
        }
    }
    out
}

/// The value at a point of a convex polygon, from the values at its corners:
/// mean value coordinates, which are smooth inside and linear along each edge,
/// so that two neighbours cut differently still agree where they meet.
fn blend(points: &[Vec3], values: &[Vec3], at: Vec3) -> Vec3 {
    let n = points.len();
    let to: Vec<(Vec3, f32)> = points.iter().map(|p| (*p - at, p.distance(at))).collect();
    if let Some(i) = to.iter().position(|(_, d)| *d < 1e-3) {
        return values[i];
    }
    // Half the angle each edge takes up as seen from the point, as a tangent.
    let mut half = vec![0.0f32; n];
    for i in 0..n {
        let ((a, da), (b, db)) = (to[i], to[(i + 1) % n]);
        let along = a.dot(b);
        let product = da * db;
        if product + along < 1e-4 * product {
            // On the edge itself.
            let t = da / (da + db);
            return values[i].lerp(values[(i + 1) % n], t);
        }
        half[i] = a.cross(b).length() / (product + along);
    }
    let mut total = Vec3::ZERO;
    let mut weights = 0.0;
    for i in 0..n {
        let w = (half[(i + n - 1) % n] + half[i]) / to[i].1;
        total += values[i] * w;
        weights += w;
    }
    total / weights.max(1e-9)
}

/// Make the fragments of one model meet: merge corners that are as good as
/// the same, and give an edge a corner wherever another surface has one.
pub fn join(fragments: &mut Vec<Fragment>) {
    let mut welder = Welder::default();
    for f in fragments.iter_mut() {
        f.corners = f.points.iter().map(|p| welder.add(*p)).collect();
        f.points = f
            .corners
            .iter()
            .map(|&i| welder.points[i as usize])
            .collect();
        drop_repeats(f);
    }
    fragments.retain(|f| f.points.len() >= 3);

    let mut near: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
    for (i, p) in welder.points.iter().enumerate() {
        near.entry(cell(*p)).or_default().push(i as u32);
    }
    fragments.par_iter_mut().for_each(|f| {
        let n = f.points.len();
        let mut out = Fragment {
            points: Vec::with_capacity(n),
            normals: Vec::with_capacity(n),
            corners: Vec::with_capacity(n),
            cells: std::mem::take(&mut f.cells),
            ..*f
        };
        for i in 0..n {
            let j = (i + 1) % n;
            let (a, b) = (f.points[i], f.points[j]);
            out.points.push(a);
            out.normals.push(f.normals[i]);
            out.corners.push(f.corners[i]);
            for (t, corner) in along(a, b, &welder.points, &near) {
                if f.corners.contains(&corner) {
                    continue;
                }
                out.points.push(welder.points[corner as usize]);
                out.normals.push(
                    f.normals[i]
                        .lerp(f.normals[j], t)
                        .normalize_or(f.normals[i]),
                );
                out.corners.push(corner);
            }
        }
        *f = out;
    });
}

fn drop_repeats(f: &mut Fragment) {
    let mut i = 0;
    while i < f.corners.len() && f.corners.len() > 1 {
        if f.corners[i] == f.corners[(i + 1) % f.corners.len()] {
            f.corners.remove(i);
            f.points.remove(i);
            f.normals.remove(i);
        } else {
            i += 1;
        }
    }
}

/// The corners that lie on an edge, and how far along, in order.
fn along(a: Vec3, b: Vec3, points: &[Vec3], near: &HashMap<[i32; 3], Vec<u32>>) -> Vec<(f32, u32)> {
    let edge = b - a;
    let length = edge.length();
    if length < WELD * 4.0 {
        return Vec::new();
    }
    let way = edge / length;
    let steps = (length / (NEAR * 0.5)).ceil() as usize;
    let mut cells: Vec<[i32; 3]> = Vec::new();
    for i in 0..=steps {
        let c = cell(a + edge * (i as f32 / steps as f32));
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    cells.push([c[0] + dx, c[1] + dy, c[2] + dz]);
                }
            }
        }
    }
    cells.sort_unstable();
    cells.dedup();
    let mut out: Vec<(f32, u32)> = cells
        .iter()
        .filter_map(|c| near.get(c))
        .flatten()
        .filter_map(|&i| {
            let d = points[i as usize] - a;
            let t = d.dot(way);
            let off = d - way * t;
            (t > WELD && t < length - WELD && off.length_squared() < WELD * WELD)
                .then_some((t / length, i))
        })
        .collect();
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out.dedup_by_key(|(_, i)| *i);
    out
}

const NEAR: f32 = 32.0;

fn cell(p: Vec3) -> [i32; 3] {
    (p / NEAR).floor().to_array().map(|v| v as i32)
}

/// Merges points that are as good as the same.
#[derive(Default)]
struct Welder {
    points: Vec<Vec3>,
    cells: HashMap<[i32; 3], Vec<u32>>,
}

impl Welder {
    fn add(&mut self, p: Vec3) -> u32 {
        // Levels are built on whole numbers. Settling on them first makes
        // most of these exact rather than close.
        let p = Vec3::from_array(p.to_array().map(|v| {
            let r = v.round();
            if (v - r).abs() < 0.01 { r } else { v }
        }));
        let lo = (p - Vec3::splat(WELD)).floor();
        let hi = (p + Vec3::splat(WELD)).floor();
        // Cells are a unit across, so nearly always there is one to look in.
        let (lo, hi) = (lo.as_ivec3(), hi.as_ivec3());
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    for &i in self.cells.get(&[x, y, z]).into_iter().flatten() {
                        if self.points[i as usize].distance_squared(p) < WELD * WELD {
                            return i;
                        }
                    }
                }
            }
        }
        let i = self.points.len() as u32;
        self.points.push(p);
        let home = p.floor().as_ivec3();
        self.cells
            .entry([home.x, home.y, home.z])
            .or_default()
            .push(i);
        i
    }
}

/// Triangles over a fragment, counter-clockwise from the front.
///
/// Corners that only mark where a neighbour meets an edge lie in a straight
/// line, and a fan from one of them makes triangles with no area and leaves
/// the seam open again. So: cut off the best-shaped corner that leaves every
/// other on its own side, until three are left.
pub fn triangles(points: &[Vec3], normal: Vec3) -> Vec<[u32; 3]> {
    let mut left: Vec<usize> = (0..points.len()).collect();
    let mut out = Vec::with_capacity(points.len().saturating_sub(2));
    while left.len() > 3 {
        let n = left.len();
        let best = (0..n)
            .filter_map(|i| {
                let (ia, ib, ic) = (left[(i + n - 1) % n], left[i], left[(i + 1) % n]);
                let (a, b, c) = (points[ia], points[ib], points[ic]);
                let across = c - a;
                let length = across.length();
                // How far the corner sticks out past the line that would cut
                // it off.
                let height = across.cross(b - a).dot(normal) / length.max(1e-6);
                let clear = left
                    .iter()
                    .filter(|&&j| j != ia && j != ib && j != ic)
                    .all(|&j| {
                        -across.cross(points[j] - a).dot(normal) / length.max(1e-6) > WELD * 0.2
                    });
                let longest = length.max(a.distance(b)).max(b.distance(c));
                (height > WELD * 0.2 && clear).then_some((height / longest, i))
            })
            .max_by(|x, y| x.0.total_cmp(&y.0).then(y.1.cmp(&x.1)));
        // None left that is any good: fan over what there is, which at worst
        // is some slivers.
        let i = best.map_or(1, |(_, i)| i);
        let (a, b, c) = (left[(i + n - 1) % n], left[i], left[(i + 1) % n]);
        out.push([a as u32, c as u32, b as u32]);
        left.remove(i);
    }
    if let [a, b, c] = left[..] {
        out.push([a as u32, c as u32, b as u32]);
    }
    out.retain(|t| {
        let [a, b, c] = t.map(|i| points[i as usize]);
        (b - a).cross(c - a).length_squared() > 1e-8
    });
    out
}
