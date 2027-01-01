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

use crate::lights::{Light, LightSet};
use crate::props::Props;
use crate::space;
use crate::surfaces::{Drawn, Place, Surface};
use kerosene_math::{Vec2, Vec3};
use kerosene_world::{LightGrid, VisKind, World, contents, encode_rgb9e5, surf};
use rayon::prelude::*;

/// Directions looked in for bounced light.
const DIRECTIONS: usize = 384;
/// About how far apart, in world units, bounced light is gathered.
const GATHER_EVERY: f32 = 32.0;
/// Further than this there is nothing.
pub const FAR: f32 = 65536.0;

#[derive(Clone, Debug)]
pub struct BakeOptions {
    /// Samples per luxel per axis. 1 is fast and hard-edged; 2 or 3 softens
    /// the stair-stepping along shadow boundaries.
    pub supersample: u32,
    /// How many times light bounces off surfaces.
    pub bounces: u32,
    /// Multiplier on everything, for exposure.
    pub scale: f32,
    /// Multiplier on the flat ambient term.
    pub ambient_scale: f32,
}

impl Default for BakeOptions {
    fn default() -> Self {
        BakeOptions {
            supersample: 2,
            bounces: 1,
            scale: 1.0,
            ambient_scale: 1.0,
        }
    }
}

/// How a bake went.
#[derive(Default, Debug)]
pub struct BakeStats {
    pub surfaces: usize,
    /// Chunks that take no lightmap: sky, water.
    pub chunks_unlit: usize,
    pub luxels: usize,
    /// Luxels lying wholly inside something, which take the light of those
    /// around them.
    pub luxels_rescued: usize,
    /// Places bounced light was gathered at.
    pub gathered: usize,
    /// Points in the open space that were lit.
    pub points: usize,
}

/// The light on each luxel of a surface; `None` where the surface is not.
type Luxels = Vec<Option<Vec3>>;

/// Light every chart of a world, and its open space.
pub fn bake(
    world: &mut World,
    lights: &LightSet,
    props: &mut Props,
    options: &BakeOptions,
) -> BakeStats {
    let surfaces = Surface::all(world);
    let mut stats = BakeStats {
        surfaces: surfaces.len(),
        chunks_unlit: world
            .chunks
            .iter()
            .filter(|c| c.page == kerosene_world::NO_PAGE)
            .count(),
        luxels: surfaces.iter().map(Surface::luxels).sum(),
        ..Default::default()
    };

    let progress = Progress::new("direct", surfaces.len());
    let near = Near::new(world, lights);
    let ambient = lights.ambient * options.ambient_scale;
    let nothing = Props::default();
    let lit = Lit {
        world,
        props: &nothing,
        ambient,
        lights,
        near: &near,
        surfaces: None,
    };
    if options.bounces > 0 {
        props.light(|props, at, normal| {
            let place = Place { at, normal };
            ambient + Lit { props, ..lit }.arriving(&place, near.of(world, at))
        });
    }
    let lit = Lit { props, ..lit };
    let direct: Vec<Luxels> = surfaces
        .par_iter()
        .map(|s| {
            let luxels = direct(&lit, s, options);
            progress.tick();
            luxels
        })
        .collect();

    let mut total = direct.clone();
    let drawn = (options.bounces > 0).then(|| Drawn::new(world));
    if let Some(drawn) = &drawn {
        let ways = directions();
        for bounce in 0..options.bounces {
            let label = format!("bounce {}/{}", bounce + 1, options.bounces);
            let progress = Progress::new(&label, surfaces.len());
            let glow = Glow::new(world, &surfaces, &total);
            let lit = Lit {
                surfaces: Some((drawn, &glow)),
                ..lit
            };
            let bounced: Vec<(Luxels, usize)> = surfaces
                .par_iter()
                .map(|s| {
                    let luxels = bounced(&lit, s, &ways);
                    progress.tick();
                    luxels
                })
                .collect();
            stats.gathered = bounced.iter().map(|(_, n)| n).sum();
            // Direct light plus what bounced, which already holds the bounce
            // before: that is how light gets around two corners.
            for ((total, direct), (bounced, _)) in total.iter_mut().zip(&direct).zip(bounced) {
                for ((t, d), b) in total.iter_mut().zip(direct).zip(bounced) {
                    *t = d.map(|d| d + b.unwrap_or_default());
                }
            }
        }
    }

    // Last, so that what is seen from there has all of its light.
    let glow = Glow::new(world, &surfaces, &total);
    let lit = Lit {
        surfaces: drawn.as_ref().map(|drawn| (drawn, &glow)),
        ..lit
    };
    let grid = space::bake(&lit, options.scale / 255.0);
    stats.points = grid.as_ref().map_or(0, LightGrid::len);
    world.lightgrid = grid;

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

    fn of(&self, world: &World, at: Vec3) -> &[u32] {
        let last = self.lights.len() - 1;
        let cluster = world.cluster_at(at).map_or(last, usize::from);
        &self.lights[cluster]
    }
}

/// A scene with its lamps on, to ask how much light there is of.
#[derive(Clone, Copy)]
pub struct Lit<'a> {
    pub world: &'a World,
    pub props: &'a Props,
    /// Light that is everywhere.
    pub ambient: Vec3,
    lights: &'a LightSet,
    near: &'a Near,
    /// How brightly lit every surface is, once that is known.
    surfaces: Option<(&'a Drawn, &'a Glow<'a>)>,
}

impl Lit<'_> {
    /// The lamps that can be seen from a place, each with the way to it and
    /// the light straight from it.
    pub fn reaching(&self, at: Vec3) -> impl Iterator<Item = (&Light, Vec3, Vec3)> {
        self.reaching_from(at, self.near.of(self.world, at), None)
    }

    /// Those out of `which`, and in front of a surface that faces some way if
    /// there is one.
    fn reaching_from<'s>(
        &'s self,
        at: Vec3,
        which: &'s [u32],
        facing: Option<Vec3>,
    ) -> impl Iterator<Item = (&'s Light, Vec3, Vec3)> {
        which.iter().filter_map(move |&light| {
            let light = &self.lights.lights[light as usize];
            let (intensity, direction) = light.sample(at)?;
            // A surface edge-on to a light receives none of it.
            if facing.is_some_and(|normal| normal.dot(direction) <= 0.0) {
                return None;
            }
            let lamp = light.shadow_target(at);
            let trace = self.world.trace_ray(at, lamp, contents::MASK_OPAQUE);
            // The sun is behind the sky: a ray that got that far is lit.
            let reached = !trace.hit() || (light.is_sun() && trace.surface_flags & surf::SKY != 0);
            (reached && !self.props.hide(lamp, at)).then_some((light, direction, intensity))
        })
    }

    /// Light arriving at a place on a surface from those lights that can be
    /// seen from it.
    fn arriving(&self, place: &Place, which: &[u32]) -> Vec3 {
        self.reaching_from(place.at, which, Some(place.normal))
            .map(|(_, direction, intensity)| intensity * place.normal.dot(direction))
            .sum()
    }

    /// Light coming back off whatever is first along a line. None from the
    /// sky, which is a lamp of its own, and none until the surfaces are lit.
    pub fn looking(&self, from: Vec3, to: Vec3) -> Vec3 {
        let Some((drawn, glow)) = self.surfaces else {
            return Vec3::ZERO;
        };
        let trace = self.world.trace_ray(from, to, contents::MASK_OPAQUE);
        if let Some((light, _)) = self.props.seen(from, trace.endpos) {
            return light;
        }
        if let Some(plane) = trace.plane
            && trace.surface_flags & surf::SKY == 0
            && let Some((chart, page)) = drawn.luxel(trace.endpos, plane.normal)
        {
            return glow.at(chart, page);
        }
        Vec3::ZERO
    }

    /// Whether anything has come off the surfaces yet.
    pub fn bounces(&self) -> bool {
        self.surfaces.is_some()
    }
}

/// Light straight from the lights.
fn direct(lit: &Lit<'_>, s: &Surface, options: &BakeOptions) -> Luxels {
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
                if let Some(place) = s.place(lit.world, middle + aside - 0.5) {
                    let which = *which.get_or_insert_with(|| lit.near.of(lit.world, place.at));
                    sum += lit.ambient + lit.arriving(&place, which);
                    taken += 1;
                }
            }
            (taken > 0).then(|| sum / taken as f32)
        })
        .collect()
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
fn bounced(lit: &Lit<'_>, s: &Surface, ways: &[Vec3]) -> (Luxels, usize) {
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
            let place = s.place(lit.world, p)?;
            places += 1;
            Some(gather(lit, &place, ways))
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

fn gather(lit: &Lit<'_>, place: &Place, ways: &[Vec3]) -> Vec3 {
    let (t, b) = place.normal.any_orthonormal_pair();
    let sum: Vec3 = ways
        .iter()
        .map(|way| t * way.x + b * way.y + place.normal * way.z)
        .map(|way| lit.looking(place.at, place.at + way * FAR))
        .sum();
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

/// A line every tenth of the way through a pass, from whichever thread
/// crosses the mark. Lighting is the longest stage of a build, and a build
/// that prints nothing for minutes looks hung.
struct Progress {
    label: String,
    total: usize,
    done: std::sync::atomic::AtomicUsize,
    started: std::time::Instant,
}

impl Progress {
    fn new(label: &str, total: usize) -> Progress {
        Progress {
            label: label.to_string(),
            total,
            done: std::sync::atomic::AtomicUsize::new(0),
            started: std::time::Instant::now(),
        }
    }

    fn tick(&self) {
        let done = self.done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let step = (self.total / 10).max(1);
        if self.total >= 200 && done.is_multiple_of(step) && done < self.total {
            println!(
                "  {:<10} {}% ({done}/{} surfaces, {:.0}s)",
                self.label,
                done * 100 / self.total,
                self.total,
                self.started.elapsed().as_secs_f32()
            );
        }
    }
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
        let mut world = cleave::compile(map, &Default::default()).unwrap().world;
        let lights = LightSet::from_kv(&world.entities_kv().unwrap());
        bake(&mut world, &lights, &mut Props::default(), options);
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

    /// A floor with a wall standing on it, and whatever entities.
    fn corner(entities: &[(&str, &[(&str, &str)])]) -> Map {
        let mut map = Map::new();
        map.add_world_solid(slab([0.0, 0.0, -16.0], [256.0, 256.0, 0.0]));
        map.add_world_solid(slab([-16.0, 0.0, -16.0], [0.0, 256.0, 128.0]));
        for (class, keys) in entities {
            let e = map.add_entity(class);
            for (k, v) in *keys {
                e.set(k, *v);
            }
        }
        map
    }

    fn every_luxel(w: &World) -> Vec<Vec3> {
        let pages = w.lightmaps.iter().flat_map(|p| &p.texels);
        pages.map(|t| decode_rgb9e5(*t) * 255.0).collect()
    }

    #[test]
    fn with_no_lights_everything_is_black() {
        let w = lit(&corner(&[]), &DIRECT);
        assert!(every_luxel(&w).iter().all(|l| *l == Vec3::ZERO));
    }

    #[test]
    fn ambient_light_reaches_everywhere_and_exposure_multiplies_it() {
        let sky: &[(&str, &str)] = &[("_light", "255 255 255 0"), ("_ambient", "255 255 255 40")];
        let map = corner(&[("light_environment", sky)]);
        for (scale, ambient_scale, want) in [(1.0, 1.0, 40.0), (2.0, 1.0, 80.0), (1.0, 0.5, 20.0)] {
            let options = BakeOptions {
                scale,
                ambient_scale,
                ..DIRECT
            };
            let w = lit(&map, &options);
            let drawn = Drawn::new(&w);
            for (at, normal) in [
                ([128.0, 128.0, 0.0], [0.0, 0.0, 1.0]),
                ([0.0, 128.0, 64.0], [1.0, 0.0, 0.0]),
            ] {
                let seen = seen(&w, &drawn, at, normal);
                assert!((seen - want).abs() < 1.0, "{seen}, not {want}");
            }
        }
    }

    #[test]
    fn the_sky_takes_no_lightmap() {
        let mut map = corner(&[("light", &[("origin", "99 99 99"), ("_light", "9 9 9 9")])]);
        let bare = lit(&map, &DIRECT).charts.len();
        map.add_world_solid(Solid::cube(
            Aabb::new(Vec3::new(0.0, 0.0, 300.0), Vec3::new(256.0, 256.0, 316.0)),
            "tools/sky",
        ));
        map.add_world_solid(Solid::cube(
            Aabb::new(Vec3::new(300.0, 0.0, 0.0), Vec3::new(316.0, 256.0, 99.0)),
            "tools/nodraw",
        ));
        assert_eq!(lit(&map, &DIRECT).charts.len(), bare);
    }

    #[test]
    fn a_bounce_reaches_the_wall_beside_a_lit_floor_and_darkens_nothing() {
        let lamp: &[(&str, &str)] = &[("origin", "128 128 100"), ("_light", "255 255 255 300")];
        let map = corner(&[("light", lamp)]);
        let direct = lit(&map, &DIRECT);
        let bounced = lit(
            &map,
            &BakeOptions {
                bounces: 1,
                ..DIRECT
            },
        );
        for (a, b) in every_luxel(&direct).iter().zip(every_luxel(&bounced)) {
            assert!(b.x >= a.x * 0.99 - 0.1, "{b} is darker than {a}");
        }
        let wall = |w: &World| seen(w, &Drawn::new(w), [0.0, 128.0, 20.0], [1.0, 0.0, 0.0]);
        assert!(wall(&bounced) > wall(&direct) * 1.01);
    }

    #[test]
    fn a_level_is_lit_the_same_every_time() {
        let lamp: &[(&str, &str)] = &[("origin", "60 90 100"), ("_light", "200 90 30 300")];
        let map = corner(&[("light", lamp)]);
        let options = BakeOptions::default();
        assert_eq!(
            lit(&map, &options).to_bytes(),
            lit(&map, &options).to_bytes()
        );
    }
}
