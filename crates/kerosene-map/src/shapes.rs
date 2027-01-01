// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Ready-made shapes: a box, a ramp, a pillar, an arch.
//!
//! Each fills a box, is one closed mesh, and is a pure function of the box and
//! a few numbers. The editor's shape tool draws with these, and a program that
//! writes maps can too.
//!
//! What is curved is cut into flat faces, as everything is in the end, and
//! given a `smoothing` angle that makes it shade as the curve it stands for.
//! Its texture goes round it without a break.

use crate::{Mesh, MeshFace};
use kerosene_math::{Aabb, Vec3};

/// A ready-made shape.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Shape {
    #[default]
    Box,
    /// A box with one edge pulled down to the floor.
    Wedge,
    Cylinder,
    Cone,
    Sphere,
    /// A ring that is round all the way through.
    Torus,
    /// A cylinder with a hole down it.
    Pipe,
    /// Part of a ring, standing on its two ends.
    Arch,
    /// A ramp that starts flat and gets steeper: a quarter pipe.
    CurvedRamp,
    Stairs,
}

impl Shape {
    pub const ALL: [Shape; 10] = [
        Shape::Box,
        Shape::Wedge,
        Shape::Cylinder,
        Shape::Cone,
        Shape::Sphere,
        Shape::Torus,
        Shape::Pipe,
        Shape::Arch,
        Shape::CurvedRamp,
        Shape::Stairs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Shape::Box => "box",
            Shape::Wedge => "wedge",
            Shape::Cylinder => "cylinder",
            Shape::Cone => "cone",
            Shape::Sphere => "sphere",
            Shape::Torus => "torus",
            Shape::Pipe => "pipe",
            Shape::Arch => "arch",
            Shape::CurvedRamp => "curved ramp",
            Shape::Stairs => "stairs",
        }
    }

    /// What it is for, in a line.
    pub fn help(self) -> &'static str {
        match self {
            Shape::Box => "A plain box.",
            Shape::Wedge => "A ramp: a box with one edge pulled down to the floor.",
            Shape::Cylinder => "A pillar or a round platform.",
            Shape::Cone => "A spike. With four sides, a pyramid.",
            Shape::Sphere => "A ball or a dome.",
            Shape::Torus => "A ring, round all the way through.",
            Shape::Pipe => "A cylinder with a hole down it, big enough to run through or not.",
            Shape::Arch => "A doorway or a tunnel: part of a ring, standing on its ends.",
            Shape::CurvedRamp => "A ramp that starts flat and gets steeper: a quarter pipe.",
            Shape::Stairs => "Solid steps.",
        }
    }

    /// What [`Options::sides`] counts for this shape, if anything.
    pub fn sides(self) -> Option<&'static str> {
        match self {
            Shape::Box | Shape::Wedge => None,
            Shape::Stairs => Some("steps"),
            _ => Some("sides"),
        }
    }

    /// What [`Options::rings`] counts, if anything.
    pub fn rings(self) -> Option<&'static str> {
        match self {
            Shape::Sphere => Some("rings"),
            Shape::Torus => Some("tube sides"),
            _ => None,
        }
    }

    /// The most [`Options::arc`] can be, if it means anything.
    pub fn most_arc(self) -> Option<f32> {
        match self {
            Shape::Arch => Some(360.0),
            Shape::CurvedRamp => Some(90.0),
            _ => None,
        }
    }

    /// Whether [`Options::wall`] means anything.
    pub fn has_wall(self) -> bool {
        matches!(self, Shape::Torus | Shape::Pipe | Shape::Arch)
    }

    /// Whether it has a curve to shade smoothly.
    pub fn is_curved(self) -> bool {
        !matches!(self, Shape::Box | Shape::Wedge | Shape::Stairs)
    }
}

/// The numbers a shape is made from. Each means something for some shapes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Faces around a curve, or steps in a staircase.
    pub sides: u32,
    /// Faces the other way: from pole to pole of a sphere, or around the tube
    /// of a torus.
    pub rings: u32,
    /// How much of a turn an arch makes, or how steep a curved ramp ends, in
    /// degrees.
    pub arc: f32,
    /// How thick the wall of a pipe or an arch is, or the tube of a torus.
    pub wall: f32,
    /// Shade it as a curve and not as the flat faces it is made of.
    pub smooth: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            sides: 16,
            rings: 8,
            arc: 180.0,
            wall: 16.0,
            smooth: true,
        }
    }
}

pub const LEAST_SIDES: u32 = 3;
pub const MOST_SIDES: u32 = 64;

/// World units per texel on everything made here.
const TEXEL: f32 = 0.25;

/// Make a shape that fills a box. `axis` (0, 1 or 2) is the way it stands: a
/// cylinder's axis, the way a ramp climbs, the way through an arch.
///
/// `None` for a box with no room in it.
pub fn build(
    shape: Shape,
    bounds: Aabb,
    axis: usize,
    options: &Options,
    material: &str,
) -> Option<Mesh> {
    if bounds.size().min_element() <= 0.0 {
        return None;
    }
    let sides = options.sides.clamp(LEAST_SIDES, MOST_SIDES);
    let rings = options.rings.clamp(LEAST_SIDES, MOST_SIDES);
    let (a, b) = across(axis);
    let mut draft = Draft::new(material);
    // How far one face of the curve turns from the next, in degrees.
    let mut turn = 360.0 / sides as f32;
    match shape {
        Shape::Box => return Some(Mesh::cube(bounds, material)),
        Shape::Wedge => {
            let at = |u: f32, v: f32| (pick(bounds, a, u), pick(bounds, axis, v));
            let side = vec![at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0)];
            draft.sweep(bounds, [a, axis, b], vec![flat(side)], vec![vec![0, 1, 2]]);
        }
        Shape::Cylinder => {
            let ring = ellipse(bounds, a, b, sides);
            let cap = (0..sides as usize).collect();
            draft.sweep(bounds, [a, b, axis], vec![curved(ring)], vec![cap]);
        }
        Shape::Cone => draft.cone(bounds, [a, b, axis], sides),
        Shape::Sphere => {
            draft.sphere(bounds, [a, b, axis], sides, rings);
            turn = turn.max(180.0 / rings as f32);
        }
        Shape::Torus => {
            let most = bounds.size()[a].min(bounds.size()[b]) * 0.5;
            let wall = options.wall.clamp(1.0, most.max(1.0) * 0.95);
            draft.torus(bounds, [a, b, axis], sides, rings, wall);
            turn = turn.max(360.0 / rings as f32);
        }
        Shape::Pipe => draft.ring(bounds, [a, b, axis], sides, 360.0, options.wall),
        Shape::Arch => {
            let arc = options.arc.clamp(10.0, 360.0);
            draft.ring(bounds, [a, b, axis], sides, arc, options.wall);
            turn = arc / sides as f32;
        }
        Shape::CurvedRamp => {
            let arc = options.arc.clamp(10.0, 90.0);
            draft.curved_ramp(bounds, [a, axis, b], sides, arc);
            turn = arc / sides as f32;
        }
        Shape::Stairs => {
            // Along the longer way, as a staircase drawn as a long thin box
            // obviously goes.
            let (run, wide) = if bounds.size()[a] >= bounds.size()[b] {
                (a, b)
            } else {
                (b, a)
            };
            draft.stairs(bounds, [run, axis, wide], sides);
        }
    }
    let mut mesh = draft.finish();
    if shape.is_curved() && options.smooth {
        // A little over what the curve turns, and short of the square edges
        // around the ends of it.
        let angle = (turn * 1.5 + 1.0).clamp(1.0, 75.0).ceil();
        mesh.set("smoothing", kerosene_kv::format_float(angle));
    }
    Some(mesh)
}

impl Mesh {
    /// A box. Its faces look up, down, +X, -X, +Y and -Y, in that order.
    pub fn cube(bounds: Aabb, material: &str) -> Mesh {
        let mut mesh = Mesh::new(0);
        mesh.vertices = (0..8)
            .map(|i| {
                let far = Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32);
                bounds.min + bounds.size() * far
            })
            .collect();
        for corners in [
            [4, 6, 7, 5],
            [0, 1, 3, 2],
            [1, 5, 7, 3],
            [0, 2, 6, 4],
            [2, 3, 7, 6],
            [0, 4, 5, 1],
        ] {
            let points = corners.map(|i: u32| mesh.vertices[i as usize]);
            mesh.faces
                .push(MeshFace::new(0, corners.to_vec(), &points, material));
        }
        mesh
    }
}

/// The two axes across one, in order.
fn across(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// Part of the way across a box along one axis.
fn pick(bounds: Aabb, axis: usize, t: f32) -> f32 {
    bounds.min[axis] + bounds.size()[axis] * t
}

/// A corner of an outline, and whether the edge from it is part of a curve.
type Outline = Vec<((f32, f32), bool)>;

fn flat(points: Vec<(f32, f32)>) -> Outline {
    points.into_iter().map(|p| (p, false)).collect()
}

fn curved(points: Vec<(f32, f32)>) -> Outline {
    points.into_iter().map(|p| (p, true)).collect()
}

/// A round outline that touches all four sides of a box.
fn ellipse(bounds: Aabb, a: usize, b: usize, sides: u32) -> Vec<(f32, f32)> {
    let unit: Vec<(f32, f32)> = (0..sides)
        .map(|i| {
            // Half a side round, so that what has four sides is square to the
            // world and what has eight has flats on the box.
            let angle = std::f32::consts::TAU * (i as f32 + 0.5) / sides as f32;
            (angle.cos(), angle.sin())
        })
        .collect();
    let reach = |of: fn(&(f32, f32)) -> f32| {
        unit.iter()
            .map(of)
            .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
    };
    let (us, vs) = (reach(|p| p.0), reach(|p| p.1));
    unit.iter()
        .map(|&(u, v)| {
            (
                pick(bounds, a, (u - us.0) / (us.1 - us.0)),
                pick(bounds, b, (v - vs.0) / (vs.1 - vs.0)),
            )
        })
        .collect()
}

/// How a texture lies on one face of a curve.
struct Wrap {
    face: usize,
    /// Which way is up on the texture.
    up: Vec3,
    /// A point, and how far round and how far up the curve it is.
    pin: Vec3,
    round: f32,
    height: f32,
    /// Which way round the distance is measured.
    along: Vec3,
    /// How much narrower the curve is here than at its widest.
    narrow: f32,
}

/// A shape being made. Faces only have to agree with each other about which
/// side is out: [`Draft::finish`] turns them all over if it was the other.
struct Draft {
    mesh: Mesh,
    material: String,
    wraps: Vec<Wrap>,
}

impl Draft {
    fn new(material: &str) -> Draft {
        Draft {
            mesh: Mesh::new(0),
            material: material.to_string(),
            wraps: Vec::new(),
        }
    }

    fn point(&mut self, p: Vec3) -> u32 {
        self.mesh.vertices.push(crate::mesh::tidy(p));
        self.mesh.vertices.len() as u32 - 1
    }

    fn at(&self, i: u32) -> Vec3 {
        self.mesh.vertices[i as usize]
    }

    fn face(&mut self, indices: Vec<u32>) -> usize {
        let points: Vec<Vec3> = indices.iter().map(|&i| self.at(i)).collect();
        self.mesh
            .faces
            .push(MeshFace::new(0, indices, &points, &self.material));
        self.mesh.faces.len() - 1
    }

    fn finish(mut self) -> Mesh {
        if self.mesh.volume() < 0.0 {
            for face in &mut self.mesh.faces {
                face.indices.reverse();
            }
        }
        for wrap in &self.wraps {
            let normal = self.mesh.face_normal(wrap.face);
            // To the right, for someone looking at it with `up` up.
            let right = wrap.up.cross(normal).normalize_or_zero();
            let down = right.cross(normal).normalize_or_zero();
            let round = wrap.round * right.dot(wrap.along).signum();
            let face = &mut self.mesh.faces[wrap.face];
            (face.uaxis.axis, face.vaxis.axis) = (right, down);
            face.uaxis.scale = TEXEL * wrap.narrow.max(0.05);
            face.vaxis.scale = TEXEL;
            // Distance round is measured at the widest, so the texture meets
            // itself on both sides of the face however narrow it is.
            face.uaxis.offset = round / TEXEL - wrap.pin.dot(right) / face.uaxis.scale;
            face.vaxis.offset = (-wrap.height - wrap.pin.dot(down)) / TEXEL;
        }
        self.mesh
    }

    /// Sweep an outline along the third of `axes`, from one end of the box to
    /// the other. The outline is in the first two, and so are the `caps`: its
    /// ends, cut into pieces without dents, by the number of each corner
    /// counted through all the outlines.
    fn sweep(
        &mut self,
        bounds: Aabb,
        axes: [usize; 3],
        outlines: Vec<Outline>,
        caps: Vec<Vec<usize>>,
    ) {
        let [a, b, w] = axes;
        let place = |(u, v): (f32, f32), h: f32| {
            let mut p = Vec3::ZERO;
            (p[a], p[b], p[w]) = (u, v, h);
            p
        };
        let mut up = Vec3::ZERO;
        up[w] = 1.0;
        let (mut low, mut high) = (Vec::new(), Vec::new());
        for outline in &outlines {
            for &(p, _) in outline {
                low.push(self.point(place(p, bounds.min[w])));
                high.push(self.point(place(p, bounds.max[w])));
            }
        }
        let mut first = 0;
        for outline in &outlines {
            let n = outline.len();
            let mut round = 0.0;
            for (i, &(_, curves)) in outline.iter().enumerate() {
                let (here, next) = (first + i, first + (i + 1) % n);
                let face = self.face(vec![low[here], low[next], high[next], high[here]]);
                let step = self.at(low[next]) - self.at(low[here]);
                if curves {
                    self.wraps.push(Wrap {
                        face,
                        up,
                        pin: self.at(low[here]),
                        round,
                        height: bounds.min[w],
                        along: step,
                        narrow: 1.0,
                    });
                }
                round += step.length();
            }
            first += n;
        }
        for cap in caps {
            self.face(cap.iter().map(|&i| high[i]).collect());
            self.face(cap.iter().rev().map(|&i| low[i]).collect());
        }
    }

    /// A ring, or the top part of one, with its ends on the floor of the box.
    fn ring(&mut self, bounds: Aabb, axes: [usize; 3], sides: u32, arc: f32, wall: f32) {
        let [a, b, _] = axes;
        let (width, height) = (bounds.size()[a], bounds.size()[b]);
        let full = arc >= 359.9;
        let n = sides as usize;
        if full {
            let outer = ellipse(bounds, a, b, sides);
            let wall = wall.clamp(1.0, (width.min(height) * 0.5).max(1.0) * 0.95);
            let mut within = bounds;
            for axis in [a, b] {
                within.min[axis] += wall;
                within.max[axis] -= wall;
            }
            let mut inner = ellipse(within, a, b, sides);
            // The hole goes round the other way, as its walls face inwards.
            inner.reverse();
            let hole = |i: usize| n + (n - 1 - i % n);
            let caps = (0..n)
                .map(|i| vec![i, (i + 1) % n, hole(i + 1), hole(i)])
                .collect();
            self.sweep(bounds, axes, vec![curved(outer), curved(inner)], caps);
            return;
        }
        let half = (arc * 0.5).to_radians();
        let low = half.cos();
        // The radii that make it as wide and as tall as the box.
        let wide = if arc >= 180.0 { 1.0 } else { half.sin() };
        let ra = width * 0.5 / wide;
        // Under half a turn it is the inside of its ends that hangs lowest.
        let wall = wall.clamp(1.0, (ra.min(height) * 0.95).max(1.0));
        let rb = if low > 0.0 {
            (height - wall * low) / (1.0 - low)
        } else {
            height / (1.0 - low)
        };
        let wall = wall.min(rb * 0.95);
        let centre = (pick(bounds, a, 0.5), bounds.max[b] - rb);
        let at = |i: usize, inset: f32| {
            let angle = std::f32::consts::FRAC_PI_2 - half + 2.0 * half * i as f32 / sides as f32;
            (
                centre.0 + angle.cos() * (ra - inset),
                centre.1 + angle.sin() * (rb - inset),
            )
        };
        let outline: Outline = (0..=n)
            .map(|i| (at(i, 0.0), i < n))
            .chain((0..=n).rev().map(|i| (at(i, wall), i > 0)))
            .collect();
        let inner = |i: usize| 2 * n + 1 - i;
        let caps = (0..n)
            .map(|i| vec![i, i + 1, inner(i + 1), inner(i)])
            .collect();
        self.sweep(bounds, axes, vec![outline], caps);
    }

    /// Climbs along the first of `axes`, up the second.
    fn curved_ramp(&mut self, bounds: Aabb, axes: [usize; 3], sides: u32, arc: f32) {
        let [a, b, _] = axes;
        let n = sides as usize;
        let end = arc.to_radians();
        let at = |i: usize| {
            let angle = end * i as f32 / sides as f32;
            (
                pick(bounds, a, angle.sin() / end.sin()),
                pick(bounds, b, (1.0 - angle.cos()) / (1.0 - end.cos())),
            )
        };
        let floor = |i: usize| (at(i).0, bounds.min[b]);
        // Along the floor, then back down the curve.
        let outline: Outline = (0..=n)
            .map(|i| (floor(i), false))
            .chain((1..=n).rev().map(|i| (at(i), true)))
            .collect();
        let top = |i: usize| 2 * n + 1 - i;
        let caps = (0..n)
            .map(|i| match i {
                0 => vec![0, 1, top(1)],
                _ => vec![i, i + 1, top(i + 1), top(i)],
            })
            .collect();
        self.sweep(bounds, axes, vec![outline], caps);
    }

    /// Climbs along the first of `axes`, up the second.
    fn stairs(&mut self, bounds: Aabb, axes: [usize; 3], steps: u32) {
        let [a, b, _] = axes;
        let n = steps as usize;
        let x = |i: usize| pick(bounds, a, i as f32 / steps as f32);
        let y = |i: usize| pick(bounds, b, i as f32 / steps as f32);
        let mut outline: Vec<(f32, f32)> = (0..=n).map(|i| (x(i), y(0))).collect();
        // Back down, two corners a step: the back of the tread, then its nose.
        for i in (1..=n).rev() {
            outline.extend([(x(i), y(i)), (x(i - 1), y(i))]);
        }
        let back = |i: usize| n + 1 + 2 * (n - i);
        let nose = |i: usize| back(i) + 1;
        let caps = (1..=n)
            .map(|i| {
                let mut cap = vec![i - 1, i, back(i), nose(i)];
                if i > 1 {
                    // Where the step below comes up to on this one's side.
                    cap.push(back(i - 1));
                }
                cap
            })
            .collect();
        self.sweep(bounds, axes, vec![flat(outline)], caps);
    }

    fn cone(&mut self, bounds: Aabb, axes: [usize; 3], sides: u32) {
        let [a, b, w] = axes;
        let base: Vec<u32> = ellipse(bounds, a, b, sides)
            .into_iter()
            .map(|(u, v)| {
                let mut p = Vec3::ZERO;
                (p[a], p[b], p[w]) = (u, v, bounds.min[w]);
                self.point(p)
            })
            .collect();
        let mut tip = bounds.center();
        tip[w] = bounds.max[w];
        let apex = self.point(tip);
        let mut round = 0.0;
        for i in 0..base.len() {
            let (here, next) = (base[i], base[(i + 1) % base.len()]);
            let face = self.face(vec![here, next, apex]);
            let step = self.at(next) - self.at(here);
            let middle = self.at(here) + step * 0.5;
            self.wraps.push(Wrap {
                face,
                up: (tip - middle).normalize_or_zero(),
                pin: self.at(here),
                round,
                height: 0.0,
                along: step,
                narrow: 1.0,
            });
            round += step.length();
        }
        self.face(base.into_iter().rev().collect());
    }

    fn sphere(&mut self, bounds: Aabb, axes: [usize; 3], sides: u32, rings: u32) {
        let [_, _, w] = axes;
        let middle = bounds.center();
        let half = bounds.size() * 0.5;
        // From one pole to the other, ring by ring.
        let profile: Vec<(f32, f32)> = (1..rings)
            .map(|r| {
                let angle = std::f32::consts::PI * r as f32 / rings as f32;
                (angle.sin(), -angle.cos())
            })
            .collect();
        let rows: Vec<Vec<u32>> = profile
            .iter()
            .map(|&(out, up)| self.hoop(bounds, axes, sides, out, middle[w] + up * half[w]))
            .collect();
        let pole = |h: f32| {
            let mut p = middle;
            p[w] = h;
            p
        };
        let (bottom, top) = (
            self.point(pole(bounds.min[w])),
            self.point(pole(bounds.max[w])),
        );
        let n = sides as usize;
        for i in 0..n {
            let j = (i + 1) % n;
            let (first, last) = (&rows[0], &rows[rows.len() - 1]);
            self.curl(
                vec![first[j], first[i], bottom],
                false,
                i,
                sides,
                bounds,
                axes,
            );
            self.curl(vec![last[i], last[j], top], true, i, sides, bounds, axes);
            for pair in rows.windows(2) {
                let quad = vec![pair[0][i], pair[0][j], pair[1][j], pair[1][i]];
                self.curl(quad, true, i, sides, bounds, axes);
            }
        }
    }

    /// A ring of corners around the middle of the box, `out` of the way from
    /// it to the sides.
    fn hoop(&mut self, bounds: Aabb, axes: [usize; 3], sides: u32, out: f32, h: f32) -> Vec<u32> {
        let [a, b, w] = axes;
        let middle = bounds.center();
        ellipse(bounds, a, b, sides)
            .into_iter()
            .map(|(u, v)| {
                let mut p = Vec3::ZERO;
                p[a] = middle[a] + (u - middle[a]) * out;
                p[b] = middle[b] + (v - middle[b]) * out;
                p[w] = h;
                self.point(p)
            })
            .collect()
    }

    /// One face of a ball, wrapped like a label round a jar: as wide at its
    /// middle as its share of the way round.
    fn curl(
        &mut self,
        indices: Vec<u32>,
        forward: bool,
        i: usize,
        sides: u32,
        bounds: Aabb,
        axes: [usize; 3],
    ) {
        let [a, b, w] = axes;
        let (from, to) = if forward {
            (self.at(indices[0]), self.at(indices[1]))
        } else {
            (self.at(indices[1]), self.at(indices[0]))
        };
        let along = (to - from).normalize_or_zero();
        let points: Vec<Vec3> = indices.iter().map(|&i| self.at(i)).collect();
        let pin = points.iter().copied().sum::<Vec3>() / points.len() as f32;
        // How wide the face is half way up, and at the widest part.
        let reach = |p: &Vec3| (*p - pin).dot(along);
        let width = points.iter().map(reach).fold(f32::MIN, f32::max)
            - points.iter().map(reach).fold(f32::MAX, f32::min);
        let round = std::f32::consts::PI * (bounds.size()[a] + bounds.size()[b]) * 0.5;
        let share = round / sides as f32;
        let mut up = Vec3::ZERO;
        up[w] = 1.0;
        let face = self.face(indices);
        let half = bounds.size()[w] * 0.5;
        let sine = ((pin[w] - bounds.center()[w]) / half).clamp(-1.0, 1.0);
        self.wraps.push(Wrap {
            face,
            up,
            pin,
            round: share * (i as f32 + 0.5),
            height: sine.asin() * half,
            along,
            narrow: (width / share).min(1.0),
        });
    }

    fn torus(&mut self, bounds: Aabb, axes: [usize; 3], sides: u32, rings: u32, wall: f32) {
        let [a, b, w] = axes;
        let middle = bounds.center();
        let size = bounds.size();
        let n = sides as usize;
        let m = rings as usize;
        let tube = ellipse(Aabb::new(-Vec3::ONE, Vec3::ONE), 0, 1, rings);
        let rows: Vec<Vec<u32>> = tube
            .into_iter()
            .map(|(out, up)| {
                let inset = wall * 0.5 * (1.0 - out);
                let mut ring = bounds;
                for axis in [a, b] {
                    ring.min[axis] += inset;
                    ring.max[axis] -= inset;
                }
                self.hoop(ring, axes, sides, 1.0, middle[w] + up * size[w] * 0.5)
            })
            .collect();
        let round = std::f32::consts::PI * (size[a] + size[b]) * 0.5;
        let girth = std::f32::consts::PI * (wall + size[w]) * 0.5;
        for r in 0..m {
            let s = (r + 1) % m;
            for i in 0..n {
                let j = (i + 1) % n;
                let quad = vec![rows[r][i], rows[r][j], rows[s][j], rows[s][i]];
                let points: Vec<Vec3> = quad.iter().map(|&i| self.at(i)).collect();
                let pin = points.iter().copied().sum::<Vec3>() * 0.25;
                let along = (points[1] - points[0]).normalize_or_zero();
                let wide =
                    ((points[1] - points[0]).length() + (points[2] - points[3]).length()) * 0.5;
                let up = (points[3] + points[2] - points[0] - points[1]).normalize_or_zero();
                let share = round / sides as f32;
                let face = self.face(quad);
                self.wraps.push(Wrap {
                    face,
                    up,
                    pin,
                    round: share * (i as f32 + 0.5),
                    height: girth * (r as f32 + 1.0) / rings as f32,
                    along,
                    narrow: (wide / share).min(1.0),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests;
