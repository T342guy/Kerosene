// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Laying surfaces flat, so that light can be kept in a picture.
//!
//! Every lit surface needs its own patch of a lightmap. A flat one is laid
//! down as it is. A curved one is *unfolded*: start with one of its facets and
//! hinge each neighbour down beside it, the way a paper model comes apart. No
//! facet is stretched, so every luxel covers the same area wherever it lands,
//! and light crosses from facet to facet with no seam.
//!
//! Something that does not unfold, like a ball, overlaps itself sooner or
//! later. The facet that would is left for the next chart.
//!
//! Luxels sit on a grid: those on the floor of one room line up with those on
//! the floor of the next, and their centres run from edge to edge of the
//! surface, so a chart needs no border to be safe to filter.

use crate::faces::{Fragment, TILE};
use crate::shape::Shape;
use kerosene_math::{Aabb, Vec2, Vec3};
use kerosene_world::surf;
use std::collections::{HashMap, VecDeque};

/// The most luxels along a chart.
const LARGEST: f32 = 510.0;
/// How wide a lightmap page is. A scene with a lot to light gets the larger.
const PAGE: u32 = 1024;
const LARGE_PAGE: u32 = 2048;
/// Between charts, against the last bit of rounding.
const GAP: u32 = 1;

/// Surfaces that are drawn together whatever happens.
#[derive(Debug, Default)]
pub struct Group {
    /// Into the fragments.
    pub fragments: Vec<u32>,
    pub chart: Option<Placed>,
}

/// Where a chart is, and where each corner of each of its fragments is on it.
#[derive(Debug)]
pub struct Placed {
    pub page: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// In luxels from the chart's corner.
    pub corners: Vec<Vec<Vec2>>,
}

/// A lightmap page's size, and the section it is for.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub section: u16,
}

fn section_of(shapes: &[Shape], f: &Fragment) -> u16 {
    shapes[f.shape as usize].section
}

/// Group the fragments of every model into charts, and pack those. For a
/// scene that is not to be `baked` there are none.
pub fn lay_out(shapes: &[Shape], fragments: &[Fragment], baked: bool) -> (Vec<Group>, Vec<Page>) {
    let mut groups = Vec::new();
    let mut lit = vec![false; fragments.len()];
    // An edge, by model and the way round it is walked: what is on the other
    // side of one walks it the other way.
    let mut edges: HashMap<(usize, u32, u32), Vec<u32>> = HashMap::new();
    for (i, f) in fragments.iter().enumerate() {
        let shape = &shapes[f.shape as usize];
        let look = &shape.looks[shape.pieces[f.piece as usize].look];
        if !baked || look.surface & (surf::NOLIGHT | surf::SKY | surf::NODRAW) != 0 {
            groups.push(Group {
                fragments: vec![i as u32],
                chart: None,
            });
            continue;
        }
        lit[i] = true;
        for (k, &a) in f.corners.iter().enumerate() {
            let b = f.corners[(k + 1) % f.corners.len()];
            edges.entry((shape.slot, a, b)).or_default().push(i as u32);
        }
    }

    let mut charts: Vec<(Group, u16)> = Vec::new();
    for seed in 0..fragments.len() {
        if lit[seed] {
            let chart = Chart::grow(shapes, fragments, &edges, &mut lit, seed);
            charts.push((chart.finish(), section_of(shapes, &fragments[seed])));
        }
    }
    let pages = pack(&mut charts);
    groups.extend(charts.into_iter().map(|(g, _)| g));
    (groups, pages)
}

/// A chart being unfolded. Everything is in world units until it is done.
struct Chart {
    fragments: Vec<u32>,
    corners: Vec<Vec<Vec2>>,
    lo: Vec2,
    hi: Vec2,
    /// World units to a luxel.
    scale: f32,
}

impl Chart {
    fn grow(
        shapes: &[Shape],
        fragments: &[Fragment],
        edges: &HashMap<(usize, u32, u32), Vec<u32>>,
        lit: &mut [bool],
        seed: usize,
    ) -> Chart {
        let look = |f: &Fragment| {
            let shape = &shapes[f.shape as usize];
            let piece = &shape.pieces[f.piece as usize];
            (shape, piece, &shape.looks[piece.look])
        };
        let first = &fragments[seed];
        let (shape, piece, dress) = look(first);
        // The frame depends on nothing but which way the surface faces, and
        // is measured from the world's own origin, so that luxels line up
        // from one surface to the next. Walls get a level one.
        let n = piece.plane.normal;
        let u = Vec3::Z
            .cross(n)
            .try_normalize()
            .filter(|_| n.z.abs() < 0.999);
        let u = u.unwrap_or(Vec3::X);
        let v = n.cross(u);
        let flat: Vec<Vec2> = first
            .points
            .iter()
            .map(|p| Vec2::new(p.dot(u), p.dot(v)))
            .collect();
        let mut chart = Chart {
            fragments: vec![seed as u32],
            lo: flat.iter().copied().fold(Vec2::INFINITY, Vec2::min),
            hi: flat.iter().copied().fold(Vec2::NEG_INFINITY, Vec2::max),
            corners: vec![flat],
            scale: dress.lightmap_scale.max(1.0),
        };
        lit[seed] = false;
        // A mesh's own surfaces can ask for more than there is room for.
        chart.scale = chart
            .scale
            .max((chart.hi - chart.lo).max_element() / LARGEST);
        let mut around = Aabb::from_points(&first.points);

        let mut queue = VecDeque::from([0usize]);
        while let Some(at) = queue.pop_front() {
            let here = &fragments[chart.fragments[at] as usize];
            let (_, here_piece, _) = look(here);
            let count = here.corners.len();
            for k in 0..count {
                let (a, b) = (here.corners[k], here.corners[(k + 1) % count]);
                for &next in edges.get(&(shape.slot, b, a)).into_iter().flatten() {
                    if !lit[next as usize] {
                        continue;
                    }
                    let there = &fragments[next as usize];
                    let (other, other_piece, other_dress) = look(there);
                    if other.section != shape.section
                        || other_dress.material != dress.material
                        || other_dress.lightmap_scale != dress.lightmap_scale
                    {
                        continue;
                    }
                    let Some(ja) = there.corners.iter().position(|c| *c == a) else {
                        continue;
                    };
                    let Some(jb) = there.corners.iter().position(|c| *c == b) else {
                        continue;
                    };
                    let level = here_piece.plane.normal.dot(other_piece.plane.normal) > 0.9999;
                    let round = there.normals[ja].dot(here.normals[k]) > 0.999
                        && there.normals[jb].dot(here.normals[(k + 1) % count]) > 0.999;
                    if !(level || round) {
                        continue;
                    }
                    let grown = around.union(&Aabb::from_points(&there.points));
                    if grown.size().max_element() > TILE * 1.25 {
                        continue;
                    }
                    let (pa, pb) = (chart.corners[at][k], chart.corners[at][(k + 1) % count]);
                    let flat = hinge(there, other_piece.plane.normal, ja, jb, pa, pb);
                    if chart.add(next, flat) {
                        lit[next as usize] = false;
                        around = grown;
                        queue.push_back(chart.fragments.len() - 1);
                    }
                }
            }
        }
        chart
    }

    /// Take a fragment in, if there is room where it would land.
    fn add(&mut self, fragment: u32, flat: Vec<Vec2>) -> bool {
        let lo = flat.iter().copied().fold(self.lo, Vec2::min);
        let hi = flat.iter().copied().fold(self.hi, Vec2::max);
        if (hi - lo).max_element() > LARGEST * self.scale
            || self.corners.iter().any(|placed| overlap(placed, &flat))
        {
            return false;
        }
        (self.lo, self.hi) = (lo, hi);
        self.fragments.push(fragment);
        self.corners.push(flat);
        true
    }

    /// To luxels, from the last whole one before the chart begins.
    fn finish(self) -> Group {
        let lo = (self.lo / self.scale + 0.01).floor();
        let hi = (self.hi / self.scale - 0.01).ceil();
        let size = (hi - lo).as_uvec2() + 1;
        Group {
            fragments: self.fragments,
            chart: Some(Placed {
                page: 0,
                x: 0,
                y: 0,
                width: size.x.max(2),
                height: size.y.max(2),
                corners: self
                    .corners
                    .into_iter()
                    .map(|c| c.into_iter().map(|p| p / self.scale - lo).collect())
                    .collect(),
            }),
        }
    }
}

/// Lay a fragment down with its edge from corner `ja` to `jb` between two
/// given points.
fn hinge(f: &Fragment, normal: Vec3, ja: usize, jb: usize, pa: Vec2, pb: Vec2) -> Vec<Vec2> {
    let a = f.points[ja];
    let along = (f.points[jb] - a).normalize_or_zero();
    let off = normal.cross(along);
    let way = (pb - pa).normalize_or_zero();
    let side = way.perp();
    f.points
        .iter()
        .map(|p| pa + way * (*p - a).dot(along) + side * (*p - a).dot(off))
        .collect()
}

/// Whether two convex polygons cover any of the same ground. Sharing an edge
/// does not count.
fn overlap(a: &[Vec2], b: &[Vec2]) -> bool {
    const TOUCH: f32 = 0.1;
    let apart = |edges: &[Vec2]| {
        (0..edges.len()).any(|i| {
            let along = edges[(i + 1) % edges.len()] - edges[i];
            let Some(out) = along.perp().try_normalize() else {
                return false;
            };
            let span = |points: &[Vec2]| {
                points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
                    let d = out.dot(*p);
                    (lo.min(d), hi.max(d))
                })
            };
            let ((alo, ahi), (blo, bhi)) = (span(a), span(b));
            ahi < blo + TOUCH || bhi < alo + TOUCH
        })
    };
    !apart(a) && !apart(b)
}

/// Put every chart on a page: rows of them, tallest first.
fn pack(charts: &mut [(Group, u16)]) -> Vec<Page> {
    let sizes: Vec<(u32, u32)> = charts
        .iter()
        .map(|(g, _)| g.chart.as_ref().map_or((0, 0), |c| (c.width, c.height)))
        .collect();
    let area: u64 = sizes
        .iter()
        .map(|(w, h)| u64::from((w + GAP) * (h + GAP)))
        .sum();
    let side = if area > u64::from(PAGE * PAGE) {
        LARGE_PAGE
    } else {
        PAGE
    };
    let mut order: Vec<usize> = (0..charts.len()).collect();
    order.sort_by_key(|&i| {
        let (w, h) = sizes[i];
        (charts[i].1, std::cmp::Reverse(h), std::cmp::Reverse(w), i)
    });

    let mut pages: Vec<Page> = Vec::new();
    let (mut x, mut y, mut row) = (0, 0, 0);
    for i in order {
        let (w, h) = sizes[i];
        let section = charts[i].1;
        if x + w > side {
            (x, y, row) = (0, y + row + GAP, 0);
        }
        if pages.last().is_none_or(|p| p.section != section) || y + h > side {
            (x, y, row) = (0, 0, 0);
            pages.push(Page {
                width: side,
                height: 0,
                section,
            });
        }
        let page = pages.len() as u32 - 1;
        if let Some(chart) = charts[i].0.chart.as_mut() {
            (chart.page, chart.x, chart.y) = (page, x, y);
        }
        row = row.max(h);
        x += w + GAP;
        let used = &mut pages[page as usize].height;
        *used = (*used).max((y + h).next_multiple_of(4));
    }
    // One page that is mostly margin is cut to what is on it.
    for (i, page) in pages.iter_mut().enumerate() {
        let used = charts
            .iter()
            .filter_map(|(g, _)| g.chart.as_ref())
            .filter(|c| c.page == i as u32)
            .map(|c| c.x + c.width)
            .max();
        page.width = used.unwrap_or(4).next_multiple_of(4);
    }
    pages
}
