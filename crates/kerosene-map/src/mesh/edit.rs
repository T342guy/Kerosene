// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Changing the shape of a mesh: moving its corners, growing it out of its
//! faces, joining things up and taking them out.
//!
//! Every edit here either happens or does not: one that is refused leaves the
//! mesh as it was, and says why. What an edit leaves to go on working with --
//! the face that was pushed out, the corner that was made -- comes back as a
//! [`Picked`].
//!
//! Faces an edit makes have the id 0 until [`crate::Map::number`] gives them
//! one of the map's.

use super::{Edge, Mesh, MeshFace, polygon_area, polygon_normal, tidy};
use crate::default_axes_for_plane;
use kerosene_math::{Plane, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use thiserror::Error;

/// How close two corners are before they are the same corner.
pub(super) const SAME_PLACE: f32 = 0.01;
/// The least area a face can have and still be one.
const LEAST_AREA: f32 = 1e-3;
/// How alike two directions are (the cosine between them) when two faces lie
/// flat together.
const FLAT_TOGETHER: f32 = 0.9998;

/// Why an edit was refused.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum EditError {
    #[error("pick something to work on first")]
    Nothing,
    #[error("that would flatten it to nothing")]
    Flat,
    #[error("that is too far: it would fold over itself")]
    TooFar,
    #[error("that needs a face on both sides of every edge, and here one is missing")]
    Open,
    #[error("only an edge with a face on one side can grow a new one")]
    Covered,
    #[error("those faces do not lie flat together, so they cannot be one face")]
    Bent,
    #[error("those faces do not touch, or leave a hole between them")]
    Apart,
    #[error("a bridge goes between two faces with the same number of corners, or two open edges")]
    NoBridge,
    #[error("only a closed shape without dents can do that")]
    NotConvex,
}

/// What an edit leaves picked. Faces are by their place in [`Mesh::faces`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    pub vertices: Vec<u32>,
    pub edges: Vec<Edge>,
    pub faces: Vec<usize>,
}

impl Picked {
    pub fn faces(faces: impl IntoIterator<Item = usize>) -> Picked {
        Picked {
            faces: faces.into_iter().collect(),
            ..Picked::default()
        }
    }

    pub fn vertices(vertices: impl IntoIterator<Item = u32>) -> Picked {
        Picked {
            vertices: vertices.into_iter().collect(),
            ..Picked::default()
        }
    }

    pub fn edges(edges: impl IntoIterator<Item = Edge>) -> Picked {
        Picked {
            edges: edges.into_iter().collect(),
            ..Picked::default()
        }
    }
}

/// How far to push faces, and which way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Push {
    /// Each the way it looks, this far.
    Out(f32),
    /// All of them by this much.
    By(Vec3),
}

impl MeshFace {
    /// A new face that wears what `like` does: its texture carried on if the
    /// two lie the same way, and laid afresh at the same size if not.
    pub(super) fn like(like: &MeshFace, indices: Vec<u32>, points: &[Vec3], was: Vec3) -> MeshFace {
        let normal = polygon_normal(points);
        let mut face = MeshFace {
            id: 0,
            indices,
            ..like.clone()
        };
        if normal.dot(was) < FLAT_TOGETHER {
            let dist = points.first().map_or(0.0, |p| normal.dot(*p));
            let (mut u, mut v) = default_axes_for_plane(&Plane::new(normal, dist), 0.25);
            u.scale = like.uaxis.safe_scale().abs();
            v.scale = like.vaxis.safe_scale().abs();
            (face.uaxis, face.vaxis) = (u, v);
        }
        face
    }

    /// Turn the texture as `turn` turns the surface, keeping the texel that
    /// was at `from` under `to`.
    fn carry_texture(&mut self, turn: Quat, from: Vec3, to: Vec3) {
        for axis in [&mut self.uaxis, &mut self.vaxis] {
            let texel = axis.project(from);
            axis.axis = turn * axis.axis;
            axis.offset += texel - axis.project(to);
        }
    }
}

impl Mesh {
    /// A new face over some corners, wearing what an existing one does.
    pub(super) fn face_like(&self, like: usize, indices: Vec<u32>) -> MeshFace {
        let points: Vec<Vec3> = indices.iter().map(|&i| self.vertices[i as usize]).collect();
        MeshFace::like(&self.faces[like], indices, &points, self.face_normal(like))
    }

    /// The corners of some faces, each once, lowest first.
    pub fn corners_of(&self, faces: &[usize]) -> Vec<u32> {
        faces
            .iter()
            .filter_map(|&f| self.faces.get(f))
            .flat_map(|f| f.indices.iter().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    // ---- moving -----------------------------------------------------------

    /// Move some corners. See [`Mesh::place_vertices`].
    pub fn move_vertices(&mut self, vertices: &[u32], delta: Vec3) -> Result<Picked, EditError> {
        self.place_vertices(vertices, |p| p + delta)
    }

    /// Put some corners somewhere else. Textures stay on the surface: a face
    /// that moves whole takes its texture along, and one that is tipped tips
    /// it too.
    ///
    /// Corners that land on other corners become one with them, and a face
    /// that leaves no room for is gone.
    pub fn place_vertices(
        &mut self,
        vertices: &[u32],
        to: impl Fn(Vec3) -> Vec3,
    ) -> Result<Picked, EditError> {
        if vertices.is_empty() {
            return Err(EditError::Nothing);
        }
        let mut out = self.clone();
        out.reshape(vertices, to);
        let picked = out.settle(Picked::vertices(vertices.iter().copied()))?;
        if self.is_closed() {
            // Pushed flat, or right through itself.
            let (was, is) = (self.volume(), out.volume());
            if is.abs() < 1e-2 || was * is < 0.0 {
                return Err(EditError::Flat);
            }
        }
        *self = out;
        Ok(picked)
    }

    /// What [`Mesh::place_vertices`] does, before what it leaves is tidied up.
    fn reshape(&mut self, vertices: &[u32], to: impl Fn(Vec3) -> Vec3) {
        let moved: BTreeSet<u32> = vertices.iter().copied().collect();
        let before = self.vertices.clone();
        for &v in &moved {
            if let Some(p) = self.vertices.get_mut(v as usize) {
                *p = tidy(to(*p));
            }
        }
        for i in 0..self.faces.len() {
            let indices = self.faces[i].indices.clone();
            if !indices.iter().any(|v| moved.contains(v)) {
                continue;
            }
            let old: Vec<Vec3> = indices.iter().map(|&v| before[v as usize]).collect();
            let new: Vec<Vec3> = indices.iter().map(|&v| self.vertices[v as usize]).collect();
            let (was, is) = (polygon_normal(&old), polygon_normal(&new));
            if was == Vec3::ZERO || is == Vec3::ZERO {
                continue;
            }
            let turn = if was.dot(is) > 0.999_999 {
                Quat::IDENTITY
            } else {
                Quat::from_rotation_arc(was, is)
            };
            // Held by a corner that stayed where it was, if there is one.
            let pin = indices
                .iter()
                .position(|v| !moved.contains(v))
                .unwrap_or_default();
            self.faces[i].carry_texture(turn, old[pin], new[pin]);
        }
    }

    /// Turn the whole mesh about a point, textures with it.
    pub fn rotate(&mut self, pivot: Vec3, rotation: Quat) {
        for v in &mut self.vertices {
            *v = tidy(pivot + rotation * (*v - pivot));
        }
        for face in &mut self.faces {
            face.carry_texture(rotation, pivot, pivot);
        }
    }

    /// Stretch the whole mesh away from a point. Textures stay as they lie in
    /// the world, so a wall pulled longer shows more of its texture and not a
    /// bigger one. A negative factor mirrors it, and it is still the right way
    /// out afterwards.
    pub fn scale(&mut self, anchor: Vec3, factor: Vec3) {
        for v in &mut self.vertices {
            *v = anchor + (*v - anchor) * factor;
        }
        if factor.x * factor.y * factor.z < 0.0 {
            for face in &mut self.faces {
                face.indices.reverse();
            }
        }
    }

    /// Give every face one material.
    pub fn set_material(&mut self, material: &str) {
        for face in &mut self.faces {
            face.material = material.to_string();
        }
    }

    // ---- growing ----------------------------------------------------------

    /// Push faces out of the mesh, with new faces around the sides of what is
    /// pushed. Faces that touch go together. A sheet pushed out of nothing
    /// keeps its back, and is a solid slab.
    pub fn extrude(&mut self, faces: &[usize], push: Push) -> Result<Picked, EditError> {
        if faces.is_empty() {
            return Err(EditError::Nothing);
        }
        let mut out = self.clone();
        let walks = self.walks();
        for island in self.islands(faces) {
            let inside: BTreeSet<usize> = island.iter().copied().collect();
            let mut shifts: BTreeMap<u32, Vec<Vec3>> = BTreeMap::new();
            for &f in &island {
                let normal = self.face_normal(f);
                for &v in &self.faces[f].indices {
                    let around = shifts.entry(v).or_default();
                    if !around.iter().any(|n| n.dot(normal) > FLAT_TOGETHER) {
                        around.push(normal);
                    }
                }
            }
            let mut lifted: HashMap<u32, u32> = HashMap::new();
            for (&v, normals) in &shifts {
                let by = match push {
                    Push::By(delta) => delta,
                    Push::Out(distance) => out_of(normals) * distance,
                };
                let p = tidy(self.vertices[v as usize] + by);
                out.vertices.push(p);
                lifted.insert(v, out.vertices.len() as u32 - 1);
            }

            let edge: Vec<(usize, u32, u32)> = island
                .iter()
                .flat_map(|&f| self.faces[f].walk().map(move |(a, b)| (f, a, b)))
                .filter(|(_, a, b)| walks.get(&(*b, *a)).is_none_or(|n| !inside.contains(n)))
                .collect();
            let sheet = edge.iter().all(|(_, a, b)| !walks.contains_key(&(*b, *a)));
            // A sheet pulled the way its back looks has its back for a front.
            let backwards = sheet
                && match push {
                    Push::Out(distance) => distance < 0.0,
                    Push::By(delta) => {
                        let all: Vec3 = island.iter().map(|&f| self.face_normal(f)).sum();
                        delta.dot(all) < 0.0
                    }
                };

            let mut made = Vec::new();
            if sheet {
                for &f in &island {
                    let mut back = self.faces[f].clone();
                    back.id = 0;
                    back.indices.reverse();
                    made.push(back);
                }
            }
            for &f in &island {
                for v in &mut out.faces[f].indices {
                    *v = lifted[v];
                }
                let points = out.face_points(&out.faces[f]);
                let (was, is) = (self.face_normal(f), polygon_normal(&points));
                if was != Vec3::ZERO && is != Vec3::ZERO {
                    let from = self.face_points(&self.faces[f])[0];
                    let turn = Quat::from_rotation_arc(was, is);
                    out.faces[f].carry_texture(turn, from, points[0]);
                }
            }
            for &(f, a, b) in &edge {
                let indices = vec![a, b, lifted[&b], lifted[&a]];
                let points: Vec<Vec3> = indices.iter().map(|&i| out.vertices[i as usize]).collect();
                let wears = &self.faces[f];
                made.push(MeshFace::like(wears, indices, &points, self.face_normal(f)));
            }
            if backwards {
                for face in &mut made {
                    face.indices.reverse();
                }
                for &f in &island {
                    out.faces[f].indices.reverse();
                }
            }
            out.faces.append(&mut made);
        }
        let picked = out.settle(Picked::faces(faces.iter().copied()))?;
        *self = out;
        Ok(picked)
    }

    /// Grow a new face out of each open edge. Pushed out, it carries on the
    /// way the face it grows from was going, and the corners between two such
    /// edges are mitred.
    pub fn extrude_edges(&mut self, edges: &[Edge], push: Push) -> Result<Picked, EditError> {
        if edges.is_empty() {
            return Err(EditError::Nothing);
        }
        let walks = self.walks();
        let mut ways: HashMap<u32, Vec<Vec3>> = HashMap::new();
        for &edge in edges {
            let (face, a, b) = open_way(&walks, edge).ok_or(EditError::Covered)?;
            let along = self.vertices[b as usize] - self.vertices[a as usize];
            let way = self.face_normal(face).cross(along).normalize_or_zero();
            for v in [a, b] {
                ways.entry(v).or_default().push(way);
            }
        }
        let shift = |v: u32| match push {
            Push::By(delta) => delta,
            Push::Out(distance) => out_of(&ways[&v]) * distance,
        };
        let mut out = self.clone();
        let mut lifted: HashMap<u32, u32> = HashMap::new();
        let mut grown = Vec::new();
        for &edge in edges {
            let (face, a, b) = open_way(&walks, edge).ok_or(EditError::Covered)?;
            let mut lift = |v: u32| {
                *lifted.entry(v).or_insert_with(|| {
                    out.vertices
                        .push(tidy(self.vertices[v as usize] + shift(v)));
                    out.vertices.len() as u32 - 1
                })
            };
            let (la, lb) = (lift(a), lift(b));
            grown.push(Edge::new(la, lb));
            let made = out.face_like(face, vec![b, a, la, lb]);
            out.faces.push(made);
        }
        let picked = out.settle(Picked::edges(grown))?;
        *self = out;
        Ok(picked)
    }

    /// Draw a smaller copy of each face inside it, `by` in from every edge,
    /// with new faces around it.
    pub fn inset(&mut self, faces: &[usize], by: f32) -> Result<Picked, EditError> {
        if faces.is_empty() {
            return Err(EditError::Nothing);
        }
        if by <= 0.0 {
            return Err(EditError::TooFar);
        }
        let mut out = self.clone();
        for &f in faces {
            let face = self.faces.get(f).ok_or(EditError::Nothing)?;
            let points = self.face_points(face);
            let inner = shrunk(&points, by).ok_or(EditError::TooFar)?;
            let first = out.vertices.len() as u32;
            out.vertices.extend(&inner);
            let n = face.indices.len() as u32;
            for (i, (a, b)) in face.walk().enumerate() {
                let i = i as u32;
                let ring = vec![a, b, first + (i + 1) % n, first + i];
                let made = out.face_like(f, ring);
                out.faces.push(made);
            }
            out.faces[f].indices = (first..first + n).collect();
        }
        let picked = out.settle(Picked::faces(faces.iter().copied()))?;
        *self = out;
        Ok(picked)
    }

    /// Turn faces to look the other way. All of a box's make it a room.
    pub fn flip_faces(&mut self, faces: &[usize]) -> Result<Picked, EditError> {
        if faces.is_empty() {
            return Err(EditError::Nothing);
        }
        for &f in faces {
            if let Some(face) = self.faces.get_mut(f) {
                face.indices.reverse();
            }
        }
        Ok(Picked::faces(faces.iter().copied()))
    }

    // ---- joining ----------------------------------------------------------

    /// Make one corner of several, in the middle of where they were.
    pub fn merge_vertices(&mut self, vertices: &[u32]) -> Result<Picked, EditError> {
        let gone: BTreeSet<u32> = vertices.iter().copied().collect();
        let keep = match gone.first() {
            Some(&first) if gone.len() > 1 => first,
            _ => return Err(EditError::Nothing),
        };
        let middle = gone
            .iter()
            .map(|&v| self.vertices[v as usize])
            .sum::<Vec3>()
            / gone.len() as f32;
        let mut out = self.clone();
        let all: Vec<u32> = gone.iter().copied().collect();
        out.reshape(&all, |_| middle);
        for face in &mut out.faces {
            for v in &mut face.indices {
                if gone.contains(v) {
                    *v = keep;
                }
            }
        }
        let picked = out.settle(Picked::vertices([keep]))?;
        *self = out;
        Ok(picked)
    }

    /// Make one face of several that touch and lie flat together.
    pub fn merge_faces(&mut self, faces: &[usize]) -> Result<Picked, EditError> {
        let inside: BTreeSet<usize> = faces.iter().copied().collect();
        let keep = match inside.first() {
            Some(&first) if inside.len() > 1 => first,
            _ => return Err(EditError::Nothing),
        };
        let normal = self.face_normal(keep);
        if inside
            .iter()
            .any(|&f| self.face_normal(f).dot(normal) < FLAT_TOGETHER)
        {
            return Err(EditError::Bent);
        }
        let steps: HashSet<(u32, u32)> =
            inside.iter().flat_map(|&f| self.faces[f].walk()).collect();
        let rim: Vec<(u32, u32)> = inside
            .iter()
            .flat_map(|&f| self.faces[f].walk())
            .filter(|&(a, b)| !steps.contains(&(b, a)))
            .collect();
        let mut rings = linked(&rim, |v| self.vertices[v as usize], normal);
        if rings.len() != 1 {
            return Err(EditError::Apart);
        }
        let mut out = self.clone();
        out.faces[keep].indices = rings.remove(0);
        for &f in inside.iter().skip(1) {
            out.faces[f].indices.clear();
        }
        out.drop_straight_corners(&out.faces[keep].indices.clone());
        let picked = out.settle(Picked::faces([keep]))?;
        *self = out;
        Ok(picked)
    }

    /// Take out corners that only mark a point along a straight edge.
    pub(super) fn drop_straight_corners(&mut self, corners: &[u32]) {
        for &v in corners {
            let at = self.vertices[v as usize];
            let straight = |indices: &[u32]| {
                let n = indices.len();
                let Some(i) = indices.iter().position(|&x| x == v) else {
                    return true;
                };
                let back = self.vertices[indices[(i + n - 1) % n] as usize] - at;
                let on = self.vertices[indices[(i + 1) % n] as usize] - at;
                n > 3 && back.normalize_or_zero().dot(on.normalize_or_zero()) < -0.999_99
            };
            if self.faces.iter().all(|f| straight(&f.indices)) {
                for face in &mut self.faces {
                    face.indices.retain(|&x| x != v);
                }
            }
        }
    }

    /// Join two faces by a tunnel with them for its ends, or two open edges
    /// by a face. A hole through a wall is a bridge between its two sides.
    pub fn bridge_faces(&mut self, one: usize, other: usize) -> Result<Picked, EditError> {
        let (Some(a), Some(b)) = (self.faces.get(one), self.faces.get(other)) else {
            return Err(EditError::Nothing);
        };
        let n = a.indices.len();
        if one == other || n != b.indices.len() {
            return Err(EditError::NoBridge);
        }
        let at = |v: u32| self.vertices[v as usize];
        let (a, b) = (a.indices.clone(), b.indices.clone());
        // Two faces that see each other go round opposite ways. Of the ways to
        // pair their corners up, the one that is the least twisted.
        let pair = |turn: usize, i: usize| b[(turn + n - i % n) % n];
        let turn = (0..n)
            .min_by(|&x, &y| {
                let length = |turn: usize| -> f32 {
                    (0..n)
                        .map(|i| at(a[i]).distance_squared(at(pair(turn, i))))
                        .sum()
                };
                length(x).total_cmp(&length(y))
            })
            .unwrap_or(0);
        let mut out = self.clone();
        let first = out.faces.len();
        for i in 0..n {
            let j = (i + 1) % n;
            let quad = vec![a[i], a[j], pair(turn, j), pair(turn, i)];
            let made = out.face_like(one, quad);
            out.faces.push(made);
        }
        out.faces[one].indices.clear();
        out.faces[other].indices.clear();
        let made = first..out.faces.len();
        let picked = out.settle(Picked::faces(made))?;
        *self = out;
        Ok(picked)
    }

    /// Put a face between two open edges.
    pub fn bridge_edges(&mut self, one: Edge, other: Edge) -> Result<Picked, EditError> {
        let walks = self.walks();
        let (Some((face, a, b)), Some((_, c, d))) =
            (open_way(&walks, one), open_way(&walks, other))
        else {
            return Err(EditError::NoBridge);
        };
        if one == other {
            return Err(EditError::NoBridge);
        }
        let mut out = self.clone();
        let mut indices = vec![b, a, d, c];
        indices.dedup();
        if indices.len() > 1 && indices.first() == indices.last() {
            indices.pop();
        }
        let made = out.face_like(face, indices);
        out.faces.push(made);
        let last = out.faces.len() - 1;
        let picked = out.settle(Picked::faces([last]))?;
        *self = out;
        Ok(picked)
    }

    /// One mesh out of several. Corners that are in the same place are one
    /// corner, and where two touch face to face there is nothing between them
    /// any more: two halves of a box make the box.
    pub fn join(meshes: &[&Mesh]) -> Result<Mesh, EditError> {
        let (first, rest) = match meshes {
            [first, rest @ ..] if !rest.is_empty() => (*first, rest),
            _ => return Err(EditError::Nothing),
        };
        let mut out = first.clone();
        for mesh in rest {
            let moved: Vec<u32> = mesh.vertices.iter().map(|&p| out.weld(p)).collect();
            for face in &mesh.faces {
                let mut face = face.clone();
                face.indices = face.indices.iter().map(|&v| moved[v as usize]).collect();
                out.faces.push(face);
            }
            if mesh.smoothing() > out.smoothing() {
                out.set("smoothing", kerosene_kv::format_float(mesh.smoothing()));
            }
        }
        // Faces back to back, and the edges around where they were.
        let ring = |f: &MeshFace| {
            let mut corners = f.indices.clone();
            corners.sort_unstable();
            corners
        };
        let mut by_ring: HashMap<Vec<u32>, Vec<usize>> = HashMap::new();
        for (i, face) in out.faces.iter().enumerate() {
            by_ring.entry(ring(face)).or_default().push(i);
        }
        let mut seams: Vec<Edge> = Vec::new();
        let mut inner: Vec<usize> = Vec::new();
        for (i, face) in out.faces.iter().enumerate() {
            let twins = &by_ring[&ring(face)];
            let facing = |j: usize| out.face_normal(i).dot(out.face_normal(j)) < 0.0;
            if twins.len() == 2 && twins.iter().any(|&j| j != i && facing(j)) {
                seams.extend(face.edges());
                inner.push(i);
            }
        }
        for i in inner {
            out.faces[i].indices.clear();
        }
        // A face that only the join had in two is one again. Kept by place, as
        // joining faces up renumbers the corners.
        seams.sort_unstable();
        seams.dedup();
        let seams: Vec<(Vec3, Vec3)> = seams
            .into_iter()
            .filter_map(|e| out.edge_points(e))
            .collect();
        out.settle(Picked::default())?;
        for (a, b) in seams {
            let &[a, b] = &out.faces_along(a, b)[..] else {
                continue;
            };
            let (x, y) = (&out.faces[a], &out.faces[b]);
            if x.material == y.material && x.uaxis == y.uaxis && x.vaxis == y.vaxis {
                // Refused for two that only meet at an angle, which is right.
                let _ = out.merge_faces(&[a, b]);
            }
        }
        Ok(out)
    }

    // ---- taking out -------------------------------------------------------

    /// Take faces out, leaving a hole.
    pub fn delete_faces(&mut self, faces: &[usize]) -> Result<(), EditError> {
        if faces.is_empty() {
            return Err(EditError::Nothing);
        }
        let mut out = self.clone();
        for &f in faces {
            if let Some(face) = out.faces.get_mut(f) {
                face.indices.clear();
            }
        }
        out.settle(Picked::default())?;
        *self = out;
        Ok(())
    }

    /// Take edges out, making one face of the two beside each. Edges at a
    /// bend stay.
    pub fn delete_edges(&mut self, edges: &[Edge]) -> Result<Picked, EditError> {
        let mut out = self.clone();
        let mut gone = 0;
        for &edge in edges {
            let (a, b) = self.edge_points(edge).ok_or(EditError::Nothing)?;
            let sides = out.faces_along(a, b);
            if sides.len() == 2 {
                out.merge_faces(&sides)?;
                gone += 1;
            }
        }
        if gone == 0 {
            return Err(EditError::Nothing);
        }
        *self = out;
        Ok(Picked::default())
    }

    /// The faces with an edge between two places.
    fn faces_along(&self, a: Vec3, b: Vec3) -> Vec<usize> {
        let at = |v: u32| self.vertices[v as usize];
        (0..self.faces.len())
            .filter(|&f| {
                self.faces[f]
                    .walk()
                    .any(|(x, y)| (at(x), at(y)) == (a, b) || (at(x), at(y)) == (b, a))
            })
            .collect()
    }

    /// Take corners out, and every face that used one.
    pub fn delete_vertices(&mut self, vertices: &[u32]) -> Result<(), EditError> {
        let faces: Vec<usize> = (0..self.faces.len())
            .filter(|&f| self.faces[f].indices.iter().any(|v| vertices.contains(v)))
            .collect();
        self.delete_faces(&faces)
    }

    // ---- keeping it sound --------------------------------------------------

    /// Put the mesh back in order after a change: corners that have come
    /// together are one corner, faces with no area left are gone, and so are
    /// corners nothing uses. `picked` is renumbered to match.
    pub(super) fn settle(&mut self, mut picked: Picked) -> Result<Picked, EditError> {
        let mut same: Vec<u32> = (0..self.vertices.len() as u32).collect();
        let mut places: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
        for (i, p) in self.vertices.iter().enumerate() {
            // Looked for in the neighbouring cells too: two corners a hair
            // apart can be on two sides of a cell's wall.
            let cell = (*p / (SAME_PLACE * 2.0)).floor().as_ivec3().to_array();
            let found = (0..27).find_map(|n| {
                let near = [
                    cell[0] + n % 3 - 1,
                    cell[1] + n / 3 % 3 - 1,
                    cell[2] + n / 9 - 1,
                ];
                places.get(&near)?.iter().copied().find(|&j| {
                    self.vertices[j as usize].distance_squared(*p) <= SAME_PLACE * SAME_PLACE
                })
            });
            match found {
                Some(j) => same[i] = j,
                None => places.entry(cell).or_default().push(i as u32),
            }
        }

        let area = |face: &MeshFace, vertices: &[Vec3]| {
            let points: Vec<Vec3> = face.indices.iter().map(|&i| vertices[i as usize]).collect();
            polygon_area(&points)
        };
        let mut thin = Vec::new();
        for (i, face) in self.faces.iter_mut().enumerate() {
            for v in &mut face.indices {
                *v = same[*v as usize];
            }
            face.indices.dedup();
            while face.indices.len() > 1 && face.indices.first() == face.indices.last() {
                face.indices.pop();
            }
            if face.indices.len() < 3 {
                face.indices.clear();
            } else if area(face, &self.vertices) < LEAST_AREA {
                thin.push(i);
            }
        }
        for i in thin {
            if area(&self.faces[i], &self.vertices) < LEAST_AREA {
                self.absorb(i);
            }
        }
        let mut kept: Vec<Option<usize>> = Vec::with_capacity(self.faces.len());
        let mut faces = Vec::with_capacity(self.faces.len());
        for face in std::mem::take(&mut self.faces) {
            if face.indices.is_empty() {
                kept.push(None);
            } else {
                kept.push(Some(faces.len()));
                faces.push(face);
            }
        }
        if faces.is_empty() {
            return Err(EditError::Flat);
        }
        self.faces = faces;

        let mut number: Vec<Option<u32>> = vec![None; self.vertices.len()];
        let mut used = vec![false; self.vertices.len()];
        for &v in self.faces.iter().flat_map(|f| &f.indices) {
            used[v as usize] = true;
        }
        let mut vertices = Vec::new();
        for (i, p) in self.vertices.iter().enumerate() {
            if used[i] {
                number[i] = Some(vertices.len() as u32);
                vertices.push(*p);
            }
        }
        self.vertices = vertices;
        for v in self.faces.iter_mut().flat_map(|f| &mut f.indices) {
            *v = number[*v as usize].expect("a corner a face uses was kept");
        }

        let renumber = |v: u32| number[same[v as usize] as usize];
        picked.vertices = picked
            .vertices
            .iter()
            .filter_map(|&v| renumber(v))
            .collect();
        picked.vertices.sort_unstable();
        picked.vertices.dedup();
        picked.edges = picked
            .edges
            .iter()
            .filter_map(|e| Some(Edge::new(renumber(e.0)?, renumber(e.1)?)))
            .filter(|e| e.0 != e.1)
            .collect();
        picked.edges.sort_unstable();
        picked.edges.dedup();
        picked.faces = picked.faces.iter().filter_map(|&f| kept[f]).collect();
        Ok(picked)
    }

    /// Take out a face too thin to be one, giving its corners to the face
    /// along its longest side so that no crack is left where it was.
    fn absorb(&mut self, thin: usize) {
        let face = std::mem::take(&mut self.faces[thin].indices);
        let n = face.len();
        let length = |i: usize| {
            let (a, b) = (face[i], face[(i + 1) % n]);
            self.vertices[a as usize].distance_squared(self.vertices[b as usize])
        };
        let Some(i) = (0..n).max_by(|&x, &y| length(x).total_cmp(&length(y))) else {
            return;
        };
        let (a, b) = (face[i], face[(i + 1) % n]);
        for beside in &mut self.faces {
            let Some(at) = beside.walk().position(|step| step == (b, a)) else {
                continue;
            };
            let rest = (2..n).map(|k| face[(i + k) % n]);
            beside.indices.splice(at + 1..at + 1, rest);
            return;
        }
    }
}

/// The way an open edge is walked by the one face it has.
fn open_way(walks: &HashMap<(u32, u32), usize>, edge: Edge) -> Option<(usize, u32, u32)> {
    match (walks.get(&(edge.0, edge.1)), walks.get(&(edge.1, edge.0))) {
        (Some(&f), None) => Some((f, edge.0, edge.1)),
        (None, Some(&f)) => Some((f, edge.1, edge.0)),
        _ => None,
    }
}

/// Where a corner goes for everything it belongs to, which looks along
/// `normals`, to move one unit out.
fn out_of(normals: &[Vec3]) -> Vec3 {
    let way = normals.iter().copied().sum::<Vec3>().normalize_or_zero();
    let least = normals.iter().map(|n| n.dot(way)).fold(1.0, f32::min);
    // At a sharp ridge that is a very long way; twice is enough.
    way / least.max(0.5)
}

/// A polygon with every edge moved `by` into it, or `None` if there is not
/// that much of it.
pub(super) fn shrunk(points: &[Vec3], by: f32) -> Option<Vec<Vec3>> {
    let normal = polygon_normal(points);
    let n = points.len();
    let inward = |i: usize| {
        (points[(i + 1) % n] - points[i])
            .normalize_or_zero()
            .cross(normal)
    };
    let inner: Vec<Vec3> = (0..n)
        .map(|i| {
            let (a, b) = (inward((i + n - 1) % n), inward(i));
            points[i] + (a + b) * (by / (1.0 + a.dot(b)).max(0.05))
        })
        .collect();
    let sound = (0..n).all(|i| {
        let j = (i + 1) % n;
        (inner[j] - inner[i]).dot(points[j] - points[i]) > 0.0
    });
    (sound && polygon_area(&inner) >= LEAST_AREA).then_some(inner)
}

/// Steps from corner to corner, linked up into closed rings. Where a ring
/// could go on two ways it takes the sharpest turn, as seen with `normal`
/// pointing at you, which keeps rings that touch at a corner apart.
pub(super) fn linked(
    steps: &[(u32, u32)],
    at: impl Fn(u32) -> Vec3,
    normal: Vec3,
) -> Vec<Vec<u32>> {
    let mut on: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(a, b) in steps {
        on.entry(a).or_default().push(b);
    }
    let mut rings = Vec::new();
    while let Some((&start, _)) = on.iter().find(|(_, to)| !to.is_empty()) {
        let mut ring = vec![start];
        let (mut last, mut here) = (None, start);
        loop {
            let Some(ways) = on.get_mut(&here).filter(|w| !w.is_empty()) else {
                // Steps that lead nowhere are no ring.
                ring.clear();
                break;
            };
            let pick = match last {
                Some(last) if ways.len() > 1 => {
                    let came = (at(here) - at(last)).normalize_or_zero();
                    let turn = |to: u32| {
                        let goes = (at(to) - at(here)).normalize_or_zero();
                        came.cross(goes).dot(normal).atan2(came.dot(goes))
                    };
                    (0..ways.len())
                        .min_by(|&x, &y| turn(ways[x]).total_cmp(&turn(ways[y])))
                        .unwrap_or(0)
                }
                _ => 0,
            };
            let next = ways.swap_remove(pick);
            if next == start {
                break;
            }
            ring.push(next);
            (last, here) = (Some(here), next);
        }
        if ring.len() >= 3 {
            rings.push(ring);
        }
    }
    rings
}
