// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The models that are part of the furniture.
//!
//! A `prop_static` never moves, so its shadow does not either, and can be
//! baked with everything else. Here every one of them is a pile of triangles
//! in the world, to be found by a line: what a lamp is hidden behind, and what
//! light comes back off.

use crate::surfaces::OFF;
use kerosene_asset::{Material, Model, model_path};
use kerosene_kv::{FromKvValue, KeyValues, Vec3Value};
use kerosene_math::{Angles, Pose, Vec3};
use kerosene_resource::Source;
use kerosene_world::{Collision, Triangle, triangle_flags};
use std::collections::{BTreeSet, HashMap};

/// Every static prop of a scene, as one pile of triangles.
#[derive(Default)]
pub struct Props {
    triangles: Collision,
    root: u32,
    /// How much of the light on each triangle comes back off it.
    reflects: Vec<Vec3>,
    /// The light that does.
    glow: Vec<Vec3>,
    /// How many props there are.
    pub count: usize,
    /// Models that were not to be found. They cast no shadow.
    pub missing: BTreeSet<String>,
}

/// Part of a model, all one material, that light does not go through.
struct Part {
    corners: Vec<[Vec3; 3]>,
    reflects: Vec3,
    two_sided: bool,
}

impl Props {
    /// Gather them from a scene's entities, reading the models they name.
    pub fn read(entities: &KeyValues, content: &dyn Source) -> Props {
        let mut props = Props::default();
        let mut models: HashMap<String, Option<Vec<Part>>> = HashMap::new();
        let set = |e: &KeyValues, key| e.get(key).is_some_and(|v| !v.trim().is_empty());
        for e in entities.blocks("entity") {
            // One that hangs from something goes where that goes, and its
            // shadow could not.
            if e.get("classname") != Some("prop_static") || set(e, "parent") {
                continue;
            }
            let Some(name) = e.get("model") else {
                continue;
            };
            let parts = models
                .entry(name.to_ascii_lowercase())
                .or_insert_with(|| parts(name, content));
            let Some(parts) = parts else {
                props.missing.insert(name.to_string());
                continue;
            };
            let vector = |key| {
                let v = e.get(key).and_then(|v| Vec3Value::from_kv(v).ok());
                v.map_or(Vec3::ZERO, |v| Vec3::from_array(v.to_array()))
            };
            let turned = vector("angles");
            let pose = Pose::new(vector("origin"), Angles::new(turned.x, turned.y, turned.z));
            props.add(parts, &pose);
        }
        let all: Vec<u32> = (0..props.reflects.len() as u32).collect();
        props.root = props.triangles.build_tree(&[], &all);
        props.glow = vec![Vec3::ZERO; all.len()];
        props
    }

    fn add(&mut self, parts: &[Part], pose: &Pose) {
        let closed = is_closed(parts);
        for part in parts {
            let open = part.two_sided || !closed;
            for corners in &part.corners {
                let corners = corners.map(|c| pose.to_world(c));
                let [a, b, c] = corners;
                let normal = (b - a).cross(c - a).normalize_or_zero();
                if normal == Vec3::ZERO {
                    continue;
                }
                let first = self.triangles.points.len() as u32;
                self.triangles.points.extend(corners.map(|c| c.to_array()));
                self.triangles.triangles.push(Triangle {
                    points: [first, first + 1, first + 2],
                    normal: normal.to_array(),
                    contents: 1,
                    mesh: self.count as u32,
                    flags: if open { triangle_flags::OPEN } else { 0 },
                    ..Default::default()
                });
                self.reflects.push(part.reflects);
            }
        }
        self.count += 1;
    }

    pub fn is_empty(&self) -> bool {
        self.reflects.is_empty()
    }

    /// Whether a prop is between a lamp and a place.
    ///
    /// Looking from the lamp, because only the outside of a prop is there:
    /// that is how a lamp shines out of the model of a lamp.
    pub fn hide(&self, lamp: Vec3, place: Vec3) -> bool {
        !self.is_empty() && self.first(lamp, place).is_some()
    }

    /// The first prop along a line: the light coming back off it there, and
    /// how far along it is.
    pub fn seen(&self, from: Vec3, to: Vec3) -> Option<(Vec3, f32)> {
        if self.is_empty() {
            return None;
        }
        let (triangle, along) = self.first(from, to)?;
        Some((self.glow[triangle as usize], along))
    }

    fn first(&self, from: Vec3, to: Vec3) -> Option<(u32, f32)> {
        self.triangles.first_triangle(self.root, from, to)
    }

    /// Whether a place is inside a prop.
    pub fn hold(&self, p: Vec3) -> bool {
        !self.is_empty() && self.triangles.contents_at(self.root, p) != 0
    }

    /// Light them, given how much light reaches a place that faces some way.
    pub fn light(&mut self, arriving: impl Fn(&Props, Vec3, Vec3) -> Vec3 + Sync) {
        use rayon::prelude::*;
        let glow = self
            .triangles
            .triangles
            .par_iter()
            .zip(&self.reflects)
            .map(|(t, reflects)| {
                let (a, b, c) = self.triangles.corners(t);
                let normal = Vec3::from(t.normal);
                arriving(self, (a + b + c) / 3.0 + normal * OFF, normal) * *reflects
            })
            .collect();
        self.glow = glow;
    }
}

/// What of a model stops light, in the pose it was made in. `None` if there is
/// no such model.
fn parts(name: &str, content: &dyn Source) -> Option<Vec<Part>> {
    let model = Model::from_bytes(&content.read(&model_path(name)).ok()?).ok()?;
    let mut parts = Vec::new();
    for (i, mesh) in model.meshes.iter().enumerate() {
        let name = model.mesh_material(i);
        let material = Material::load(content, name).unwrap_or_default();
        if material.is_translucent() {
            continue;
        }
        let texture = material.drawn_texture(content, name);
        let colour = texture.map_or(Vec3::splat(0.5), |t| t.reflectivity);
        let indices = mesh.first_index as usize..(mesh.first_index + mesh.index_count) as usize;
        parts.push(Part {
            corners: model.indices[indices]
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| t.map(|i| Vec3::from(model.vertices[i as usize].position)))
                .collect(),
            reflects: colour * material.color_tint(),
            two_sided: material.is_two_sided(),
        });
    }
    Some(parts)
}

/// Whether some triangles have an inside. The sides of anything that does
/// cancel out: as much of it faces left as right.
fn is_closed(parts: &[Part]) -> bool {
    let (mut sum, mut whole) = (Vec3::ZERO, 0.0);
    for [a, b, c] in parts.iter().flat_map(|p| &p.corners) {
        let across = (*b - *a).cross(*c - *a);
        sum += across;
        whole += across.length();
    }
    sum.length() <= whole * 1e-3
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kerosene_asset::{Mesh, Vertex};
    use std::collections::HashMap;

    /// A box `half` out from its middle each way, wearing `dev/crate`.
    pub(crate) fn crate_model(half: f32) -> Model {
        let mut model = Model::new();
        for way in [Vec3::X, Vec3::Y, Vec3::Z] {
            for n in [way, -way] {
                let (t, b) = n.any_orthonormal_pair();
                let first = model.vertices.len() as u32;
                for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let p = (n + t * x + b * y) * half;
                    model.vertices.push(Vertex::rigid(p, n, [0.0; 2]));
                }
                let facing = t.cross(b).dot(n) > 0.0;
                for t in [[0, 1, 2], [0, 2, 3]] {
                    let t = if facing { t } else { [t[0], t[2], t[1]] };
                    model.indices.extend(t.map(|i| first + i));
                }
            }
        }
        let material_offset = model.intern("dev/crate");
        model.meshes.push(Mesh {
            index_count: model.indices.len() as u32,
            material_offset,
            ..Default::default()
        });
        model.recompute_bounds();
        model
    }

    /// The props of a few entities, given as their keys, where `crate` wears
    /// a material of these keys.
    fn read(material: &str, entities: &[&str]) -> Props {
        let text: String = entities
            .iter()
            .map(|keys| format!("entity {{ \"classname\" \"prop_static\" {keys} }}\n"))
            .collect();
        let content: HashMap<String, Vec<u8>> = [
            (
                "models/crate.kmdl".to_string(),
                crate_model(16.0).to_bytes(),
            ),
            (
                "materials/dev/crate.kmat".to_string(),
                format!("lit {{ {material} }}").into_bytes(),
            ),
        ]
        .into();
        Props::read(&KeyValues::parse(&text).unwrap(), &content)
    }

    const CRATE: &str = r#""model" "crate" "origin" "100 0 0""#;

    #[test]
    fn a_crate_is_in_the_way_from_outside_and_not_from_inside() {
        let props = read("", &[CRATE]);
        assert_eq!((props.count, props.missing.len()), (1, 0));
        let (here, there) = (Vec3::ZERO, Vec3::X * 200.0);
        let middle = Vec3::X * 100.0;
        assert!(props.hide(here, there) && props.hide(there, here));
        assert!(props.hide(here, middle), "the inside is in shadow");
        assert!(!props.hide(middle, there), "a lamp in it shines out");
        assert!(!props.hide(here, Vec3::Y * 200.0));
        assert!(props.hold(middle) && !props.hold(here));
        let (_, along) = props.seen(here, there).unwrap();
        assert!((along - 0.42).abs() < 1e-3, "{along}");
    }

    #[test]
    fn it_is_turned_as_the_entity_is() {
        let at = Vec3::new(100.0 + 20.0, 0.0, 0.0);
        assert!(!read("", &[CRATE]).hold(at));
        let turned = format!(r#"{CRATE} "angles" "0 45 0""#);
        assert!(read("", &[&turned]).hold(at));
    }

    #[test]
    fn glass_casts_no_shadow_and_a_model_that_is_not_there_is_named() {
        let glass = read(r#""$translucent" "1""#, &[CRATE]);
        assert!(glass.is_empty() && !glass.hide(Vec3::ZERO, Vec3::X * 200.0));
        let gone = read("", &[CRATE, r#""model" "gone" "origin" "0 0 0""#]);
        assert_eq!(gone.count, 1);
        assert!(gone.missing.contains("gone"));
        assert!(read("", &[]).is_empty());
    }

    #[test]
    fn a_crate_sends_back_the_light_that_falls_on_it() {
        let mut props = read("\"$color\" \"1 0.5 0\"", &[CRATE]);
        let dark = props.seen(Vec3::ZERO, Vec3::X * 100.0).unwrap();
        assert_eq!(dark.0, Vec3::ZERO);
        // Light going along x.
        props.light(|_, _, normal| Vec3::ONE * normal.dot(-Vec3::X).max(0.0));
        let front = props.seen(Vec3::ZERO, Vec3::X * 100.0).unwrap().0;
        assert!(
            (front - Vec3::new(0.5, 0.25, 0.0)).length() < 0.01,
            "{front}"
        );
        let back = props.seen(Vec3::X * 200.0, Vec3::X * 100.0).unwrap().0;
        assert_eq!(back, Vec3::ZERO);
    }

    #[test]
    fn a_sheet_has_no_inside_and_hides_a_lamp_from_either_side() {
        let mut model = crate_model(16.0);
        // Just the one side of it.
        model.indices.truncate(6);
        model.meshes[0].index_count = 6;
        let content: HashMap<String, Vec<u8>> =
            [("models/crate.kmdl".to_string(), model.to_bytes())].into();
        let text = format!("entity {{ \"classname\" \"prop_static\" {CRATE} }}");
        let props = Props::read(&KeyValues::parse(&text).unwrap(), &content);
        let (here, there) = (Vec3::ZERO, Vec3::X * 200.0);
        assert!(props.hide(here, there) && props.hide(there, here));
        assert!(!props.hold(Vec3::X * 100.0));
    }
}
