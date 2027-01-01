// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Measuring open space.
//!
//! The world is looked at on a grid: is the middle of this cube open, and can
//! the middle of the next be seen from it? Everything else follows by walking
//! from cube to cube. What can be walked to from the edge of the world is
//! *outside*, and surfaces that face only that are never seen; the rest is
//! gathered into clusters for [`Cells`].
//!
//! Clusters divide where space is narrow, because that is where what can be
//! seen and how it sounds change: a doorway is the edge of a room wherever it
//! falls on the grid. [`Space::rooms`] finds those places, and the grid then
//! divides what is left into pieces of a useful size.
//!
//! An entity outside means the scene is open to the sky, or has a hole. Either
//! way there is no outside to speak of, and everything is kept. Nothing has to
//! be sealed.

use kerosene_math::{Aabb, Vec3};
use kerosene_world::cells::{BLOCK, BLOCKS_SPACE, CLEAR, Cluster, Link, NOWHERE};
use kerosene_world::{Cells, World, contents};
use rayon::prelude::*;
use std::collections::HashMap;

/// A voxel's side. A player is this wide, so nothing one fits through is
/// missed by much.
const VOXEL: f32 = 32.0;
/// More voxels than this and they are made larger.
const MOST_VOXELS: usize = 24_000_000;
/// More clusters than this and they are made larger: what can be seen from
/// where is worked out for each pair.
const MOST_CLUSTERS: usize = 2048;
/// A cluster with fewer voxels than this joins a neighbour.
const FEWEST_VOXELS: u32 = 4;
/// The grid is set off from the world's by this much, so that the middle of a
/// voxel is not exactly on the face of something built on a grid of its own.
const ASKEW: f32 = 5.3;

/// How far from a wall is far enough, in voxels: all big rooms are alike.
const WIDEST: u8 = 8;
/// A gap no further across than this from its middle, in voxels, can be the
/// end of a room. Wider, and it is an open side.
const NARROW: u8 = 2;

const OPEN: u8 = 1;
/// Nothing solid in any part of it.
const EMPTY: u8 = 2;
const WET: u8 = 4;
/// Open to the next along x, y and z.
const JOINED: [u8; 3] = [8, 16, 32];
const OUTSIDE: u8 = 64;

/// Open, and somewhere that can be got to.
fn inside(flags: u8) -> bool {
    flags & OPEN != 0 && flags & OUTSIDE == 0
}

/// What is in front of a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Facing {
    /// A cluster of open space.
    Inside(u16),
    /// Space nothing can get to.
    Outside,
    /// Something solid.
    Buried,
    /// A gap too small to have been measured.
    Unknown,
}

/// Open space, measured.
pub struct Space {
    pub cells: Cells,
    /// Whether entities can get out of it.
    pub open: bool,
    /// Entities that are inside something.
    pub buried: Vec<Vec3>,
    flags: Vec<u8>,
    cluster: Vec<u16>,
    /// Voxels along each axis.
    dims: [usize; 3],
}

impl Space {
    /// Measure the space around `around` in a world with its collision built.
    pub fn measure(world: &World, around: Aabb, entities: &[Vec3]) -> Space {
        let mut around = around;
        for p in entities {
            around.add_point(*p);
        }
        let mut size = VOXEL;
        let (origin, blocks) = loop {
            let origin = ((around.min - Vec3::splat(ASKEW)) / size).floor() * size
                - Vec3::splat(size + ASKEW);
            let blocks = ((around.max + Vec3::splat(size) - origin) / (size * BLOCK as f32))
                .ceil()
                .max(Vec3::ONE)
                .as_uvec3()
                .to_array();
            let count: usize = blocks.iter().map(|b| *b as usize * BLOCK).product();
            if count <= MOST_VOXELS {
                break (origin, blocks);
            }
            size *= 2.0;
        };
        let dims = blocks.map(|b| b as usize * BLOCK);
        let mut grid = Cells::default();
        (grid.origin, grid.size, grid.dims) = (origin.to_array(), size, blocks);
        let mut space = Space {
            cells: grid,
            open: entities.is_empty(),
            buried: Vec::new(),
            flags: look(world, origin, size, dims),
            cluster: Vec::new(),
            dims,
        };
        space.find_outside(world, entities);
        space.gather();
        let Space { flags, cluster, .. } = &space;
        let mut packed = Cells::pack(origin, size, blocks, |i| match cluster[i] {
            NOWHERE => NOWHERE,
            c if flags[i] & EMPTY != 0 => c | CLEAR,
            c => c,
        });
        packed.clusters = std::mem::take(&mut space.cells.clusters);
        packed.links = std::mem::take(&mut space.cells.links);
        space.cells = packed;
        space
    }

    fn index(&self, at: [i32; 3]) -> Option<usize> {
        let inside = (0..3).all(|i| at[i] >= 0 && (at[i] as usize) < self.dims[i]);
        inside.then(|| {
            at[0] as usize + self.dims[0] * (at[1] as usize + self.dims[1] * at[2] as usize)
        })
    }

    fn place(&self, i: usize) -> [usize; 3] {
        let [x, y, _] = self.dims;
        [i % x, i / x % y, i / (x * y)]
    }

    fn middle(&self, i: usize) -> Vec3 {
        self.cells.centre_of(self.place(i).map(|v| v as i32))
    }

    /// The voxels a voxel opens onto.
    fn neighbours(&self, i: usize) -> [Option<usize>; 6] {
        let step = [1, self.dims[0], self.dims[0] * self.dims[1]];
        std::array::from_fn(|k| {
            let axis = k / 2;
            if k % 2 == 0 {
                return (self.flags[i] & JOINED[axis] != 0).then(|| i + step[axis]);
            }
            // The last of a row never opens onto the first of the next, so
            // there is no need to ask where in its row this one is.
            i.checked_sub(step[axis])
                .filter(|&j| self.flags[j] & JOINED[axis] != 0)
        })
    }

    /// The nearest open voxel to a point that can be seen from it.
    fn nearest(&self, world: &World, p: Vec3) -> Option<usize> {
        let home = self.cells.voxel_of(p);
        if let Some(i) = self.index(home)
            && self.flags[i] & (OPEN | EMPTY) == OPEN | EMPTY
        {
            return Some(i);
        }
        let mut near: Vec<(f32, usize)> = Vec::new();
        for dz in -2..=2 {
            for dy in -2..=2 {
                for dx in -2..=2 {
                    if let Some(i) = self.index([home[0] + dx, home[1] + dy, home[2] + dz])
                        && self.flags[i] & OPEN != 0
                    {
                        near.push((self.middle(i).distance_squared(p), i));
                    }
                }
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        near.into_iter()
            .find(|(_, i)| world.is_visible_between(p, self.middle(*i), BLOCKS_SPACE))
            .map(|(_, i)| i)
    }

    /// Mark what can be reached from the edge of the world, unless an entity
    /// can be reached from there too.
    fn find_outside(&mut self, world: &World, entities: &[Vec3]) {
        for &p in entities {
            if world.is_solid(p) {
                self.buried.push(p);
            }
        }
        if self.open {
            return;
        }
        let mut stack: Vec<usize> = (0..self.flags.len())
            .filter(|&i| {
                let at = self.place(i);
                self.flags[i] & OPEN != 0 && (0..3).any(|a| at[a] == 0 || at[a] + 1 == self.dims[a])
            })
            .collect();
        for &i in &stack {
            self.flags[i] |= OUTSIDE;
        }
        while let Some(i) = stack.pop() {
            for j in self.neighbours(i).into_iter().flatten() {
                if self.flags[j] & OUTSIDE == 0 {
                    self.flags[j] |= OUTSIDE;
                    stack.push(j);
                }
            }
        }
        self.open = entities
            .iter()
            .filter_map(|p| self.nearest(world, *p))
            .any(|i| self.flags[i] & OUTSIDE != 0);
        if self.open {
            for f in &mut self.flags {
                *f &= !OUTSIDE;
            }
        }
    }

    /// Gather the voxels inside into clusters: what connects within one room
    /// and one region of the grid. Regions grow until there are few enough.
    fn gather(&mut self) {
        let rooms = self.rooms();
        let mut region = BLOCK;
        let count = loop {
            let count = self.gather_by(region, &rooms);
            if count <= MOST_CLUSTERS || region >= *self.dims.iter().max().unwrap_or(&0) {
                break count;
            }
            region *= 2;
        };
        self.describe(count);
    }

    /// How far each voxel is from a wall, going only sideways: a low ceiling
    /// does not make a hall a passage.
    fn width(&self) -> Vec<u8> {
        let mut width = vec![0u8; self.flags.len()];
        let mut edge: Vec<usize> = Vec::new();
        for (i, w) in width.iter_mut().enumerate() {
            let sideways = || self.neighbours(i).into_iter().take(4);
            if inside(self.flags[i]) && sideways().any(|j| j.is_none()) {
                *w = 1;
                edge.push(i);
            }
        }
        for far in 2..=WIDEST {
            let mut next = Vec::new();
            for i in edge {
                for j in self.neighbours(i).into_iter().take(4).flatten() {
                    if width[j] == 0 {
                        width[j] = far;
                        next.push(j);
                    }
                }
            }
            edge = next;
        }
        for (i, w) in width.iter_mut().enumerate() {
            if *w == 0 && inside(self.flags[i]) {
                *w = WIDEST;
            }
        }
        width
    }

    /// How wide the opening from one voxel to the next along an axis is, each
    /// way from here: up to [`NARROW`], and [`WIDEST`] past that.
    ///
    /// Of the opening and not of the voxels either side of it, because a wall
    /// is often thinner than a voxel and lies between two of them, and then
    /// there is nowhere that is *in* the doorway.
    fn opening(&self, i: usize, axis: usize) -> u8 {
        let mut least = WIDEST;
        for k in (0..6).filter(|k| k / 2 != axis) {
            let mut at = i;
            for far in 1..=NARROW {
                // Where there is no going on sideways there is a wall beside
                // the voxel, and its own width says so; or a floor or a
                // ceiling, which do not count.
                let Some(next) = self.neighbours(at)[k] else {
                    break;
                };
                at = next;
                if self.flags[at] & JOINED[axis] == 0 {
                    least = least.min(far);
                    break;
                }
            }
        }
        least
    }

    /// A number for each voxel, the same for all of one room.
    ///
    /// Filled from the widest places down, as if with water. Where two pools
    /// meet, they are one room, unless they met in a gap that is narrow beside
    /// both of them: then that is a doorway, and they stay two.
    fn rooms(&self) -> Vec<u32> {
        let width = self.width();
        let step = [1, self.dims[0], self.dims[0] * self.dims[1]];
        let openings: Vec<[u8; 3]> = (0..width.len())
            .into_par_iter()
            .map(|i| match width[i] {
                0 => [0; 3],
                _ => [0, 1, 2].map(|axis| self.opening(i, axis)),
            })
            .collect();
        let mut starts: Vec<Vec<usize>> = vec![Vec::new(); usize::from(WIDEST) + 1];
        for (i, &w) in width.iter().enumerate() {
            if w > 0 {
                starts[usize::from(w)].push(i);
            }
        }
        let mut pool = vec![u32::MAX; width.len()];
        // For each pool, the one it is now part of, and its widest place.
        let mut joined: Vec<(u32, u8)> = Vec::new();
        fn find(joined: &mut [(u32, u8)], mut a: u32) -> u32 {
            while joined[a as usize].0 != a {
                let up = joined[a as usize].0;
                joined[a as usize].0 = joined[up as usize].0;
                a = up;
            }
            a
        }
        // What is about to be filled, and from which pool, by how wide the way
        // there is.
        let mut queues: Vec<Vec<(usize, u32)>> = vec![Vec::new(); usize::from(WIDEST) + 1];
        for level in (1..=WIDEST).rev() {
            let mut starts = std::mem::take(&mut starts[usize::from(level)]).into_iter();
            let mut queue = std::mem::take(&mut queues[usize::from(level)]);
            let mut next = 0;
            loop {
                while let Some(&(i, p)) = queue.get(next) {
                    next += 1;
                    if pool[i] != u32::MAX {
                        let (a, b) = (find(&mut joined, p), find(&mut joined, pool[i]));
                        let (wa, wb) = (joined[a as usize].1, joined[b as usize].1);
                        if a != b && (level > NARROW || level * 2 > wa.min(wb)) {
                            // The wider of them goes on.
                            let (on, off) = if wa >= wb { (a, b) } else { (b, a) };
                            joined[off as usize].0 = on;
                        }
                        continue;
                    }
                    pool[i] = p;
                    for (k, j) in self.neighbours(i).into_iter().enumerate() {
                        let Some(j) = j.filter(|&j| pool[j] != p) else {
                            continue;
                        };
                        let from = if k % 2 == 0 { i } else { i - step[k / 2] };
                        let way = openings[from][k / 2].min(width[j]).min(level);
                        if way == level {
                            queue.push((j, p));
                        } else {
                            queues[usize::from(way)].push((j, p));
                        }
                    }
                }
                // What is this wide and nothing has reached is a place of its
                // own.
                let Some(i) = starts.find(|&i| pool[i] == u32::MAX) else {
                    break;
                };
                let p = joined.len() as u32;
                joined.push((p, level));
                queue.push((i, p));
            }
        }
        for p in &mut pool {
            if *p != u32::MAX {
                *p = find(&mut joined, *p);
            }
        }
        pool
    }

    fn gather_by(&mut self, region: usize, rooms: &[u32]) -> usize {
        let mut label = vec![u32::MAX; self.flags.len()];
        let mut sizes: Vec<u32> = Vec::new();
        let mut stack = Vec::new();
        // Region by region, so that clusters near one another are numbered
        // near one another, which is what makes visibility compress.
        let across = self.dims.map(|d| d.div_ceil(region));
        for r in 0..across[0] * across[1] * across[2] {
            let corner = [
                r % across[0] * region,
                r / across[0] % across[1] * region,
                r / (across[0] * across[1]) * region,
            ];
            let end: [usize; 3] = std::array::from_fn(|a| (corner[a] + region).min(self.dims[a]));
            let row = |y: usize, z: usize| {
                let first = self.dims[0] * (y + self.dims[1] * z);
                first + corner[0]..first + end[0]
            };
            let rows =
                || (corner[2]..end[2]).flat_map(|z| (corner[1]..end[1]).map(move |y| (y, z)));
            // Most of a big place is nothing but air, and air all connects.
            let first = row(corner[1], corner[2]).start;
            let (flags, room) = (self.flags[first], rooms[first]);
            let air = inside(flags)
                && rows().all(|(y, z)| {
                    row(y, z).all(|i| {
                        self.flags[i] & EMPTY != 0
                            && (self.flags[i] ^ flags) & WET == 0
                            && rooms[i] == room
                    })
                });
            if air {
                for (y, z) in rows() {
                    label[row(y, z)].fill(sizes.len() as u32);
                }
                sizes.push((0..3).map(|a| (end[a] - corner[a]) as u32).product());
                continue;
            }
            for z in corner[2]..end[2] {
                for y in corner[1]..end[1] {
                    for x in corner[0]..end[0] {
                        let i = x + self.dims[0] * (y + self.dims[1] * z);
                        if label[i] != u32::MAX || !inside(self.flags[i]) {
                            continue;
                        }
                        let id = sizes.len() as u32;
                        let wet = self.flags[i] & WET;
                        let mut size = 0;
                        label[i] = id;
                        stack.push(i);
                        while let Some(i) = stack.pop() {
                            size += 1;
                            for j in self.neighbours(i).into_iter().flatten() {
                                let at = self.place(j);
                                if label[j] == u32::MAX
                                    && inside(self.flags[j])
                                    && self.flags[j] & WET == wet
                                    && rooms[j] == rooms[i]
                                    && (0..3).all(|a| at[a] >= corner[a] && at[a] < end[a])
                                {
                                    label[j] = id;
                                    stack.push(j);
                                }
                            }
                        }
                        sizes.push(size);
                    }
                }
            }
        }

        // Too many whatever is done with them.
        let places = sizes.iter().filter(|n| **n >= FEWEST_VOXELS).count();
        if places > MOST_CLUSTERS && across != [1; 3] {
            return places;
        }

        // A handful of voxels is the corner of somewhere, not a place.
        let links = self.links(&label);
        let mut joins: Vec<u32> = (0..sizes.len() as u32).collect();
        for (i, size) in sizes.iter().enumerate() {
            if *size >= FEWEST_VOXELS {
                continue;
            }
            let i = i as u32;
            let widest = links
                .iter()
                .filter(|((a, b, wet), _)| !wet && (*a == i || *b == i))
                .max_by_key(|((a, b, _), n)| (**n, std::cmp::Reverse((*a, *b))));
            if let Some(((a, b, _), _)) = widest {
                let other = if *a == i { *b } else { *a };
                // Never into one that has itself moved on.
                if joins[other as usize] == other {
                    joins[i as usize] = other;
                }
            }
        }
        let mut number = vec![u16::MAX; sizes.len()];
        let mut count = 0usize;
        for i in 0..sizes.len() {
            if joins[i] == i as u32 {
                number[i] = count.min(NOWHERE as usize - 1) as u16;
                count += 1;
            }
        }
        for i in 0..sizes.len() {
            let mut to = i;
            while joins[to] != to as u32 {
                to = joins[to] as usize;
            }
            number[i] = number[to];
        }
        self.cluster = label
            .into_iter()
            .map(|l| number.get(l as usize).copied().unwrap_or(NOWHERE))
            .collect();
        count
    }

    /// How many voxel faces each pair of labels opens onto one another by,
    /// and whether one of them is under water and the other not.
    fn links(&self, label: &[u32]) -> HashMap<(u32, u32, bool), u32> {
        let mut out = HashMap::new();
        let step = [1, self.dims[0], self.dims[0] * self.dims[1]];
        for (i, &a) in label.iter().enumerate() {
            if a == u32::MAX {
                continue;
            }
            for axis in 0..3 {
                if self.flags[i] & JOINED[axis] == 0 {
                    continue;
                }
                let j = i + step[axis];
                let b = label[j];
                if b != a && b != u32::MAX {
                    let wet = (self.flags[i] ^ self.flags[j]) & WET != 0;
                    *out.entry((a.min(b), a.max(b), wet)).or_default() += 1;
                }
            }
        }
        out
    }

    /// What is known of each cluster, and how they join.
    fn describe(&mut self, count: usize) {
        let half = Vec3::splat(self.cells.size * 0.5);
        let volume = self.cells.size.powi(3);
        let mut bounds = vec![Aabb::EMPTY; count];
        let mut sums = vec![(Vec3::ZERO, 0u32); count];
        let mut clusters = vec![Cluster::default(); count];
        for (i, &c) in self.cluster.iter().enumerate() {
            if c == NOWHERE {
                continue;
            }
            let (c, p) = (c as usize, self.middle(i));
            bounds[c].add_point(p - half);
            bounds[c].add_point(p + half);
            sums[c].0 += p;
            sums[c].1 += 1;
            if self.flags[i] & WET != 0 {
                clusters[c].contents = contents::WATER;
            }
        }
        let mut nearest = vec![f32::MAX; count];
        for (i, &c) in self.cluster.iter().enumerate() {
            if c == NOWHERE {
                continue;
            }
            let (c, p) = (c as usize, self.middle(i));
            let d = p.distance_squared(sums[c].0 / sums[c].1 as f32);
            if d < nearest[c] {
                nearest[c] = d;
                clusters[c].centre = p.to_array();
            }
        }
        for (c, cluster) in clusters.iter_mut().enumerate() {
            cluster.mins = bounds[c].min.to_array();
            cluster.maxs = bounds[c].max.to_array();
            cluster.volume = sums[c].1 as f32 * volume;
        }
        self.cells.clusters = clusters;

        let labels: Vec<u32> = self
            .cluster
            .iter()
            .map(|&c| if c == NOWHERE { u32::MAX } else { u32::from(c) })
            .collect();
        let face = self.cells.size * self.cells.size;
        let mut links: HashMap<(u32, u32), u32> = HashMap::new();
        for ((a, b, _), n) in self.links(&labels) {
            *links.entry((a, b)).or_default() += n;
        }
        self.cells.links = links
            .into_iter()
            .map(|((a, b), n)| Link {
                a,
                b,
                area: n as f32 * face,
            })
            .collect();
        self.cells.links.sort_by_key(|l| (l.a, l.b));
    }

    /// What is in front of a point a little way off a surface.
    pub fn facing(&self, world: &World, p: Vec3) -> Facing {
        match self.nearest(world, p) {
            Some(i) if self.flags[i] & OUTSIDE != 0 => Facing::Outside,
            Some(i) => Facing::Inside(self.cluster[i]),
            None if world.is_solid(p) => Facing::Buried,
            None => Facing::Unknown,
        }
    }
}

/// Look at every voxel: is it open, and onto which of the next ones?
fn look(world: &World, origin: Vec3, size: f32, dims: [usize; 3]) -> Vec<u8> {
    let [x, y, z] = dims;
    let middle = |at: [usize; 3]| origin + (Vec3::from_array(at.map(|v| v as f32)) + 0.5) * size;
    // Whether a cube has anything solid or wet in any part of it.
    let touched = |centre: Vec3, half: f32| {
        let half = Vec3::splat(half);
        let mask = BLOCKS_SPACE | contents::WATER | contents::SLIME;
        world
            .trace_box(centre, centre, -half, half, mask)
            .start_solid
    };
    let state = |centre: Vec3| {
        let c = world.contents_at(centre);
        let open = if c & BLOCKS_SPACE == 0 { OPEN } else { 0 };
        let wet = if c & (contents::WATER | contents::SLIME) != 0 {
            WET
        } else {
            0
        };
        open | wet
    };

    // A block at a time: most are all air or all rock, and one look settles
    // all of one.
    let blocks = [x / BLOCK, y / BLOCK, z / BLOCK];
    let looked: Vec<[u8; BLOCK * BLOCK * BLOCK]> = (0..blocks[0] * blocks[1] * blocks[2])
        .into_par_iter()
        .map(|b| {
            let corner = [
                b % blocks[0] * BLOCK,
                b / blocks[0] % blocks[1] * BLOCK,
                b / (blocks[0] * blocks[1]) * BLOCK,
            ];
            let side = size * BLOCK as f32;
            let centre = middle(corner) + Vec3::splat((side - size) * 0.5);
            if !touched(centre, side * 0.5) {
                let state = state(centre);
                return [state | EMPTY; BLOCK * BLOCK * BLOCK];
            }
            std::array::from_fn(|i| {
                let centre = middle([
                    corner[0] + i % BLOCK,
                    corner[1] + i / BLOCK % BLOCK,
                    corner[2] + i / (BLOCK * BLOCK),
                ]);
                let empty = if touched(centre, size * 0.5) {
                    0
                } else {
                    EMPTY
                };
                state(centre) | empty
            })
        })
        .collect();
    let mut flags = vec![0u8; x * y * z];
    flags
        .par_chunks_mut(x * y)
        .enumerate()
        .for_each(|(k, slab)| {
            for (i, f) in slab.iter_mut().enumerate() {
                let at = [i % x, i / x, k];
                let block = at[0] / BLOCK + blocks[0] * (at[1] / BLOCK + blocks[1] * (k / BLOCK));
                let within = at.map(|v| v % BLOCK);
                *f = looked[block][within[0] + BLOCK * (within[1] + BLOCK * within[2])];
            }
        });

    let step = [1, x, x * y];
    let joined: Vec<u8> = (0..flags.len())
        .into_par_iter()
        .map(|i| {
            if flags[i] & OPEN == 0 {
                return 0;
            }
            let at = [i % x, i / x % y, i / (x * y)];
            (0..3)
                .filter(|&axis| {
                    if at[axis] + 1 >= dims[axis] {
                        return false;
                    }
                    let j = i + step[axis];
                    if flags[j] & OPEN == 0 {
                        return false;
                    }
                    let both = flags[i] & flags[j] & EMPTY != 0;
                    let mut next = at;
                    next[axis] += 1;
                    both || world.is_visible_between(middle(at), middle(next), BLOCKS_SPACE)
                })
                .map(|axis| JOINED[axis])
                .sum()
        })
        .collect();
    for (f, j) in flags.iter_mut().zip(joined) {
        *f |= j;
    }
    flags
}
