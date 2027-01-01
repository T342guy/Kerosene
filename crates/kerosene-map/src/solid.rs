// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! A shape without dents, as the planes around it rather than its corners.
//!
//! Two things are easiest this way. Maps from before maps were meshes are
//! written as planes, and are read as planes and then made into meshes. And a
//! shape is turned into walls by moving its planes inwards, which cannot go
//! wrong: what is behind a set of planes is closed and convex or nothing.

use crate::editor::{EditorData, unknown_pairs};
use crate::mesh::{Mesh, MeshFace};
use crate::texture::{TextureAxis, default_axes_for_plane};
use crate::{DEFAULT_LIGHTMAP_SCALE, WalkmapRule, read_id};
use kerosene_kv::{KeyValues, Vec3Value};
use kerosene_math::{Plane, Vec3, Winding};
use thiserror::Error;

/// What can be wrong with a brush in an old map.
#[derive(Debug, Error)]
pub enum SolidError {
    #[error("the three points of side {id} are on one line")]
    DegeneratePlane { id: u32 },
    #[error("side {id} has no plane that can be read")]
    UnparseablePlane { id: u32 },
}

/// One plane, and the face that lies on it. The face has no corners of its
/// own: they are where the planes meet.
#[derive(Clone, Debug)]
pub(crate) struct Side {
    pub plane: Plane,
    pub face: MeshFace,
    smoothing_groups: u32,
}

/// The keys an old side had that mean something; the rest are kept.
const SIDE_KEYS: &[&str] = &[
    "id",
    "plane",
    "material",
    "uaxis",
    "vaxis",
    "rotation",
    "lightmapscale",
    "smoothing_groups",
    "walkmap",
];

impl Side {
    pub fn new(plane: Plane, face: MeshFace) -> Side {
        Side {
            plane,
            face,
            smoothing_groups: 0,
        }
    }

    fn from_kv(kv: &KeyValues) -> Result<Side, SolidError> {
        let id = read_id(kv);
        let [a, b, c] = kv
            .get("plane")
            .and_then(parse_points)
            .ok_or(SolidError::UnparseablePlane { id })?;
        let plane = Plane::from_map_points(a, b, c).ok_or(SolidError::DegeneratePlane { id })?;
        let (u, v) = default_axes_for_plane(&plane, 0.25);
        let axis = |key: &str| kv.get(key).and_then(TextureAxis::parse);
        Ok(Side {
            plane,
            face: MeshFace {
                id,
                indices: Vec::new(),
                material: kv.get("material").unwrap_or("dev/grid").to_string(),
                uaxis: axis("uaxis").unwrap_or(u),
                vaxis: axis("vaxis").unwrap_or(v),
                lightmap_scale: kv.get_or("lightmapscale", DEFAULT_LIGHTMAP_SCALE),
                walkmap: kv
                    .get("walkmap")
                    .map(WalkmapRule::parse)
                    .unwrap_or_default(),
                properties: unknown_pairs(kv, SIDE_KEYS),
            },
            smoothing_groups: kv.get_or("smoothing_groups", 0),
        })
    }
}

/// Parse `"(x y z) (x y z) (x y z)"`.
fn parse_points(s: &str) -> Option<[Vec3; 3]> {
    use kerosene_kv::FromKvValue;
    let mut points = s
        .split(')')
        .filter_map(|group| group.split_once('('))
        .map(|(_, p)| Vec3Value::from_kv(p).ok());
    let mut next = || Some(Vec3::from_array(points.next()??.to_array()));
    let found = [next()?, next()?, next()?];
    points.next().is_none().then_some(found)
}

/// The space behind some planes.
#[derive(Clone, Debug)]
pub(crate) struct Solid {
    pub id: u32,
    pub sides: Vec<Side>,
    pub properties: Vec<(String, String)>,
    pub editor: EditorData,
}

impl Solid {
    /// Read a brush out of an old map.
    pub fn from_kv(kv: &KeyValues) -> Result<Solid, SolidError> {
        Ok(Solid {
            id: read_id(kv),
            sides: kv
                .blocks("side")
                .map(Side::from_kv)
                .collect::<Result<_, _>>()?,
            properties: unknown_pairs(kv, &["id"]),
            editor: kv
                .block("editor")
                .map(EditorData::from_kv)
                .unwrap_or_default(),
        })
    }

    /// The polygon of each side, or `None` for one that bounds nothing.
    fn windings(&self) -> Vec<Option<Winding>> {
        let planes: Vec<Plane> = self.sides.iter().map(|s| s.plane).collect();
        Winding::faces_of(&planes)
    }

    /// The same shape as a mesh, by the same ids: the polygons where the
    /// planes meet, with the corners they share welded into one.
    ///
    /// It has no faces if the planes enclose nothing.
    pub fn to_mesh(&self) -> Mesh {
        let mut mesh = Mesh::new(self.id);
        mesh.editor = self.editor.clone();
        mesh.properties = self.properties.clone();
        for (side, winding) in self.sides.iter().zip(self.windings()) {
            let Some(winding) = winding else {
                continue;
            };
            // Clockwise from the front, as a mesh's faces are.
            let indices = winding.points.iter().map(|&p| mesh.weld(p)).collect();
            mesh.faces.push(MeshFace {
                indices,
                ..side.face.clone()
            });
        }
        if mesh.faces.len() < 4 {
            mesh.faces.clear();
            mesh.vertices.clear();
        }
        if let Some(angle) = self.smoothed_by_groups() {
            mesh.set("smoothing", kerosene_kv::format_float(angle));
        }
        mesh
    }

    /// The smoothing angle that does what the sides' smoothing groups asked
    /// for: just past the sharpest turn between two that share a group.
    /// `None` when no two do.
    fn smoothed_by_groups(&self) -> Option<f32> {
        let mut sharpest: Option<f32> = None;
        for (i, side) in self.sides.iter().enumerate() {
            // Sides of one group all around a cylinder include its far side,
            // which it never meets: what counts is the nearest turn.
            let nearest = self
                .sides
                .iter()
                .enumerate()
                .filter(|(j, s)| *j != i && s.smoothing_groups & side.smoothing_groups != 0)
                .map(|(_, s)| {
                    let alike = side.plane.normal.dot(s.plane.normal);
                    alike.clamp(-1.0, 1.0).acos().to_degrees()
                })
                .reduce(f32::min);
            if let Some(angle) = nearest {
                sharpest = Some(sharpest.map_or(angle, |s| s.max(angle)));
            }
        }
        sharpest.map(|a| (a + 1.0).min(180.0))
    }

    /// The part behind one more plane, which wears what the side that looks
    /// most nearly the same way does. `None` if nothing is left.
    fn behind(&self, plane: Plane) -> Option<Solid> {
        let like = self.sides.iter().max_by(|a, b| {
            let alike = |s: &Side| s.plane.normal.dot(plane.normal);
            alike(a).total_cmp(&alike(b))
        })?;
        let (mut u, mut v) = (like.face.uaxis, like.face.vaxis);
        // Its texture too, where that still lies across the new plane.
        if [u, v].iter().any(|a| a.axis.dot(plane.normal).abs() > 0.9) {
            let (fresh_u, fresh_v) = default_axes_for_plane(&plane, 0.25);
            (u.axis, v.axis) = (fresh_u.axis, fresh_v.axis);
        }
        let mut cut = self.clone();
        cut.sides.push(Side::new(
            plane,
            MeshFace {
                id: 0,
                uaxis: u,
                vaxis: v,
                ..like.face.clone()
            },
        ));
        let windings = cut.windings();
        let mut bounds_something = windings.iter().map(Option::is_some);
        cut.sides
            .retain(|_| bounds_something.next().unwrap_or(false));
        (cut.sides.len() >= 4).then_some(cut)
    }

    /// The shape as a shell: one wall a side, `thickness` thick, mitred where
    /// they meet so that no two overlap. Negative puts the walls outside, and
    /// leaves the shape itself as the room.
    pub fn hollow(&self, thickness: f32) -> Vec<Solid> {
        let mut outer = self.clone();
        for side in &mut outer.sides {
            side.plane.dist += (-thickness).max(0.0);
        }
        let inner: Vec<Plane> = self
            .sides
            .iter()
            .map(|s| Plane::new(s.plane.normal, s.plane.dist - thickness.max(0.0)))
            .collect();
        let mut walls = Vec::new();
        for (i, plane) in inner.iter().enumerate() {
            // Between a side and its inner plane, and inside the inner planes
            // of the walls there are already, so that corners are shared out.
            let mut wall = outer.behind(plane.flipped());
            for earlier in &inner[..i] {
                wall = wall.and_then(|w| w.behind(*earlier));
            }
            walls.extend(wall);
        }
        walls
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_math::Aabb;

    fn brush(sides: &str) -> Result<Solid, SolidError> {
        let text = format!("solid {{ \"id\" \"2\" \"detail\" \"1\" {sides} }}");
        let kv = KeyValues::parse(&text).unwrap();
        Solid::from_kv(kv.blocks("solid").next().unwrap())
    }

    /// A 64-unit cube, as an old map spells one.
    const CUBE: &str = r#"
        side { "id" "3" "plane" "(64 0 64) (0 0 64) (0 64 64)" "material" "dev/floor" "walkmap" "deny" "mine" "kept" }
        side { "id" "4" "plane" "(0 64 0) (0 0 0) (64 0 0)" "material" "dev/wall" "rotation" "0" }
        side { "id" "5" "plane" "(64 64 0) (64 0 0) (64 0 64)" "material" "dev/wall" "lightmapscale" "32" }
        side { "id" "6" "plane" "(0 0 64) (0 0 0) (0 64 0)" "material" "dev/wall" "uaxis" "[0 1 0 8] 0.5" }
        side { "id" "7" "plane" "(0 64 64) (0 64 0) (64 64 0)" "material" "dev/wall" }
        side { "id" "8" "plane" "(64 0 0) (0 0 0) (0 0 64)" "material" "dev/wall" }
    "#;

    #[test]
    fn a_brush_becomes_a_closed_mesh_by_the_same_ids() {
        let mesh = brush(CUBE).unwrap().to_mesh();
        assert_eq!((mesh.vertices.len(), mesh.faces.len()), (8, 6));
        assert!(mesh.is_closed() && mesh.is_convex());
        assert_eq!(mesh.validate(), Ok(()));
        assert!((mesh.volume() - 64.0 * 64.0 * 64.0).abs() < 1.0);
        assert_eq!(mesh.bounds(), Aabb::new(Vec3::ZERO, Vec3::splat(64.0)));
        assert_eq!(mesh.id, 2);
        assert_eq!(mesh.get("detail"), Some("1"));
        let ids: Vec<u32> = mesh.faces.iter().map(|f| f.id).collect();
        assert_eq!(ids, [3, 4, 5, 6, 7, 8]);
        // And each face wears what its side did.
        assert_eq!(mesh.faces[0].material, "dev/floor");
        assert_eq!(mesh.faces[0].walkmap, WalkmapRule::Deny);
        assert_eq!(mesh.faces[0].get("mine"), Some("kept"));
        assert_eq!(mesh.faces[1].get("rotation"), None);
        assert_eq!(mesh.faces[2].lightmap_scale, 32.0);
        assert_eq!(mesh.faces[3].uaxis, TextureAxis::new(Vec3::Y, 8.0, 0.5));
    }

    #[test]
    fn a_side_that_bounds_nothing_is_left_out() {
        let far = r#"side { "id" "9" "plane" "(0 0 200) (0 64 200) (64 64 200)" "material" "x" }"#;
        let mesh = brush(&format!("{CUBE} {far}")).unwrap().to_mesh();
        assert_eq!(mesh.faces.len(), 6);
    }

    #[test]
    fn planes_around_nothing_make_a_mesh_with_no_faces() {
        let one = r#"side { "id" "3" "plane" "(0 0 0) (0 64 0) (64 64 0)" "material" "x" }"#;
        let mesh = brush(one).unwrap().to_mesh();
        assert!(mesh.faces.is_empty() && mesh.vertices.is_empty());
    }

    #[test]
    fn planes_that_cannot_be_read_are_errors() {
        for (plane, degenerate) in [
            ("(0 0 0) (1 0 0) (2 0 0)", true),
            ("(0 0 0) (1 0 0)", false),
            ("(0 0 0) (1 0 0) (0 1 0) (1 1 0)", false),
            ("here", false),
        ] {
            let found = brush(&format!("side {{ \"id\" \"3\" \"plane\" \"{plane}\" }}"));
            match found {
                Err(SolidError::DegeneratePlane { id: 3 }) => assert!(degenerate, "{plane}"),
                Err(SolidError::UnparseablePlane { id: 3 }) => assert!(!degenerate, "{plane}"),
                other => panic!("{plane}: {other:?}"),
            }
        }
    }

    #[test]
    fn smoothing_groups_become_an_angle() {
        // The four walls in one group: they turn a right angle at a time.
        let grouped = CUBE.replace("\"dev/wall\"", "\"dev/wall\" \"smoothing_groups\" \"1\"");
        let grouped = grouped.replacen(" \"smoothing_groups\" \"1\"", "", 1);
        assert_eq!(brush(&grouped).unwrap().to_mesh().smoothing(), 91.0);
        assert_eq!(brush(CUBE).unwrap().to_mesh().smoothing(), 0.0);
    }

    #[test]
    fn hollowing_leaves_a_room_the_walls_do_not_reach_into() {
        for (thickness, room) in [(8.0, 48.0), (-8.0, 64.0)] {
            let solid = brush(CUBE).unwrap();
            let walls: Vec<Mesh> = solid.hollow(thickness).iter().map(Solid::to_mesh).collect();
            assert_eq!(walls.len(), 6);
            let total: f32 = walls.iter().map(Mesh::volume).sum();
            let outside = room + 16.0;
            let want = f32::powi(outside, 3) - f32::powi(room, 3);
            assert!((total - want).abs() < 2.0, "{total} for {want}");
            assert!(walls.iter().all(|w| w.is_closed() && w.is_convex()));
            // The floor's inside wears the floor, the walls' the wall.
            let inner = walls[0]
                .faces
                .iter()
                .find(|f| crate::polygon_normal(&walls[0].face_points(f)).z < -0.9);
            assert!(inner.is_some());
        }
    }
}
