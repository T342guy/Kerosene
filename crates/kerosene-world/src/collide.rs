// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What can be bumped into, and sweeping a box or a ray through it.
//!
//! Every "did it hit anything" question funnels through here: the player's
//! movement, bullets, line of sight, and the shadow rays the lighting compile
//! fires at every luxel.
//!
//! Solid things come in two kinds, and the compiler picks for each mesh:
//!
//! * A **hull** is a closed convex shape kept as the planes around it. A box
//!   is six dot products however it is textured, and there is an inside to be
//!   in. Anything convex is one.
//! * **Triangles** are everything else: arches, pipes, rocks, a sheet with no
//!   back. Each knows which of its edges are seams in a smooth or hollow
//!   surface rather than corners, because a box sliding over a floor must not
//!   trip on the line between two triangles of it.
//!
//! Both hang in one tree of bounding boxes per model, so a sweep across a
//! whole level tests the few things along its way. Nothing is ever cut to fit
//! the tree, and nothing has to be sealed for it to work.
//!
//! A sweep stops [`DIST_EPSILON`] short of what it hits. Ending exactly on a
//! surface would leave the next sweep to start inside it.

mod build;
mod turned;

pub use turned::Turned;

use crate::flags::contents as content_flags;
use bytemuck::{Pod, Zeroable};
use kerosene_math::{Aabb, DIST_EPSILON, Plane, Pose, Vec3, Winding};

/// A closed convex solid.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Hull {
    pub mins: [f32; 3],
    /// Into [`Collision::planes`].
    pub first_plane: u32,
    pub maxs: [f32; 3],
    pub plane_count: u32,
    /// What it is made of: [`crate::contents`].
    pub contents: u32,
    /// The streamed section it is in.
    pub section: u32,
}

/// One plane around a hull, facing out.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct HullPlane {
    pub normal: [f32; 3],
    pub dist: f32,
    /// The material of the face it is of, with [`BEVEL`] set for a plane that
    /// is no face: one the compiler added so that a box meets the hull's
    /// edges and corners where they are, and not where its faces would cross
    /// if they went on.
    pub material: u32,
}

/// See [`HullPlane::material`].
pub const BEVEL: u32 = 1 << 31;

/// One solid triangle, counter-clockwise from its front.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Triangle {
    /// Into [`Collision::points`].
    pub points: [u32; 3],
    pub normal: [f32; 3],
    pub contents: u32,
    pub material: u16,
    pub section: u16,
    /// Which mesh it is of. Being inside is a question about a whole one.
    pub mesh: u32,
    /// [`triangle_flags`].
    pub flags: u32,
}

/// What [`Triangle::flags`] means.
pub mod triangle_flags {
    /// Bit `1 << i`: the edge from corner `i` to the next is a seam, with
    /// more of the same surface beyond it, flat or rising. Nothing can catch
    /// on it.
    pub const SEAMS: u32 = 0b111;
    /// Of a mesh that is not closed. It has two sides and no inside.
    pub const OPEN: u32 = 1 << 3;
}

/// A node of a model's tree of boxes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Node {
    pub mins: [f32; 3],
    /// A leaf's first entry in [`Collision::items`], or the second of two
    /// children. The first child is always the next node.
    pub first: u32,
    pub maxs: [f32; 3],
    /// How many items a leaf has. 0 for a node with children.
    pub count: u32,
}

/// Set on an item that is a triangle.
const TRIANGLE: u32 = 1 << 31;
/// A model with nothing solid in it.
pub const NO_TREE: u32 = u32::MAX;
/// As deep as a tree goes: the builder stops splitting here.
const MAX_DEPTH: usize = 48;
/// A sweep's own way of asking for everything.
const TINY: f32 = 1e-9;

/// Everything solid in a world.
#[derive(Clone, Debug, Default)]
pub struct Collision {
    pub hulls: Vec<Hull>,
    pub planes: Vec<HullPlane>,
    pub points: Vec<[f32; 3]>,
    pub triangles: Vec<Triangle>,
    /// The trees of every model, one after another.
    pub nodes: Vec<Node>,
    /// What the leaves hold: a hull, or with the top bit a triangle.
    pub items: Vec<u32>,
}

/// What a trace found.
#[derive(Clone, Copy, Debug)]
pub struct Trace {
    /// How far along the path the trace got, in `[0, 1]`. `1.0` means it
    /// reached the end without hitting anything.
    pub fraction: f32,
    /// Where it stopped.
    pub endpos: Vec3,
    /// The surface it stopped against, if any.
    pub plane: Option<Plane>,
    /// Contents of whatever it hit.
    pub contents: u32,
    /// Surface flags of the face it hit, when known.
    pub surface_flags: u32,
    /// The material of the face it hit, in [`World::materials`], when known.
    /// This is what ties a trace back to a material's `$surfaceprop`.
    ///
    /// [`World::materials`]: crate::World::materials
    pub material: Option<u32>,
    /// The trace began inside something solid.
    pub start_solid: bool,
    /// The entire path was inside one solid.
    pub all_solid: bool,
    /// Index of the model hit; 0 is the world.
    pub model: usize,
}

impl Trace {
    /// A trace that reached its destination.
    pub fn miss(end: Vec3) -> Trace {
        Trace {
            fraction: 1.0,
            endpos: end,
            plane: None,
            contents: 0,
            surface_flags: 0,
            material: None,
            start_solid: false,
            all_solid: false,
            model: 0,
        }
    }

    pub fn hit(&self) -> bool {
        self.fraction < 1.0 || self.start_solid
    }
}

/// A box swept from `start` to `end`, stopping on anything whose contents
/// meet `mask`. `mins` and `maxs` are relative to the swept point.
#[derive(Clone, Copy, Debug)]
pub struct Sweep {
    pub start: Vec3,
    pub end: Vec3,
    pub mins: Vec3,
    pub maxs: Vec3,
    pub mask: u32,
}

impl Collision {
    /// Sweep through the tree at `root`. Surface flags are the caller's to
    /// fill in: they are the material's.
    pub fn trace(&self, root: u32, sweep: &Sweep) -> Trace {
        let mut work = Work::new(self, sweep);
        work.run(root);
        let mut trace = work.trace;
        if trace.fraction < 1.0 {
            trace.endpos = sweep.start + (sweep.end - sweep.start) * trace.fraction;
        }
        trace
    }

    /// The first triangle along a line, seen from its front, and how far
    /// along it is.
    pub fn first_triangle(&self, root: u32, start: Vec3, end: Vec3) -> Option<(u32, f32)> {
        let sweep = Sweep {
            start,
            end,
            mins: Vec3::ZERO,
            maxs: Vec3::ZERO,
            mask: u32::MAX,
        };
        let mut work = Work::new(self, &sweep);
        work.run(root);
        Some((work.triangle?, work.trace.fraction))
    }

    /// Contents at a point: every solid it is inside, together.
    pub fn contents_at(&self, root: u32, p: Vec3) -> u32 {
        let mut out = 0;
        // Meshes the point might be in, and how many of their faces lie above
        // it, those facing up less those facing down.
        let mut above: Vec<(u32, u32, i32)> = Vec::new();
        self.visit_column(root, p, |item| {
            if item & TRIANGLE == 0 {
                let hull = &self.hulls[item as usize];
                if out & hull.contents != hull.contents && self.hull_contains(hull, p) {
                    out |= hull.contents;
                }
                return;
            }
            let t = &self.triangles[(item & !TRIANGLE) as usize];
            if t.flags & triangle_flags::OPEN != 0 {
                return;
            }
            let (a, b, c) = self.corners(t);
            if let Some(facing) = crosses_above(p, a, b, c) {
                match above.iter_mut().find(|(mesh, ..)| *mesh == t.mesh) {
                    Some((.., n)) => *n += facing,
                    None => above.push((t.mesh, t.contents, facing)),
                }
            }
        });
        for (_, contents, n) in above {
            if n != 0 {
                out |= contents;
            }
        }
        out
    }

    fn hull_contains(&self, hull: &Hull, p: Vec3) -> bool {
        self.hull_planes(hull)
            .iter()
            .all(|plane| Vec3::from_array(plane.normal).dot(p) - plane.dist <= 0.0)
    }

    /// The planes around a hull.
    pub fn hull_planes(&self, hull: &Hull) -> &[HullPlane] {
        let first = hull.first_plane as usize;
        self.planes
            .get(first..first + hull.plane_count as usize)
            .unwrap_or_default()
    }

    /// The hulls and the triangles in the tree at `root`.
    pub fn solids(&self, root: u32) -> (Vec<u32>, Vec<u32>) {
        let (mut hulls, mut triangles) = (Vec::new(), Vec::new());
        let mut stack = vec![root];
        while let Some(index) = stack.pop() {
            let Some(node) = self.nodes.get(index as usize) else {
                continue;
            };
            if node.count == 0 {
                stack.extend([node.first, index + 1]);
                continue;
            }
            let first = node.first as usize;
            for item in &self.items[first..first + node.count as usize] {
                match item & TRIANGLE {
                    0 => hulls.push(*item),
                    _ => triangles.push(item & !TRIANGLE),
                }
            }
        }
        // As they were added, and not as they happen to hang.
        hulls.sort_unstable();
        triangles.sort_unstable();
        (hulls, triangles)
    }

    /// Where a hull's corners are, worked back out of its planes.
    pub fn hull_corners(&self, hull: &Hull) -> Vec<Vec3> {
        let faces: Vec<Plane> = self
            .hull_planes(hull)
            .iter()
            .filter(|p| p.material & BEVEL == 0)
            .map(|p| Plane::new(Vec3::from_array(p.normal), p.dist))
            .collect();
        let mut out: Vec<Vec3> = Vec::new();
        for face in Winding::faces_of(&faces).iter().flatten() {
            for p in &face.points {
                if out.iter().all(|q| q.distance_squared(*p) > 0.01) {
                    out.push(*p);
                }
            }
        }
        out
    }

    /// A triangle's corners.
    pub fn corners(&self, t: &Triangle) -> (Vec3, Vec3, Vec3) {
        let [a, b, c] = t.points.map(|i| Vec3::from_array(self.points[i as usize]));
        (a, b, c)
    }

    /// Every item whose box a line straight up from `p` meets.
    fn visit_column(&self, root: u32, p: Vec3, mut visit: impl FnMut(u32)) {
        if root == NO_TREE {
            return;
        }
        let mut stack = [0u32; MAX_DEPTH + 2];
        stack[0] = root;
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth];
            let Some(node) = self.nodes.get(index as usize) else {
                continue;
            };
            if p.x < node.mins[0]
                || p.x > node.maxs[0]
                || p.y < node.mins[1]
                || p.y > node.maxs[1]
                || p.z > node.maxs[2]
            {
                continue;
            }
            if node.count > 0 {
                let first = node.first as usize;
                for &item in &self.items[first..first + node.count as usize] {
                    visit(item);
                }
            } else if depth + 2 <= stack.len() {
                stack[depth] = node.first;
                stack[depth + 1] = index + 1;
                depth += 2;
            }
        }
    }

    /// Hang a model's hulls and triangles in a tree, returning its root.
    pub fn build_tree(&mut self, hulls: &[u32], triangles: &[u32]) -> u32 {
        let mut entries: Vec<(Aabb, Vec3, u32)> = hulls
            .iter()
            .map(|&h| {
                let hull = &self.hulls[h as usize];
                let b = Aabb::new(Vec3::from_array(hull.mins), Vec3::from_array(hull.maxs));
                (b, b.center(), h)
            })
            .chain(triangles.iter().map(|&t| {
                let (a, b, c) = self.corners(&self.triangles[t as usize]);
                let b = Aabb::from_points(&[a, b, c]);
                (b, b.center(), t | TRIANGLE)
            }))
            .collect();
        if entries.is_empty() {
            return NO_TREE;
        }
        let root = self.nodes.len() as u32;
        self.split(&mut entries, 0);
        root
    }

    /// Cut a list in two where it costs a sweep least, and again.
    fn split(&mut self, entries: &mut [(Aabb, Vec3, u32)], depth: usize) {
        const BINS: usize = 12;
        const LEAF: usize = 2;
        let bounds = entries
            .iter()
            .fold(Aabb::EMPTY, |all, (b, ..)| all.union(b));
        let index = self.nodes.len();
        self.nodes.push(Node {
            mins: bounds.min.to_array(),
            first: self.items.len() as u32,
            maxs: bounds.max.to_array(),
            count: entries.len() as u32,
        });

        let centres = entries.iter().fold(Aabb::EMPTY, |mut all, (_, c, _)| {
            all.add_point(*c);
            all
        });
        let size = centres.size();
        let cut = (entries.len() > LEAF && depth < MAX_DEPTH)
            .then(|| {
                // Half the surface of a box is how likely a sweep is to meet
                // it, so the best cut is the one with the least surface times
                // things on each side.
                let half_area = |b: &Aabb| {
                    let s = b.size();
                    s.x * s.y + s.y * s.z + s.z * s.x
                };
                let mut best: Option<(f32, usize, usize)> = None;
                for axis in 0..3 {
                    if size[axis] < 1e-3 {
                        continue;
                    }
                    let mut bins = [(Aabb::EMPTY, 0usize); BINS];
                    for (b, c, _) in entries.iter() {
                        let bin = &mut bins[bin_of(*c, axis, &centres, BINS)];
                        bin.0 = bin.0.union(b);
                        bin.1 += 1;
                    }
                    let mut right = [(0.0f32, 0usize); BINS];
                    let (mut all, mut n) = (Aabb::EMPTY, 0);
                    for i in (1..BINS).rev() {
                        all = all.union(&bins[i].0);
                        n += bins[i].1;
                        right[i] = (half_area(&all), n);
                    }
                    let (mut all, mut n) = (Aabb::EMPTY, 0);
                    for i in 1..BINS {
                        all = all.union(&bins[i - 1].0);
                        n += bins[i - 1].1;
                        if n == 0 || right[i].1 == 0 {
                            continue;
                        }
                        let cost = half_area(&all) * n as f32 + right[i].0 * right[i].1 as f32;
                        if best.is_none_or(|(b, ..)| cost < b) {
                            best = Some((cost, axis, i));
                        }
                    }
                }
                let (cost, axis, at) = best?;
                // Not worth a cut when a leaf would do as well.
                (entries.len() > 8 || cost < half_area(&bounds) * (entries.len() as f32 - 1.0))
                    .then_some((axis, at))
            })
            .flatten();

        let mid = match cut {
            Some((axis, at)) => {
                // Stable, so the tree is the same on every machine.
                entries.sort_by_key(|(_, c, _)| bin_of(*c, axis, &centres, BINS) >= at);
                entries.partition_point(|(_, c, _)| bin_of(*c, axis, &centres, BINS) < at)
            }
            // Many things in one place: halve them, whatever they are.
            None if entries.len() > 8 && depth < MAX_DEPTH => entries.len() / 2,
            None => {
                self.items.extend(entries.iter().map(|(.., item)| *item));
                return;
            }
        };
        let (left, right) = entries.split_at_mut(mid);
        self.split(left, depth + 1);
        let second = self.nodes.len() as u32;
        self.split(right, depth + 1);
        self.nodes[index].first = second;
        self.nodes[index].count = 0;
    }

    /// Check that every index points at something real. Runs at load, so that
    /// a damaged file is an error there and not a crash in a trace.
    pub fn validate(&self) -> Result<(), String> {
        for (i, h) in self.hulls.iter().enumerate() {
            if h.first_plane as usize + h.plane_count as usize > self.planes.len() {
                return Err(format!("hull {i}'s planes run past the end"));
            }
        }
        for (i, t) in self.triangles.iter().enumerate() {
            if t.points.iter().any(|&p| p as usize >= self.points.len()) {
                return Err(format!("solid triangle {i} has a corner that is not there"));
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            let fine = match n.count {
                // Children always follow their parent, so a walk down ends.
                0 => n.first as usize > i && (n.first as usize) < self.nodes.len(),
                count => n.first as usize + count as usize <= self.items.len(),
            };
            if !fine {
                return Err(format!("collision node {i} points nowhere"));
            }
        }
        for (i, &item) in self.items.iter().enumerate() {
            let n = (item & !TRIANGLE) as usize;
            let of = if item & TRIANGLE != 0 {
                self.triangles.len()
            } else {
                self.hulls.len()
            };
            if n >= of {
                return Err(format!("collision item {i} is {n} of {of}"));
            }
        }
        Ok(())
    }
}

fn bin_of(c: Vec3, axis: usize, centres: &Aabb, bins: usize) -> usize {
    let size = centres.max[axis] - centres.min[axis];
    let t = (c[axis] - centres.min[axis]) / size.max(1e-6);
    ((t * bins as f32) as usize).min(bins - 1)
}

/// Whether a line up from `p` passes through a triangle above it, and from
/// which side: 1 through the back and out, -1 through the front and in.
fn crosses_above(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<i32> {
    let (ax, ay) = (f64::from(a.x - p.x), f64::from(a.y - p.y));
    let (bx, by) = (f64::from(b.x - p.x), f64::from(b.y - p.y));
    let (cx, cy) = (f64::from(c.x - p.x), f64::from(c.y - p.y));
    // Each edge keeps the half of itself that leaves `p` strictly to one
    // side, by the rule rasterisers use, so a point under the seam of two
    // triangles is under exactly one of them.
    let edge = |x0: f64, y0: f64, x1: f64, y1: f64| -> Option<bool> {
        let d = x0 * y1 - y0 * x1;
        if d != 0.0 {
            return Some(d > 0.0);
        }
        // On the line itself: the answer must be the other way about when the
        // edge is walked the other way.
        match y0.total_cmp(&y1).then(x0.total_cmp(&x1)) {
            std::cmp::Ordering::Less => Some(true),
            std::cmp::Ordering::Greater => Some(false),
            std::cmp::Ordering::Equal => None,
        }
    };
    let e0 = edge(ax, ay, bx, by)?;
    let e1 = edge(bx, by, cx, cy)?;
    let e2 = edge(cx, cy, ax, ay)?;
    if e0 != e1 || e1 != e2 {
        return None;
    }
    // The height of the triangle over `p`.
    let (w0, w1, w2) = (bx * cy - by * cx, cx * ay - cy * ax, ax * by - ay * bx);
    let total = w0 + w1 + w2;
    if total == 0.0 {
        return None;
    }
    let z = (w0 * f64::from(a.z) + w1 * f64::from(b.z) + w2 * f64::from(c.z)) / total;
    (z > f64::from(p.z)).then_some(if e0 { 1 } else { -1 })
}

struct Work<'a> {
    world: &'a Collision,
    start: Vec3,
    end: Vec3,
    delta: Vec3,
    mins: Vec3,
    maxs: Vec3,
    /// The middle of the box from the swept point, and half its size.
    middle: Vec3,
    half: Vec3,
    inverse: Vec3,
    is_point: bool,
    mask: u32,
    trace: Trace,
    /// The triangle that was hit, if it was one.
    triangle: Option<u32>,
}

impl<'a> Work<'a> {
    fn new(world: &'a Collision, sweep: &Sweep) -> Work<'a> {
        let delta = sweep.end - sweep.start;
        // A direction of nothing is a huge number rather than infinity: a
        // start exactly on a slab's face then multiplies to 0 and not NaN.
        let inverse = |d: f32| {
            if d.abs() > TINY {
                1.0 / d
            } else {
                1e30f32.copysign(d)
            }
        };
        Work {
            world,
            start: sweep.start,
            end: sweep.end,
            delta,
            mins: sweep.mins,
            maxs: sweep.maxs,
            middle: (sweep.mins + sweep.maxs) * 0.5,
            half: (sweep.maxs - sweep.mins) * 0.5,
            inverse: Vec3::new(inverse(delta.x), inverse(delta.y), inverse(delta.z)),
            is_point: sweep.mins == Vec3::ZERO && sweep.maxs == Vec3::ZERO,
            mask: sweep.mask,
            trace: Trace::miss(sweep.end),
            triangle: None,
        }
    }

    /// When the swept box first touches this one, if it does before the
    /// nearest hit so far.
    #[inline]
    fn reaches(&self, mins: &[f32; 3], maxs: &[f32; 3]) -> Option<f32> {
        // A little over: a hit is called this far short of the surface.
        let grow = self.half + Vec3::splat(DIST_EPSILON * 2.0);
        let from = self.start + self.middle;
        let a = (Vec3::from_array(*mins) - grow - from) * self.inverse;
        let b = (Vec3::from_array(*maxs) + grow - from) * self.inverse;
        let enter = a.min(b).max_element().max(0.0);
        let leave = a.max(b).min_element();
        (enter <= leave && enter < self.trace.fraction).then_some(enter)
    }

    fn run(&mut self, root: u32) {
        let nodes = &self.world.nodes;
        let Some(node) = nodes.get(root as usize) else {
            return;
        };
        let Some(enter) = self.reaches(&node.mins, &node.maxs) else {
            return;
        };
        let mut stack = [(0u32, 0.0f32); MAX_DEPTH + 2];
        stack[0] = (root, enter);
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let (index, enter) = stack[depth];
            if enter >= self.trace.fraction {
                continue;
            }
            let node = &nodes[index as usize];
            if node.count > 0 {
                let first = node.first as usize;
                for i in first..first + node.count as usize {
                    self.test(self.world.items[i]);
                }
                if self.trace.fraction == 0.0 && self.trace.all_solid {
                    return;
                }
                continue;
            }
            // The nearer last, to be taken first.
            let (one, two) = (index + 1, node.first);
            let (a, b) = (&nodes[one as usize], &nodes[two as usize]);
            let a = self.reaches(&a.mins, &a.maxs).map(|t| (one, t));
            let b = self.reaches(&b.mins, &b.maxs).map(|t| (two, t));
            let (near, far) = match (a, b) {
                (Some(a), Some(b)) if b.1 < a.1 => (Some(b), Some(a)),
                (None, b) => (b, None),
                pair => pair,
            };
            for next in [far, near].into_iter().flatten() {
                // Trees are built no deeper than this; one that is came from
                // a damaged file.
                if depth < stack.len() {
                    stack[depth] = next;
                    depth += 1;
                }
            }
        }
    }

    fn test(&mut self, item: u32) {
        if item & TRIANGLE != 0 {
            let t = &self.world.triangles[(item & !TRIANGLE) as usize];
            if t.contents & self.mask != 0 {
                let before = self.trace.fraction;
                if self.is_point {
                    self.ray_triangle(t);
                } else {
                    self.sweep_triangle(t);
                }
                if self.trace.fraction < before {
                    self.triangle = Some(item & !TRIANGLE);
                }
            }
            return;
        }
        let hull = &self.world.hulls[item as usize];
        if hull.contents & self.mask != 0 && self.reaches(&hull.mins, &hull.maxs).is_some() {
            self.sweep_hull(hull);
        }
    }

    /// Clip the sweep against one convex solid.
    ///
    /// Walks its planes tracking where the path *enters* (the latest crossing
    /// front to back) and where it *leaves* (the earliest back to front). If
    /// it enters before it leaves, it is inside, and the entry is the hit.
    /// A box is swept as a point by pushing each plane out by how far the box
    /// reaches towards it.
    fn sweep_hull(&mut self, hull: &Hull) {
        let mut enter = -1.0f32;
        let mut leave = 1.0f32;
        let mut hit: Option<&HullPlane> = None;
        let mut starts_out = false;
        let mut ends_out = false;

        for plane in self.world.hull_planes(hull) {
            let n = Vec3::from_array(plane.normal);
            let dist = if self.is_point {
                plane.dist
            } else {
                // The corner of the box that leads along the normal.
                let corner = Vec3::select(n.cmplt(Vec3::ZERO), self.maxs, self.mins);
                plane.dist - corner.dot(n)
            };
            let d1 = n.dot(self.start) - dist;
            let d2 = n.dot(self.end) - dist;
            ends_out |= d2 > 0.0;
            starts_out |= d1 > 0.0;

            // In front of this plane and getting no closer: it never enters.
            if d1 > 0.0 && (d2 >= DIST_EPSILON || d2 >= d1) {
                return;
            }
            if d1 <= 0.0 && d2 <= 0.0 {
                continue;
            }
            if d1 > d2 {
                let f = (d1 - DIST_EPSILON) / (d1 - d2);
                if f > enter {
                    enter = f;
                    hit = Some(plane);
                }
            } else {
                leave = leave.min((d1 + DIST_EPSILON) / (d1 - d2));
            }
        }

        if !starts_out {
            self.trace.start_solid = true;
            self.trace.contents |= hull.contents;
            if !ends_out {
                self.trace.all_solid = true;
                self.trace.fraction = 0.0;
            }
            return;
        }
        if enter < leave
            && enter > -1.0
            && enter < self.trace.fraction
            && let Some(plane) = hit
        {
            self.trace.fraction = enter.max(0.0);
            self.trace.plane = Some(Plane::new(Vec3::from_array(plane.normal), plane.dist));
            self.trace.contents = hull.contents;
            self.trace.material = Some(plane.material & !BEVEL);
        }
    }

    /// A triangle's front, turned to face the sweep when it has two.
    /// `None` when the sweep is not going into it.
    fn facing(&self, t: &Triangle) -> Option<(Vec3, f32)> {
        let n = Vec3::from_array(t.normal);
        if self.delta == Vec3::ZERO {
            // Going nowhere: the question is only whether it is touching.
            return Some((n, 0.0));
        }
        let into = self.delta.dot(n);
        if t.flags & triangle_flags::OPEN != 0 && into > 0.0 {
            return Some((-n, -into));
        }
        (into < 0.0 || t.flags & triangle_flags::OPEN != 0).then_some((n, into))
    }

    fn ray_triangle(&mut self, t: &Triangle) {
        let Some((n, into)) = self.facing(t) else {
            return;
        };
        if into > -TINY {
            return;
        }
        let (a, b, c) = self.world.corners(t);
        let gap = n.dot(self.start - a);
        // Behind it already, or short of it at the end.
        if gap < 0.0 || gap + into >= DIST_EPSILON {
            return;
        }
        let at = self.start + self.delta * (gap / -into);
        let front = Vec3::from_array(t.normal);
        let inside = [(a, b), (b, c), (c, a)].into_iter().all(|(p, q)| {
            // On an edge is in, a hair over: two triangles sharing one must
            // not leave a gap between them for a ray to find.
            let edge = q - p;
            front.dot(edge.cross(at - p)) >= -1e-3 * edge.length()
        });
        if !inside {
            return;
        }
        let f = ((gap - DIST_EPSILON) / -into).max(0.0);
        if f < self.trace.fraction {
            self.hit_triangle(t, f, n, n.dot(a));
        }
    }

    fn hit_triangle(&mut self, t: &Triangle, fraction: f32, normal: Vec3, dist: f32) {
        self.trace.fraction = fraction;
        self.trace.plane = Some(Plane::new(normal, dist));
        self.trace.contents = t.contents;
        self.trace.material = Some(u32::from(t.material));
    }

    /// Sweep the box against a triangle.
    ///
    /// Two convex things moving past each other touch at the moment the last
    /// direction that held them apart stops doing so, and for a box and a
    /// triangle there are thirteen to try: the triangle's own, the box's
    /// three, and each of its edges crossed with each of the triangle's. The
    /// one that gave way last is the normal of the contact.
    fn sweep_triangle(&mut self, t: &Triangle) {
        let Some((n, into)) = self.facing(t) else {
            return;
        };
        let (a, b, c) = self.world.corners(t);
        let from = self.start + self.middle;
        let (a, b, c) = (a - from, b - from, c - from);

        let mut enter = f32::NEG_INFINITY;
        let mut leave = f32::INFINITY;
        let mut normal = n;
        let mut apart = false;
        let mut axis = |l: Vec3, is_face: bool| -> bool {
            let (pa, pb, pc) = (l.dot(a), l.dot(b), l.dot(c));
            let reach = self.half.dot(l.abs());
            let low = pa.min(pb).min(pc) - reach;
            let high = pa.max(pb).max(pc) + reach;
            let speed = l.dot(self.delta);
            // Which side the box is on, how far off it begins and how far
            // off it ends; negative is overlapping.
            let (gap, gap_end, far, towards) = if low > 0.0 {
                (low, low - speed, high, 1.0)
            } else if high < 0.0 {
                (-high, speed - high, -low, -1.0)
            } else {
                // Overlapping from the start; only when it parts matters.
                if speed.abs() > TINY {
                    let out = if speed > 0.0 { high } else { -low };
                    leave = leave.min((out + DIST_EPSILON) / speed.abs());
                }
                return true;
            };
            apart = true;
            if gap_end >= DIST_EPSILON || gap_end >= gap {
                return false;
            }
            let speed = speed.abs();
            let f = (gap - DIST_EPSILON) / speed;
            if f > enter {
                enter = f;
                // Out of the triangle, towards the box.
                normal = if is_face { n } else { l * -towards };
            }
            leave = leave.min((far + DIST_EPSILON) / speed);
            true
        };

        if !axis(n, true) || !axis(Vec3::X, false) || !axis(Vec3::Y, false) || !axis(Vec3::Z, false)
        {
            return;
        }
        for edge in [b - a, c - b, a - c] {
            for side in [Vec3::X, Vec3::Y, Vec3::Z] {
                let l = side.cross(edge);
                // Parallel to a side of the box: that side's own has it.
                let length = l.length();
                if length > 1e-4 && !axis(l / length, false) {
                    return;
                }
            }
        }

        if !apart {
            // Touching it before it moves. Going on in is refused and coming
            // out is not, so something that has sunk a hair into a floor can
            // be walked out of it and never through it.
            self.trace.start_solid = true;
            self.trace.contents |= t.contents;
            if into < 0.0 && n.dot(a) <= 0.0 && self.trace.fraction > 0.0 {
                self.hit_triangle(t, 0.0, n, n.dot(a + from));
            }
            return;
        }
        if enter >= leave || enter >= self.trace.fraction {
            return;
        }
        if normal != n && self.is_seam(t, normal, a, b, c) {
            // There is more of the surface past this edge, so what was met is
            // the surface and not an edge of it.
            if into >= 0.0 {
                return;
            }
            normal = n;
        }
        // The plane through whichever corner the contact is nearest to.
        let touch = [a, b, c]
            .into_iter()
            .map(|p| normal.dot(p + from))
            .fold(f32::NEG_INFINITY, f32::max);
        self.hit_triangle(t, enter.max(0.0), normal, touch);
    }

    /// Whether the part of a triangle that faces along `normal` is all seam.
    fn is_seam(&self, t: &Triangle, normal: Vec3, a: Vec3, b: Vec3, c: Vec3) -> bool {
        let reach = [a, b, c].map(|p| normal.dot(p));
        let most = reach.into_iter().fold(f32::NEG_INFINITY, f32::max);
        let touching = reach.map(|r| r > most - 0.01);
        let seam = |edge: usize| t.flags & (1 << edge) != 0;
        match touching {
            [true, true, true] => true,
            [true, true, false] => seam(0),
            [false, true, true] => seam(1),
            [true, false, true] => seam(2),
            // A corner is as sharp as the sharper of the edges that meet
            // there.
            [true, false, false] => seam(0) && seam(2),
            [false, true, false] => seam(0) && seam(1),
            [false, false, _] => seam(1) && seam(2),
        }
    }
}

/// The planes a box needs to meet a convex hull's edges and corners exactly,
/// beyond the hull's own faces: each side of the box, and each edge of the
/// hull crossed with each edge of the box, where nothing of the hull sticks
/// out past it. `points` are the hull's corners and `edges` pairs of them.
pub fn bevels(faces: &[Plane], points: &[Vec3], edges: &[(Vec3, Vec3)]) -> Vec<Plane> {
    let mut out: Vec<Plane> = Vec::new();
    let mut add = |n: Vec3| {
        let n = n.normalize_or_zero();
        let Some(dist) = points.iter().map(|p| n.dot(*p)).reduce(f32::max) else {
            return;
        };
        let plane = Plane::new(kerosene_math::snap_normal(n), dist);
        let known = |p: &Plane| p.normal.dot(plane.normal) > 0.999_99;
        if n != Vec3::ZERO && !faces.iter().any(known) && !out.iter().any(known) {
            out.push(plane);
        }
    };
    let sides = [Vec3::X, Vec3::Y, Vec3::Z];
    for side in sides {
        add(side);
        add(-side);
    }
    for &(p, q) in edges {
        let edge = (q - p).normalize_or_zero();
        for side in sides {
            let n = side.cross(edge);
            if n.length() < 1e-3 {
                continue;
            }
            for n in [n.normalize(), -n.normalize()] {
                // Only a direction in which this edge is as far as the hull
                // goes: in any other it would cut the hull.
                let here = n.dot(p);
                if points.iter().all(|x| n.dot(*x) <= here + 0.01) {
                    add(n);
                }
            }
        }
    }
    out
}

impl crate::World {
    /// Trace a ray against the world.
    pub fn trace_ray(&self, start: Vec3, end: Vec3, mask: u32) -> Trace {
        self.trace_box(start, end, Vec3::ZERO, Vec3::ZERO, mask)
    }

    /// Trace an axis-aligned box against the world.
    ///
    /// `mins`/`maxs` are relative to the traced point, so a standing player is
    /// roughly `(-16, -16, 0)` to `(16, 16, 72)`.
    pub fn trace_box(&self, start: Vec3, end: Vec3, mins: Vec3, maxs: Vec3, mask: u32) -> Trace {
        self.trace_model(0, start, end, mins, maxs, mask)
    }

    /// Trace against one model, in its own space: a door, a platform, or
    /// with 0 the world itself.
    pub fn trace_model(
        &self,
        model: usize,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
        mask: u32,
    ) -> Trace {
        let Some(m) = self.models.get(model) else {
            return Trace::miss(end);
        };
        let mut trace = self.collision.trace(
            m.tree,
            &Sweep {
                start,
                end,
                mins,
                maxs,
                mask,
            },
        );
        self.label(&mut trace, model);
        trace
    }

    /// Trace against one model where it has been put. Everything is in the
    /// world's space, the plane it hit too. `turned` is for this model at this
    /// pose, and is best kept while it stays there.
    pub fn trace_placed(
        &self,
        model: usize,
        pose: &Pose,
        sweep: &Sweep,
        turned: &mut Turned,
    ) -> Trace {
        let Some(m) = self.models.get(model) else {
            return Trace::miss(sweep.end);
        };
        let is_point = sweep.mins == Vec3::ZERO && sweep.maxs == Vec3::ZERO;
        let mut trace = if pose.is_rotated() && !is_point {
            self.collision.trace_turned(m.tree, pose, sweep, turned)
        } else {
            // It can be brought to the model instead.
            let local = Sweep {
                start: pose.to_local(sweep.start),
                end: pose.to_local(sweep.end),
                ..*sweep
            };
            let mut trace = self.collision.trace(m.tree, &local);
            trace.endpos = sweep.start + (sweep.end - sweep.start) * trace.fraction;
            trace.plane = trace.plane.map(|plane| {
                let normal = pose.direction_to_world(plane.normal);
                Plane::new(normal, plane.dist + normal.dot(pose.origin))
            });
            trace
        };
        self.label(&mut trace, model);
        trace
    }

    /// Say what a trace of a model's solids hit.
    fn label(&self, trace: &mut Trace, model: usize) {
        trace.model = model;
        if let Some(material) = trace.material {
            trace.surface_flags = self.materials.get(material as usize).map_or(0, |m| m.flags);
        }
    }

    /// Whether a straight line between two points is unobstructed.
    pub fn is_visible_between(&self, a: Vec3, b: Vec3, mask: u32) -> bool {
        !self.trace_ray(a, b, mask).hit()
    }

    /// Everything a point in the world is inside of, together.
    pub fn contents_at(&self, p: Vec3) -> u32 {
        self.model_contents_at(0, p)
    }

    /// Everything of a model that a point in its space is inside of.
    pub fn model_contents_at(&self, model: usize, p: Vec3) -> u32 {
        self.models
            .get(model)
            .map_or(0, |m| self.collision.contents_at(m.tree, p))
    }

    /// Whether a point is inside something solid.
    pub fn is_solid(&self, p: Vec3) -> bool {
        self.contents_at(p) & content_flags::SOLID != 0
    }
}

#[cfg(test)]
mod tests;
