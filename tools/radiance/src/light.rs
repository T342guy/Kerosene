// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Baking lightmaps.
//!
//! Every lit surface has a grid of *luxels*, each the light arriving at one
//! patch of it. **Direct** light is asked for at each: which lights can be
//! seen from here? **Bounced** light is gathered: look out from the surface in
//! a few hundred directions, and add up how brightly lit whatever is there is.
//! That changes slowly across a surface, so it is gathered at every second or
//! third luxel and smoothed between them.
//!
//! The directions are the same ones everywhere. Random ones would be as right
//! on average, and would leave every wall a little blotchy.

use crate::bake::{BakeOptions, BakeStats, Progress};
use crate::lights::LightSet;
use crate::surfaces::{Drawn, Place, Surface};
use kerosene_math::{Vec2, Vec3};
use kerosene_world::{VisKind, World, contents, encode_rgb9e5, surf};
use rayon::prelude::*;

/// Directions looked in for bounced light.
const DIRECTIONS: usize = 384;
/// About how far apart, in world units, bounced light is gathered.
const GATHER_EVERY: f32 = 32.0;
/// Further than this there is nothing.
const FAR: f32 = 65536.0;

/// The light on each luxel of a surface; `None` where the surface is not.
type Luxels = Vec<Option<Vec3>>;

/// Light every chart of a world.
pub fn bake(world: &mut World, lights: &LightSet, options: &BakeOptions) -> BakeStats {
    let surfaces = Surface::all(world);
    let mut stats = BakeStats {
        faces_lit: surfaces.len(),
        faces_unlit: world
            .chunks
            .iter()
            .filter(|c| c.page == kerosene_world::NO_PAGE)
            .count(),
        luxels: surfaces.iter().map(Surface::luxels).sum(),
        ..Default::default()
    };

    let progress = Progress::new("direct", surfaces.len());
    let near = Near::new(world, lights);
    let direct: Vec<Luxels> = surfaces
        .par_iter()
        .map(|s| {
            let lit = direct(world, s, &near, lights, options);
            progress.tick();
            lit
        })
        .collect();

    let mut total = direct.clone();
    if options.bounces > 0 {
        let drawn = Drawn::new(world);
        let ways = directions();
        for bounce in 0..options.bounces {
            let label = format!("bounce {}/{}", bounce + 1, options.bounces);
            let progress = Progress::new(&label, surfaces.len());
            let out = Glow::new(world, &surfaces, &total);
            let bounced: Vec<(Luxels, usize)> = surfaces
                .par_iter()
                .map(|s| {
                    let lit = bounced(world, s, &drawn, &out, &ways);
                    progress.tick();
                    lit
                })
                .collect();
            stats.bounce_patches = bounced.iter().map(|(_, n)| n).sum();
            // Direct light plus what bounced, which already holds the bounce
            // before: that is how light gets around two corners.
            for ((total, direct), (bounced, _)) in total.iter_mut().zip(&direct).zip(bounced) {
                for ((t, d), b) in total.iter_mut().zip(direct).zip(bounced) {
                    *t = d.map(|d| d + b.unwrap_or_default());
                }
            }
        }
    }

    for page in &mut world.lightmaps {
        page.texels = vec![0; (page.width * page.height) as usize];
    }
    for (s, mut luxels) in surfaces.iter().zip(total) {
        let (w, h) = (s.chart.width as usize, s.chart.height as usize);
        stats.luxels_rescued += spread(&mut luxels, w, h);
        let page = &mut world.lightmaps[s.chart.page as usize];
        for (i, light) in luxels.iter().enumerate() {
            let (x, y) = (s.chart.x as usize + i % w, s.chart.y as usize + i / w);
            let light = light.unwrap_or_default() * (options.scale / 255.0);
            page.texels[x + y * page.width as usize] = encode_rgb9e5(light);
        }
    }
    stats
}

/// Which lights are worth asking about from where.
///
/// A level has hundreds of lamps and any one place is lit by a few. Umbra has
/// worked out what can be seen from where: a lamp that can be seen neither
/// from here nor from anywhere next to here does not light it. The places next
/// to here are asked as well because Umbra can miss a sliver, and a sliver of
/// light missing from a floor shows.
struct Near {
    /// By cluster, and after the last of them for somewhere that is in none.
    lights: Vec<Vec<u32>>,
}

impl Near {
    fn new(world: &World, lights: &LightSet) -> Near {
        let homes: Vec<Option<u16>> = lights
            .lights
            .iter()
            .map(|l| {
                if l.is_sun() {
                    None
                } else {
                    world.cluster_at(l.origin)
                }
            })
            .collect();
        let clusters = world.cells.clusters.len();
        let mut around: Vec<Vec<u16>> = (0..clusters as u16).map(|c| vec![c]).collect();
        for link in &world.cells.links {
            around[link.a as usize].push(link.b as u16);
            around[link.b as usize].push(link.a as u16);
        }
        let all = 0..homes.len() as u32;
        let mut near: Vec<Vec<u32>> = around
            .par_iter()
            .map(|around| {
                let seen = |home| {
                    around
                        .iter()
                        .any(|&c| world.reaches(Some(c), home, VisKind::Pvs))
                };
                all.clone().filter(|&i| seen(homes[i as usize])).collect()
            })
            .collect();
        near.push(all.collect());
        Near { lights: near }
    }

    fn of(&self, world: &World, place: &Place) -> &[u32] {
        let last = self.lights.len() - 1;
        let cluster = world.cluster_at(place.at).map_or(last, usize::from);
        &self.lights[cluster]
    }
}

/// Light straight from the lights.
fn direct(
    world: &World,
    s: &Surface,
    near: &Near,
    lights: &LightSet,
    options: &BakeOptions,
) -> Luxels {
    let n = options.supersample.max(1);
    let w = s.chart.width;
    (0..s.luxels() as u32)
        .map(|i| {
            let middle = Vec2::new((i % w) as f32, (i / w) as f32);
            let (mut sum, mut taken) = (Vec3::ZERO, 0);
            let mut which: Option<&[u32]> = None;
            for k in 0..n * n {
                // Spread over the luxel, so that the edge of a shadow comes
                // out as how much of the luxel is in it.
                let aside = Vec2::new((k % n) as f32 + 0.5, (k / n) as f32 + 0.5) / n as f32;
                if let Some(place) = s.place(world, middle + aside - 0.5) {
                    let which = *which.get_or_insert_with(|| near.of(world, &place));
                    let ambient = lights.ambient * options.ambient_scale;
                    sum += ambient + arriving(world, &place, lights, which);
                    taken += 1;
                }
            }
            (taken > 0).then(|| sum / taken as f32)
        })
        .collect()
}

/// Light arriving at a place from those lights that can be seen from it.
fn arriving(world: &World, place: &Place, lights: &LightSet, which: &[u32]) -> Vec3 {
    let mut total = Vec3::ZERO;
    for &light in which {
        let light = &lights.lights[light as usize];
        let Some((intensity, direction)) = light.sample(place.at) else {
            continue;
        };
        // A surface edge-on to a light receives none of it.
        let square_on = place.normal.dot(direction);
        if square_on <= 0.0 {
            continue;
        }
        let trace = world.trace_ray(
            place.at,
            light.shadow_target(place.at),
            contents::MASK_OPAQUE,
        );
        // The sun is behind the sky: a ray that got that far is lit.
        let reached = !trace.hit() || (light.is_sun() && trace.surface_flags & surf::SKY != 0);
        if reached {
            total += intensity * square_on;
        }
    }
    total
}

/// How much light each luxel sends back out.
struct Glow<'a> {
    surfaces: &'a [Surface],
    luxels: Vec<Vec<Vec3>>,
}

impl<'a> Glow<'a> {
    fn new(world: &World, surfaces: &'a [Surface], light: &[Luxels]) -> Glow<'a> {
        Glow {
            surfaces,
            luxels: surfaces
                .iter()
                .zip(light)
                .map(|(s, light)| {
                    let material = &world.materials[s.chart.material as usize];
                    let back = Vec3::from(material.reflectivity);
                    light.iter().map(|l| l.unwrap_or_default() * back).collect()
                })
                .collect(),
        }
    }

    fn at(&self, chart: u32, page: Vec2) -> Vec3 {
        let c = &self.surfaces[chart as usize].chart;
        let x = (page.x as u32).clamp(c.x, c.x + c.width - 1) - c.x;
        let y = (page.y as u32).clamp(c.y, c.y + c.height - 1) - c.y;
        self.luxels[chart as usize][(x + y * c.width) as usize]
    }
}

/// Directions out of a surface facing up, more of them where more light comes
/// from, and as even as they can be.
fn directions() -> Vec<Vec3> {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    (0..DIRECTIONS)
        .map(|i| {
            let u = (i as f32 + 0.5) / DIRECTIONS as f32;
            let (sin, cos) = (i as f32 * golden).sin_cos();
            let out = u.sqrt();
            Vec3::new(out * cos, out * sin, (1.0 - u).sqrt())
        })
        .collect()
}

/// Light that has come off other surfaces, and how many places it was
/// gathered at.
fn bounced(
    world: &World,
    s: &Surface,
    drawn: &Drawn,
    glow: &Glow<'_>,
    ways: &[Vec3],
) -> (Luxels, usize) {
    let (w, h) = (s.chart.width as usize, s.chart.height as usize);
    let step = ((GATHER_EVERY / s.luxel_size()).round() as usize).clamp(1, 8);
    // The last is always one of them, or the far edge would be a guess.
    let along = |n: usize| (n - 1).div_ceil(step) + 1;
    let (cols, rows) = (along(w), along(h));
    let at = |i: usize, n: usize| (i * step).min(n - 1);
    let mut places = 0;
    let coarse: Vec<Option<Vec3>> = (0..cols * rows)
        .map(|i| {
            let p = Vec2::new(at(i % cols, w) as f32, at(i / cols, h) as f32);
            let place = s.place(world, p)?;
            places += 1;
            Some(gather(world, &place, drawn, glow, ways))
        })
        .collect();

    let fine = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (cx, cy) = (x / step, y / step);
            let (mut sum, mut weight) = (Vec3::ZERO, 0.0);
            for (ix, iy) in [(cx, cy), (cx + 1, cy), (cx, cy + 1), (cx + 1, cy + 1)] {
                if ix >= cols || iy >= rows {
                    continue;
                }
                let Some(light) = coarse[ix + iy * cols] else {
                    continue;
                };
                let near = |v: usize, c: usize, n: usize| {
                    1.0 - (v as f32 - at(c, n) as f32).abs() / step as f32
                };
                let k = near(x, ix, w).max(0.0) * near(y, iy, h).max(0.0);
                sum += light * k;
                weight += k;
            }
            (weight > 1e-4).then(|| sum / weight)
        })
        .collect();
    (fine, places)
}

fn gather(world: &World, place: &Place, drawn: &Drawn, glow: &Glow<'_>, ways: &[Vec3]) -> Vec3 {
    let (t, b) = place.normal.any_orthonormal_pair();
    let mut sum = Vec3::ZERO;
    for way in ways {
        let way = t * way.x + b * way.y + place.normal * way.z;
        let trace = world.trace_ray(place.at, place.at + way * FAR, contents::MASK_OPAQUE);
        if let Some(plane) = trace.plane
            && trace.surface_flags & surf::SKY == 0
            && let Some((chart, page)) = drawn.luxel(trace.endpos, plane.normal)
        {
            sum += glow.at(chart, page);
        }
    }
    // The directions are already spread as the light is, so what arrives is
    // simply the average of what was seen.
    sum / ways.len() as f32
}

/// Give luxels that are not on the surface the light of those beside them
/// that are. Returns how many.
fn spread(luxels: &mut Luxels, w: usize, h: usize) -> usize {
    let mut filled = 0;
    for _ in 0..2 {
        let before = luxels.clone();
        for (i, luxel) in luxels.iter_mut().enumerate() {
            if luxel.is_some() {
                continue;
            }
            let (x, y) = (i % w, i / w);
            let (mut sum, mut n) = (Vec3::ZERO, 0);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    if let Some(light) = before[nx + ny * w] {
                        sum += light;
                        n += 1;
                    }
                }
            }
            if n > 0 {
                *luxel = Some(sum / n as f32);
                filled += 1;
            }
        }
    }
    filled
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_map::{Map, Mesh, MeshFace, Solid};
    use kerosene_math::Aabb;
    use kerosene_world::decode_rgb9e5;

    fn slab(lo: [f32; 3], hi: [f32; 3]) -> Solid {
        Solid::cube(Aabb::new(lo.into(), hi.into()), "dev/wall")
    }

    fn lit(map: &Map, options: &BakeOptions) -> World {
        let mut world = cleave::scene::compile(map, &Default::default())
            .unwrap()
            .world;
        let lights = LightSet::from_kv(&world.entities_kv().unwrap());
        bake(&mut world, &lights, options);
        world.validate().unwrap();
        world
    }

    fn lamp(map: &mut Map, at: &str, light: &str) {
        let e = map.add_entity("light");
        e.set("origin", at).set("_light", light);
    }

    /// The light the renderer would show at a place on a surface: filtered,
    /// as it will be.
    fn seen(world: &World, drawn: &Drawn, at: [f32; 3], normal: [f32; 3]) -> f32 {
        let (chart, page) = drawn
            .luxel(at.into(), normal.into())
            .expect("there is a lit surface there");
        let c = &world.charts[chart as usize];
        let p = &world.lightmaps[c.page as usize];
        let (base, part) = ((page - 0.5).floor(), (page - 0.5).fract());
        let mut sum = 0.0;
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (x, y) = (base.x as u32 + dx, base.y as u32 + dy);
            let near = |d: u32, f: f32| if d == 0 { 1.0 - f } else { f };
            let texel = p.texels[(x.min(p.width - 1) + y.min(p.height - 1) * p.width) as usize];
            sum += decode_rgb9e5(texel).x * 255.0 * near(dx, part.x) * near(dy, part.y);
        }
        sum
    }

    const DIRECT: BakeOptions = BakeOptions {
        supersample: 2,
        bounces: 0,
        scale: 1.0,
        ambient_scale: 1.0,
    };

    #[test]
    fn light_falls_off_and_shadows_fall() {
        let mut map = Map::new();
        map.add_world_solid(slab([0.0, 0.0, -16.0], [512.0, 512.0, 0.0]));
        map.add_world_solid(slab([240.0, 240.0, 40.0], [272.0, 272.0, 50.0]));
        lamp(&mut map, "256 256 160", "255 255 255 300");
        let w = lit(&map, &DIRECT);
        let drawn = Drawn::new(&w);
        let floor = |x: f32, y: f32| seen(&w, &drawn, [x, y, 0.0], [0.0, 0.0, 1.0]);
        // Under the little roof it is dark; beside it, it is not; and further
        // off it is less.
        assert!(floor(256.0, 256.0) < 1.0, "{}", floor(256.0, 256.0));
        assert!(floor(330.0, 256.0) > floor(450.0, 256.0));
        assert!(floor(450.0, 256.0) > 5.0);
        // The roof's own top is lit: nearest of all.
        let top = seen(&w, &drawn, [256.0, 256.0, 50.0], [0.0, 0.0, 1.0]);
        assert!(top > floor(330.0, 256.0), "{top}");
    }

    #[test]
    fn the_edges_of_a_lit_floor_are_not_dark() {
        // Walls come right down to it, so that everything past its edges is
        // inside something.
        let mut map = Map::new();
        map.add_world_solid(slab([0.0, 0.0, -16.0], [300.0, 300.0, 0.0]));
        map.add_world_solid(slab([-16.0, 0.0, -16.0], [0.0, 300.0, 128.0]));
        map.add_world_solid(slab([300.0, 0.0, -16.0], [316.0, 300.0, 128.0]));
        lamp(&mut map, "150 150 400", "255 255 255 1000");
        let w = lit(&map, &DIRECT);
        let drawn = Drawn::new(&w);
        for x in [0.5f32, 2.0, 8.0, 298.0, 299.5] {
            let edge = seen(&w, &drawn, [x, 150.0, 0.0], [0.0, 0.0, 1.0]);
            let near = seen(
                &w,
                &drawn,
                [x.clamp(20.0, 280.0), 150.0, 0.0],
                [0.0, 0.0, 1.0],
            );
            assert!(
                (edge / near - 1.0).abs() < 0.1,
                "{edge} beside {near} at {x}"
            );
        }
    }

    #[test]
    fn light_bounces_into_what_no_lamp_can_see() {
        // A lamp under a shelf: nothing straight from it gets above.
        let mut map = Map::new();
        for s in [
            slab([-16.0, -16.0, -16.0], [528.0, 528.0, 0.0]),
            slab([-16.0, -16.0, 256.0], [528.0, 528.0, 272.0]),
            slab([-16.0, -16.0, 0.0], [0.0, 528.0, 256.0]),
            slab([512.0, -16.0, 0.0], [528.0, 528.0, 256.0]),
            slab([0.0, -16.0, 0.0], [512.0, 0.0, 256.0]),
            slab([0.0, 512.0, 0.0], [512.0, 528.0, 256.0]),
            slab([0.0, 0.0, 120.0], [300.0, 512.0, 136.0]),
        ] {
            map.add_world_solid(s);
        }
        lamp(&mut map, "100 256 60", "255 255 255 20000");
        let shelf = |bounces| {
            let w = lit(&map, &BakeOptions { bounces, ..DIRECT });
            seen(&w, &Drawn::new(&w), [100.0, 256.0, 136.0], [0.0, 0.0, 1.0])
        };
        let (none, one, three) = (shelf(0), shelf(1), shelf(3));
        assert!(none < 0.1, "{none}");
        assert!(one > 0.5, "{one}");
        assert!(three > one * 1.2, "{three} after {one}");
    }

    #[test]
    fn a_curve_is_lit_as_a_curve() {
        // A pillar of 12 flats, smooth, with the light from one side.
        let (sides, radius, height) = (12u32, 64.0f32, 128.0);
        let mut mesh = Mesh::new(1);
        for z in [0.0, height] {
            for i in 0..sides {
                let (sin, cos) = (i as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
                mesh.vertices.push(Vec3::new(cos * radius, sin * radius, z));
            }
        }
        let mut faces: Vec<Vec<u32>> = (0..sides)
            .map(|i| {
                let j = (i + 1) % sides;
                vec![i, i + sides, j + sides, j]
            })
            .collect();
        faces.push((0..sides).rev().map(|i| i + sides).collect());
        faces.push((0..sides).collect());
        for f in faces {
            let points: Vec<Vec3> = f.iter().map(|i| mesh.vertices[*i as usize]).collect();
            mesh.faces.push(MeshFace::new(0, f, &points, "dev/wall"));
        }
        for face in &mut mesh.faces {
            face.lightmap_scale = 4.0;
        }
        mesh.set("smoothing", "40");
        let mut map = Map::new();
        map.world.meshes.push(mesh);
        lamp(&mut map, "4000 0 64", "255 255 255 4000000");
        let w = lit(&map, &DIRECT);
        let drawn = Drawn::new(&w);
        let around = |degrees: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            // On the flat, which is a little inside the circle.
            let n = ((degrees / 30.0).floor() * 30.0 + 15.0).to_radians();
            let flat = Vec3::new(n.cos(), n.sin(), 0.0);
            let out = radius * 15f32.to_radians().cos() / (n - degrees.to_radians()).cos();
            let at = [cos * out, sin * out, 64.0];
            seen(&w, &drawn, at, flat.to_array())
        };
        let front = around(1.0);
        let mut last = front;
        for step in 1..30 {
            let degrees = 1.0 + step as f32 * 3.0;
            let light = around(degrees);
            // As much as the curve is turned to the light, all the way round
            // to where it is turned from it, with no steps at the flats.
            let want = front * degrees.to_radians().cos().max(0.0);
            assert!(
                (light - want).abs() < front * 0.06,
                "{light}, not {want}, at {degrees}"
            );
            assert!((light - last).abs() < front * 0.1, "a step at {degrees}");
            last = light;
        }
    }

    #[test]
    fn the_sun_comes_in_only_through_the_sky() {
        let mut map = Map::new();
        map.add_world_solid(slab([0.0, 0.0, -16.0], [512.0, 512.0, 0.0]));
        map.add_world_solid(slab([0.0, 0.0, 200.0], [256.0, 512.0, 216.0]));
        map.add_world_solid(Solid::cube(
            Aabb::new(Vec3::new(256.0, 0.0, 200.0), Vec3::new(512.0, 512.0, 216.0)),
            "tools/sky",
        ));
        let sun = map.add_entity("light_environment");
        sun.set("angles", "90 0 0").set("_light", "255 255 255 200");
        let w = lit(&map, &DIRECT);
        let drawn = Drawn::new(&w);
        let floor = |x: f32| seen(&w, &drawn, [x, 256.0, 0.0], [0.0, 0.0, 1.0]);
        assert!(floor(100.0) < 0.1);
        assert!((floor(400.0) - 200.0).abs() < 2.0, "{}", floor(400.0));
    }
}
