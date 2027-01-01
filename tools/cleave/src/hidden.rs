// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Removing the surfaces nobody can see.
//!
//! Levels are built out of shapes pushed into one another. A room is six slabs
//! that cross at the corners; a pillar is sunk into the floor. Every buried
//! face is something to draw and to light, hidden inside solid rock, and the
//! light it is given is black, which then shows at its edges.
//!
//! Each face is cut against every closed convex shape that could bury it, and
//! only what comes out the other side is kept. Two faces in one plane are the
//! subtle part:
//!
//! * **Facing the same way**, two shapes flush side by side: the earlier of
//!   them keeps the shared area and the other drops it, so one surface is left
//!   and not two fighting over the same pixels.
//! * **Facing each other**, two shapes back to back: both drop it. It is a
//!   seam inside the rock.

use crate::shape::Shape;
use kerosene_math::{Aabb, ON_EPSILON, Plane, Vec3, Winding};
use rayon::prelude::*;
use std::collections::HashMap;

/// Cut every shape's faces, filling in their fragments. Returns how many were
/// hidden whole.
pub fn remove(shapes: &mut [Shape]) -> usize {
    let cutters: Vec<Cutter> = shapes
        .iter()
        .enumerate()
        .filter(|(_, s)| s.closed && s.convex && strength(s.contents) > 0)
        .map(|(index, s)| Cutter {
            index,
            slot: s.slot,
            strength: strength(s.contents),
            bounds: s.bounds,
            planes: s.planes().into_iter().map(|(p, _)| p).collect(),
        })
        .collect();
    let grid = Grid::new(cutters.iter().map(|c| c.bounds));

    shapes
        .par_iter_mut()
        .enumerate()
        .map(|(index, shape)| {
            let strength = strength(shape.contents);
            let near: Vec<&Cutter> = grid
                .near(&shape.bounds)
                .into_iter()
                .map(|i| &cutters[i as usize])
                // Only within one entity: a door has to leave a wall behind
                // it when it opens. And only by something at least as solid:
                // a pool of water does not bury its own floor.
                .filter(|c| c.index != index && c.slot == shape.slot && c.strength >= strength)
                .collect();
            let mut hidden = 0;
            for piece in &mut shape.pieces {
                let bounds = piece.winding.bounds();
                let mut fragments = vec![piece.winding.clone()];
                for cutter in &near {
                    if fragments.is_empty() {
                        break;
                    }
                    if !cutter.bounds.expanded(ON_EPSILON).intersects(&bounds) {
                        continue;
                    }
                    let keeps_tie = index < cutter.index;
                    fragments = fragments
                        .into_iter()
                        .flat_map(|f| cutter.subtract_from(f, &piece.plane, keeps_tie))
                        .collect();
                }
                hidden += usize::from(fragments.is_empty() && shape.looks[piece.look].drawn);
                piece.fragments = fragments;
            }
            hidden
        })
        .sum()
}

/// How thoroughly something buries what is inside it. Triggers and clips
/// bury nothing.
fn strength(contents: u32) -> u8 {
    use kerosene_world::contents as c;
    if contents & c::SOLID != 0 {
        4
    } else if contents & c::WINDOW != 0 {
        3
    } else if contents & c::GRATE != 0 {
        2
    } else if contents & (c::WATER | c::SLIME) != 0 {
        1
    } else {
        0
    }
}

/// A shape that buries things.
struct Cutter {
    index: usize,
    slot: usize,
    strength: u8,
    bounds: Aabb,
    planes: Vec<Plane>,
}

impl Cutter {
    /// The parts of a face that lie outside this shape: peel off what is in
    /// front of each of its planes, and what remains at the end is inside.
    fn subtract_from(&self, face: Winding, plane: &Plane, keeps_tie: bool) -> Vec<Winding> {
        let whole = face.clone();
        let mut outside = Vec::new();
        let mut rest = face;
        let (mut flush, mut facing) = (false, false);
        for side in &self.planes {
            // A face cannot be cut by the plane it lies in.
            let along = side.normal.dot(plane.normal);
            if along.abs() > 0.999
                && rest
                    .points
                    .iter()
                    .all(|p| side.distance_to(*p).abs() <= ON_EPSILON)
            {
                flush |= along > 0.0;
                facing |= along < 0.0;
                continue;
            }
            let (front, back) = rest.split(side, ON_EPSILON);
            if let Some(f) = front
                && !f.is_tiny()
            {
                outside.push(f);
            }
            match back {
                Some(b) => rest = b,
                // None of it is inside, so none of it was cut: give back the
                // face as it came, not in the pieces it was tested in.
                None => return vec![whole],
            }
        }
        if rest.is_tiny() {
            return vec![whole];
        }
        if flush && !facing && keeps_tie {
            outside.push(rest);
        }
        outside
    }
}

/// Boxes by where they are, so that looking for neighbours is not looking at
/// everything.
pub struct Grid {
    bounds: Vec<Aabb>,
    cells: HashMap<[i32; 3], Vec<u32>>,
    /// Those so large that they are everyone's neighbour.
    large: Vec<u32>,
}

const CELL: f32 = 256.0;
const LARGE: i64 = 2048;

fn span(b: &Aabb) -> ([i32; 3], [i32; 3], i64) {
    let cell = |v: Vec3| (v / CELL).floor().to_array().map(|v| v as i32);
    let (lo, hi) = (
        cell(b.min - Vec3::splat(ON_EPSILON)),
        cell(b.max + Vec3::splat(ON_EPSILON)),
    );
    let count = (0..3)
        .map(|i| i64::from(hi[i]) - i64::from(lo[i]) + 1)
        .product();
    (lo, hi, count)
}

fn cells(lo: [i32; 3], hi: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    (lo[0]..=hi[0]).flat_map(move |x| {
        (lo[1]..=hi[1]).flat_map(move |y| (lo[2]..=hi[2]).map(move |z| [x, y, z]))
    })
}

impl Grid {
    pub fn new(boxes: impl Iterator<Item = Aabb>) -> Grid {
        let mut grid = Grid {
            bounds: boxes.collect(),
            cells: HashMap::new(),
            large: Vec::new(),
        };
        for (i, b) in grid.bounds.iter().enumerate() {
            let (lo, hi, count) = span(b);
            if count > LARGE {
                grid.large.push(i as u32);
                continue;
            }
            for cell in cells(lo, hi) {
                grid.cells.entry(cell).or_default().push(i as u32);
            }
        }
        grid
    }

    /// Every box that touches this one, in order.
    pub fn near(&self, b: &Aabb) -> Vec<u32> {
        let (lo, hi, count) = span(b);
        let mut out = if count > LARGE {
            (0..self.bounds.len() as u32).collect()
        } else {
            let mut out = self.large.clone();
            for cell in cells(lo, hi) {
                out.extend(self.cells.get(&cell).into_iter().flatten());
            }
            out.sort_unstable();
            out.dedup();
            out
        };
        let b = b.expanded(ON_EPSILON);
        out.retain(|&i| self.bounds[i as usize].intersects(&b));
        out
    }
}
