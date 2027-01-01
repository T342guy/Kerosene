// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Lighting the open space, for what moves through it.
//!
//! The same light as on the surfaces, asked for at points in the air instead:
//! which lamps can be seen from here, and how brightly lit is whatever is
//! there in every direction? What comes of it is a [`LightGrid`].

use crate::light::{FAR, Lit};
use kerosene_math::Vec3;
use kerosene_math::light::Around;
use kerosene_world::cells::{BLOCK, NOWHERE};
use kerosene_world::{LightGrid, LightPoint, World, lightgrid};
use rayon::prelude::*;

/// About how far apart points are, in world units: a step or two.
const APART: f32 = 64.0;
/// A scene so big that it would have more points than this has them further
/// apart.
const MOST: usize = 120_000;
/// Directions looked in from each point.
const DIRECTIONS: usize = 256;

/// Where the points of a scene are: each open place in a grid of them, and
/// where that really is.
struct Places {
    origin: Vec3,
    size: f32,
    dims: [u32; 3],
    /// For each place in the grid, x fastest, the point there.
    at: Vec<Option<Vec3>>,
}

/// Light a scene's open space, with all of it multiplied by `scale`.
pub fn bake(lit: &Lit<'_>, scale: f32) -> Option<LightGrid> {
    let places = places(lit)?;
    // Nothing to look at unless light comes off the surfaces.
    let ways: Vec<Vec3> = directions().filter(|_| lit.bounces()).collect();
    let points: Vec<LightPoint> = places
        .at
        .par_iter()
        .enumerate()
        .map(|(i, at)| {
            let Some(at) = *at else {
                return LightPoint::NONE;
            };
            let light = around(lit, at, places.size, &ways) * scale;
            let aside = (at - places.middle(i)) / places.size;
            LightPoint::new(light, aside)
        })
        .collect();
    let [x, y, _] = places.dims.map(|d| d * lightgrid::BLOCK);
    Some(LightGrid::pack(
        places.origin,
        places.size,
        places.dims,
        |at| points[(at[0] + x * (at[1] + y * at[2])) as usize],
    ))
}

impl Places {
    /// Where a place in the grid is, whether or not its point is there.
    fn middle(&self, i: usize) -> Vec3 {
        let [x, y, _] = self.dims.map(|d| (d * lightgrid::BLOCK) as usize);
        let at = [i % x, i / x % y, i / (x * y)];
        self.origin + Vec3::from(at.map(|v| v as f32)) * self.size
    }
}

/// Choose the points: one to each cube of a few voxels that has open space in
/// it. In the middle of the cube if that is open, and otherwise in the nearest
/// voxel that is.
fn places(lit: &Lit<'_>) -> Option<Places> {
    let cells = &lit.world.cells;
    if cells.is_empty() {
        return None;
    }
    let mut each = ((APART / cells.size).round() as u32).max(1);
    loop {
        let size = cells.size * each as f32;
        let dims = cells
            .dims
            .map(|d| (d * BLOCK as u32).div_ceil(each).div_ceil(lightgrid::BLOCK));
        let mut places = Places {
            origin: Vec3::from(cells.origin) + size / 2.0,
            size,
            dims,
            at: Vec::new(),
        };
        let [x, y, z] = dims.map(|d| d * lightgrid::BLOCK);
        places.at = (0..x as usize * y as usize * z as usize)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (x as usize, y as usize);
                let cube = [i % x, i / x % y, i / (x * y)].map(|v| v as i32 * each as i32);
                open_in(lit, cube, each as i32, places.middle(i))
            })
            .collect();
        if places.at.iter().flatten().count() <= MOST {
            return Some(places);
        }
        each *= 2;
    }
}

fn open_in(lit: &Lit<'_>, cube: [i32; 3], each: i32, middle: Vec3) -> Option<Vec3> {
    let (world, props): (&World, _) = (lit.world, lit.props);
    let cells = &world.cells;
    let side = || 0..each;
    let mut open: Vec<Vec3> = side()
        .flat_map(|z| side().flat_map(move |y| side().map(move |x| [x, y, z])))
        .map(|d| std::array::from_fn(|a| cube[a] + d[a]))
        .filter(|at| cells.voxel(*at) != NOWHERE)
        .map(|at| cells.centre_of(at))
        .collect();
    if open.is_empty() {
        return None;
    }
    if !world.is_solid(middle) && world.cluster_at(middle).is_some() && !props.hold(middle) {
        return Some(middle);
    }
    open.sort_by(|a, b| {
        let far = |p: &Vec3| p.distance_squared(middle);
        far(a).total_cmp(&far(b))
    });
    open.into_iter()
        .find(|p| !world.is_solid(*p) && !props.hold(*p))
}

/// The light at a point from all around it, looking in `ways` for what comes
/// off the surfaces.
fn around(lit: &Lit<'_>, at: Vec3, apart: f32, ways: &[Vec3]) -> Around {
    let mut light = Around::even(lit.ambient);
    for (lamp, direction, _) in lit.reaching(at) {
        // One right beside a lamp would pass how bright that is on to
        // everything as far as the next point.
        let clear = lamp.origin - direction * lamp.origin.distance(at).max(apart / 2.0);
        let from = if lamp.is_sun() { at } else { clear };
        if let Some((intensity, _)) = lamp.sample(from) {
            light += Around::from_one(direction, intensity);
        }
    }
    for way in ways {
        // Each way is as good as a lamp of its own, and between them they add
        // up to what an even glow would be.
        let seen = lit.looking(at, at + *way * FAR);
        light += Around::from_one(*way, seen * 4.0 / ways.len() as f32);
    }
    light
}

/// Directions spread evenly all round.
fn directions() -> impl Iterator<Item = Vec3> {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    (0..DIRECTIONS).map(move |i| {
        let z = 1.0 - (i as f32 + 0.5) * 2.0 / DIRECTIONS as f32;
        let (sin, cos) = (i as f32 * golden).sin_cos();
        let out = (1.0 - z * z).sqrt();
        Vec3::new(out * cos, out * sin, z)
    })
}

#[cfg(test)]
mod tests {
    use crate::light::{BakeOptions, bake};
    use crate::lights::LightSet;
    use crate::props::{Props, tests::crate_model};
    use kerosene_map::{Map, Solid};
    use kerosene_math::{Aabb, Vec3};
    use kerosene_world::{LightGrid, World, decode_rgb9e5};
    use std::collections::HashMap;

    /// A room 512 across and 256 high, with a wall across the middle of it up
    /// to `wall` high.
    fn room(wall: f32) -> Map {
        let mut map = Map::new();
        let (out, high) = (528.0, 272.0);
        for (lo, hi) in [
            ([-16.0, -16.0, -16.0], [out, out, 0.0]),
            ([-16.0, -16.0, 256.0], [out, out, high]),
            ([-16.0, -16.0, 0.0], [0.0, out, 256.0]),
            ([512.0, -16.0, 0.0], [out, out, 256.0]),
            ([0.0, -16.0, 0.0], [512.0, 0.0, 256.0]),
            ([0.0, 512.0, 0.0], [512.0, out, 256.0]),
            ([248.0, 0.0, 0.0], [264.0, 512.0, wall]),
        ] {
            let b = Aabb::new(Vec3::from(lo), Vec3::from(hi));
            map.add_world_solid(Solid::cube(b, "dev/wall"));
        }
        map
    }

    fn add(map: &mut Map, class: &str, at: &str, keys: &[(&str, &str)]) {
        let e = map.add_entity(class);
        e.set("origin", at);
        for (key, value) in keys {
            e.set(key, *value);
        }
    }

    fn lit(map: &Map, bounces: u32) -> World {
        let mut world = cleave::compile(map, &Default::default()).unwrap().world;
        let entities = world.entities_kv().unwrap();
        let content: HashMap<String, Vec<u8>> = [(
            "models/crate.kmdl".to_string(),
            crate_model(32.0).to_bytes(),
        )]
        .into();
        let mut props = Props::read(&entities, &content);
        let options = BakeOptions {
            bounces,
            ..Default::default()
        };
        bake(
            &mut world,
            &LightSet::from_kv(&entities),
            &mut props,
            &options,
        );
        world.validate().unwrap();
        world
    }

    #[test]
    fn a_thing_is_lit_from_the_side_the_lamp_is_on() {
        let mut map = room(200.0);
        let red = [("_light", "255 128 0 400")];
        add(&mut map, "light", "40 256 128", &red);
        let w = lit(&map, 0);
        let light = w.light_at(Vec3::new(140.0, 256.0, 128.0)).unwrap();
        let (near, far) = (light.on(-Vec3::X), light.on(Vec3::X));
        // As bright as a wall would be there: a hundred units off, 400 parts
        // of 255.
        assert!((near.x - 400.0 / 255.0).abs() < 0.3, "{near}");
        assert!(far.x < near.x * 0.1, "{far} behind, {near} in front");
        assert!(near.y > near.x * 0.4 && near.y < near.x * 0.6 && near.z < 0.01);
        // On the other side of the wall, right up against it, it is dark.
        let dark = w.light_at(Vec3::new(270.0, 256.0, 60.0)).unwrap();
        assert!(dark.mean.x < 0.01, "{}", dark.mean);
        // And what comes round the corner comes from above, where the gap is.
        let w = lit(&map, 2);
        let round = w.light_at(Vec3::new(290.0, 256.0, 60.0)).unwrap();
        assert!(round.mean.x > 0.001, "{}", round.mean);
        assert!(round.on(Vec3::Z).x > round.on(-Vec3::Z).x);
    }

    #[test]
    fn being_right_beside_a_lamp_does_not_light_up_everything_near_it() {
        // The lamp is where a point of the grid is.
        let mut map = room(1.0);
        add(&mut map, "light", "100 100 100", &[]);
        let bare = lit(&map, 0);
        let grid = bare.lightgrid.as_ref().unwrap();
        let at = grid.place([2, 2, 2]);
        let mut map = room(1.0);
        let on = format!("{} {} {}", at.x + 1.0, at.y, at.z);
        add(&mut map, "light", &on, &[("_light", "255 255 255 100")]);
        let w = lit(&map, 0);
        let most = w.light_at(at).unwrap().on(Vec3::X).x;
        // As it is 32 units off, half way to the next: ten times the 100 it is
        // at 100.
        assert!(most > 2.0 && most < 4.5, "{most}");
    }

    #[test]
    fn there_are_points_wherever_there_is_space_and_none_in_what_is_solid() {
        let mut map = room(256.0);
        add(&mut map, "light", "100 100 100", &[]);
        add(&mut map, "prop_static", "400 400 32", &[("model", "crate")]);
        let w = lit(&map, 0);
        let grid = w.lightgrid.as_ref().unwrap();
        assert!(grid.len() > 100, "{}", grid.len());
        for x in (4..512).step_by(28) {
            for z in [4.0, 100.0, 250.0] {
                let p = Vec3::new(x as f32, 300.0, z);
                if !w.is_solid(p) {
                    assert!(w.light_at(p).is_some(), "{p}");
                    let corners = grid.around(p).unwrap();
                    assert_ne!(w.sees_corners(p, &corners), 0, "{p}");
                }
            }
        }
    }

    #[test]
    fn a_crate_is_lit_by_its_lamp_and_its_shadow_is_on_the_floor() {
        let floor = |w: &World, at: Vec3| {
            let drawn = crate::surfaces::Drawn::new(w);
            let (chart, page) = drawn.luxel(at, Vec3::Z).unwrap();
            let p = &w.lightmaps[w.charts[chart as usize].page as usize];
            decode_rgb9e5(p.texels[page.x as usize + page.y as usize * p.width as usize]).x
        };
        let shadow = Vec3::new(128.0, 200.0, 0.0);
        let beside = Vec3::new(128.0, 330.0, 0.0);
        let with = |props: &[(&str, &str)]| {
            let mut map = room(1.0);
            let bright = [("_light", "255 255 255 400")];
            add(&mut map, "light", "128 256 200", &bright);
            if !props.is_empty() {
                add(&mut map, "prop_static", "128 236 100", props);
            }
            lit(&map, 1)
        };
        let (bare, crated) = (with(&[]), with(&[("model", "crate")]));
        assert!(floor(&crated, shadow) < floor(&bare, shadow) * 0.5);
        assert!((floor(&crated, beside) / floor(&bare, beside) - 1.0).abs() < 0.1);
        // One that could move has no shadow to leave behind.
        let hung = with(&[("model", "crate"), ("parent", "crane")]);
        assert_eq!(floor(&hung, shadow), floor(&bare, shadow));
        // In the middle of the crate is still a place with light around it.
        let inside = crated.light_at(Vec3::new(128.0, 236.0, 100.0)).unwrap();
        assert!(inside.on(Vec3::Z).x > 0.3, "{}", inside.on(Vec3::Z));
    }

    #[test]
    fn a_scene_with_no_space_has_no_points() {
        assert_eq!(World::default().lightgrid, None::<LightGrid>);
        assert!(World::default().light_at(Vec3::ZERO).is_none());
    }
}
