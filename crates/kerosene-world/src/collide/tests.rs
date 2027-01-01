// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;
use crate::contents::{MASK_PLAYER_SOLID, SOLID, WATER};
use crate::{Material, Model, World};

const MINS: Vec3 = Vec3::new(-16.0, -16.0, 0.0);
const MAXS: Vec3 = Vec3::new(16.0, 16.0, 72.0);

fn world(fill: impl FnOnce(&mut Collision)) -> World {
    let mut world = World::default();
    for name in ["a", "b"] {
        world.materials.push(Material {
            name: name.into(),
            size: (64, 64),
            reflectivity: [0.5; 3],
            flags: 0,
        });
    }
    fill(&mut world.collision);
    let c = &mut world.collision;
    let hulls: Vec<u32> = (0..c.hulls.len() as u32).collect();
    let triangles: Vec<u32> = (0..c.triangles.len() as u32).collect();
    let tree = c.build_tree(&hulls, &triangles);
    world.models.push(Model {
        tree,
        ..Default::default()
    });
    world.collision.validate().unwrap();
    world
}

fn cube(lo: [f32; 3], hi: [f32; 3]) -> Aabb {
    Aabb::new(Vec3::from(lo), Vec3::from(hi))
}

/// A box as twelve triangles.
fn box_mesh(b: Aabb) -> (Vec<Vec3>, Vec<([u32; 3], u32)>) {
    let p = |i: usize| {
        Vec3::new(
            if i & 1 == 0 { b.min.x } else { b.max.x },
            if i & 2 == 0 { b.min.y } else { b.max.y },
            if i & 4 == 0 { b.min.z } else { b.max.z },
        )
    };
    let quads = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let triangles = quads
        .iter()
        .flat_map(|[a, b, c, d]| [([*a, *b, *c], 1), ([*a, *c, *d], 1)])
        .collect();
    ((0..8).map(p).collect(), triangles)
}

struct Dice(u64);
impl Dice {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn within(&mut self, r: f32) -> Vec3 {
        Vec3::new(self.unit(), self.unit(), self.unit()) * (2.0 * r) - Vec3::splat(r)
    }
}

#[test]
fn a_box_stops_a_hair_short_of_a_wall() {
    let w = world(|c| {
        c.add_box(cube([100.0, -64.0, 0.0], [116.0, 64.0, 128.0]), 1, SOLID);
    });
    let t = w.trace_box(Vec3::ZERO, Vec3::new(200.0, 0.0, 0.0), MINS, MAXS, SOLID);
    assert!((t.endpos.x - (84.0 - DIST_EPSILON)).abs() < 1e-3, "{t:?}");
    assert_eq!(t.plane.unwrap().normal, -Vec3::X);
    assert_eq!(w.material_name(t.material.unwrap()), "b");
    assert!(!t.start_solid && !t.all_solid);
    // Away from it, and along it, are free.
    for to in [Vec3::new(-50.0, 0.0, 0.0), Vec3::new(0.0, 300.0, 0.0)] {
        let from = t.endpos;
        assert!(!w.trace_box(from, from + to, MINS, MAXS, SOLID).hit());
    }
}

#[test]
fn a_mask_that_does_not_match_goes_through() {
    let w = world(|c| {
        c.add_box(cube([100.0, -64.0, 0.0], [116.0, 64.0, 128.0]), 0, WATER);
    });
    let to = Vec3::new(200.0, 0.0, 10.0);
    assert!(!w.trace_ray(Vec3::new(0.0, 0.0, 10.0), to, SOLID).hit());
    assert!(w.trace_ray(Vec3::new(0.0, 0.0, 10.0), to, WATER).hit());
    assert_eq!(w.contents_at(Vec3::new(108.0, 0.0, 10.0)), WATER);
    assert_eq!(w.contents_at(Vec3::new(98.0, 0.0, 10.0)), 0);
}

/// The two kinds of solid are the same solid: a box made of triangles stops
/// everything where the same box made of planes does.
#[test]
fn a_box_of_triangles_collides_as_a_box_of_planes() {
    let b = cube([-40.0, -24.0, -10.0], [30.0, 50.0, 44.0]);
    let hull = world(|c| _ = c.add_box(b, 1, SOLID));
    let mesh = world(|c| {
        let (points, triangles) = box_mesh(b);
        c.add_mesh(&points, &triangles, SOLID, 0);
    });
    let mut dice = Dice(77);
    let (mut hits, mut points_in) = (0, 0);
    for i in 0..120_000 {
        let from = dice.within(140.0);
        let to = from + dice.within(200.0);
        let (mins, maxs) = match i % 3 {
            0 => (Vec3::ZERO, Vec3::ZERO),
            1 => (MINS, MAXS),
            _ => (Vec3::splat(-3.0), Vec3::splat(3.0)),
        };
        let inside = hull.is_solid(from);
        assert_eq!(inside, mesh.is_solid(from), "inside at {from}");
        points_in += usize::from(inside);
        let a = hull.trace_box(from, to, mins, maxs, SOLID);
        let t = mesh.trace_box(from, to, mins, maxs, SOLID);
        if a.start_solid {
            // Triangles have no inside to be in, so what they do from within
            // is their own business.
            continue;
        }
        hits += usize::from(a.hit());
        let length = (to - from).length();
        // Sweeps that only graze a corner may fall either way, and an end
        // that differs by less than the gap kept is no difference.
        // Measured straight towards the surface: a path that runs nearly
        // along one covers a lot of ground while closing very little of it.
        let closing = [a.plane, t.plane]
            .into_iter()
            .flatten()
            .map(|p| p.normal.dot(to - from).abs())
            .fold(length, f32::min);
        let close = (a.fraction - t.fraction).abs() * closing < 0.1;
        let grazes = [-0.06f32, 0.06].iter().any(|grow| {
            let g = Vec3::splat(*grow);
            hull.trace_box(from, to, mins - g, maxs + g, SOLID).hit() != a.hit()
        });
        assert!(close || grazes, "{from} to {to}: {a:?} against {t:?}");
        if close && a.hit() && !grazes {
            let (p, q) = (a.plane.unwrap().normal, t.plane.unwrap().normal);
            // Where two sides are met at once either will do.
            let tie = a.fraction * length < 0.2 || {
                let at = a.endpos;
                (0..3)
                    .filter(|&x| {
                        let gap = (b.min[x] - (at[x] + maxs[x])).max(at[x] + mins[x] - b.max[x]);
                        gap > -0.1
                    })
                    .count()
                    > 1
            };
            assert!(tie || p.dot(q) > 0.999, "{from} to {to}: {p} against {q}");
        }
    }
    assert!(hits > 5_000 && points_in > 100, "{hits} {points_in}");
}

/// A floor of many triangles is a floor. This is the thing triangle worlds
/// get wrong: the box catching on the line between two of them.
#[test]
fn a_box_does_not_trip_on_the_seams_of_a_floor() {
    let w = world(|c| {
        let n = 40;
        let mut points = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                points.push(Vec3::new(x as f32 * 24.0, y as f32 * 24.0, 0.0));
            }
        }
        let mut triangles = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let i = y * (n + 1) + x;
                triangles.push(([i, i + 1, i + n + 2], 0));
                triangles.push(([i, i + n + 2, i + n + 1], 0));
            }
        }
        c.add_mesh(&points, &triangles, SOLID, 0);
    });
    let mut dice = Dice(5);
    for _ in 0..4_000 {
        // Coming down onto it at a slant, then sliding along it.
        let from = Vec3::new(
            100.0 + dice.unit() * 300.0,
            100.0 + dice.unit() * 300.0,
            0.05 + dice.unit() * 6.0,
        );
        let way = dice.within(300.0) * Vec3::new(1.0, 1.0, 0.0) - Vec3::Z * dice.unit() * 20.0;
        let t = w.trace_box(from, from + way, MINS, MAXS, MASK_PLAYER_SOLID);
        if let Some(plane) = t.plane {
            assert_eq!(plane.normal, Vec3::Z, "{from} by {way}");
        }
        let slide = way * Vec3::new(1.0, 1.0, 0.0);
        let along = w.trace_box(t.endpos, t.endpos + slide, MINS, MAXS, MASK_PLAYER_SOLID);
        assert!(!along.hit(), "stopped sliding at {along:?}");
    }
}

#[test]
fn a_sheet_stops_things_from_both_sides() {
    let w = world(|c| {
        let p = [
            Vec3::new(0.0, -50.0, 0.0),
            Vec3::new(0.0, 50.0, 0.0),
            Vec3::new(0.0, 50.0, 100.0),
            Vec3::new(0.0, -50.0, 100.0),
        ];
        c.add_mesh(&p, &[([0, 1, 2], 0), ([0, 2, 3], 0)], SOLID, 0);
    });
    for side in [-1.0f32, 1.0] {
        let from = Vec3::new(60.0 * side, 0.0, 10.0);
        for (mins, maxs) in [(MINS, MAXS), (Vec3::ZERO, Vec3::ZERO)] {
            let t = w.trace_box(from, from * Vec3::new(-1.0, 1.0, 1.0), mins, maxs, SOLID);
            assert_eq!(t.plane.unwrap().normal, Vec3::X * side);
            assert!(t.endpos.x * side > 0.0);
        }
    }
    // There is no being inside one.
    assert!(!w.is_solid(Vec3::new(0.01, 0.0, 10.0)));
}

/// A box over the sloped edge of a ramp meets the edge, and not the place the
/// ramp's face would be if it went on for ever.
#[test]
fn bevels_stop_a_box_at_an_edge_and_not_before() {
    let points = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(100.0, 0.0, 0.0),
        Vec3::new(100.0, 0.0, 100.0),
        Vec3::new(0.0, 100.0, 0.0),
        Vec3::new(100.0, 100.0, 0.0),
        Vec3::new(100.0, 100.0, 100.0),
    ];
    let slope = Vec3::new(-1.0, 0.0, 1.0).normalize();
    let faces = [
        (Plane::new(slope, 0.0), 0),
        (Plane::new(Vec3::X, 100.0), 0),
        (Plane::new(-Vec3::Z, 0.0), 0),
        (Plane::new(Vec3::Y, 100.0), 0),
        (Plane::new(-Vec3::Y, 0.0), 0),
    ];
    let w = world(|c| _ = c.add_hull(&faces, &points, &[], SOLID, 0));
    // Falling past the top edge, just clear of it.
    let from = Vec3::new(117.0, 50.0, 200.0);
    let t = w.trace_box(from, from - Vec3::Z * 150.0, MINS, MAXS, SOLID);
    assert!(!t.hit(), "{t:?}");
    // And just over it: it lands on the edge.
    let from = Vec3::new(115.0, 50.0, 200.0);
    let t = w.trace_box(from, from - Vec3::Z * 150.0, MINS, MAXS, SOLID);
    assert!((t.endpos.z - 100.0).abs() < 0.1, "{t:?}");
}

#[test]
fn being_inside_a_hollow_shape_is_being_in_its_walls() {
    // A box with a box cut out of it, as one mesh: the inner one inside out.
    let w = world(|c| {
        let (mut points, mut triangles) = box_mesh(cube([-50.0; 3], [50.0; 3]));
        let (inner, faces) = box_mesh(cube([-30.0; 3], [30.0; 3]));
        points.extend(inner);
        triangles.extend(
            faces
                .iter()
                .map(|([a, b, c], m)| ([a + 8, c + 8, b + 8], *m)),
        );
        c.add_mesh(&points, &triangles, SOLID, 0);
    });
    assert!(w.is_solid(Vec3::new(40.0, 0.0, 0.0)));
    assert!(w.is_solid(Vec3::new(0.0, 0.0, 40.0)));
    assert!(w.is_solid(Vec3::new(0.0, 0.0, -40.0)));
    assert!(!w.is_solid(Vec3::ZERO));
    assert!(!w.is_solid(Vec3::new(60.0, 0.0, 0.0)));
    // Right under an edge shared by two triangles, and right under a corner.
    assert!(w.is_solid(Vec3::new(30.0, 30.0, -40.0)));
}

/// What the tree finds is what looking at everything finds.
#[test]
fn the_tree_misses_nothing() {
    let mut dice = Dice(1234);
    let boxes: Vec<Aabb> = (0..300)
        .map(|_| {
            let at = dice.within(900.0);
            let half = (dice.within(40.0)).abs() + Vec3::splat(4.0);
            Aabb::new(at - half, at + half)
        })
        .collect();
    let all = world(|c| {
        for (i, b) in boxes.iter().enumerate() {
            if i % 2 == 0 {
                c.add_box(*b, 0, SOLID);
            } else {
                let (points, triangles) = box_mesh(*b);
                c.add_mesh(&points, &triangles, SOLID, 0);
            }
        }
    });
    let singles: Vec<World> = boxes
        .iter()
        .enumerate()
        .map(|(i, b)| {
            world(|c| {
                if i % 2 == 0 {
                    c.add_box(*b, 0, SOLID);
                } else {
                    let (points, triangles) = box_mesh(*b);
                    c.add_mesh(&points, &triangles, SOLID, 0);
                }
            })
        })
        .collect();
    let mut hits = 0;
    for i in 0..4_000 {
        let from = dice.within(1000.0);
        let to = from + dice.within(600.0);
        let (mins, maxs) = if i % 2 == 0 {
            (MINS, MAXS)
        } else {
            (Vec3::ZERO, Vec3::ZERO)
        };
        let found = all.trace_box(from, to, mins, maxs, SOLID);
        let least = singles
            .iter()
            .map(|w| w.trace_box(from, to, mins, maxs, SOLID))
            .filter(|t| !t.start_solid)
            .fold(1.0f32, |f, t| f.min(t.fraction));
        if !found.start_solid {
            assert_eq!(found.fraction, least, "{from} to {to}");
            hits += usize::from(found.hit());
        }
        let solid = singles.iter().any(|w| w.is_solid(from));
        assert_eq!(all.is_solid(from), solid);
    }
    assert!(hits > 300, "{hits}");
}

/// Sunk a hair into a floor, a box can be taken out of it and not through it.
#[test]
fn a_box_sunk_into_triangles_comes_out_and_not_through() {
    let w = world(|c| {
        let (points, triangles) = box_mesh(cube([-100.0, -100.0, -50.0], [100.0, 100.0, 0.0]));
        c.add_mesh(&points, &triangles, SOLID, 0);
    });
    let from = Vec3::new(0.0, 0.0, -0.01);
    let down = w.trace_box(from, from - Vec3::Z * 20.0, MINS, MAXS, SOLID);
    assert!(down.start_solid && down.fraction == 0.0 && !down.all_solid);
    assert_eq!(down.plane.unwrap().normal, Vec3::Z);
    let up = w.trace_box(from, from + Vec3::Z * 20.0, MINS, MAXS, SOLID);
    assert_eq!(up.fraction, 1.0, "{up:?}");
}

/// Tilted every way there is, a convex solid as planes and as triangles stop
/// a box at the same moment. This is what the bevels are for, and what the
/// thirteen directions of the triangle sweep are for, each checking the other.
#[test]
fn a_tilted_solid_collides_the_same_as_planes_and_as_triangles() {
    let mut dice = Dice(4242);
    let (mut hits, mut differ) = (0, 0);
    for _ in 0..200 {
        let axis = dice.within(1.0).normalize_or(Vec3::Z);
        let turn = glam_rotation(axis, dice.unit() * 6.0);
        let half = dice.within(40.0).abs() + Vec3::splat(6.0);
        let (points, triangles) = box_mesh(Aabb::new(-half, half));
        let points: Vec<Vec3> = points.iter().map(|p| turn(*p)).collect();
        let faces: Vec<(Plane, u32)> = [Vec3::X, Vec3::Y, Vec3::Z]
            .into_iter()
            .flat_map(|n| [turn(n), -turn(n)].map(|n| (Plane::new(n, 0.0), n)))
            .map(|(p, n)| {
                let d = points.iter().map(|q| n.dot(*q)).fold(f32::MIN, f32::max);
                (Plane::new(p.normal, d), 0)
            })
            .collect();
        let mut edges = Vec::new();
        for i in 0..8usize {
            for bit in [1, 2, 4] {
                if i & bit == 0 {
                    edges.push((points[i], points[i | bit]));
                }
            }
        }
        let hull = world(|c| _ = c.add_hull(&faces, &points, &edges, SOLID, 0));
        let mesh = world(|c| {
            c.add_mesh(&points, &triangles, SOLID, 0);
        });
        for _ in 0..400 {
            let from = dice.within(150.0);
            let to = dice.within(60.0);
            let a = hull.trace_box(from, to, MINS, MAXS, SOLID);
            let b = mesh.trace_box(from, to, MINS, MAXS, SOLID);
            if a.start_solid || b.start_solid {
                continue;
            }
            hits += usize::from(a.hit());
            let apart = (a.fraction - b.fraction).abs() * (to - from).length();
            // A grazing sweep comes to within the gap that is kept anyway.
            if apart > 0.25 {
                differ += 1;
            }
        }
    }
    assert!(hits > 10_000, "{hits}");
    assert!(differ * 200 < hits, "{differ} of {hits} differ");
}

fn glam_rotation(axis: Vec3, angle: f32) -> impl Fn(Vec3) -> Vec3 {
    let (sin, cos) = angle.sin_cos();
    move |v| v * cos + axis.cross(v) * sin + axis * axis.dot(v) * (1.0 - cos)
}
