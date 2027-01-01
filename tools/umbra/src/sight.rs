// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Working out which clusters of open space can see which.
//!
//! By looking. Points are scattered through each cluster, and two clusters can
//! see one another if any point of one can see any point of the other. Most of
//! the points are in its openings: a line of sight has to leave by one and
//! arrive by another, and a view through three doorways in a row is a sliver
//! that points spread over the whole of two rooms nearly always miss.
//!
//! Trying every pair would be mostly looking at walls, and there is no need
//! to. A line of sight passes through everything between its ends, so whatever
//! can be seen from a cluster hangs together: start from the clusters next to
//! it and go on outwards only from those that were seen. A pair on the edge of
//! that is looked at hard, with hundreds of lines, because that is where being
//! wrong shows.
//!
//! What looking cannot do is prove that nothing is there. A slot a finger wide
//! on the far side of a hall can be missed, and something seen only through it
//! is then not drawn. `r_novis` shows whether that is what has happened.

use kerosene_math::{Aabb, Vec3};
use kerosene_world::cells::{BLOCK, BLOCKS_SPACE, CLEAR, NOWHERE};
use kerosene_world::{VisBuilder, World};
use rayon::prelude::*;

/// Points looked from in each cluster.
const POINTS: usize = 192;
/// How many of those are anywhere in it, rather than in its openings.
const ANYWHERE: usize = 64;
/// Lines tried between two clusters before giving up on them.
const LINES: usize = 9216;

/// What can be seen from where.
pub struct Sight {
    /// For each cluster, those it can see, in order. Each can see itself.
    pub visible: Vec<Vec<u16>>,
    /// How many lines were looked along.
    pub lines: usize,
}

impl Sight {
    /// How many clusters the average one can see.
    pub fn average(&self) -> f64 {
        let all: usize = self.visible.iter().map(Vec::len).sum();
        all as f64 / self.visible.len().max(1) as f64
    }

    /// As the world keeps it. Sound carries one place further than sight.
    pub fn encode(&self) -> Vec<u8> {
        if self.visible.is_empty() {
            return Vec::new();
        }
        let mut builder = VisBuilder::new(self.visible.len());
        for (from, seen) in self.visible.iter().enumerate() {
            for &to in seen {
                builder.set_visible(from, usize::from(to));
            }
        }
        builder.derive_pas();
        builder.build()
    }
}

/// Look from every cluster.
pub fn look(world: &World) -> Sight {
    let count = world.cells.clusters.len();
    let points = scatter(world);
    let beside = beside(world);

    let found: Vec<(Vec<u16>, usize)> = (0..count)
        .into_par_iter()
        .map(|from| {
            let mut asked = vec![false; count];
            asked[from] = true;
            let mut seen = vec![from as u16];
            let mut next = 0;
            let mut tried = 0;
            while let Some(&at) = seen.get(next) {
                next += 1;
                for &to in &beside[usize::from(at)] {
                    if std::mem::replace(&mut asked[usize::from(to)], true) {
                        continue;
                    }
                    let to_points = &points[usize::from(to)];
                    let clear = at as usize == from && linked(world, from as u16, to)
                        || sees(world, &points[from], to_points, &mut tried);
                    if clear {
                        seen.push(to);
                    }
                }
            }
            (seen, tried)
        })
        .collect();

    // If one was seen from the other, then so was the other from it.
    let mut visible: Vec<Vec<u16>> = vec![Vec::new(); count];
    let mut lines = 0;
    for (from, (seen, tried)) in found.into_iter().enumerate() {
        lines += tried;
        for to in seen {
            visible[from].push(to);
            visible[usize::from(to)].push(from as u16);
        }
    }
    for row in &mut visible {
        row.sort_unstable();
        row.dedup();
    }
    Sight { visible, lines }
}

/// Whether two clusters open straight onto one another.
fn linked(world: &World, a: u16, b: u16) -> bool {
    let key = (u32::from(a.min(b)), u32::from(a.max(b)));
    world
        .cells
        .links
        .binary_search_by_key(&key, |l| (l.a, l.b))
        .is_ok()
}

fn sees(world: &World, a: &[Vec3], b: &[Vec3], tried: &mut usize) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    // Each of one with a different one of the other, and round again one
    // further on, so that no pair comes up twice.
    (0..LINES.min(a.len() * b.len())).any(|i| {
        *tried += 1;
        let p = a[i % a.len()];
        let q = b[(i * 29 + i / a.len()) % b.len()];
        world.is_visible_between(p, q, BLOCKS_SPACE)
    })
}

/// The clusters near enough to each to be the next along a line from it:
/// those that touch, whether or not anything as wide as a voxel goes through.
fn beside(world: &World) -> Vec<Vec<u16>> {
    let boxes: Vec<Aabb> = world
        .cells
        .clusters
        .iter()
        .map(|c| Aabb::new(c.mins.into(), c.maxs.into()).expanded(world.cells.size * 0.75))
        .collect();
    (0..boxes.len())
        .into_par_iter()
        .map(|i| {
            (0..boxes.len())
                .filter(|&j| i != j && boxes[i].intersects(&boxes[j]))
                .map(|j| j as u16)
                .collect()
        })
        .collect()
}

/// Points to look from in each cluster. They are not always in the middle of
/// a voxel: an eye can be right up against a wall.
fn scatter(world: &World) -> Vec<Vec<Vec3>> {
    let cells = &world.cells;
    let count = cells.clusters.len();
    let dims = cells.dims.map(|d| d as i32 * BLOCK as i32);
    let mut voxels: Vec<Vec<[i32; 3]>> = vec![Vec::new(); count];
    // A voxel on the edge of a cluster, and the axis it can be left along.
    let mut edges: Vec<Vec<([i32; 3], usize)>> = vec![Vec::new(); count];
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                let at = [x, y, z];
                let v = cells.voxel(at);
                if v == NOWHERE {
                    continue;
                }
                let here = usize::from(v & !CLEAR);
                voxels[here].push(at);
                for axis in 0..3 {
                    let mut next = at;
                    next[axis] += 1;
                    let v = cells.voxel(next);
                    if v != NOWHERE && usize::from(v & !CLEAR) != here {
                        edges[here].push((at, axis));
                        edges[usize::from(v & !CLEAR)].push((at, axis));
                    }
                }
            }
        }
    }
    (0..count)
        .into_par_iter()
        .map(|cluster| {
            let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ (cluster as u64 + 1) << 17);
            // One from each stretch of a list, which runs through the cluster
            // a row at a time.
            let mut pick = |i: usize, of: usize, n: usize| {
                let at = (i as f32 + dice.unit()) / of as f32 * n as f32;
                let aside = Vec3::new(dice.unit(), dice.unit(), dice.unit()) - Vec3::splat(0.5);
                ((at as usize).min(n - 1), aside * cells.size)
            };
            let near = |middle: Vec3, aside: Vec3| {
                let way = world.trace_ray(middle, middle + aside, BLOCKS_SPACE);
                // Not quite as far as whatever is in the way.
                middle.lerp(way.endpos, 0.95)
            };
            let (voxels, edges) = (&voxels[cluster], &edges[cluster]);
            let mut points = vec![Vec3::from(cells.clusters[cluster].centre)];
            let within = if edges.is_empty() { POINTS } else { ANYWHERE };
            for i in 1..within {
                let (voxel, aside) = pick(i, within, voxels.len());
                points.push(near(cells.centre_of(voxels[voxel]), aside));
            }
            for i in 0..POINTS - within {
                let (edge, mut aside) = pick(i, POINTS - within, edges.len());
                let (voxel, axis) = edges[edge];
                aside[axis] = cells.size * 0.5;
                points.push(near(cells.centre_of(voxel), aside));
            }
            points
        })
        .collect()
}

/// Random enough, and the same every time.
struct Dice(u64);

impl Dice {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_map::{Map, Solid};
    use kerosene_world::VisKind;

    fn slab(lo: [f32; 3], hi: [f32; 3]) -> Solid {
        Solid::cube(Aabb::new(lo.into(), hi.into()), "dev/wall")
    }

    /// Three rooms in a row, each 512 across. The first two are joined by a
    /// doorway; whether the last is, is up to `open`.
    fn rooms(open: bool) -> World {
        let mut map = Map::new();
        let (w, d, h) = (1600.0, 512.0, 192.0);
        for s in [
            slab([-16.0, -16.0, -16.0], [w, d + 16.0, 0.0]),
            slab([-16.0, -16.0, h], [w, d + 16.0, h + 16.0]),
            slab([-16.0, -16.0, 0.0], [w, 0.0, h]),
            slab([-16.0, d, 0.0], [w, d + 16.0, h]),
            slab([-16.0, 0.0, 0.0], [0.0, d, h]),
            slab([w - 16.0, 0.0, 0.0], [w, d, h]),
            // The first wall, with a doorway at one side.
            slab([512.0, 64.0, 0.0], [528.0, d, h]),
        ] {
            map.add_world_solid(s);
        }
        let wall = if open {
            slab([1040.0, 0.0, 0.0], [1056.0, d - 64.0, h])
        } else {
            slab([1040.0, 0.0, 0.0], [1056.0, d, h])
        };
        map.add_world_solid(wall);
        for x in [100, 1300] {
            map.add_entity("info_player_start")
                .set("origin", format!("{x} 256 20"));
        }
        cleave::scene::compile(&map, &Default::default())
            .unwrap()
            .world
    }

    #[test]
    fn a_wall_hides_and_a_doorway_shows() {
        let mut w = rooms(false);
        w.visibility = look(&w).encode();
        let at = |x: f32, y: f32| w.cluster_at(Vec3::new(x, y, 90.0));
        let see = |a, b| w.reaches(a, b, VisKind::Pvs);
        // Through the doorway and along the wall it is in.
        assert!(see(at(40.0, 32.0), at(1000.0, 32.0)));
        assert!(see(at(1000.0, 32.0), at(40.0, 32.0)));
        // Not into the room with no way in.
        for x in [40.0, 400.0, 900.0] {
            for y in [32.0, 480.0] {
                assert!(!see(at(x, y), at(1300.0, 256.0)), "from {x} {y}");
            }
        }
    }

    /// Nothing that can be seen from anywhere in a cluster may be missed by
    /// more than a sliver: what is missed is not drawn.
    #[test]
    fn what_can_be_seen_was_found() {
        let w = rooms(true);
        let sight = look(&w);
        let mut dice = Dice(77);
        let (mut clear, mut missed) = (0, 0);
        for _ in 0..40_000 {
            let mut p = || {
                Vec3::new(
                    dice.unit() * 1580.0,
                    dice.unit() * 510.0 + 1.0,
                    dice.unit() * 190.0 + 1.0,
                )
            };
            let (a, b) = (p(), p());
            if let (Some(from), Some(to)) = (w.cluster_at(a), w.cluster_at(b))
                && w.is_visible_between(a, b, BLOCKS_SPACE)
            {
                clear += 1;
                let seen = sight.visible[usize::from(from)].binary_search(&to).is_ok();
                missed += usize::from(!seen);
            }
        }
        assert!(clear > 10_000, "{clear}");
        assert_eq!(missed, 0, "of {clear}");
        // And it is worth something: not everything sees everything.
        assert!(sight.average() < w.cells.clusters.len() as f64 * 0.9);
    }

    #[test]
    fn sight_goes_both_ways() {
        let sight = look(&rooms(true));
        for (from, seen) in sight.visible.iter().enumerate() {
            assert!(seen.contains(&(from as u16)));
            for to in seen {
                assert!(sight.visible[usize::from(*to)].contains(&(from as u16)));
            }
        }
    }
}
