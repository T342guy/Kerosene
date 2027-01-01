// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Baking cubemap probes.
//!
//! Runs after the lightmaps, because a probe is a picture of the *lit* world:
//! from each `env_cubemap`, one ray per texel goes out, and the texel becomes
//! whatever that ray hit -- the lightmap at the point it landed, tinted by the
//! surface's reflectivity, or the sky's colour if it got out.
//!
//! Nothing here is a renderer. A probe is small (a few thousand texels) and
//! the renderer blurs it further for rough surfaces, so one sample per texel
//! and a surface's average colour are as much detail as it can use. What
//! matters is that the brightness is right, and it is: the same luxels the
//! engine draws the walls with.

use crate::surfaces::Drawn;
use kerosene_bsp::cubemaps::{FACES, texel_direction};
use kerosene_bsp::{Bsp, Cubemaps, Probe, contents, encode_rgb9e5, surf};
use kerosene_kv::{FromKvValue, KeyValues, Vec3Value};
use kerosene_math::Vec3;
use kerosene_world::{NO_PAGE, NO_PROBE, World};
use rayon::prelude::*;
use std::collections::HashMap;

/// Texels along one edge of a face, by default. 32 is what Source ships its
/// default cubemaps at, and more is wasted on a surface that blurs it anyway.
pub const DEFAULT_FACE_SIZE: u32 = 32;

/// Far enough to cross any map.
const MAX_DISTANCE: f32 = 65536.0;

/// How a probe bake went.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProbeStats {
    pub probes: usize,
    /// Probes whose origin is inside a wall. They are kept -- removing one
    /// would renumber the rest -- but they see nothing.
    pub buried: usize,
    /// Rays that hit something no face could be found for, such as a brush
    /// entity. Drawn black.
    pub unresolved: usize,
    pub texels: usize,
}

/// Every `env_cubemap` origin among the entities, in order.
pub fn probe_origins(entities: &KeyValues) -> Vec<Vec3> {
    entities
        .blocks("entity")
        .filter(|e| e.get("classname") == Some("env_cubemap"))
        .filter_map(|e| e.get("origin"))
        .filter_map(|o| Vec3Value::from_kv(o).ok())
        .map(|v| Vec3::from_array(v.to_array()))
        .collect()
}

/// Bake a probe at each of `origins`. `sky` is the colour a ray that escapes
/// the map sees, on the atlas's scale (1.0 is full light).
pub fn bake(bsp: &Bsp, origins: &[Vec3], face_size: u32, sky: Vec3) -> (Cubemaps, ProbeStats) {
    let faces = FaceIndex::new(bsp);
    picture(
        origins,
        face_size,
        |p| bsp.point_is_solid(p),
        |from, way| radiance_along(bsp, &faces, from, way, sky),
    )
}

/// As [`bake`], for a compiled scene whose lightmaps are baked.
pub fn bake_world(
    world: &World,
    origins: &[Vec3],
    face_size: u32,
    sky: Vec3,
) -> (Cubemaps, ProbeStats) {
    let drawn = Drawn::new(world);
    picture(
        origins,
        face_size,
        |p| world.is_solid(p),
        |from, way| {
            let trace = world.trace_ray(from, from + way * MAX_DISTANCE, contents::MASK_OPAQUE);
            if !trace.hit() || trace.surface_flags & surf::SKY != 0 {
                return Some(sky);
            }
            let (chart, page) = drawn.luxel(trace.endpos, trace.plane?.normal)?;
            let chart = &world.charts[chart as usize];
            let back = Vec3::from(world.materials[chart.material as usize].reflectivity);
            Some(world.lightmaps[chart.page as usize].at(page) * back)
        },
    )
}

/// Say which probe each surface of a scene reflects.
///
/// One for a whole surface, since a change of reflection part of the way
/// across a floor is a line across the floor: whichever most of it is
/// nearest to, and can see.
pub fn assign(world: &mut World) {
    let chosen: Vec<(Vec<usize>, u32)> = surfaces(world)
        .into_par_iter()
        .map(|(model, base, indices)| {
            let origin = Vec3::from(world.models[model as usize].origin);
            let mut votes: HashMap<u32, f32> = HashMap::new();
            let corners: Vec<usize> = world.indices[indices]
                .iter()
                .map(|&i| (base + i) as usize)
                .collect();
            for t in corners.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|i| Vec3::from(world.vertices[i].position));
                let across = (b - a).cross(c - a);
                let middle = origin + (a + b + c) / 3.0;
                // Judged from just off the surface, or it would be in the way.
                let probe = world.probe_for(middle + across.normalize_or_zero() * 2.0);
                *votes.entry(probe).or_default() += across.length();
            }
            let most = votes
                .into_iter()
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                .map_or(NO_PROBE, |(probe, _)| probe);
            (corners, most)
        })
        .collect();
    for (corners, probe) in chosen {
        for i in corners {
            world.vertices[i].probe = probe;
        }
    }
}

/// Every surface: each lightmap chart, and each chunk of what is not lit.
/// The model it is of, the first vertex of its section, and its triangles.
fn surfaces(world: &World) -> Vec<(u32, u32, std::ops::Range<usize>)> {
    let base = |section: u32| world.sections[section as usize].first_vertex;
    let range = |first: u32, count: u32| first as usize..(first + count) as usize;
    let lit = world.charts.iter().map(|c| {
        (
            c.model,
            base(c.section),
            range(c.first_index, c.index_count),
        )
    });
    let unlit = world.chunks.iter().filter(|c| c.page == NO_PAGE).map(|c| {
        (
            c.model,
            base(c.section),
            range(c.first_index, c.index_count),
        )
    });
    lit.chain(unlit).collect()
}

/// A picture of everything around each of some points, given what to do when
/// one is buried and how to look along a line. `None` from that is something
/// with no picture of its own, which comes out black.
fn picture(
    origins: &[Vec3],
    face_size: u32,
    buried: impl Fn(Vec3) -> bool + Sync,
    look: impl Fn(Vec3, Vec3) -> Option<Vec3> + Sync,
) -> (Cubemaps, ProbeStats) {
    let mut stats = ProbeStats {
        probes: origins.len(),
        ..Default::default()
    };
    let probes: Vec<(Probe, bool, usize)> = origins
        .par_iter()
        .map(|&origin| {
            let buried = buried(origin);
            let mut unresolved = 0;
            let mut texels = Vec::with_capacity(FACES * (face_size * face_size) as usize);
            for face in 0..FACES {
                for y in 0..face_size {
                    for x in 0..face_size {
                        let way = texel_direction(face, x, y, face_size);
                        let color = if buried {
                            Vec3::ZERO
                        } else {
                            look(origin, way).unwrap_or_else(|| {
                                unresolved += 1;
                                Vec3::ZERO
                            })
                        };
                        texels.push(encode_rgb9e5(color));
                    }
                }
            }
            (Probe { origin, texels }, buried, unresolved)
        })
        .collect();

    let mut out = Vec::with_capacity(probes.len());
    for (probe, buried, unresolved) in probes {
        stats.buried += buried as usize;
        stats.unresolved += unresolved;
        stats.texels += probe.texels.len();
        out.push(probe);
    }
    (
        Cubemaps {
            face_size,
            probes: out,
        },
        stats,
    )
}

/// The light arriving at `origin` from `dir`. `None` when the ray stopped on
/// something no world face could be found for.
fn radiance_along(
    bsp: &Bsp,
    faces: &FaceIndex,
    origin: Vec3,
    dir: Vec3,
    sky: Vec3,
) -> Option<Vec3> {
    let trace = bsp.trace_ray(origin, origin + dir * MAX_DISTANCE, contents::MASK_OPAQUE);
    if !trace.hit() {
        // Out of the world entirely: a leak, or a probe in the void. Sky is
        // the least surprising thing to show.
        return Some(sky);
    }
    if trace.surface_flags & surf::SKY != 0 {
        return Some(sky);
    }
    let normal = trace.plane.map(|p| p.normal).unwrap_or(-dir);
    let face = faces.face_at(bsp, trace.endpos, normal)?;
    let light = luxel_at(bsp, face, trace.endpos)?;
    Some(light * reflectivity(bsp, face))
}

/// The world's faces, bucketed by the plane they lie in.
///
/// A trace reports the plane it stopped on and where; this turns that into a
/// face. The obvious route -- the faces of the leaf in front of the hit --
/// misses: Cleave files each face into the leaf that sees it, and a hit an
/// epsilon off the floor can sit in a thin neighbouring leaf with none. The
/// plane is the one thing the trace and the face are sure to agree on.
struct FaceIndex {
    by_plane: HashMap<PlaneKey, Vec<usize>>,
}

/// A plane rounded coarsely enough that the brush plane a trace reports and
/// the face plane Cleave wrote land in the same bucket, and finely enough
/// that two parallel walls a unit apart do not.
type PlaneKey = (i32, i32, i32, i32);

fn plane_key(normal: Vec3, dist: f32) -> PlaneKey {
    let q = |v: f32| (v * 1000.0).round() as i32;
    (q(normal.x), q(normal.y), q(normal.z), dist.round() as i32)
}

impl FaceIndex {
    fn new(bsp: &Bsp) -> FaceIndex {
        let mut by_plane: HashMap<PlaneKey, Vec<usize>> = HashMap::new();
        // World faces only: a brush entity is baked where it was compiled,
        // which is not where it will be when anyone looks at the reflection.
        let world = bsp.models.first().map_or(0..0, |m| {
            m.first_face as usize..(m.first_face + m.num_faces) as usize
        });
        for face in world {
            if let Some(plane) = bsp.face_plane(face) {
                by_plane
                    .entry(plane_key(plane.normal, plane.dist))
                    .or_default()
                    .push(face);
            }
        }
        FaceIndex { by_plane }
    }

    /// The face that `point`, on a surface facing `normal`, lies on.
    ///
    /// Prefers a face whose polygon contains the point; failing that, the
    /// nearest in the plane, because a ray that lands on an edge can miss
    /// both neighbours by a rounding error.
    fn face_at(&self, bsp: &Bsp, point: Vec3, normal: Vec3) -> Option<usize> {
        let dist = normal.dot(point);
        let mut nearest: Option<(f32, usize)> = None;
        // The neighbouring buckets too, for a plane that rounds the other way.
        for d in [0, -1, 1] {
            let (x, y, z, w) = plane_key(normal, dist);
            let Some(faces) = self.by_plane.get(&(x, y, z, w + d)) else {
                continue;
            };
            for &face in faces {
                let Some(plane) = bsp.face_plane(face) else {
                    continue;
                };
                if plane.normal.dot(normal) < 0.99 || plane.distance_to(point).abs() > 1.0 {
                    continue;
                }
                let verts = bsp.face_vertices(face);
                if verts.len() < 3 {
                    continue;
                }
                if contains(&verts, plane.normal, point) {
                    return Some(face);
                }
                let centre = verts.iter().copied().sum::<Vec3>() / verts.len() as f32;
                let d = centre.distance_squared(point);
                if nearest.is_none_or(|(best, _)| d < best) {
                    nearest = Some((d, face));
                }
            }
        }
        nearest.map(|(_, f)| f)
    }
}

/// Whether a convex polygon contains a point on its plane. Either winding.
fn contains(verts: &[Vec3], normal: Vec3, point: Vec3) -> bool {
    const EPSILON: f32 = 0.1;
    let (mut ahead, mut behind) = (false, false);
    for i in 0..verts.len() {
        let a = verts[i];
        let b = verts[(i + 1) % verts.len()];
        let side = (b - a).cross(point - a).dot(normal);
        let len = (b - a).length().max(1e-6);
        if side / len > EPSILON {
            ahead = true;
        } else if side / len < -EPSILON {
            behind = true;
        }
    }
    !(ahead && behind)
}

/// The baked light at `point` on `face`, on the atlas's scale.
///
/// The inverse of how `bake::light_face` lays its grid out: luxels span the
/// face's extent in lightmap space evenly, first to last.
fn luxel_at(bsp: &Bsp, face: usize, point: Vec3) -> Option<Vec3> {
    let f = bsp.faces.get(face)?;
    if f.lightmap_offset < 0 {
        return None;
    }
    let ti = bsp.texinfo.get(f.texinfo as usize)?;
    let (w, h) = (f.lightmap_size[0] as usize, f.lightmap_size[1] as usize);
    if w == 0 || h == 0 {
        return None;
    }

    let (mut min_u, mut min_v) = (f32::INFINITY, f32::INFINITY);
    let (mut max_u, mut max_v) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in bsp.face_vertices(face) {
        let (u, v) = ti.lightcoord(p);
        min_u = min_u.min(u);
        max_u = max_u.max(u);
        min_v = min_v.min(v);
        max_v = max_v.max(v);
    }
    let index = |value: f32, min: f32, max: f32, count: usize| -> usize {
        if count <= 1 || max <= min {
            return 0;
        }
        let t = (value - min) / (max - min) * (count - 1) as f32;
        (t.round().max(0.0) as usize).min(count - 1)
    };
    let (u, v) = ti.lightcoord(point);
    let x = index(u, min_u, max_u, w);
    let y = index(v, min_v, max_v, h);
    let sample = bsp.lighting.get(f.lightmap_offset as usize + y * w + x)?;
    Some(sample.to_linear() / 255.0)
}

/// How much of the light reaching a face it sends back: its texture's average
/// colour, as Cleave measured it.
fn reflectivity(bsp: &Bsp, face: usize) -> Vec3 {
    bsp.faces
        .get(face)
        .and_then(|f| bsp.texinfo.get(f.texinfo as usize))
        .and_then(|ti| bsp.texdata.get(ti.texdata as usize))
        .map(|td| Vec3::from_array(td.reflectivity))
        .unwrap_or(Vec3::splat(0.5))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_polygon_contains_its_centre_and_not_a_point_outside() {
        let square = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 64.0, 0.0),
            Vec3::new(64.0, 64.0, 0.0),
            Vec3::new(64.0, 0.0, 0.0),
        ];
        assert!(contains(&square, Vec3::Z, Vec3::new(32.0, 32.0, 0.0)));
        assert!(
            contains(&square, Vec3::Z, Vec3::new(0.0, 32.0, 0.0)),
            "edges count"
        );
        assert!(!contains(&square, Vec3::Z, Vec3::new(80.0, 32.0, 0.0)));
        // The other winding answers the same.
        let mut reversed = square;
        reversed.reverse();
        assert!(contains(&reversed, Vec3::Z, Vec3::new(32.0, 32.0, 0.0)));
        assert!(!contains(&reversed, Vec3::Z, Vec3::new(-5.0, 32.0, 0.0)));
    }

    #[test]
    fn probe_origins_come_from_env_cubemap_entities_only() {
        let mut bsp = Bsp::new();
        bsp.entities = r#"
entity { "classname" "worldspawn" }
entity { "classname" "env_cubemap" "origin" "1 2 3" }
entity { "classname" "light" "origin" "9 9 9" }
entity { "classname" "env_cubemap" "origin" "-4 5 64" }
"#
        .into();
        assert_eq!(
            probe_origins(&bsp.entities_kv().unwrap()),
            vec![Vec3::new(1.0, 2.0, 3.0), Vec3::new(-4.0, 5.0, 64.0)]
        );
    }

    /// Two rooms with a wall between, a probe and a lamp in each, one lit
    /// red and one blue.
    fn red_and_blue() -> World {
        let mut map = kerosene_map::Map::new();
        for (lo, hi) in [
            ([-16.0, -16.0, -16.0], [528.0, 272.0, 0.0]),
            ([-16.0, -16.0, 128.0], [528.0, 272.0, 144.0]),
            ([-16.0, -16.0, 0.0], [0.0, 272.0, 128.0]),
            ([512.0, -16.0, 0.0], [528.0, 272.0, 128.0]),
            ([0.0, -16.0, 0.0], [512.0, 0.0, 128.0]),
            ([0.0, 256.0, 0.0], [512.0, 272.0, 128.0]),
            ([250.0, 0.0, 0.0], [262.0, 256.0, 128.0]),
        ] {
            let b = kerosene_math::Aabb::new(Vec3::from_array(lo), Vec3::from_array(hi));
            map.add_world_solid(kerosene_map::Solid::cube(b, "dev/wall"));
        }
        for (at, light) in [
            ("120 128 100", "255 0 0 4000"),
            ("390 128 100", "0 0 255 4000"),
        ] {
            let e = map.add_entity("light");
            e.set("origin", at).set("_light", light);
        }
        // The first is a hand's breadth from the wall: nearer to some of the
        // blue room's floor than the blue room's own.
        for at in ["240 128 40", "480 128 40"] {
            map.add_entity("env_cubemap").set("origin", at);
        }
        let mut world = cleave::scene::compile(&map, &Default::default())
            .unwrap()
            .world;
        let entities = world.entities_kv().unwrap();
        let lights = crate::lights::LightSet::from_kv(&entities);
        crate::light::bake(&mut world, &lights, &Default::default());
        let (cubemaps, stats) = bake_world(&world, &probe_origins(&entities), 8, Vec3::splat(9.0));
        assert_eq!((stats.probes, stats.buried, stats.unresolved), (2, 0, 0));
        world.cubemaps = Some(cubemaps);
        assign(&mut world);
        world.validate().unwrap();
        world
    }

    #[test]
    fn a_probe_sees_the_lit_room_it_is_in() {
        let world = red_and_blue();
        let probes = &world.cubemaps.as_ref().unwrap().probes;
        let mean = |i: usize| {
            let texels = &probes[i].texels;
            let all: Vec3 = texels.iter().map(|&t| kerosene_bsp::decode_rgb9e5(t)).sum();
            all / texels.len() as f32
        };
        assert!(mean(0).x > 0.01 && mean(0).z == 0.0, "{}", mean(0));
        assert!(mean(1).z > 0.01 && mean(1).x == 0.0, "{}", mean(1));
    }

    #[test]
    fn a_surface_reflects_the_room_it_is_in() {
        let world = red_and_blue();
        let mut seen = [0; 2];
        for t in world.indices.as_chunks::<3>().0 {
            let t = t.map(|i| &world.vertices[i as usize]);
            let middle = t.iter().map(|v| Vec3::from(v.position)).sum::<Vec3>() / 3.0;
            let front = middle + Vec3::from(t[0].normal);
            // Not the outsides of the walls.
            if front.cmpgt(Vec3::ZERO).all() && front.cmplt(Vec3::new(512.0, 256.0, 128.0)).all() {
                let room = usize::from(front.x > 256.0);
                seen[room] += 1;
                assert_eq!(t.map(|v| v.probe), [room as u32; 3], "at {middle}");
            }
        }
        assert!(seen[0] > 8 && seen[1] > 8, "{seen:?}");
    }
}
