// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The surfaces light lands on, as places to ask about.
//!
//! A lightmap chart is a surface laid flat. Going the other way -- where in
//! the world is this luxel, and which way does the surface face there? -- is
//! finding the triangle the luxel is on and reading off its corners. A luxel
//! over the edge of a chart is given the nearest place on it instead, because
//! the filter reaches for that luxel when it draws the edge.

use kerosene_math::{Vec2, Vec3};
use kerosene_world::{Chart, Collision, World};

/// How far off a surface to look from, so as not to see the surface itself.
pub const OFF: f32 = 0.5;

/// A luxel further than this from the surface is never looked at.
const REACH: f32 = 1.5;

/// A triangle of a chart, in the world and on the page.
#[derive(Clone, Copy, Debug)]
struct Facet {
    /// In luxels from the chart's corner.
    flat: [Vec2; 3],
    points: [Vec3; 3],
    normals: [Vec3; 3],
}

/// A place on a surface.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// Just off the surface.
    pub at: Vec3,
    /// Which way the surface faces there, smoothly.
    pub normal: Vec3,
}

/// A chart that can be asked where its luxels are.
pub struct Surface {
    pub chart: Chart,
    facets: Vec<Facet>,
    /// Which facets are in reach of each square of [`BIN`] luxels.
    bins: Vec<Vec<u32>>,
}

const BIN: u32 = 4;

impl Surface {
    pub fn all(world: &World) -> Vec<Surface> {
        world
            .charts
            .iter()
            .map(|chart| Surface::new(world, chart))
            .collect()
    }

    fn new(world: &World, chart: &Chart) -> Surface {
        let facets = facets(world, chart);
        let (cols, rows) = (chart.width.div_ceil(BIN), chart.height.div_ceil(BIN));
        let mut bins = vec![Vec::new(); (cols * rows) as usize];
        for (i, f) in facets.iter().enumerate() {
            let lo = f.flat.iter().copied().fold(Vec2::INFINITY, Vec2::min) - REACH;
            let hi = f.flat.iter().copied().fold(Vec2::NEG_INFINITY, Vec2::max) + REACH;
            // As many as the cast is good for; below nothing is nothing.
            let bin = |v: f32, most: u32| ((v / BIN as f32) as u32).min(most - 1);
            for y in bin(lo.y, rows)..=bin(hi.y, rows) {
                for x in bin(lo.x, cols)..=bin(hi.x, cols) {
                    bins[(x + y * cols) as usize].push(i as u32);
                }
            }
        }
        Surface {
            chart: *chart,
            facets,
            bins,
        }
    }

    /// The facets a point of the chart might be on.
    fn near(&self, at: Vec2) -> impl Iterator<Item = &Facet> {
        let cols = self.chart.width.div_ceil(BIN);
        let rows = self.chart.height.div_ceil(BIN);
        let x = ((at.x / BIN as f32) as u32).min(cols - 1);
        let y = ((at.y / BIN as f32) as u32).min(rows - 1);
        self.bins[(x + y * cols) as usize]
            .iter()
            .map(|i| &self.facets[*i as usize])
    }

    pub fn luxels(&self) -> usize {
        (self.chart.width * self.chart.height) as usize
    }

    /// How far apart two luxels are in the world.
    pub fn luxel_size(&self) -> f32 {
        let (mut world, mut flat) = (0.0, 0.0);
        for f in &self.facets {
            world += f.points[0].distance(f.points[1]);
            flat += f.flat[0].distance(f.flat[1]);
        }
        if flat > 0.0 { world / flat } else { 1.0 }
    }

    /// The surface at a point of the chart, in luxels from its corner; or the
    /// nearest there is to that. `None` when that is not near, or is inside
    /// something however it is approached.
    pub fn place(&self, world: &World, at: Vec2) -> Option<Place> {
        let (facet, weights, _) = self
            .near(at)
            .filter_map(|f| {
                let (w, d) = nearest(at, &f.flat);
                (d < REACH * REACH).then_some((f, w, d))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))?;
        let mix = |v: &[Vec3; 3]| v[0] * weights.x + v[1] * weights.y + v[2] * weights.z;
        let (p, normal) = (mix(&facet.points), mix(&facet.normals).normalize_or_zero());
        // A curve made of flats lies under the curve it stands for, and light
        // along it would be cut off by the next flat over. So look from where
        // the curve would have been: this point as each corner's own tangent
        // plane has it, mixed.
        let mut lifted = Vec3::ZERO;
        for i in 0..3 {
            let n = facet.normals[i];
            let below = (p - facet.points[i]).dot(n).min(0.0);
            lifted += (p - n * below) * weights[i];
        }
        let at = lifted + normal * OFF;
        if !world.is_solid(at) {
            return Some(Place { at, normal });
        }
        // Up against something, or under it. Step in from the edge.
        let middle = (facet.points[0] + facet.points[1] + facet.points[2]) / 3.0;
        let inwards = (middle - p).normalize_or_zero();
        let most = p.distance(middle);
        [0.5, 1.0, 2.0, 4.0, 8.0]
            .into_iter()
            .filter(|step| *step < most)
            .map(|step| at + inwards * step)
            .find(|p| !world.is_solid(*p))
            .map(|at| Place { at, normal })
    }
}

fn facets(world: &World, chart: &Chart) -> Vec<Facet> {
    let pose = world.models[chart.model as usize].pose();
    let page = &world.lightmaps[chart.page as usize];
    let size = Vec2::new(page.width as f32, page.height as f32);
    let corner = Vec2::new(chart.x as f32, chart.y as f32) + 0.5;
    triangles(world, chart)
        .map(|v| Facet {
            flat: v.map(|v| Vec2::from(v.lightmap_uv) * size - corner),
            points: v.map(|v| pose.to_world(Vec3::from(v.position))),
            normals: v.map(|v| pose.direction_to_world(Vec3::from(v.normal))),
        })
        .collect()
}

fn triangles<'a>(
    world: &'a World,
    chart: &Chart,
) -> impl Iterator<Item = [&'a kerosene_world::Vertex; 3]> + 'a {
    let base = world.sections[chart.section as usize].first_vertex;
    let first = chart.first_index as usize;
    world.indices[first..first + chart.index_count as usize]
        .as_chunks::<3>()
        .0
        .iter()
        .map(move |t| t.map(|i| &world.vertices[(base + i) as usize]))
}

/// The nearest point of a triangle to a point, as how much of each corner it
/// is, and the square of how far off.
fn nearest(p: Vec2, t: &[Vec2; 3]) -> (Vec3, f32) {
    let [a, b, c] = *t;
    let area = (b - a).perp_dot(c - a);
    if area.abs() > 1e-9 {
        let u = (c - b).perp_dot(p - b) / area;
        let v = (a - c).perp_dot(p - c) / area;
        let w = 1.0 - u - v;
        if u >= 0.0 && v >= 0.0 && w >= 0.0 {
            return (Vec3::new(u, v, w), 0.0);
        }
    }
    let mut best = (Vec3::X, f32::INFINITY);
    for i in 0..3 {
        let j = (i + 1) % 3;
        let edge = t[j] - t[i];
        let along = ((p - t[i]).dot(edge) / edge.length_squared().max(1e-12)).clamp(0.0, 1.0);
        let d = (t[i] + edge * along).distance_squared(p);
        if d < best.1 {
            let mut weights = Vec3::ZERO;
            weights[i] = 1.0 - along;
            weights[j] = along;
            best = (weights, d);
        }
    }
    best
}

/// Everything that is drawn, to be found by a line through it. Collision will
/// say that a ray stopped; this says on which luxel.
pub struct Drawn {
    triangles: Collision,
    root: u32,
    /// For each triangle, the chart it is on and its corners on the page.
    flat: Vec<(u32, [Vec2; 3])>,
}

impl Drawn {
    /// The world's own surfaces. What moves is somewhere else by the time
    /// anyone looks.
    pub fn new(world: &World) -> Drawn {
        let mut triangles = Collision::default();
        let mut flat = Vec::new();
        for (i, chart) in world
            .charts
            .iter()
            .enumerate()
            .filter(|(_, c)| c.model == 0)
        {
            let page = &world.lightmaps[chart.page as usize];
            let size = Vec2::new(page.width as f32, page.height as f32);
            for v in self::triangles(world, chart) {
                let first = triangles.points.len() as u32;
                let [a, b, c] = v.map(|v| Vec3::from(v.position));
                triangles.points.extend(v.map(|v| v.position));
                triangles.triangles.push(kerosene_world::Triangle {
                    points: [first, first + 1, first + 2],
                    normal: (b - a).cross(c - a).normalize_or_zero().to_array(),
                    contents: 1,
                    ..Default::default()
                });
                flat.push((i as u32, v.map(|v| Vec2::from(v.lightmap_uv) * size)));
            }
        }
        let all: Vec<u32> = (0..flat.len() as u32).collect();
        let root = triangles.build_tree(&[], &all);
        Drawn {
            triangles,
            root,
            flat,
        }
    }

    /// The chart a surface is on, and where on its page, given a point that
    /// is as good as on it and the way it faces. `None` for something that is
    /// not lit, or not drawn.
    pub fn luxel(&self, at: Vec3, normal: Vec3) -> Option<(u32, Vec2)> {
        let (from, to) = (at + normal, at - normal);
        let (triangle, along) = self.triangles.first_triangle(self.root, from, to)?;
        let (chart, flat) = self.flat[triangle as usize];
        let p = from.lerp(to, along);
        let (a, b, c) = self
            .triangles
            .corners(&self.triangles.triangles[triangle as usize]);
        // How much of each corner the point is, from the areas opposite them.
        let whole = (b - a).cross(c - a);
        let over = whole.length_squared().max(1e-12);
        let v = (p - a).cross(c - a).dot(whole) / over;
        let w = (b - a).cross(p - a).dot(whole) / over;
        Some((chart, flat[0] * (1.0 - v - w) + flat[1] * v + flat[2] * w))
    }
}
