// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Cutting a mesh: in two along a plane, by the shape of another, into a
//! shell, or only its faces, by a loop round it or a line across one.

use super::edit::linked;
use super::{
    Edge, EditError, Mesh, MeshFace, Picked, is_flat_and_convex, polygon_normal, triangulate,
};
use kerosene_math::{Plane, Vec3};
use std::collections::{BTreeSet, HashMap, HashSet};

/// How near a plane a corner can be and be on it.
const ON_PLANE: f32 = 0.01;

impl Mesh {
    /// Cut the mesh in two along a plane: what is behind it, and what is in
    /// front. Either is `None` if there is nothing of it there.
    ///
    /// The halves of a closed mesh are closed, and go by the same numbers as
    /// each other until [`crate::Map::renumber`] says otherwise. The cut end wears what the
    /// face that looks most nearly the same way does, so a clipped wall is
    /// wall all round.
    pub fn clip(&self, plane: &Plane) -> (Option<Mesh>, Option<Mesh>) {
        let sides: Vec<i8> = self
            .vertices
            .iter()
            .map(|p| match plane.distance_to(*p) {
                d if d > ON_PLANE => 1,
                d if d < -ON_PLANE => -1,
                _ => 0,
            })
            .collect();
        if sides.iter().all(|&s| s <= 0) {
            return (Some(self.clone()), None);
        }
        if sides.iter().all(|&s| s >= 0) {
            return (None, Some(self.clone()));
        }

        let mut cut = Cut {
            plane,
            sides,
            vertices: self.vertices.clone(),
            crossings: HashMap::new(),
        };
        let (mut behind, mut front) = (Vec::new(), Vec::new());
        for (i, face) in self.faces.iter().enumerate() {
            if face.indices.iter().all(|&v| cut.sides[v as usize] == 0) {
                // Lying along the cut: part of whichever half it is the
                // surface of.
                if self.face_normal(i).dot(plane.normal) > 0.0 {
                    behind.push(face.clone());
                } else {
                    front.push(face.clone());
                }
                continue;
            }
            // The first piece of it in each half goes by its number.
            let mut ids = [face.id; 2];
            for piece in cut.simple_pieces(&face.indices) {
                let (b, f) = cut.split(&piece);
                for ((indices, half), id) in [(b, &mut behind), (f, &mut front)]
                    .into_iter()
                    .zip(&mut ids)
                {
                    if indices.len() >= 3 {
                        half.push(MeshFace {
                            id: std::mem::take(id),
                            indices,
                            ..face.clone()
                        });
                    }
                }
            }
        }

        let closed = self.is_closed();
        let half = |faces: Vec<MeshFace>, out: Vec3| {
            let mut mesh = Mesh {
                vertices: cut.vertices.clone(),
                faces,
                ..self.clone()
            };
            if closed {
                let like = self.face_facing(out)?;
                mesh.cap(out, &self.faces[like], self.face_normal(like));
            }
            mesh.settle(Picked::default()).ok()?;
            let size = mesh.bounds().size();
            let sliver = if closed {
                size.min_element() < 1e-3 || mesh.volume().abs() < 1e-3
            } else {
                size.max_element() < 1e-3
            };
            (!sliver).then_some(mesh)
        };
        (half(behind, plane.normal), half(front, -plane.normal))
    }

    /// Close every hole that lies flat across `out`, with faces that look
    /// that way and wear what `like` does, which looks along `looks`.
    fn cap(&mut self, out: Vec3, like: &MeshFace, looks: Vec3) {
        let walked: HashSet<(u32, u32)> = self.faces.iter().flat_map(MeshFace::walk).collect();
        let mut rim: Vec<(u32, u32)> = walked
            .iter()
            .filter(|&&(a, b)| !walked.contains(&(b, a)))
            .map(|&(a, b)| (b, a))
            .collect();
        rim.sort_unstable();
        let at = |v: u32| self.vertices[v as usize];
        let points = |ring: &[u32]| ring.iter().map(|&v| at(v)).collect::<Vec<_>>();
        let (outer, mut holes): (Vec<_>, Vec<_>) = linked(&rim, at, out)
            .into_iter()
            .partition(|ring| polygon_normal(&points(ring)).dot(out) > 0.0);

        let mut caps = Vec::new();
        for ring in outer {
            let within: Vec<Vec<u32>> = {
                let outline = points(&ring);
                let (inside, rest) = holes
                    .into_iter()
                    .partition(|hole: &Vec<u32>| contains(&outline, at(hole[0]), out));
                holes = rest;
                inside
            };
            match &within[..] {
                [] => caps.push(ring),
                // The end of a pipe: a ring of four-sided faces.
                [hole] if hole.len() == ring.len() => {
                    let n = ring.len();
                    let pair = |turn: usize, i: usize| hole[(turn + n - i % n) % n];
                    let turn = (0..n)
                        .min_by(|&x, &y| {
                            let far = |t: usize| -> f32 {
                                (0..n)
                                    .map(|i| at(ring[i]).distance_squared(at(pair(t, i))))
                                    .sum()
                            };
                            far(x).total_cmp(&far(y))
                        })
                        .unwrap_or(0);
                    for i in 0..n {
                        caps.push(vec![
                            ring[i],
                            ring[(i + 1) % n],
                            pair(turn, i + 1),
                            pair(turn, i),
                        ]);
                    }
                }
                _ => {
                    let ring = keyholed(ring, within, at);
                    let outline = points(&ring);
                    caps.extend(
                        triangulate(&outline)
                            .into_iter()
                            .map(|t| t.map(|i| ring[i]).to_vec()),
                    );
                }
            }
        }
        for indices in caps {
            let points = points(&indices);
            self.faces
                .push(MeshFace::like(like, indices, &points, looks));
        }
    }

    /// What is left once `carver` has been taken out of it: nothing if it is
    /// all inside, one untouched copy if they do not meet, and otherwise a
    /// piece for each side of the carver there is something beyond.
    pub fn subtract(&self, carver: &Mesh) -> Result<Vec<Mesh>, EditError> {
        if !carver.is_closed() || !carver.is_convex() {
            return Err(EditError::NotConvex);
        }
        if !self.bounds().intersects(&carver.bounds()) {
            return Ok(vec![self.clone()]);
        }
        let mut pieces = Vec::new();
        let mut left = Some(self.clone());
        for plane in carver.planes() {
            let Some(current) = left else {
                break;
            };
            let (behind, front) = current.clip(&plane);
            pieces.extend(front);
            left = behind;
        }
        if left.is_none() && pieces.len() == 1 {
            // Nothing of it was inside after all, so nothing was cut.
            return Ok(vec![self.clone()]);
        }
        Ok(pieces)
    }

    /// Whether any of this mesh is inside a closed, convex one.
    pub fn reaches_into(&self, carver: &Mesh) -> bool {
        if !self.bounds().intersects(&carver.bounds()) {
            return false;
        }
        let mut left = Some(self.clone());
        for plane in carver.planes() {
            left = left.and_then(|m| m.clip(&plane).0);
        }
        left.is_some()
    }

    /// The mesh as a shell of separate walls, `thickness` thick. Negative
    /// puts the walls outside, and leaves the shape itself as the room.
    pub fn hollow(&self, thickness: f32) -> Result<Vec<Mesh>, EditError> {
        let solid = self.to_solid().ok_or(EditError::NotConvex)?;
        let walls: Vec<Mesh> = solid
            .hollow(thickness)
            .iter()
            .map(Mesh::from_solid)
            .collect();
        if walls.len() < 2 {
            return Err(EditError::TooFar);
        }
        Ok(walls)
    }

    // ---- cutting faces ----------------------------------------------------

    /// Cut a ring of faces across, all the way round from one edge: `cuts`
    /// new edges, spread evenly, or a single one `at` a place along it.
    ///
    /// The ring goes from each four-sided face to the one opposite, and stops
    /// at the first face that has no opposite side.
    pub fn loop_cut(&mut self, edge: Edge, cuts: u32, at: f32) -> Result<Picked, EditError> {
        let walks = self.walks();
        let cuts = cuts.clamp(1, 64);
        // The edges crossed, each with its near end first, and the faces
        // between one and the next.
        let mut rungs = vec![(edge.0, edge.1)];
        let mut crossed: Vec<usize> = Vec::new();
        let mut ring = false;
        for way in [(edge.0, edge.1), (edge.1, edge.0)] {
            let mut here = way;
            while let Some(&face) = walks.get(&here) {
                let indices = &self.faces[face].indices;
                if indices.len() != 4 || crossed.contains(&face) {
                    break;
                }
                let i = indices.iter().position(|&v| v == here.0).unwrap_or(0);
                // The face goes here.0, here.1, c, d: the far side is c-d.
                let (c, d) = (indices[(i + 2) % 4], indices[(i + 3) % 4]);
                crossed.push(face);
                // Near ends stay together: `d` is beside here.0.
                let forward = way.0 == edge.0;
                let rung = if forward { (d, c) } else { (c, d) };
                if Edge::new(c, d) == edge {
                    ring = true;
                    break;
                }
                rungs.push(rung);
                here = (d, c);
            }
            if ring {
                break;
            }
        }
        if !walks.contains_key(&(edge.0, edge.1)) && !walks.contains_key(&(edge.1, edge.0)) {
            return Err(EditError::Nothing);
        }

        let mut out = self.clone();
        let mut marks: HashMap<Edge, (u32, Vec<u32>)> = HashMap::new();
        for &(a, b) in &rungs {
            let (pa, pb) = (self.vertices[a as usize], self.vertices[b as usize]);
            let new: Vec<u32> = (1..=cuts)
                .map(|i| {
                    let t = if cuts == 1 {
                        at.clamp(0.01, 0.99)
                    } else {
                        i as f32 / (cuts + 1) as f32
                    };
                    out.vertices.push(pa.lerp(pb, t));
                    out.vertices.len() as u32 - 1
                })
                .collect();
            marks.insert(Edge::new(a, b), (a, new));
        }
        let along = |a: u32, b: u32| -> Option<Vec<u32>> {
            let (near, new) = marks.get(&Edge::new(a, b))?;
            let mut new = new.clone();
            if *near != a {
                new.reverse();
            }
            Some(new)
        };
        let mut made = Vec::new();
        let mut edges = Vec::new();
        for (f, face) in self.faces.iter().enumerate() {
            if crossed.contains(&f) {
                let n = face.indices.len();
                let i = (0..n)
                    .find(|&i| {
                        marks.contains_key(&Edge::new(face.indices[i], face.indices[(i + 1) % n]))
                    })
                    .expect("a crossed face has a cut edge");
                let [a, b, c, d] = [0, 1, 2, 3].map(|k| face.indices[(i + k) % 4]);
                let (Some(one), Some(two)) = (along(a, b), along(d, c)) else {
                    continue;
                };
                // Across the face in strips, from a-d to b-c.
                let near: Vec<u32> = std::iter::once(a).chain(one).chain([b]).collect();
                let far: Vec<u32> = std::iter::once(d).chain(two).chain([c]).collect();
                for k in 0..near.len() - 1 {
                    let indices = vec![near[k], near[k + 1], far[k + 1], far[k]];
                    if k == 0 {
                        out.faces[f].indices = indices;
                    } else {
                        edges.push(Edge::new(near[k], far[k]));
                        made.push(MeshFace {
                            id: 0,
                            indices,
                            ..face.clone()
                        });
                    }
                }
            } else {
                // Where the ring stops, the face beyond gets the corner only.
                let mut indices = Vec::with_capacity(face.indices.len());
                for (a, b) in face.walk() {
                    indices.push(a);
                    indices.extend(along(a, b).into_iter().flatten());
                }
                out.faces[f].indices = indices;
            }
        }
        if edges.is_empty() {
            return Err(EditError::Nothing);
        }
        out.faces.append(&mut made);
        let picked = out.settle(Picked::edges(edges))?;
        if self.is_closed() && !out.is_closed() {
            // A ring that runs over itself cannot be cut in one go.
            return Err(EditError::TooFar);
        }
        *self = out;
        Ok(picked)
    }

    /// Put a corner part of the way along an edge, in every face that has it.
    pub fn split_edge(&mut self, edge: Edge, t: f32) -> Result<Picked, EditError> {
        let (a, b) = self.edge_points(edge).ok_or(EditError::Nothing)?;
        if !(0.0..1.0).contains(&t) || t <= 0.0 {
            return Err(EditError::TooFar);
        }
        self.vertices.push(a.lerp(b, t));
        let new = self.vertices.len() as u32 - 1;
        for face in &mut self.faces {
            let n = face.indices.len();
            if let Some(i) =
                (0..n).find(|&i| Edge::new(face.indices[i], face.indices[(i + 1) % n]) == edge)
            {
                face.indices.insert(i + 1, new);
            }
        }
        Ok(Picked::vertices([new]))
    }

    /// Cut each face that has two or more of these corners from one to the
    /// next.
    pub fn connect(&mut self, vertices: &[u32]) -> Result<Picked, EditError> {
        let chosen: HashSet<u32> = vertices.iter().copied().collect();
        let mut edges = Vec::new();
        for f in 0..self.faces.len() {
            let indices = self.faces[f].indices.clone();
            let n = indices.len();
            let marks: Vec<usize> = (0..n).filter(|&i| chosen.contains(&indices[i])).collect();
            if marks.len() < 2 {
                continue;
            }
            let mut middle = Vec::new();
            let mut cut_off = Vec::new();
            for (k, &from) in marks.iter().enumerate() {
                let to = marks[(k + 1) % marks.len()];
                let steps = (to + n - from) % n;
                middle.push(indices[from]);
                // Two corners next to each other already have their edge.
                if steps > 1 && n - steps > 1 {
                    let edge = Edge::new(indices[from], indices[to]);
                    if !edges.contains(&edge) {
                        edges.push(edge);
                    }
                    cut_off.push(
                        (0..=steps)
                            .map(|s| indices[(from + s) % n])
                            .collect::<Vec<u32>>(),
                    );
                }
            }
            if middle.len() >= 3 {
                cut_off.insert(0, middle);
            }
            if cut_off.len() < 2 {
                continue;
            }
            let mut cut_off = cut_off.into_iter();
            self.faces[f].indices = cut_off.next().expect("there are at least two");
            for indices in cut_off {
                let face = MeshFace {
                    id: 0,
                    indices,
                    ..self.faces[f].clone()
                };
                self.faces.push(face);
            }
        }
        if edges.is_empty() {
            return Err(EditError::Nothing);
        }
        Ok(Picked::edges(edges))
    }

    /// Split edges in the middle, and cut the faces between from one middle
    /// to the next.
    pub fn split_edges(&mut self, edges: &[Edge]) -> Result<Picked, EditError> {
        if edges.is_empty() {
            return Err(EditError::Nothing);
        }
        let mut out = self.clone();
        let mut middles = Vec::new();
        for &edge in edges {
            middles.extend(out.split_edge(edge, 0.5)?.vertices);
        }
        let mut picked = Picked::vertices(middles.iter().copied());
        if let Ok(cut) = out.connect(&middles) {
            picked.edges = cut.edges;
        }
        *self = out;
        Ok(picked)
    }

    /// Cut each face into four-sided ones around its middle, as many as it
    /// has corners.
    pub fn split_faces(&mut self, faces: &[usize]) -> Result<Picked, EditError> {
        if faces.is_empty() {
            return Err(EditError::Nothing);
        }
        let mut out = self.clone();
        let chosen: BTreeSet<usize> = faces.iter().copied().collect();
        let centres: Vec<(usize, Vec3, Vec<u32>)> = chosen
            .iter()
            .filter(|&&f| f < self.faces.len())
            .map(|&f| (f, self.face_centre(f), self.faces[f].indices.clone()))
            .collect();
        let edges: BTreeSet<Edge> = chosen
            .iter()
            .filter_map(|&f| self.faces.get(f))
            .flat_map(MeshFace::edges)
            .collect();
        let mut middle: HashMap<Edge, u32> = HashMap::new();
        for edge in edges {
            let new = out.split_edge(edge, 0.5)?;
            middle.insert(edge, new.vertices[0]);
        }
        let mut picked = Vec::new();
        for (f, centre, corners) in centres {
            out.vertices.push(centre);
            let centre = out.vertices.len() as u32 - 1;
            let n = corners.len();
            for i in 0..n {
                let (prev, here, next) =
                    (corners[(i + n - 1) % n], corners[i], corners[(i + 1) % n]);
                let indices = vec![
                    middle[&Edge::new(prev, here)],
                    here,
                    middle[&Edge::new(here, next)],
                    centre,
                ];
                if i == 0 {
                    out.faces[f].indices = indices;
                    picked.push(f);
                } else {
                    let face = MeshFace {
                        id: 0,
                        indices,
                        ..out.faces[f].clone()
                    };
                    out.faces.push(face);
                    picked.push(out.faces.len() - 1);
                }
            }
        }
        *self = out;
        Ok(Picked::faces(picked))
    }
}

/// A cut under way.
struct Cut<'a> {
    plane: &'a Plane,
    /// Which side of the plane each corner is on.
    sides: Vec<i8>,
    vertices: Vec<Vec3>,
    /// Where each edge crosses, once however many faces have it.
    crossings: HashMap<Edge, u32>,
}

impl Cut<'_> {
    /// The face, or its triangles if the plane goes through it more than
    /// once.
    fn simple_pieces(&self, indices: &[u32]) -> Vec<Vec<u32>> {
        let points: Vec<Vec3> = indices.iter().map(|&v| self.vertices[v as usize]).collect();
        let side = |i: usize| self.sides[indices[i % indices.len()] as usize];
        let off: Vec<i8> = (0..indices.len()).map(side).filter(|&s| s != 0).collect();
        let turns = (0..off.len())
            .filter(|&i| off[i] != off[(i + 1) % off.len()])
            .count();
        let along = (0..indices.len()).any(|i| side(i) == 0 && side(i + 1) == 0);
        if turns == 0 || (turns == 2 && !along) || is_flat_and_convex(&points) {
            return vec![indices.to_vec()];
        }
        triangulate(&points)
            .into_iter()
            .map(|t| t.map(|i| indices[i]).to_vec())
            .collect()
    }

    /// What of a face is behind the plane, and what in front.
    fn split(&mut self, indices: &[u32]) -> (Vec<u32>, Vec<u32>) {
        let n = indices.len();
        let side = |sides: &[i8], i: usize| sides[indices[i % n] as usize];
        let any = |sides: &[i8], s: i8| (0..n).any(|i| side(sides, i) == s);
        if !any(&self.sides, 1) {
            return (indices.to_vec(), Vec::new());
        }
        if !any(&self.sides, -1) {
            return (Vec::new(), indices.to_vec());
        }
        let (mut behind, mut front) = (Vec::new(), Vec::new());
        for i in 0..n {
            let (here, next) = (indices[i], indices[(i + 1) % n]);
            let (s, t) = (side(&self.sides, i), side(&self.sides, i + 1));
            let before = side(&self.sides, i + n - 1);
            match s {
                -1 => behind.push(here),
                1 => front.push(here),
                // A corner that only touches the plane belongs to the half
                // that it is a corner of.
                _ => {
                    if before < 0 || t < 0 {
                        behind.push(here);
                    }
                    if before > 0 || t > 0 {
                        front.push(here);
                    }
                }
            }
            if s * t < 0 {
                let new = self.crossing(Edge::new(here, next));
                behind.push(new);
                front.push(new);
            }
        }
        (behind, front)
    }

    fn crossing(&mut self, edge: Edge) -> u32 {
        if let Some(&v) = self.crossings.get(&edge) {
            return v;
        }
        let (a, b) = (
            self.vertices[edge.0 as usize],
            self.vertices[edge.1 as usize],
        );
        let (da, db) = (self.plane.distance_to(a), self.plane.distance_to(b));
        self.vertices.push(super::tidy(a.lerp(b, da / (da - db))));
        self.sides.push(0);
        let v = self.vertices.len() as u32 - 1;
        self.crossings.insert(edge, v);
        v
    }
}

/// Whether a point on the polygon's plane is inside it.
fn contains(polygon: &[Vec3], p: Vec3, normal: Vec3) -> bool {
    let u = normal.any_orthonormal_vector();
    let v = normal.cross(u);
    let flat = |q: Vec3| ((q - p).dot(u), (q - p).dot(v));
    let mut inside = false;
    for (i, &a) in polygon.iter().enumerate() {
        let ((ax, ay), (bx, by)) = (flat(a), flat(polygon[(i + 1) % polygon.len()]));
        if (ay > 0.0) != (by > 0.0) && ax + (bx - ax) * (-ay / (by - ay)) > 0.0 {
            inside = !inside;
        }
    }
    inside
}

/// One outline out of an outline with holes in it, by a slit to each hole.
fn keyholed(mut ring: Vec<u32>, mut holes: Vec<Vec<u32>>, at: impl Fn(u32) -> Vec3) -> Vec<u32> {
    while !holes.is_empty() {
        let mut slits: Vec<(f32, usize, usize, usize)> = Vec::new();
        for (i, &a) in ring.iter().enumerate() {
            for (h, hole) in holes.iter().enumerate() {
                for (j, &b) in hole.iter().enumerate() {
                    slits.push((at(a).distance_squared(at(b)), i, h, j));
                }
            }
        }
        slits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let clear = |i: usize, h: usize, j: usize| {
            let (a, b) = (ring[i], holes[h][j]);
            std::iter::once(&ring).chain(&holes).all(|ring| {
                (0..ring.len()).all(|k| {
                    let (c, d) = (ring[k], ring[(k + 1) % ring.len()]);
                    let touch = [c, d].iter().any(|&v| {
                        at(v).distance_squared(at(a)) < 1e-6 || at(v).distance_squared(at(b)) < 1e-6
                    });
                    touch || !cross(at(a), at(b), at(c), at(d))
                })
            })
        };
        let &(_, i, h, j) = slits
            .iter()
            .find(|&&(_, i, h, j)| clear(i, h, j))
            .unwrap_or(&slits[0]);
        let hole = holes.swap_remove(h);
        let mut joined = ring[..=i].to_vec();
        joined.extend(&hole[j..]);
        joined.extend(&hole[..=j]);
        joined.extend(&ring[i..]);
        ring = joined;
    }
    ring
}

/// Whether two stretches on one plane cross.
fn cross(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> bool {
    let sides = |p: Vec3, q: Vec3, r: Vec3, s: Vec3| {
        let line = q - p;
        line.cross(r - p).dot(line.cross(s - p)) < 0.0
    };
    sides(a, b, c, d) && sides(c, d, a, b)
}
