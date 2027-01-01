// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What meets what in a mesh: its edges, the faces along them, and the faces
//! around a corner.

use super::{Mesh, MeshFace, polygon_normal};
use crate::{Side, Solid};
use kerosene_math::{Plane, Vec3};
use std::collections::{HashMap, HashSet};

/// An edge, by the corners at its ends, the lower number first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Edge(pub u32, pub u32);

impl Edge {
    pub fn new(a: u32, b: u32) -> Edge {
        Edge(a.min(b), a.max(b))
    }

    pub fn has(self, corner: u32) -> bool {
        self.0 == corner || self.1 == corner
    }
}

/// How far in front of a face a corner can be and the mesh still be convex.
/// The same as the compiler allows, so the editor's word on it is good.
const CONVEX_SLACK: f32 = 0.02;

/// One face's share of a corner.
#[derive(Clone, Copy, Debug)]
pub(super) struct Corner {
    pub face: usize,
    /// The corner before this one, going round the face.
    pub prev: u32,
    /// The corner after.
    pub next: u32,
}

impl MeshFace {
    /// Its edges in the order and direction they are walked.
    pub fn walk(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let n = self.indices.len();
        (0..n).map(move |i| (self.indices[i], self.indices[(i + 1) % n]))
    }

    /// Its edges, whichever way they are walked.
    pub fn edges(&self) -> impl Iterator<Item = Edge> + '_ {
        self.walk().map(|(a, b)| Edge::new(a, b))
    }
}

impl Mesh {
    /// Every edge once, in the order the faces come to them.
    pub fn edges(&self) -> Vec<Edge> {
        let mut seen = HashSet::new();
        self.faces
            .iter()
            .flat_map(MeshFace::edges)
            .filter(|e| e.0 != e.1 && seen.insert(*e))
            .collect()
    }

    /// Where an edge's two ends are.
    pub fn edge_points(&self, edge: Edge) -> Option<(Vec3, Vec3)> {
        let at = |i: u32| self.vertices.get(i as usize).copied();
        Some((at(edge.0)?, at(edge.1)?))
    }

    /// Where in [`Mesh::faces`] the face with an id is.
    pub fn face_index(&self, id: u32) -> Option<usize> {
        self.faces.iter().position(|f| f.id == id)
    }

    /// Which way a face looks.
    pub fn face_normal(&self, face: usize) -> Vec3 {
        polygon_normal(&self.face_points(&self.faces[face]))
    }

    /// The middle of a face.
    pub fn face_centre(&self, face: usize) -> Vec3 {
        let points = self.face_points(&self.faces[face]);
        points.iter().copied().sum::<Vec3>() / points.len().max(1) as f32
    }

    /// The plane a face lies on, or lies closest to if it is bent.
    pub fn face_plane(&self, face: usize) -> Plane {
        let normal = self.face_normal(face);
        Plane::new(normal, normal.dot(self.face_centre(face)))
    }

    /// Which face walks along each edge, by the direction it walks it in.
    /// Two faces that meet at an edge walk it in opposite directions.
    pub(super) fn walks(&self) -> HashMap<(u32, u32), usize> {
        let mut out = HashMap::new();
        for (i, face) in self.faces.iter().enumerate() {
            for step in face.walk() {
                out.insert(step, i);
            }
        }
        out
    }

    /// Whether the mesh has an inside: every edge has a face on both sides.
    pub fn is_closed(&self) -> bool {
        let mut walked = HashSet::new();
        // An edge walked the same way twice is two faces back to back.
        let once = self
            .faces
            .iter()
            .flat_map(MeshFace::walk)
            .all(|step| walked.insert(step));
        once && !self.faces.is_empty() && walked.iter().all(|&(a, b)| walked.contains(&(b, a)))
    }

    /// Whether no corner sticks out in front of any face. A closed, convex
    /// mesh collides as exactly what it is, and is the cheapest thing there
    /// is to collide with.
    pub fn is_convex(&self) -> bool {
        (0..self.faces.len()).all(|i| {
            let plane = self.face_plane(i);
            plane.normal != Vec3::ZERO
                && self
                    .vertices
                    .iter()
                    .all(|p| plane.distance_to(*p) <= CONVEX_SLACK)
        })
    }

    /// How much space it encloses: negative if it is inside out, and no more
    /// than a rough idea if it is not closed.
    pub fn volume(&self) -> f32 {
        let from = self.bounds().center();
        let mut total = 0.0;
        for face in &self.faces {
            let p = self.face_points(face);
            for i in 1..p.len().saturating_sub(1) {
                total -= (p[0] - from).dot((p[i] - from).cross(p[i + 1] - from));
            }
        }
        total / 6.0
    }

    /// The planes around a convex mesh, each once.
    pub fn planes(&self) -> Vec<Plane> {
        let mut out: Vec<Plane> = Vec::new();
        for i in 0..self.faces.len() {
            let plane = self.face_plane(i);
            if !out
                .iter()
                .any(|p| p.normal.dot(plane.normal) > 0.99999 && (p.dist - plane.dist).abs() < 0.02)
            {
                out.push(plane);
            }
        }
        out
    }

    /// The same shape as planes, for what is easiest done with planes.
    /// `None` unless it is closed and convex.
    pub fn to_solid(&self) -> Option<Solid> {
        if !self.is_closed() || !self.is_convex() {
            return None;
        }
        let mut solid = Solid::new(self.id, Vec::new());
        for plane in self.planes() {
            let face = &self.faces[self.face_facing(plane.normal)?];
            let mut side = Side::from_plane(face.id, plane, &face.material);
            side.uaxis = face.uaxis;
            side.vaxis = face.vaxis;
            side.lightmap_scale = face.lightmap_scale;
            side.walkmap = face.walkmap;
            side.properties = face.properties.clone();
            solid.sides.push(side);
        }
        solid.properties = self.properties.clone();
        solid.editor = self.editor.clone();
        Some(solid)
    }

    /// The face that looks most nearly a given way.
    pub(super) fn face_facing(&self, normal: Vec3) -> Option<usize> {
        (0..self.faces.len())
            .map(|f| (self.face_normal(f).dot(normal), f))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, f)| f)
    }

    /// The faces around a corner, each next to the one before it. `None` if
    /// they do not go all the way round, or go round more than once.
    pub(super) fn fan(&self, walks: &HashMap<(u32, u32), usize>, at: u32) -> Option<Vec<Corner>> {
        let corner = |face: usize| -> Option<Corner> {
            let indices = &self.faces[face].indices;
            let n = indices.len();
            let i = indices.iter().position(|&v| v == at)?;
            Some(Corner {
                face,
                prev: indices[(i + n - 1) % n],
                next: indices[(i + 1) % n],
            })
        };
        let uses = self
            .faces
            .iter()
            .flat_map(|f| &f.indices)
            .filter(|&&v| v == at)
            .count();
        let first = self.faces.iter().position(|f| f.indices.contains(&at))?;
        let mut out = vec![corner(first)?];
        loop {
            let last = out.last()?;
            let face = *walks.get(&(at, last.prev))?;
            if face == first {
                break;
            }
            if out.len() == uses {
                return None;
            }
            out.push(corner(face)?);
        }
        (out.len() == uses).then_some(out)
    }

    /// The groups of faces, out of those given, that hang together by edges.
    pub(super) fn islands(&self, faces: &[usize]) -> Vec<Vec<usize>> {
        let mut left: Vec<usize> = faces.to_vec();
        left.sort_unstable();
        left.dedup();
        let mut out = Vec::new();
        while let Some(first) = left.pop() {
            let mut island = vec![first];
            let mut edges: HashSet<Edge> = self.faces[first].edges().collect();
            while let Some(i) = left
                .iter()
                .position(|&f| self.faces[f].edges().any(|e| edges.contains(&e)))
            {
                let face = left.remove(i);
                edges.extend(self.faces[face].edges());
                island.push(face);
            }
            island.sort_unstable();
            out.push(island);
        }
        out.reverse();
        out
    }
}
