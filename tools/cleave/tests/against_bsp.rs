// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The safety net under the move away from BSP: the same map through both
//! compilers, and the same questions asked of what comes out.
//!
//! How a level collides is how the game feels, so the answers have to be the
//! same ones. Where they are meant to differ it is this:
//!
//! * A box is stopped **later**, never sooner, by a solid with slanted edges.
//!   The old one had no planes for those, and stopped a box where the faces on
//!   either side would have met had they gone on.
//! * What a point is inside of is right more often. The old one left out
//!   `detail` solids, and took some open space near walls for solid. The
//!   map's own solids are the judge of that here, and the new one has to agree
//!   with them every time.
//!
//! Set `KEROSENE_COMPARE` to the path of a `.kmap` to compare that as well.

use kerosene_map::{Map, Side, Solid};
use kerosene_math::{Aabb, Plane, Vec3};
use kerosene_world::contents;

struct Dice(u64);

impl Dice {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn within(&mut self, lo: Vec3, hi: Vec3) -> Vec3 {
        lo + Vec3::new(self.unit(), self.unit(), self.unit()) * (hi - lo)
    }
}

/// A sealed room full of boxes, slabs turned every way, clips and water.
fn clutter() -> Map {
    let mut map = Map::new();
    let room = Aabb::new(Vec3::splat(-768.0), Vec3::splat(768.0));
    let outer = room.expanded(32.0);
    for axis in 0..3 {
        for low in [true, false] {
            let (mut lo, mut hi) = (outer.min, outer.max);
            if low {
                hi[axis] = room.min[axis];
            } else {
                lo[axis] = room.max[axis];
            }
            map.add_world_solid(Solid::cube(Aabb::new(lo, hi), "dev/wall"));
        }
    }
    let mut dice = Dice(31337);
    for i in 0..220 {
        let at = dice.within(room.min, room.max).round();
        let half = (dice.within(Vec3::splat(4.0), Vec3::splat(90.0))).round();
        let material = match i % 9 {
            7 => "tools/clip",
            8 => "tools/water",
            n if n % 2 == 0 => "dev/floor",
            _ => "dev/orange",
        };
        let b = Aabb::new(at - half, at + half);
        let mut solid = Solid::cube(b, material);
        if i % 3 == 0 {
            // Lop a corner off, which leaves edges no axis runs along.
            let n = dice
                .within(Vec3::splat(-1.0), Vec3::splat(1.0))
                .normalize_or(Vec3::Z);
            let plane = Plane::new(n, n.dot(at) + half.min_element() * 0.4);
            solid.sides.push(Side::from_plane(0, plane, material));
        }
        map.add_world_solid(solid);
    }
    let start = map.add_entity("info_player_start");
    start.set("origin", "0 0 -700");
    map
}

/// How far two answers can be apart and be the same answer: a little over
/// the gap that is kept from every surface.
const SAME: f32 = 0.1;

#[derive(Default, Debug)]
struct Tally {
    traces: usize,
    hits: usize,
    /// Found further on, or not at all, by the new.
    later: usize,
    /// Found sooner by the new.
    sooner: usize,
    normals: usize,
    materials: usize,
    points: usize,
    contents: usize,
    /// Solid to the old at the start and not to the new.
    starts_old: usize,
    starts_new: usize,
}

fn compare(name: &str, map: &Map, traces: usize) -> Tally {
    let old = cleave::compile(
        map,
        &cleave::CompileOptions {
            ignore_leaks: true,
            ..Default::default()
        },
    )
    .unwrap()
    .bsp;
    let new = cleave::scene::compile(map, &Default::default())
        .unwrap()
        .world;
    let solids: Vec<(Vec<Plane>, u32)> = map
        .world
        .solids
        .iter()
        .chain(
            map.entities
                .iter()
                .filter(|e| e.classname() == "detail")
                .flat_map(|e| &e.solids),
        )
        .map(|s| {
            let faces = s.sides.iter().map(|side| {
                let flags = cleave::material::flags_for(&side.material);
                (
                    flags.contents,
                    cleave::material::is_known_tool(&side.material),
                )
            });
            let planes = s.sides.iter().filter_map(Side::plane).collect();
            (planes, cleave::brush::resolve_contents_of(faces))
        })
        .collect();
    let bounds = new.bounds();
    let mut dice = Dice(99);
    let mut tally = Tally::default();
    let mut pairs = std::collections::BTreeMap::new();
    let hulls = [
        (Vec3::ZERO, Vec3::ZERO),
        (Vec3::new(-16.0, -16.0, 0.0), Vec3::new(16.0, 16.0, 72.0)),
        (Vec3::splat(-4.0), Vec3::splat(4.0)),
    ];
    let masks = [contents::MASK_PLAYER_SOLID, contents::MASK_SHOT];
    while tally.traces < traces {
        let p = dice.within(bounds.min, bounds.max);
        if old.point_leaf(p) == 0 {
            continue;
        }
        tally.points += 1;
        // The marks the old one put on solids are about the tree.
        let told = old.point_contents(p) & !contents::DETAIL;
        let tells = new.contents_at(p);
        if told != tells {
            // Who is right: whatever the map's own solids say.
            let (mut truth, mut close) = (0, false);
            for (solid, contents) in &solids {
                let deepest = solid
                    .iter()
                    .map(|plane| plane.distance_to(p))
                    .fold(f32::MIN, f32::max);
                close |= deepest.abs() < SAME;
                if deepest <= 0.0 {
                    truth |= contents;
                }
            }
            if !close {
                tally.contents += usize::from(tells != truth);
                *pairs.entry((told, tells, truth)).or_insert(0) += 1;
            }
        }
        let q = p + dice.within(Vec3::splat(-300.0), Vec3::splat(300.0));
        let (mins, maxs) = hulls[tally.points % 3];
        let mask = masks[tally.points % 2];
        let a = old.trace_box(p, q, mins, maxs, mask);
        let b = new.trace_box(p, q, mins, maxs, mask);
        if a.start_solid || b.start_solid {
            tally.starts_old += usize::from(a.start_solid && !b.start_solid);
            tally.starts_new += usize::from(b.start_solid && !a.start_solid);
            continue;
        }
        tally.traces += 1;
        tally.hits += usize::from(a.hit());
        // Straight towards what was hit: a path that runs nearly along a
        // surface covers a lot of ground while closing very little of it.
        let way = q - p;
        let gap = [a.plane, b.plane]
            .into_iter()
            .flatten()
            .map(|plane| ((a.fraction - b.fraction) * way.dot(plane.normal)).abs())
            .fold((a.fraction - b.fraction).abs() * way.length(), f32::min);
        if gap > SAME {
            if std::env::var_os("KEROSENE_COMPARE_SHOW").is_some() {
                println!("{p} to {q} in {mins}..{maxs}\n  old {a:?}\n  new {b:?}");
            }
            if b.fraction > a.fraction {
                tally.later += 1;
            } else {
                tally.sooner += 1;
            }
            continue;
        }
        if let (Some(m), Some(n)) = (a.plane, b.plane) {
            if m.normal.dot(n.normal) < 0.999 {
                tally.normals += 1;
            } else {
                let old_name = old.texdata_name(
                    old.texinfo
                        .get(a.texture_index.max(0) as usize)
                        .map_or(0, |t| t.texdata as usize),
                );
                if !old_name.eq_ignore_ascii_case(new.material_name(b.material.unwrap())) {
                    tally.materials += 1;
                }
            }
        }
    }
    println!("{name}: {tally:?}\n  contents, old, new and true: {pairs:x?}");
    tally
}

fn judge(t: &Tally) {
    let few = |n: usize, of: usize| n * 1000 <= of;
    assert!(t.hits * 10 > t.traces, "too few hits to tell: {t:?}");
    assert_eq!(t.contents, 0, "{t:?}");
    assert_eq!(t.sooner, 0, "{t:?}");
    assert!(t.later * 100 < t.traces, "{t:?}");
    for rare in [t.normals, t.materials, t.starts_old, t.starts_new] {
        assert!(few(rare, t.traces), "{t:?}");
    }
}

#[test]
fn the_room_collides_as_it_did() {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../content/maps/kerosene_room.kmap"
    ))
    .unwrap();
    judge(&compare("room", &Map::parse(&text).unwrap(), 20_000));
}

#[test]
fn clutter_collides_as_it_did() {
    judge(&compare("clutter", &clutter(), 20_000));
}

#[test]
fn a_map_of_your_own_collides_as_it_did() {
    let Some(path) = std::env::var_os("KEROSENE_COMPARE") else {
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap();
    judge(&compare("own", &Map::parse(&text).unwrap(), 200_000));
}
