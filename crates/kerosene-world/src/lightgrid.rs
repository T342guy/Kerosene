// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The light in open space, for everything that is not part of the level.
//!
//! A lightmap says how much light lands on a wall. A crate, a gun or another
//! player is wherever it has got to, and turned however it is, so what it
//! needs is the light *passing through* the place: how much, of what colour,
//! and from which side. Radiance works that out at points a couple of steps
//! apart all through the open space, and this keeps them: a thing is lit by
//! the points around it, mixed by how near each is, less those it has a wall
//! between it and.
//!
//! The points are in a grid, so finding them is arithmetic. One that would be
//! in a wall is moved to the nearest open place and remembers where that is;
//! one with no open place near it is not there. They are kept in blocks, and a
//! block with none in it takes four bytes.

use crate::{World, contents, decode_rgb9e5, encode_rgb9e5};
use bytemuck::{Pod, Zeroable};
use kerosene_math::Vec3;
use kerosene_math::light::Around;

/// Points along one side of a block.
pub const BLOCK: u32 = 4;
const POINTS: u32 = BLOCK * BLOCK * BLOCK;

/// A block with no points in it.
const EMPTY: u32 = u32::MAX;

/// Light at points through a scene's open space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightGrid {
    /// Where the first point would be.
    pub origin: Vec3,
    /// How far apart points are.
    pub size: f32,
    /// Blocks along each axis.
    pub dims: [u32; 3],
    /// Where each block's points start, or [`EMPTY`].
    blocks: Vec<u32>,
    points: Vec<LightPoint>,
}

/// The light at one point, as it is in the file.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct LightPoint {
    /// [`Around::mean`], RGB9E5.
    mean: u32,
    /// [`Around::toward`] as a share of the mean, red's then green's then
    /// blue's, where 127 is all of it.
    toward: [i8; 9],
    /// How far from its place in the grid it really is, where 127 is half of
    /// the way to the next. [`NOT_THERE`] is a point that is not there.
    aside: [i8; 3],
}

const NOT_THERE: [i8; 3] = [i8::MIN; 3];

impl LightPoint {
    /// A point in the grid with nowhere open near it.
    pub const NONE: LightPoint = LightPoint {
        mean: 0,
        toward: [0; 9],
        aside: NOT_THERE,
    };

    /// `aside` is how far it is from its place, as a part of the distance
    /// between points, and no more than half of that along any axis.
    pub fn new(light: Around, aside: Vec3) -> LightPoint {
        let byte = |v: f32| (v.clamp(-1.0, 1.0) * 127.0).round() as i8;
        let mean = light.mean.to_array();
        LightPoint {
            mean: encode_rgb9e5(light.mean),
            toward: std::array::from_fn(|i| match mean[i / 3] {
                m if m > 0.0 => byte(light.toward[i / 3][i % 3] / m),
                _ => 0,
            }),
            aside: aside.to_array().map(|v| byte(v * 2.0)),
        }
    }

    pub fn is_there(&self) -> bool {
        self.aside != NOT_THERE
    }

    pub fn light(&self) -> Around {
        let mean = decode_rgb9e5(self.mean);
        let share = |i: usize| f32::from(self.toward[i]) / 127.0;
        Around {
            mean,
            toward: std::array::from_fn(|c| {
                Vec3::new(share(c * 3), share(c * 3 + 1), share(c * 3 + 2)) * mean[c]
            }),
        }
    }

    fn aside(&self) -> Vec3 {
        Vec3::from(self.aside.map(|v| f32::from(v) / 254.0))
    }
}

/// The points of the grid around a place, and how much each counts there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners {
    /// Which square of the grid it is, so that a thing that has moved within
    /// one knows it has.
    pub square: [i32; 3],
    points: [Option<u32>; 8],
    weights: [f32; 8],
}

impl LightGrid {
    /// A grid of `dims` blocks along each axis, of points as `point` gives
    /// them for a place in the grid.
    pub fn pack(
        origin: Vec3,
        size: f32,
        dims: [u32; 3],
        point: impl Fn([u32; 3]) -> LightPoint,
    ) -> LightGrid {
        let mut grid = LightGrid {
            origin,
            size,
            dims,
            ..Default::default()
        };
        let [bx, by, bz] = dims;
        for block in 0..bx * by * bz {
            let corner = [block % bx, block / bx % by, block / (bx * by)];
            let here: Vec<LightPoint> = (0..POINTS)
                .map(|i| {
                    let within = [i % BLOCK, i / BLOCK % BLOCK, i / (BLOCK * BLOCK)];
                    point(std::array::from_fn(|a| corner[a] * BLOCK + within[a]))
                })
                .collect();
            if here.iter().any(LightPoint::is_there) {
                grid.blocks.push(grid.points.len() as u32);
                grid.points.extend(here);
            } else {
                grid.blocks.push(EMPTY);
            }
        }
        grid
    }

    /// How many points there are.
    pub fn len(&self) -> usize {
        self.points.iter().filter(|p| p.is_there()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// The place in the grid at `at`, wherever its point really is.
    pub fn place(&self, at: [i32; 3]) -> Vec3 {
        self.origin + Vec3::from(at.map(|v| v as f32)) * self.size
    }

    /// The point at a place in the grid, if one is there.
    fn point(&self, at: [i32; 3]) -> Option<u32> {
        let most = self.dims.map(|d| (d * BLOCK) as i32);
        if (0..3).any(|a| at[a] < 0 || at[a] >= most[a]) {
            return None;
        }
        let [x, y, z] = at.map(|v| v as u32);
        let [bx, by, _] = self.dims;
        let block = x / BLOCK + bx * (y / BLOCK + by * (z / BLOCK));
        let first = self.blocks[block as usize];
        if first == EMPTY {
            return None;
        }
        let i = first + x % BLOCK + BLOCK * (y % BLOCK + BLOCK * (z % BLOCK));
        self.points[i as usize].is_there().then_some(i)
    }

    /// The points around somewhere. `None` where there are none.
    pub fn around(&self, p: Vec3) -> Option<Corners> {
        if self.is_empty() {
            return None;
        }
        let along = (p - self.origin) / self.size;
        // Off every grid there could be, and the sums below have to be able
        // to take one more.
        if !along.is_finite() || along.abs().max_element() > 1e6 {
            return None;
        }
        let (square, part) = (along.floor(), along - along.floor());
        let square = square.to_array().map(|v| v as i32);
        let mut corners = Corners {
            square,
            points: [None; 8],
            weights: [0.0; 8],
        };
        for i in 0..8 {
            let up = [i & 1, i >> 1 & 1, i >> 2];
            corners.points[i] = self.point(std::array::from_fn(|a| square[a] + up[a] as i32));
            corners.weights[i] = (0..3)
                .map(|a| if up[a] == 1 { part[a] } else { 1.0 - part[a] })
                .product();
        }
        corners
            .points
            .iter()
            .any(Option::is_some)
            .then_some(corners)
    }

    /// Where a point of some corners really is.
    fn position(&self, corners: &Corners, i: usize) -> Option<Vec3> {
        let point = &self.points[corners.points[i]? as usize];
        let up = [i & 1, i >> 1 & 1, i >> 2];
        let at = std::array::from_fn(|a| corners.square[a] + up[a] as i32);
        Some(self.place(at) + point.aside() * self.size)
    }

    /// The light between some points, leaving out all but those in `seen`, a
    /// bit for each. If that is none of them, all of them: a thing with its
    /// middle in a wall is still somewhere.
    pub fn mix(&self, corners: &Corners, seen: u8) -> Around {
        let sum = |which: u8| {
            let (mut light, mut whole) = (Around::default(), 0.0);
            for (i, (point, weight)) in corners.points.iter().zip(corners.weights).enumerate() {
                if let Some(point) = point
                    && which & 1 << i != 0
                {
                    // A little of each, or right beside a point that is not
                    // there the rest would come to nothing.
                    let weight = weight + 1e-4;
                    light += self.points[*point as usize].light() * weight;
                    whole += weight;
                }
            }
            (whole > 0.0).then(|| light * (1.0 / whole))
        };
        sum(seen).or_else(|| sum(u8::MAX)).unwrap_or_default()
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for v in self.origin.to_array().into_iter().chain([self.size]) {
            out.extend(v.to_le_bytes());
        }
        for v in self.dims.iter().chain(&self.blocks) {
            out.extend(v.to_le_bytes());
        }
        out.extend_from_slice(bytemuck::cast_slice(&self.points));
        out
    }

    /// Read one back. Nothing at all is `Ok(None)`: a scene that has not been
    /// lit.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Option<LightGrid>, String> {
        if bytes.is_empty() {
            return Ok(None);
        }
        let (head, rest) = bytes
            .split_at_checked(28)
            .ok_or("the light grid is cut short")?;
        let head: Vec<u32> = crate::format::records(head);
        let size = f32::from_bits(head[3]);
        let origin = Vec3::from([head[0], head[1], head[2]].map(f32::from_bits));
        if !origin.is_finite() || !(size.is_finite() && size > 0.0) {
            return Err("the light grid has no size".into());
        }
        let dims = [head[4], head[5], head[6]];
        // No side is none, or longer than there is world for.
        if !dims.iter().all(|d| (1..1 << 20).contains(d)) {
            return Err("the light grid is no size a grid can be".into());
        }
        let count = dims
            .iter()
            .try_fold(1usize, |n, &d| n.checked_mul(d as usize))
            .filter(|n| n.checked_mul(4).is_some_and(|n| n <= rest.len()))
            .ok_or("the light grid is cut short")?;
        let (blocks, points) = rest.split_at(count * 4);
        let grid = LightGrid {
            origin,
            size,
            dims,
            blocks: crate::format::records(blocks),
            points: crate::format::records(points),
        };
        let fits = |&b: &u32| b == EMPTY || b as usize + POINTS as usize <= grid.points.len();
        if !grid.blocks.iter().all(fits) {
            return Err("the light grid has blocks past its end".into());
        }
        Ok(Some(grid))
    }
}

impl World {
    /// Which of some points of the light grid can be seen from a place, a bit
    /// for each.
    pub fn sees_corners(&self, p: Vec3, corners: &Corners) -> u8 {
        let Some(grid) = &self.lightgrid else {
            return 0;
        };
        (0..8)
            .filter(|&i| {
                grid.position(corners, i)
                    .is_some_and(|at| self.is_visible_between(p, at, contents::MASK_OPAQUE))
            })
            .fold(0, |seen, i| seen | 1 << i)
    }

    /// The light reaching a place from all around it. `None` in a scene that
    /// has not been lit, and out of its open space.
    pub fn light_at(&self, p: Vec3) -> Option<Around> {
        let grid = self.lightgrid.as_ref()?;
        let corners = grid.around(p)?;
        Some(grid.mix(&corners, self.sees_corners(p, &corners)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_math::Aabb;

    fn lamp(x: f32) -> Around {
        Around::from_one(Vec3::X, Vec3::new(x, x * 0.5, 0.0)) + Around::even(Vec3::splat(0.1))
    }

    /// Eight points along x, brighter as they go; none at the third.
    fn sample() -> LightGrid {
        LightGrid::pack(Vec3::ZERO, 64.0, [3, 1, 1], |[x, y, z]| {
            if y > 1 || z > 1 || x == 3 || x >= 8 {
                LightPoint::NONE
            } else {
                LightPoint::new(lamp(x as f32), Vec3::ZERO)
            }
        })
    }

    #[test]
    fn a_point_keeps_its_light_and_its_place() {
        let light = Around::from_one(Vec3::new(0.6, 0.0, -0.8), Vec3::new(3.0, 0.2, 0.0))
            + Around::even(Vec3::new(0.2, 0.4, 0.0));
        let point = LightPoint::new(light, Vec3::new(0.25, -0.5, 0.0));
        assert!(point.is_there() && !LightPoint::NONE.is_there());
        let back = point.light();
        assert!((back.mean - light.mean).length() < 0.005);
        for (a, b) in back.toward.iter().zip(light.toward) {
            assert!((*a - b).length() < 0.01, "{a}, not {b}");
        }
        assert!((point.aside() - Vec3::new(0.25, -0.5, 0.0)).length() < 0.005);
        // All of it from one side is as much as there can be.
        let all = LightPoint::new(Around::from_one(-Vec3::Y, Vec3::ONE), Vec3::NEG_ONE / 2.0);
        assert!(all.is_there());
        assert!((all.light().on(-Vec3::Y) - 1.0).length() < 0.01);
    }

    #[test]
    fn between_points_is_between_their_light() {
        let grid = sample();
        assert_eq!(grid.len(), 7 * 4);
        // The last of the three blocks has nothing in it.
        assert_eq!(grid.points.len(), 2 * POINTS as usize);
        let at = |x: f32| {
            let corners = grid.around(Vec3::new(x, 32.0, 32.0)).unwrap();
            grid.mix(&corners, u8::MAX).mean.x
        };
        let want = |x: f32| lamp(x).mean.x;
        assert!((at(64.0) - want(1.0)).abs() < 0.01);
        assert!((at(96.0) - want(1.5)).abs() < 0.01);
        // Nothing at the third: whatever is beside it is all there is to go by.
        assert!((at(190.0) - want(2.0)).abs() < 0.01);
        assert!((at(194.0) - want(4.0)).abs() < 0.01);
        for off in [Vec3::splat(-500.0), Vec3::splat(f32::NAN), Vec3::X * 1e30] {
            assert_eq!(grid.around(off), None, "{off}");
        }
        assert_eq!(grid.around(Vec3::new(600.0, 0.0, 0.0)), None);
    }

    #[test]
    fn light_does_not_come_through_a_wall() {
        let mut world = World {
            lightgrid: Some(sample()),
            ..Default::default()
        };
        let p = Vec3::new(96.0, 32.0, 32.0);
        let open = world.light_at(p).unwrap().mean.x;
        // Between it and the brighter points.
        let wall = Aabb::new(
            Vec3::new(100.0, -64.0, -64.0),
            Vec3::new(110.0, 128.0, 128.0),
        );
        let hull = world.collision.add_box(wall, 0, contents::SOLID);
        let tree = world.collision.build_tree(&[hull], &[]);
        world.models.push(crate::Model {
            tree,
            ..Default::default()
        });
        let walled = world.light_at(p).unwrap().mean.x;
        assert!(walled < open);
        assert!((walled - lamp(1.0).mean.x).abs() < 0.01, "{walled}");
        // Inside the wall nothing is seen, and any light is better than none.
        let inside = world.light_at(Vec3::new(105.0, 32.0, 32.0)).unwrap();
        assert!(inside.mean.x > 0.0);
    }

    #[test]
    fn a_grid_reads_back_as_it_was_written_and_a_broken_one_does_not() {
        let grid = sample();
        let bytes = grid.encode();
        assert_eq!(LightGrid::parse(&bytes), Ok(Some(grid)));
        assert_eq!(LightGrid::parse(&[]), Ok(None));
        for cut in [1, 27, 30, bytes.len() - 16] {
            assert!(LightGrid::parse(&bytes[..cut]).is_err(), "at {cut}");
        }
        let mut huge = bytes.clone();
        huge[16..28].fill(0xff);
        assert!(LightGrid::parse(&huge).is_err());
        let mut none = bytes.clone();
        none[20..24].fill(0);
        assert!(LightGrid::parse(&none).is_err());
        let mut flat = bytes;
        flat[12..16].fill(0);
        assert!(LightGrid::parse(&flat).is_err());
    }
}
