// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The compiler's working form of a mesh.
//!
//! Faces become flat convex *pieces*, which is what everything downstream can
//! cut, light and triangulate; the mesh's materials become contents; and two
//! questions are answered that decide how it is treated from here on. Is it
//! *closed*, with an inside? And is it *convex*?

use crate::brush::{Warning, resolve_contents_of};
use crate::material;
use kerosene_map::{Mesh, TextureAxis, WalkmapRule, polygon_normal};
use kerosene_math::{Aabb, Plane, Vec3, Winding, snap_normal};
use kerosene_world::contents;
use std::collections::HashMap;

/// How one face of a mesh is dressed.
#[derive(Clone, Debug)]
pub struct Look {
    /// Into the world's materials.
    pub material: u32,
    pub uaxis: TextureAxis,
    pub vaxis: TextureAxis,
    pub lightmap_scale: f32,
    pub walkmap: WalkmapRule,
    /// Whether it is ever drawn: most of `tools/` is not.
    pub drawn: bool,
    /// [`kerosene_world::surf`].
    pub surface: u32,
}

/// A flat convex part of a face.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Clockwise from the front.
    pub winding: Winding,
    /// The smooth normal at each corner, or `None` where the face is flat.
    pub normals: Option<Vec<Vec3>>,
    pub plane: Plane,
    /// Into [`Shape::looks`].
    pub look: usize,
    /// What is left once the parts inside other shapes are cut away.
    pub fragments: Vec<Winding>,
}

/// A mesh on its way through the compiler.
#[derive(Clone, Debug)]
pub struct Shape {
    /// The mesh's id, for messages that point back at it.
    pub id: u32,
    /// 0 for the world, then one for each entity that has geometry.
    pub slot: usize,
    pub section: u16,
    pub contents: u32,
    pub bounds: Aabb,
    pub pieces: Vec<Piece>,
    pub looks: Vec<Look>,
    /// Every edge has a face on both sides, so there is an inside.
    pub closed: bool,
    /// No corner sticks out in front of any face.
    pub convex: bool,
}

/// How far in front of a face a corner can be and the mesh still count as
/// convex: less than the gap a trace keeps.
const CONVEX_SLACK: f32 = 0.02;

/// Where a corner is, exactly enough to tell one from another.
pub fn place(p: Vec3) -> [i32; 3] {
    (p * 64.0).round().to_array().map(|v| v as i32)
}

/// Where a mesh goes, and what it is called there.
pub struct Placing<'a> {
    pub slot: usize,
    pub section: u16,
    /// Its entity's class, which can decide what it is made of.
    pub classname: &'a str,
}

impl Shape {
    /// `None` for a mesh there is nothing to make of, with a warning if that
    /// is likely to be a surprise.
    pub fn new(
        mesh: &Mesh,
        placing: &Placing<'_>,
        mut material_index: impl FnMut(&str) -> u32,
        warnings: &mut Vec<Warning>,
    ) -> Option<Shape> {
        let mut warn = |message: String| {
            warnings.push(Warning {
                brush_id: mesh.id,
                message,
            })
        };
        if let Err(e) = mesh.validate() {
            warn(format!("mesh {e}; skipped"));
            return None;
        }

        let mut unknown: Vec<&str> = mesh
            .faces
            .iter()
            .map(|f| f.material.as_str())
            .filter(|m| !material::is_known_tool(m))
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        for name in unknown {
            warn(format!(
                "unknown tool material '{name}'; treated as world geometry"
            ));
        }

        let mut looks = Vec::with_capacity(mesh.faces.len());
        let mut pieces = Vec::new();
        for face in &mesh.faces {
            let flags = material::flags_for(&face.material);
            for points in mesh.face_pieces(face) {
                let normal = snap_normal(polygon_normal(&points));
                if normal == Vec3::ZERO {
                    continue;
                }
                // Through the middle of it, for a face that is a hair bent.
                let dist = points.iter().map(|p| normal.dot(*p)).sum::<f32>() / points.len() as f32;
                pieces.push(Piece {
                    winding: Winding::new(points),
                    normals: None,
                    plane: Plane::new(normal, dist),
                    look: looks.len(),
                    fragments: Vec::new(),
                });
            }
            looks.push(Look {
                material: material_index(&face.material),
                uaxis: face.uaxis,
                vaxis: face.vaxis,
                lightmap_scale: face.lightmap_scale,
                walkmap: face.walkmap,
                drawn: flags.emits_face,
                surface: flags.surface,
            });
        }

        let contents = material::contents_for_classname(placing.classname).unwrap_or_else(|| {
            resolve_contents_of(mesh.faces.iter().map(|f| {
                let flags = material::flags_for(&f.material);
                (flags.contents, material::is_known_tool(&f.material))
            }))
        }) & !contents::DETAIL;
        if contents == contents::EMPTY && looks.iter().all(|l| !l.drawn) {
            // A hint, a skip: nothing to see and nothing to touch.
            return None;
        }

        let mut shape = Shape {
            id: mesh.id,
            slot: placing.slot,
            section: placing.section,
            contents,
            bounds: mesh.bounds(),
            closed: is_closed(&pieces),
            convex: is_convex(&pieces),
            pieces,
            looks,
        };
        shape.smooth(mesh.smoothing());
        Some(shape)
    }

    /// Give each corner the average direction of the faces around it that
    /// turn less than `degrees` from its own, weighted by how much of each
    /// there is. A curve cut into flats shades as a curve again.
    fn smooth(&mut self, degrees: f32) {
        if degrees <= 0.0 {
            return;
        }
        let limit = (degrees + 0.1).min(180.0).to_radians().cos();
        let mut around: HashMap<[i32; 3], Vec<(Vec3, f32)>> = HashMap::new();
        for piece in &self.pieces {
            let points = &piece.winding.points;
            let area = piece.winding.area();
            for (i, &p) in points.iter().enumerate() {
                let n = points.len();
                let back = (points[(i + n - 1) % n] - p).normalize_or_zero();
                let on = (points[(i + 1) % n] - p).normalize_or_zero();
                let angle = back.dot(on).clamp(-1.0, 1.0).acos();
                around
                    .entry(place(p))
                    .or_default()
                    .push((piece.plane.normal, angle * area));
            }
        }
        for piece in &mut self.pieces {
            let own = piece.plane.normal;
            let normals: Vec<Vec3> = piece
                .winding
                .points
                .iter()
                .map(|&p| {
                    around[&place(p)]
                        .iter()
                        .filter(|(n, _)| own.dot(*n) >= limit)
                        .map(|(n, weight)| *n * *weight)
                        .sum::<Vec3>()
                        .normalize_or(own)
                })
                .collect();
            if normals.iter().any(|n| n.dot(own) < 0.9999) {
                piece.normals = Some(normals);
            }
        }
    }

    /// The planes around it, each once.
    pub fn planes(&self) -> Vec<(Plane, u32)> {
        let mut out: Vec<(Plane, u32)> = Vec::new();
        for piece in &self.pieces {
            if !out.iter().any(|(p, _)| same_plane(p, &piece.plane)) {
                out.push((piece.plane, self.looks[piece.look].material));
            }
        }
        out
    }

    /// Its edges, leaving out those between two pieces of one flat face.
    pub fn edges(&self) -> Vec<(Vec3, Vec3)> {
        let mut seen: HashMap<Edge, (Vec3, Vec3, Plane, bool)> = HashMap::new();
        for piece in &self.pieces {
            let points = &piece.winding.points;
            for (i, &a) in points.iter().enumerate() {
                let b = points[(i + 1) % points.len()];
                let key = (place(a).min(place(b)), place(a).max(place(b)));
                seen.entry(key)
                    .and_modify(|(.., plane, sharp)| *sharp = !same_plane(plane, &piece.plane))
                    .or_insert((a, b, piece.plane, true));
            }
        }
        let mut edges: Vec<_> = seen.into_iter().filter(|(_, e)| e.3).collect();
        edges.sort_by_key(|(key, _)| *key);
        edges.into_iter().map(|(_, (a, b, ..))| (a, b)).collect()
    }

    /// Every corner once.
    pub fn corners(&self) -> Vec<Vec3> {
        let mut seen = std::collections::HashSet::new();
        self.pieces
            .iter()
            .flat_map(|p| p.winding.points.iter().copied())
            .filter(|p| seen.insert(place(*p)))
            .collect()
    }
}

/// An edge, by where its ends are.
type Edge = ([i32; 3], [i32; 3]);

/// Whether two planes are the same for every purpose a compile has.
pub fn same_plane(a: &Plane, b: &Plane) -> bool {
    a.normal.dot(b.normal) > 0.999_999 && (a.dist - b.dist).abs() < 0.02
}

fn is_closed(pieces: &[Piece]) -> bool {
    let mut edges: HashMap<Edge, i32> = HashMap::new();
    for piece in pieces {
        let points = &piece.winding.points;
        for (i, &a) in points.iter().enumerate() {
            let (a, b) = (place(a), place(points[(i + 1) % points.len()]));
            // Each edge walked once each way comes to nothing.
            let (key, way) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
            *edges.entry(key).or_default() += way;
        }
    }
    edges.values().all(|n| *n == 0)
}

fn is_convex(pieces: &[Piece]) -> bool {
    pieces.iter().all(|piece| {
        pieces
            .iter()
            .flat_map(|other| &other.winding.points)
            .all(|p| piece.plane.distance_to(*p) <= CONVEX_SLACK)
    })
}
