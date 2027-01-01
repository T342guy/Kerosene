// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Bevelling: a slope, or a curve, where two faces met at an edge.
//!
//! Every face along a bevelled edge draws back from it, and the gap that
//! leaves is filled by a strip. Around a corner where three or more strips
//! come together there is a gap too, and it gets a face of its own.

use super::topology::Corner;
use super::{Edge, EditError, Mesh, MeshFace, Picked};
use kerosene_math::Vec3;
use std::collections::{BTreeSet, HashMap};

/// The most faces across a rounded edge.
pub const MAX_SEGMENTS: u32 = 16;

impl Mesh {
    /// Bevel edges: draw the faces beside each back by `width`, and put
    /// `segments` faces in the gap -- one for a flat slope, more for a curve.
    pub fn bevel(
        &mut self,
        edges: &[Edge],
        width: f32,
        segments: u32,
    ) -> Result<Picked, EditError> {
        let chosen: BTreeSet<Edge> = edges.iter().copied().collect();
        if chosen.is_empty() {
            return Err(EditError::Nothing);
        }
        if width <= 0.0 {
            return Err(EditError::TooFar);
        }
        let walks = self.walks();
        let mut work = Work {
            mesh: self,
            chosen: &chosen,
            width,
            segments: segments.clamp(1, MAX_SEGMENTS),
            points: self.vertices.clone(),
            slid: HashMap::new(),
            arcs: HashMap::new(),
        };

        // What becomes of each corner of each face, in the order the face
        // walks it.
        let mut corners: HashMap<(usize, u32), Vec<u32>> = HashMap::new();
        let mut gaps: Vec<(Vec<u32>, usize)> = Vec::new();
        let touched: BTreeSet<u32> = chosen.iter().flat_map(|e| [e.0, e.1]).collect();
        for &v in &touched {
            let fan = self.fan(&walks, v).ok_or(EditError::Open)?;
            work.slide(v, &fan)?;
            let mut rim = Vec::new();
            let mut ends: Vec<u32> = Vec::new();
            for (i, corner) in fan.iter().enumerate() {
                let own = work.corner(v, corner);
                ends.extend(&own);
                rim.extend(&own);
                corners.insert((corner.face, v), own.iter().rev().copied().collect());
                if chosen.contains(&Edge::new(v, corner.prev)) {
                    let beyond = work.corner(v, &fan[(i + 1) % fan.len()]);
                    let arc = work.arc(v, *own.last().expect("never empty"), beyond[0]);
                    rim.extend(&arc[1..arc.len() - 1]);
                }
            }
            rim.dedup();
            if rim.len() > 1 && rim.first() == rim.last() {
                rim.pop();
            }
            ends.sort_unstable();
            ends.dedup();
            let strips = fan
                .iter()
                .filter(|c| chosen.contains(&Edge::new(v, c.prev)))
                .count();
            match (ends.len(), strips) {
                // One strip running out into a face: the face takes its
                // rounded end.
                (2, 1) => {
                    let plain = fan.iter().find(|c| corners[&(c.face, v)].len() == 2);
                    if let Some(corner) = plain {
                        let own = &corners[&(corner.face, v)];
                        let arc = work.arc(v, own[0], own[1]);
                        corners.insert((corner.face, v), arc);
                    }
                }
                // Two strips meeting end to end leave no gap.
                (..=2, _) => {}
                _ => {
                    let first = fan.iter().map(|c| c.face).min().expect("never empty");
                    if rim.len() > ends.len() && rim.len() > 4 {
                        // Rounded: domed over, from a point in the middle.
                        let centre = ends.iter().map(|&i| work.points[i as usize]).sum::<Vec3>()
                            / ends.len() as f32;
                        // As far towards the old corner as a ball in the
                        // corner of a box would reach.
                        const DOME: f32 = 0.366;
                        work.points
                            .push(centre.lerp(self.vertices[v as usize], DOME));
                        let top = work.points.len() as u32 - 1;
                        for i in 0..rim.len() {
                            gaps.push((vec![rim[i], rim[(i + 1) % rim.len()], top], first));
                        }
                    } else {
                        gaps.push((rim, first));
                    }
                }
            }
        }

        // The strips.
        let mut strips: Vec<(Vec<u32>, usize)> = Vec::new();
        for &edge in &chosen {
            let (&one, &other) = walks
                .get(&(edge.0, edge.1))
                .zip(walks.get(&(edge.1, edge.0)))
                .ok_or(EditError::Open)?;
            // `one` walks from edge.0 to edge.1: it leaves the first corner
            // by its last point, and comes to the second by its first.
            let last = |f: usize, v: u32| *corners[&(f, v)].last().expect("never empty");
            let first = |f: usize, v: u32| corners[&(f, v)][0];
            let near = work.arc(edge.0, last(one, edge.0), first(other, edge.0));
            let far = work.arc(edge.1, first(one, edge.1), last(other, edge.1));
            for i in 0..near.len() - 1 {
                strips.push((vec![far[i], near[i], near[i + 1], far[i + 1]], one));
            }
        }

        let points = work.points;
        let segments = work.segments;
        let mut out = self.clone();
        out.vertices = points;
        for (f, face) in self.faces.iter().enumerate() {
            if !face.indices.iter().any(|v| touched.contains(v)) {
                continue;
            }
            let of = |v: u32| corners.get(&(f, v)).cloned().unwrap_or(vec![v]);
            for (a, b) in face.walk() {
                let at = |i: u32| out.vertices[i as usize];
                let (from, to) = (*of(a).last().expect("never empty"), of(b)[0]);
                let was = self.vertices[b as usize] - self.vertices[a as usize];
                if (at(to) - at(from)).dot(was) <= 1e-4 {
                    return Err(EditError::TooFar);
                }
            }
            out.faces[f].indices = face.indices.iter().flat_map(|&v| of(v)).collect();
        }
        let first = out.faces.len();
        for (indices, like) in strips.into_iter().chain(gaps) {
            let corners: Vec<Vec3> = indices.iter().map(|&i| out.vertices[i as usize]).collect();
            out.faces.push(MeshFace::like(
                &self.faces[like],
                indices,
                &corners,
                self.face_normal(like),
            ));
        }
        if segments > 1 {
            // Shaded as the curve it stands for.
            let sharpest = chosen
                .iter()
                .filter_map(|e| {
                    let (a, b) = (walks.get(&(e.0, e.1))?, walks.get(&(e.1, e.0))?);
                    Some(self.face_normal(*a).angle_between(self.face_normal(*b)))
                })
                .fold(0.0, f32::max)
                .to_degrees();
            let needed = (sharpest / segments as f32 + 2.0).min(60.0);
            if out.smoothing() < needed {
                out.set("smoothing", kerosene_kv::format_float(needed.ceil()));
            }
        }
        let made = first..out.faces.len();
        let picked = out.settle(Picked::faces(made))?;
        if self.is_closed() && !out.is_closed() {
            return Err(EditError::TooFar);
        }
        *self = out;
        Ok(picked)
    }
}

/// A bevel under way.
struct Work<'a> {
    mesh: &'a Mesh,
    chosen: &'a BTreeSet<Edge>,
    width: f32,
    segments: u32,
    /// The mesh's corners, and after them the new ones.
    points: Vec<Vec3>,
    /// Where a corner has slid to along each edge that stays, by the corner
    /// and the far end of the edge.
    slid: HashMap<(u32, u32), u32>,
    /// The curves from face to face, by the old corner and the two ends.
    arcs: HashMap<(u32, u32, u32), Vec<u32>>,
}

impl Work<'_> {
    fn at(&self, v: u32) -> Vec3 {
        self.mesh.vertices[v as usize]
    }

    fn is_chosen(&self, a: u32, b: u32) -> bool {
        self.chosen.contains(&Edge::new(a, b))
    }

    /// Slide the corner `v` along each of its edges that stays, far enough
    /// that the faces beside it are `width` back from the edges that go; and
    /// into each face between two that go.
    fn slide(&mut self, v: u32, fan: &[Corner]) -> Result<(), EditError> {
        let at = self.at(v);
        let way = |to: u32| (self.at(to) - at).normalize_or_zero();
        let mut new: Vec<(u32, u32, Vec3)> = Vec::new();
        for (i, corner) in fan.iter().enumerate() {
            // The edge this face shares with the next one round.
            let along = corner.prev;
            if self.is_chosen(v, along) {
                continue;
            }
            let beside = fan[(i + 1) % fan.len()];
            let mut far: f32 = 0.0;
            for (face_has, other) in [
                (self.is_chosen(v, corner.next), corner.next),
                (self.is_chosen(v, beside.prev), beside.prev),
            ] {
                if face_has {
                    let sine = way(along).cross(way(other)).length();
                    if sine < 0.02 {
                        return Err(EditError::TooFar);
                    }
                    far = far.max(self.width / sine);
                }
            }
            if far == 0.0 {
                far = self.width;
            }
            new.push((v, along, at + way(along) * far));
        }
        for corner in fan {
            if self.is_chosen(v, corner.prev) && self.is_chosen(v, corner.next) {
                let normal = self.mesh.face_normal(corner.face);
                let a = (-way(corner.prev)).cross(normal);
                let b = way(corner.next).cross(normal);
                let p = at + (a + b) * (self.width / (1.0 + a.dot(b)).max(0.05));
                // Keyed by the face, out of the way of the corners' numbers.
                new.push((v, u32::MAX - corner.face as u32, p));
            }
        }
        for (v, key, p) in new {
            self.points.push(super::tidy(p));
            self.slid.insert((v, key), self.points.len() as u32 - 1);
        }
        Ok(())
    }

    /// What a face has in place of its corner, going round the corner the way
    /// the fan does: from its next edge to its previous one.
    fn corner(&self, v: u32, corner: &Corner) -> Vec<u32> {
        let (next, prev) = (
            self.is_chosen(v, corner.next),
            self.is_chosen(v, corner.prev),
        );
        match (next, prev) {
            (true, true) => vec![self.slid[&(v, u32::MAX - corner.face as u32)]],
            (true, false) => vec![self.slid[&(v, corner.prev)]],
            (false, true) => vec![self.slid[&(v, corner.next)]],
            (false, false) => vec![self.slid[&(v, corner.next)], self.slid[&(v, corner.prev)]],
        }
    }

    /// The curve from one face's point to another's, bending round where the
    /// corner `v` was. The same points whichever way it is asked for.
    fn arc(&mut self, v: u32, from: u32, to: u32) -> Vec<u32> {
        if from == to {
            return vec![from, to];
        }
        if let Some(arc) = self.arcs.get(&(v, from, to)) {
            return arc.clone();
        }
        let (a, c, b) = (
            self.points[from as usize],
            self.at(v),
            self.points[to as usize],
        );
        // A piece of a circle, when the two ends are as far from the corner
        // as each other; the nearest thing to one when not.
        let half = (a - c).angle_between(b - c) * 0.5;
        let weight = half.sin();
        let mut arc = vec![from];
        for i in 1..self.segments {
            let t = i as f32 / self.segments as f32;
            let (x, y, z) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t) * weight, t * t);
            self.points.push((a * x + c * y + b * z) / (x + y + z));
            arc.push(self.points.len() as u32 - 1);
        }
        arc.push(to);
        self.arcs.insert((v, from, to), arc.clone());
        self.arcs
            .insert((v, to, from), arc.iter().rev().copied().collect());
        arc
    }
}
