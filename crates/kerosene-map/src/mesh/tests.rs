// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Editing: every operation leaves something the compiler can use.
use super::*;
use crate::shapes::{self, Options, Shape};
use kerosene_math::Quat;

fn cube() -> Mesh {
    Mesh::cube(Aabb::new(Vec3::ZERO, Vec3::splat(64.0)), "dev/wall")
}

/// A box `n` by `n` by 1 faces, by looping round a box.
fn grid(n: u32) -> Mesh {
    let mut mesh = cube();
    for way in [Vec3::X, Vec3::Y] {
        let edge = mesh
            .edges()
            .into_iter()
            .find(|&e| {
                let (a, b) = mesh.edge_points(e).unwrap();
                (b - a).normalize().dot(way).abs() > 0.99
            })
            .unwrap();
        mesh.loop_cut(edge, n - 1, 0.5).unwrap();
    }
    mesh
}

fn facing(mesh: &Mesh, way: Vec3) -> Vec<usize> {
    (0..mesh.faces.len())
        .filter(|&f| mesh.face_normal(f).dot(way) > 0.99)
        .collect()
}

fn edge_at(mesh: &Mesh, a: Vec3, b: Vec3) -> Edge {
    mesh.edges()
        .into_iter()
        .find(|&e| {
            let (p, q) = mesh.edge_points(e).unwrap();
            (p == a && q == b) || (p == b && q == a)
        })
        .expect("there is an edge there")
}

#[track_caller]
fn sound(mesh: &Mesh, volume: f32) {
    assert_eq!(mesh.validate(), Ok(()));
    assert!(mesh.is_closed(), "closed");
    let got = mesh.volume();
    assert!(
        (got - volume).abs() <= volume.abs() * 1e-3 + 0.5,
        "volume {got}, not {volume}"
    );
    let used: std::collections::HashSet<u32> =
        mesh.faces.iter().flat_map(|f| f.indices.clone()).collect();
    assert_eq!(used.len(), mesh.vertices.len(), "no corner is left over");
}

const WHOLE: f32 = 64.0 * 64.0 * 64.0;

#[test]
fn a_cube_is_closed_and_convex_and_has_twelve_edges() {
    let mesh = cube();
    sound(&mesh, WHOLE);
    assert!(mesh.is_convex());
    assert_eq!(mesh.edges().len(), 12);
    let back = mesh.to_solid().unwrap().to_mesh();
    sound(&back, WHOLE);
    for (f, way) in [Vec3::Z, -Vec3::Z, Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y]
        .into_iter()
        .enumerate()
    {
        assert_eq!(mesh.face_normal(f), way);
    }
}

#[test]
fn a_moved_corner_leaves_the_textures_beside_it_alone() {
    let mut mesh = cube();
    let top = facing(&mesh, Vec3::Z)[0];
    let side = facing(&mesh, Vec3::X)[0];
    let was = mesh.faces[side].clone();
    let corners = mesh.faces[top].indices.clone();
    let picked = mesh
        .move_vertices(&corners, Vec3::new(0.0, 0.0, 32.0))
        .unwrap();
    assert_eq!(picked.vertices.len(), 4);
    sound(&mesh, WHOLE * 1.5);
    assert_eq!(mesh.faces[side].uaxis, was.uaxis);
    assert_eq!(mesh.faces[side].vaxis, was.vaxis);
}

#[test]
fn a_tipped_face_keeps_its_texture_the_same_size() {
    let mut mesh = cube();
    let top = facing(&mesh, Vec3::Z)[0];
    let edge = edge_at(&mesh, Vec3::new(64.0, 0.0, 64.0), Vec3::splat(64.0));
    mesh.move_vertices(&[edge.0, edge.1], Vec3::new(0.0, 0.0, 64.0))
        .unwrap();
    sound(&mesh, WHOLE * 1.5);
    let face = &mesh.faces[top];
    let points = mesh.face_points(face);
    let (low, high) = (Vec3::new(0.0, 0.0, 64.0), Vec3::new(64.0, 0.0, 128.0));
    assert!(points.contains(&low) && points.contains(&high));
    let texels = (face.uaxis.project(high) - face.uaxis.project(low)).abs();
    let want = low.distance(high) / 0.25;
    assert!((texels - want).abs() < 0.5, "{texels} for {want}");
    // And the edge that stayed has the texel it had.
    assert!((face.uaxis.project(low) - 0.0).abs() < 0.1);
}

#[test]
fn a_corner_dropped_on_another_becomes_it() {
    let mut mesh = cube();
    let edge = edge_at(&mesh, Vec3::new(64.0, 0.0, 64.0), Vec3::splat(64.0));
    let (a, b) = mesh.edge_points(edge).unwrap();
    mesh.move_vertices(&[edge.0], b - a).unwrap();
    assert_eq!(mesh.vertices.len(), 7);
    assert!(mesh.is_closed());
    assert_eq!(mesh.validate(), Ok(()));
}

#[test]
fn what_is_pushed_flat_or_inside_out_is_refused_and_left_alone() {
    let mut mesh = cube();
    let before = mesh.clone();
    let top = mesh.faces[facing(&mesh, Vec3::Z)[0]].indices.clone();
    for down in [-64.0, -100.0] {
        assert_eq!(
            mesh.move_vertices(&top, Vec3::new(0.0, 0.0, down)),
            Err(EditError::Flat)
        );
        assert_eq!(mesh, before);
    }
}

#[test]
fn turning_and_mirroring_keep_it_the_right_way_out() {
    let mut mesh = shapes::build(
        Shape::Wedge,
        Aabb::new(Vec3::ZERO, Vec3::splat(64.0)),
        2,
        &Options::default(),
        "x",
    )
    .unwrap();
    let face = mesh.faces[0].clone();
    let p = mesh.face_points(&face)[0];
    let texel = face.uaxis.project(p);
    let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    mesh.rotate(Vec3::splat(32.0), turn);
    sound(&mesh, WHOLE * 0.5);
    let q = Vec3::splat(32.0) + turn * (p - Vec3::splat(32.0));
    assert!((mesh.faces[0].uaxis.project(q) - texel).abs() < 0.01);
    mesh.scale(Vec3::splat(32.0), Vec3::new(-2.0, 1.0, 1.0));
    sound(&mesh, WHOLE);
}

#[test]
fn a_face_pushed_out_grows_sides() {
    let mut mesh = cube();
    let top = facing(&mesh, Vec3::Z);
    let picked = mesh.extrude(&top, Push::Out(32.0)).unwrap();
    assert_eq!(picked.faces, top, "the face that was pushed stays picked");
    assert_eq!(mesh.faces.len(), 10);
    sound(&mesh, WHOLE * 1.5);
    assert_eq!(mesh.face_centre(top[0]).z, 96.0);

    // And in again, it makes a pit: still one closed shape.
    let mut pit = grid(3);
    let middle = (0..pit.faces.len())
        .find(|&f| pit.face_centre(f).distance(Vec3::new(32.0, 32.0, 64.0)) < 1.0)
        .unwrap();
    pit.extrude(&[middle], Push::Out(-32.0)).unwrap();
    let hole = 64.0 / 3.0;
    sound(&pit, WHOLE - hole * hole * 32.0);
}

#[test]
fn faces_that_touch_are_pushed_as_one() {
    let mut mesh = grid(2);
    let top = facing(&mesh, Vec3::Z);
    assert_eq!(top.len(), 4);
    mesh.extrude(&top, Push::Out(64.0)).unwrap();
    sound(&mesh, WHOLE * 2.0);
    // Round a corner, they part evenly: each ends up the full way out.
    let mut mesh = cube();
    let both = [facing(&mesh, Vec3::Z)[0], facing(&mesh, Vec3::X)[0]];
    mesh.extrude(&both, Push::Out(16.0)).unwrap();
    let size = mesh.bounds().size();
    assert!(
        (size - Vec3::new(80.0, 64.0, 80.0)).length() < 0.01,
        "{size}"
    );
    assert!(mesh.is_closed());
}

#[test]
fn a_sheet_pushed_either_way_is_a_slab() {
    for distance in [16.0, -16.0] {
        let mut sheet = cube();
        let others: Vec<usize> = (0..6)
            .filter(|f| !facing(&sheet, Vec3::Z).contains(f))
            .collect();
        sheet.delete_faces(&others).unwrap();
        assert_eq!((sheet.faces.len(), sheet.vertices.len()), (1, 4));
        sheet.extrude(&[0], Push::Out(distance)).unwrap();
        sound(&sheet, 64.0 * 64.0 * 16.0);
    }
}

#[test]
fn an_open_edge_grows_a_face_and_a_covered_one_does_not() {
    let mut mesh = cube();
    let edge = edge_at(&mesh, Vec3::new(64.0, 0.0, 64.0), Vec3::splat(64.0));
    assert_eq!(
        mesh.extrude_edges(&[edge], Push::By(Vec3::X * 32.0)),
        Err(EditError::Covered)
    );
    mesh.delete_faces(&facing(&mesh, Vec3::X)).unwrap();
    let edge = edge_at(&mesh, Vec3::new(64.0, 0.0, 64.0), Vec3::splat(64.0));
    let picked = mesh
        .extrude_edges(&[edge], Push::By(Vec3::X * 32.0))
        .unwrap();
    assert_eq!(mesh.faces.len(), 6);
    let new = mesh.faces.len() - 1;
    assert!(
        mesh.face_normal(new).z > 0.99,
        "it looks as its neighbour does"
    );
    let (a, b) = mesh.edge_points(picked.edges[0]).unwrap();
    assert_eq!((a.x, b.x), (96.0, 96.0));
}

#[test]
fn edges_pushed_out_carry_on_the_way_their_face_was_going() {
    // A floor, grown 16 units all round: the corners are mitred, so it is a
    // bigger square and not a cross.
    let mut mesh = cube();
    let sides: Vec<usize> = (0..6).filter(|&f| mesh.face_normal(f).z < 0.99).collect();
    mesh.delete_faces(&sides).unwrap();
    let rim = mesh.edges();
    mesh.extrude_edges(&rim, Push::Out(16.0)).unwrap();
    assert_eq!(mesh.faces.len(), 5);
    let bounds = mesh.bounds();
    assert_eq!(bounds.min, Vec3::new(-16.0, -16.0, 64.0));
    assert_eq!(bounds.max, Vec3::new(80.0, 80.0, 64.0));
    let up = (0..5).all(|f| mesh.face_normal(f).z > 0.99);
    assert!(up, "and it all looks the same way");
}

#[test]
fn corners_shade_with_the_faces_that_turn_little_from_them() {
    let mesh = cube();
    let faces: Vec<Vec<Vec3>> = mesh.faces.iter().map(|f| mesh.face_points(f)).collect();
    let pieces: Vec<(&[Vec3], Vec3)> = faces
        .iter()
        .enumerate()
        .map(|(f, points)| (points.as_slice(), mesh.face_normal(f)))
        .collect();
    for degrees in [0.0, 60.0] {
        let normals = super::corner_normals(&pieces, degrees);
        for (normals, (_, own)) in normals.iter().zip(&pieces) {
            assert!(normals.iter().all(|n| n == own), "a right angle is sharp");
        }
    }
    // Smoothed past its right angles, a box's corners look out along the
    // diagonal.
    let normals = super::corner_normals(&pieces, 90.0);
    for (normals, (points, _)) in normals.iter().zip(&pieces) {
        for (normal, p) in normals.iter().zip(*points) {
            let out = (*p - Vec3::splat(32.0)).normalize();
            assert!(normal.distance(out) < 1e-4, "{normal} at {p}");
        }
    }
}

#[test]
fn a_face_is_inset_and_one_with_no_room_is_not() {
    let mut mesh = cube();
    let top = facing(&mesh, Vec3::Z);
    mesh.inset(&top, 8.0).unwrap();
    sound(&mesh, WHOLE);
    assert_eq!(mesh.faces.len(), 10);
    let inner = mesh.face_points(&mesh.faces[top[0]]);
    let size = Aabb::from_points(&inner).size();
    assert!((size - Vec3::new(48.0, 48.0, 0.0)).length() < 0.01);
    assert_eq!(mesh.inset(&top, 24.0), Err(EditError::TooFar));
}

#[test]
fn a_bevelled_edge_loses_a_prism() {
    let mut mesh = cube();
    let edge = edge_at(&mesh, Vec3::new(64.0, 0.0, 64.0), Vec3::splat(64.0));
    mesh.bevel(&[edge], 16.0, 1).unwrap();
    sound(&mesh, WHOLE - 16.0 * 16.0 * 0.5 * 64.0);
    assert!(mesh.is_convex());
    assert_eq!(mesh.faces.len(), 7);
    assert_eq!(mesh.smoothing(), 0.0);

    let mut round = cube();
    let edge = edge_at(&round, Vec3::new(64.0, 0.0, 64.0), Vec3::splat(64.0));
    round.bevel(&[edge], 16.0, 16).unwrap();
    let quarter = 16.0 * 16.0 * (1.0 - std::f32::consts::PI / 4.0);
    sound(&round, WHOLE - quarter * 64.0);
    assert!(round.is_convex(), "a rounded edge has no dents");
    assert!(round.smoothing() > 0.0);
}

#[test]
fn every_edge_of_a_box_can_be_bevelled_at_once() {
    for segments in [1, 2, 3, 6] {
        let mut mesh = cube();
        let edges = mesh.edges();
        mesh.bevel(&edges, 8.0, segments).unwrap();
        assert!(mesh.is_closed(), "{segments}");
        assert_eq!(mesh.validate(), Ok(()));
        assert_eq!(mesh.bounds().size(), Vec3::splat(64.0));
        // Less than a box and more than the same with its edges flat.
        assert!(mesh.volume() < WHOLE && mesh.volume() > WHOLE * 0.9);
        assert!((0..mesh.faces.len()).all(|f| {
            mesh.face_normal(f)
                .dot(mesh.face_centre(f) - Vec3::splat(32.0))
                > 0.0
        }));
    }
}

#[test]
fn a_rim_and_a_loop_can_be_bevelled() {
    for segments in [1, 4] {
        // The edges round the top of a pillar.
        let mut pillar = shapes::build(
            Shape::Cylinder,
            Aabb::new(Vec3::ZERO, Vec3::splat(64.0)),
            2,
            &Options::default(),
            "x",
        )
        .unwrap();
        let before = pillar.volume();
        let rim: Vec<Edge> = pillar.faces[facing(&pillar, Vec3::Z)[0]].edges().collect();
        pillar.bevel(&rim, 8.0, segments).unwrap();
        assert!(pillar.is_closed() && pillar.validate().is_ok());
        assert!(pillar.volume() < before && pillar.volume() > before * 0.85);

        // And a loop round a box, where nothing turns.
        let mut mesh = grid(2);
        let ring: Vec<Edge> = mesh
            .edges()
            .into_iter()
            .filter(|&e| {
                let (a, b) = mesh.edge_points(e).unwrap();
                a.x == 32.0 && b.x == 32.0
            })
            .collect();
        assert_eq!(ring.len(), 6);
        mesh.bevel(&ring, 8.0, segments).unwrap();
        sound(&mesh, WHOLE);
    }
}

#[test]
fn a_bevel_with_no_room_is_refused() {
    let mut mesh = cube();
    let before = mesh.clone();
    let edges = mesh.edges();
    assert_eq!(mesh.bevel(&edges, 40.0, 1), Err(EditError::TooFar));
    assert_eq!(mesh, before);
    mesh.delete_faces(&[0]).unwrap();
    let edges = mesh.edges();
    assert_eq!(mesh.bevel(&edges, 4.0, 1), Err(EditError::Open));
}

#[test]
fn a_loop_goes_all_the_way_round() {
    let mut mesh = cube();
    let edge = edge_at(&mesh, Vec3::new(0.0, 0.0, 64.0), Vec3::new(64.0, 0.0, 64.0));
    let picked = mesh.loop_cut(edge, 1, 0.25).unwrap();
    assert_eq!(picked.edges.len(), 4);
    assert_eq!(mesh.faces.len(), 10);
    sound(&mesh, WHOLE);
    let xs: Vec<f32> = picked
        .edges
        .iter()
        .map(|&e| mesh.edge_points(e).unwrap().0.x)
        .collect();
    assert!(xs.iter().all(|x| *x == xs[0]), "straight round: {xs:?}");
    assert!(xs[0] == 16.0 || xs[0] == 48.0);

    let mut mesh = cube();
    let edge = edge_at(&mesh, Vec3::new(0.0, 0.0, 64.0), Vec3::new(64.0, 0.0, 64.0));
    mesh.loop_cut(edge, 3, 0.5).unwrap();
    assert_eq!(mesh.faces.len(), 2 + 4 * 4);
    sound(&mesh, WHOLE);
}

#[test]
fn a_loop_stops_at_a_face_with_no_other_side() {
    // Up the side of a pillar: round it, never onto its ends.
    let mut pillar = shapes::build(
        Shape::Cylinder,
        Aabb::new(Vec3::ZERO, Vec3::splat(64.0)),
        2,
        &Options::default(),
        "x",
    )
    .unwrap();
    let volume = pillar.volume();
    let upright = pillar
        .edges()
        .into_iter()
        .find(|&e| {
            let (a, b) = pillar.edge_points(e).unwrap();
            a.x == b.x && a.y == b.y
        })
        .unwrap();
    pillar.loop_cut(upright, 1, 0.5).unwrap();
    assert_eq!(pillar.faces.len(), 16 * 2 + 2);
    sound(&pillar, volume);
    // Along the rim: one strip up the side, stopping at the two ends, which
    // get the new corner.
    let rim = pillar.faces[facing(&pillar, Vec3::Z)[0]]
        .edges()
        .next()
        .unwrap();
    pillar.loop_cut(rim, 1, 0.5).unwrap();
    sound(&pillar, volume);
    assert_eq!(pillar.faces[facing(&pillar, Vec3::Z)[0]].indices.len(), 17);
}

#[test]
fn edges_faces_and_corners_split() {
    let mut mesh = cube();
    let top = facing(&mesh, Vec3::Z)[0];
    // Opposite corners of the top: two triangles.
    let corners = mesh.faces[top].indices.clone();
    let picked = mesh.connect(&[corners[0], corners[2]]).unwrap();
    assert_eq!(picked.edges.len(), 1);
    assert_eq!(facing(&mesh, Vec3::Z).len(), 2);
    sound(&mesh, WHOLE);
    // Neighbouring corners have their edge already.
    assert_eq!(
        cube().connect(&[corners[0], corners[1]]),
        Err(EditError::Nothing)
    );

    let mut mesh = cube();
    let sides: Vec<Edge> = {
        let mut edges: Vec<Edge> = mesh.faces[top].edges().collect();
        edges.truncate(3);
        edges
    };
    let picked = mesh.split_edges(&sides).unwrap();
    assert_eq!(picked.vertices.len(), 3);
    assert_eq!(
        facing(&mesh, Vec3::Z).len(),
        4,
        "three cut off and the middle"
    );
    sound(&mesh, WHOLE);

    let mut mesh = cube();
    let picked = mesh.split_faces(&[top]).unwrap();
    assert_eq!(picked.faces.len(), 4);
    sound(&mesh, WHOLE);
}

#[test]
fn a_bridge_makes_a_hole_through_a_wall() {
    let mut mesh = cube();
    let ends = [facing(&mesh, Vec3::X)[0], facing(&mesh, -Vec3::X)[0]];
    mesh.inset(&ends, 16.0).unwrap();
    mesh.bridge_faces(ends[0], ends[1]).unwrap();
    sound(&mesh, WHOLE - 32.0 * 32.0 * 64.0);
    let wrong = mesh.clone().bridge_faces(0, 0);
    assert_eq!(wrong, Err(EditError::NoBridge));
}

#[test]
fn a_bridge_between_open_edges_closes_the_gap() {
    let mut mesh = cube();
    let top = facing(&mesh, Vec3::Z);
    mesh.delete_faces(&top).unwrap();
    assert!(!mesh.is_closed());
    let at = |x: f32, y: f32| Vec3::new(x, y, 64.0);
    let one = edge_at(&mesh, at(0.0, 0.0), at(0.0, 64.0));
    let other = edge_at(&mesh, at(64.0, 0.0), at(64.0, 64.0));
    mesh.bridge_edges(one, other).unwrap();
    sound(&mesh, WHOLE);
}

#[test]
fn flat_faces_merge_and_bent_ones_do_not() {
    let mut mesh = grid(3);
    sound(&mesh, WHOLE);
    let top = facing(&mesh, Vec3::Z);
    assert_eq!(top.len(), 9);
    mesh.merge_faces(&top).unwrap();
    assert_eq!(facing(&mesh, Vec3::Z).len(), 1);
    sound(&mesh, WHOLE);
    let pair = [facing(&mesh, Vec3::Z)[0], facing(&mesh, Vec3::X)[0]];
    assert_eq!(mesh.merge_faces(&pair), Err(EditError::Bent));
    let mut apart = grid(3);
    let top = facing(&apart, Vec3::Z);
    let far: Vec<usize> = top
        .iter()
        .copied()
        .filter(|&f| {
            let c = apart.face_centre(f);
            (c.x < 20.0 && c.y < 20.0) || (c.x > 44.0 && c.y > 44.0)
        })
        .collect();
    assert_eq!(apart.merge_faces(&far), Err(EditError::Apart));
}

#[test]
fn an_edge_taken_out_joins_the_faces_beside_it() {
    let mut mesh = grid(2);
    let seams: Vec<Edge> = mesh
        .edges()
        .into_iter()
        .filter(|&e| {
            let (a, b) = mesh.edge_points(e).unwrap();
            a.y == 32.0 && b.y == 32.0
        })
        .collect();
    let faces = mesh.faces.len();
    mesh.delete_edges(&seams).unwrap();
    assert_eq!(mesh.faces.len(), faces - seams.len());
    sound(&mesh, WHOLE);
}

#[test]
fn corners_merge_to_their_middle() {
    let mut mesh = cube();
    let top = mesh.faces[facing(&mesh, Vec3::Z)[0]].indices.clone();
    mesh.merge_vertices(&top).unwrap();
    // A box whose top is one point is a pyramid.
    sound(&mesh, WHOLE / 3.0);
    assert_eq!(mesh.faces.len(), 5);
}

#[test]
fn two_halves_join_back_into_the_box_they_were() {
    let mesh = cube();
    let plane = Plane::new(Vec3::X, 24.0);
    let (behind, front) = mesh.clip(&plane);
    let (behind, front) = (behind.unwrap(), front.unwrap());
    sound(&behind, WHOLE * 24.0 / 64.0);
    sound(&front, WHOLE * 40.0 / 64.0);
    assert!(behind.is_convex() && front.is_convex());
    let whole = Mesh::join(&[&behind, &front]).unwrap();
    sound(&whole, WHOLE);
    assert_eq!((whole.faces.len(), whole.vertices.len()), (6, 8));
}

#[test]
fn a_cut_end_wears_the_wall_and_a_miss_cuts_nothing() {
    let mut mesh = cube();
    for face in facing(&mesh, Vec3::X) {
        mesh.faces[face].material = "dev/orange".into();
    }
    let slanted = Plane::from_point_normal(Vec3::splat(32.0), Vec3::new(2.0, 1.0, 0.0).normalize());
    let (behind, front) = mesh.clip(&slanted);
    let (behind, front) = (behind.unwrap(), front.unwrap());
    sound(&behind, WHOLE * 0.5);
    sound(&front, WHOLE * 0.5);
    let cap = behind.face_facing(slanted.normal).unwrap();
    assert_eq!(behind.faces[cap].material, "dev/orange");
    assert_eq!(
        mesh.clip(&Plane::new(Vec3::X, 64.0)),
        (Some(mesh.clone()), None)
    );
    assert_eq!(
        mesh.clip(&Plane::new(Vec3::X, -8.0)),
        (None, Some(mesh.clone()))
    );
}

#[test]
fn shapes_with_holes_and_dents_cut_cleanly() {
    let bounds = Aabb::new(Vec3::ZERO, Vec3::new(128.0, 128.0, 64.0));
    for shape in Shape::ALL {
        for axis in 0..3 {
            let mesh = shapes::build(shape, bounds, axis, &Options::default(), "x").unwrap();
            let whole = mesh.volume();
            for normal in [
                Vec3::X,
                Vec3::Y,
                Vec3::Z,
                Vec3::new(1.0, 2.0, 3.0).normalize(),
                Vec3::new(-1.0, 0.3, 0.7).normalize(),
            ] {
                for off in [0.0, 5.3, -17.0] {
                    let plane = Plane::from_point_normal(bounds.center() + normal * off, normal);
                    let (behind, front) = mesh.clip(&plane);
                    let what = format!("{shape:?} along {axis}, {normal} + {off}");
                    let mut total = 0.0;
                    for half in [behind, front].into_iter().flatten() {
                        assert!(half.is_closed(), "{what}");
                        assert_eq!(half.validate(), Ok(()), "{what}");
                        total += half.volume();
                    }
                    assert!(
                        (total - whole).abs() < whole * 2e-3,
                        "{what}: {total} of {whole}"
                    );
                }
            }
        }
    }
}

#[test]
fn carving_takes_out_what_it_covers() {
    let mesh = cube();
    let carver = Mesh::cube(Aabb::new(Vec3::splat(32.0), Vec3::splat(96.0)), "x");
    let pieces = mesh.subtract(&carver).unwrap();
    let left: f32 = pieces.iter().map(Mesh::volume).sum();
    assert!((left - WHOLE * 7.0 / 8.0).abs() < 1.0, "{left}");
    assert!(pieces.iter().all(|p| p.is_closed() && p.is_convex()));
    assert!(mesh.reaches_into(&carver));
    // Side by side is not inside.
    let beside = Mesh::cube(Aabb::new(Vec3::X * 64.0, Vec3::new(128.0, 64.0, 64.0)), "x");
    assert!(!mesh.reaches_into(&beside));
    assert_eq!(mesh.subtract(&beside).unwrap(), vec![mesh.clone()]);
    let dented = shapes::build(Shape::Pipe, mesh.bounds(), 2, &Options::default(), "x").unwrap();
    assert_eq!(mesh.subtract(&dented), Err(EditError::NotConvex));
}

#[test]
fn a_hollowed_box_is_six_walls() {
    let walls = cube().hollow(8.0).unwrap();
    assert_eq!(walls.len(), 6);
    let total: f32 = walls.iter().map(Mesh::volume).sum();
    assert!(
        (total - (WHOLE - 48.0 * 48.0 * 48.0)).abs() < 1.0,
        "{total}"
    );
    assert!(walls.iter().all(Mesh::is_closed));
    let pipe = shapes::build(Shape::Pipe, cube().bounds(), 2, &Options::default(), "x").unwrap();
    assert_eq!(pipe.hollow(8.0), Err(EditError::NotConvex));
}

#[test]
fn flipping_every_face_makes_a_room_of_a_box() {
    let mut mesh = cube();
    let all: Vec<usize> = (0..6).collect();
    mesh.flip_faces(&all).unwrap();
    sound(&mesh, -WHOLE);
}

#[test]
fn taking_a_corner_out_takes_its_faces() {
    let mut mesh = cube();
    mesh.delete_vertices(&[0]).unwrap();
    assert_eq!((mesh.faces.len(), mesh.vertices.len()), (3, 7));
    assert_eq!(
        cube().delete_faces(&[0, 1, 2, 3, 4, 5]),
        Err(EditError::Flat)
    );
}
