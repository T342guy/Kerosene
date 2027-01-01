// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Where open space is, and which part of it a point is in.
//!
//! The space a scene encloses is measured in *voxels*, cubes a couple of feet
//! across, and the open ones are gathered into *clusters*: everything in one
//! block of [`BLOCK`] voxels a side that connects within it. A wall across a
//! block makes two clusters of it and a doorway makes them one. Clusters are
//! what visibility, sound and streaming are worked out between.
//!
//! Nothing has to be sealed for this to work. Space a player could reach is
//! open, space nothing can get to is not, and a level with a hole in it is a
//! level with more open space around it.
//!
//! Most blocks are all open and all one cluster, or all nothing, and take
//! four bytes. Only a block with a wall in it keeps its voxels, and those as
//! numbers into a list of the few different things it has in it: a wall
//! between two rooms is two bits to a voxel.

use crate::World;
use crate::flags::contents;
use bytemuck::{Pod, Zeroable};
use kerosene_math::Vec3;

/// Voxels along one side of a block.
pub const BLOCK: usize = 8;
const VOXELS: usize = BLOCK * BLOCK * BLOCK;

/// A voxel that is in no cluster.
pub const NOWHERE: u16 = u16::MAX;
/// Set on a voxel with nothing solid in any part of it, which a point can be
/// placed in without a second look.
pub const CLEAR: u16 = 1 << 15;
/// The most clusters a scene can have, the top bit being spoken for.
pub const MAX_CLUSTERS: usize = (CLEAR - 1) as usize;

/// A block of nothing.
const EMPTY_BLOCK: u32 = u32::MAX;
/// Set on a block that is all one cluster, and clear throughout.
const WHOLE: u32 = 1 << 31;

/// Open space, divided.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cells {
    /// The corner of the first voxel.
    pub origin: [f32; 3],
    /// How long a voxel's side is.
    pub size: f32,
    /// Blocks along each axis.
    pub dims: [u32; 3],
    blocks: Vec<u32>,
    /// The blocks with voxels: how many bits to each and how many different
    /// things there are, those things, and then the voxels.
    mixed: Vec<u16>,
    pub clusters: Vec<Cluster>,
    /// Which clusters open onto which.
    pub links: Vec<Link>,
}

/// A piece of open space.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Cluster {
    pub mins: [f32; 3],
    /// How much open space it is, in cubic units.
    pub volume: f32,
    pub maxs: [f32; 3],
    /// Water, if it is under water; otherwise nothing.
    pub contents: u32,
    /// A point in it, as near its middle as there is one.
    pub centre: [f32; 3],
    pub _pad: u32,
}

/// An opening between two clusters.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Link {
    pub a: u32,
    pub b: u32,
    /// How big the opening is, in square units.
    pub area: f32,
}

impl Cells {
    /// Pack voxels, given as `NOWHERE` or a cluster with perhaps [`CLEAR`],
    /// `dims` blocks along each axis, x fastest.
    pub fn pack(origin: Vec3, size: f32, dims: [u32; 3], voxel: impl Fn(usize) -> u16) -> Cells {
        let mut cells = Cells {
            origin: origin.to_array(),
            size,
            dims,
            ..Default::default()
        };
        let [bx, by, bz] = dims.map(|d| d as usize);
        let (row, slab) = (bx * BLOCK, bx * BLOCK * by * BLOCK);
        for block in 0..bx * by * bz {
            let (x, y, z) = (block % bx, block / bx % by, block / (bx * by));
            let corner = x * BLOCK + y * BLOCK * row + z * BLOCK * slab;
            let mut here = [NOWHERE; VOXELS];
            for (i, v) in here.iter_mut().enumerate() {
                let (dx, dy, dz) = (i % BLOCK, i / BLOCK % BLOCK, i / (BLOCK * BLOCK));
                *v = voxel(corner + dx + dy * row + dz * slab);
            }
            let first = here[0];
            let same = here.iter().all(|&v| v == first);
            cells.blocks.push(if same && first == NOWHERE {
                EMPTY_BLOCK
            } else if same && first & CLEAR != 0 {
                WHOLE | u32::from(first & !CLEAR)
            } else {
                let at = cells.mixed.len() as u32;
                pack_block(&here, &mut cells.mixed);
                at
            });
        }
        cells
    }

    /// Whether there is anything here: a scene compiled without its space
    /// measured has no clusters, and everything in it counts as in sight.
    pub fn is_empty(&self) -> bool {
        self.clusters.is_empty()
    }

    /// What a voxel holds, by its place from the origin.
    pub fn voxel(&self, at: [i32; 3]) -> u16 {
        let mut block = [0usize; 3];
        let mut within = [0usize; 3];
        for axis in 0..3 {
            let Ok(v) = usize::try_from(at[axis]) else {
                return NOWHERE;
            };
            if v >= self.dims[axis] as usize * BLOCK {
                return NOWHERE;
            }
            (block[axis], within[axis]) = (v / BLOCK, v % BLOCK);
        }
        let [bx, by, _] = self.dims.map(|d| d as usize);
        let block = self.blocks[block[0] + block[1] * bx + block[2] * bx * by];
        match block {
            EMPTY_BLOCK => NOWHERE,
            b if b & WHOLE != 0 => (b & !WHOLE) as u16 | CLEAR,
            b => {
                let i = within[0] + within[1] * BLOCK + within[2] * BLOCK * BLOCK;
                let (kinds, voxels, bits) = unpack_block(&self.mixed[b as usize..]);
                let per = 16 / bits;
                let which = voxels[i / per] >> (i % per * bits);
                kinds[usize::from(which) & ((1 << bits) - 1)]
            }
        }
    }

    /// The voxel a point is in.
    pub fn voxel_of(&self, p: Vec3) -> [i32; 3] {
        ((p - Vec3::from_array(self.origin)) / self.size)
            .floor()
            .to_array()
            .map(|v| v as i32)
    }

    /// The middle of a voxel.
    pub fn centre_of(&self, at: [i32; 3]) -> Vec3 {
        Vec3::from_array(self.origin) + (Vec3::from_array(at.map(|v| v as f32)) + 0.5) * self.size
    }

    /// The middle of every voxel in a cluster, and the cluster.
    pub fn open(&self) -> impl Iterator<Item = (Vec3, u16)> + '_ {
        let [x, y, z] = self.dims.map(|d| d as i32 * BLOCK as i32);
        (0..z).flat_map(move |z| {
            (0..y).flat_map(move |y| {
                (0..x).filter_map(move |x| {
                    let v = self.voxel([x, y, z]);
                    (v != NOWHERE).then(|| (self.centre_of([x, y, z]), v & !CLEAR))
                })
            })
        })
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(bytemuck::bytes_of(&self.origin));
        out.extend_from_slice(bytemuck::bytes_of(&self.size));
        out.extend_from_slice(bytemuck::bytes_of(&self.dims));
        out.extend_from_slice(&(self.mixed.len() as u32).to_le_bytes());
        out.extend_from_slice(bytemuck::cast_slice(&self.blocks));
        out.extend_from_slice(bytemuck::cast_slice(&self.mixed));
        out
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Cells, String> {
        const HEAD: usize = 32;
        if bytes.is_empty() {
            return Ok(Cells::default());
        }
        let short = || "the cells are cut short".to_string();
        let head: [u32; 8] = bytemuck::pod_read_unaligned(bytes.get(..HEAD).ok_or_else(short)?);
        let dims = [head[4], head[5], head[6]];
        let count = dims
            .iter()
            .try_fold(1usize, |n, &d| n.checked_mul(d as usize))
            .filter(|n| *n <= bytes.len() / 4)
            .ok_or_else(short)?;
        let mixed = head[7] as usize;
        if bytes.len() != HEAD + count * 4 + mixed * 2 {
            return Err(short());
        }
        let (blocks, rest) = bytes[HEAD..].split_at(count * 4);
        let cells = Cells {
            origin: [head[0], head[1], head[2]].map(f32::from_bits),
            size: f32::from_bits(head[3]),
            dims,
            blocks: crate::format::records(blocks),
            mixed: crate::format::records(rest),
            clusters: Vec::new(),
            links: Vec::new(),
        };
        // A prefab has none, and nothing to say how big they are.
        if count > 0 && !(cells.size.is_normal() && cells.size > 0.0) {
            return Err("the cells have no size".into());
        }
        Ok(cells)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        let n = self.clusters.len();
        let known = |v: u16| v == NOWHERE || usize::from(v & !CLEAR) < n;
        for &block in &self.blocks {
            let fine = match block {
                EMPTY_BLOCK => true,
                b if b & WHOLE != 0 => ((b & !WHOLE) as usize) < n,
                b => {
                    let block = self.mixed.get(b as usize..).unwrap_or_default();
                    is_block(block) && unpack_block(block).0.iter().all(|v| known(*v))
                }
            };
            if !fine {
                return Err("a block of cells is not what it should be".into());
            }
        }
        if self.links.iter().any(|l| l.a.max(l.b) as usize >= n) {
            return Err("an opening leads to a cluster that is not there".into());
        }
        Ok(())
    }
}

/// How many bits a voxel can take.
const WIDTHS: [usize; 4] = [1, 2, 4, 8];

/// A block's voxels as numbers into the list of things they are. The list is
/// as long as those numbers can count, so that none can be off the end.
fn pack_block(voxels: &[u16; VOXELS], out: &mut Vec<u16>) {
    let mut kinds = voxels.to_vec();
    kinds.sort_unstable();
    kinds.dedup();
    // The last of them is `NOWHERE` if it is there at all, and is what a
    // voxel becomes in a block with more kinds than there are numbers for.
    // That would take every other voxel being a place of its own.
    kinds.drain(..kinds.len().saturating_sub(256));
    let last = kinds.len() - 1;
    let bits = WIDTHS
        .into_iter()
        .find(|b| kinds.len() <= 1 << b)
        .unwrap_or(8);
    out.push(bits as u16);
    out.extend(&kinds);
    out.extend(std::iter::repeat_n(NOWHERE, (1 << bits) - kinds.len()));
    out.extend(voxels.chunks(16 / bits).map(|group| {
        group.iter().enumerate().fold(0u16, |word, (i, v)| {
            let number = kinds.binary_search(v).unwrap_or(last) as u16;
            word | number << (i * bits)
        })
    }));
}

/// What [`pack_block`] wrote: the things, the voxels, and the bits to each.
fn unpack_block(block: &[u16]) -> (&[u16], &[u16], usize) {
    let bits = usize::from(block[0]);
    let (kinds, voxels) = block[1..].split_at(1 << bits);
    (kinds, voxels, bits)
}

/// Whether there is a block here, all of it.
fn is_block(block: &[u16]) -> bool {
    block.first().is_some_and(|&bits| {
        let bits = usize::from(bits);
        WIDTHS.contains(&bits) && block.len() > (1 << bits) + VOXELS * bits / 16
    })
}

/// How far from a point to look for the open space it belongs to, in voxels.
const REACH: i32 = 2;

impl World {
    /// The cluster a point is in. `None` inside something solid, and outside
    /// of everything.
    pub fn cluster_at(&self, p: Vec3) -> Option<u16> {
        let cells = &self.cells;
        if cells.is_empty() {
            return None;
        }
        let home = cells.voxel_of(p);
        let v = cells.voxel(home);
        if v != NOWHERE && v & CLEAR != 0 {
            return Some(v & !CLEAR);
        }
        // There is a wall in this voxel. The point is in whatever open space
        // it can see the middle of, nearest first; and no middle is nearer
        // than that of the voxel it is in.
        let sees = |at| self.is_visible_between(p, cells.centre_of(at), BLOCKS_SPACE);
        if v != NOWHERE && sees(home) {
            return Some(v);
        }
        // From inside something nothing is seen, and finding that out a voxel
        // at a time is slow.
        if self.contents_at(p) & BLOCKS_SPACE != 0 {
            return None;
        }
        // Those around it, and only if none of them will do those around
        // them: almost always the first one looked at is the one.
        (1..=REACH).find_map(|ring| {
            let mut near = [(f32::MAX, [0; 3], NOWHERE); ((2 * REACH + 1).pow(3)) as usize];
            let mut count = 0;
            let side = || -ring..=ring;
            for [dx, dy, dz] in side()
                .flat_map(|z| side().flat_map(move |y| side().map(move |x| [x, y, z])))
                .filter(|d| d.iter().any(|d| d.abs() == ring))
            {
                // A point can be any distance off, and the sum has to stay a
                // number.
                let at = [
                    home[0].saturating_add(dx),
                    home[1].saturating_add(dy),
                    home[2].saturating_add(dz),
                ];
                let v = cells.voxel(at);
                if v != NOWHERE {
                    near[count] = (cells.centre_of(at).distance_squared(p), at, v & !CLEAR);
                    count += 1;
                }
            }
            // Picked out one at a time, for the first is nearly always it.
            let near = &mut near[..count];
            (0..count).find_map(|from| {
                let rest = near[from..].iter().enumerate();
                let (next, _) =
                    rest.min_by(|(_, a), (_, b)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))?;
                near.swap(from, from + next);
                let (_, at, cluster) = near[from];
                sees(at).then_some(cluster)
            })
        })
    }
}

/// What divides space: whatever neither a person nor light gets through.
/// Glass and grates do not, or the far side of a window would be a place
/// nothing in the room can see.
pub const BLOCKS_SPACE: u32 = contents::SOLID;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_keeps_every_voxel_however_many_kinds_there_are() {
        for kinds in [1u16, 2, 3, 4, 5, 16, 17, 200] {
            let voxel = |i: usize| match i as u16 % kinds {
                0 => NOWHERE,
                k if k % 3 == 0 => k | CLEAR,
                k => k,
            };
            let mut cells = Cells::pack(Vec3::ZERO, 32.0, [2, 1, 1], voxel);
            cells.clusters = vec![Cluster::default(); 300];
            cells.validate().unwrap();
            let bytes = cells.encode();
            let mut back = Cells::decode(&bytes).unwrap();
            back.clusters.clone_from(&cells.clusters);
            assert_eq!(back, cells);
            for z in 0..BLOCK {
                for y in 0..BLOCK {
                    for x in 0..2 * BLOCK {
                        let i = x + 2 * BLOCK * (y + BLOCK * z);
                        let at = [x, y, z].map(|v| v as i32);
                        assert_eq!(cells.voxel(at), voxel(i), "{kinds} kinds at {at:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_wall_through_a_block_is_two_bits_to_a_voxel() {
        let wall = Cells::pack(Vec3::ZERO, 32.0, [1, 1, 1], |i| match i % BLOCK {
            3 => NOWHERE,
            4 => 0,
            _ => CLEAR,
        });
        assert_eq!(wall.mixed.len(), 1 + 4 + VOXELS * 2 / 16);
    }
}
