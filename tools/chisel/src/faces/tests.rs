// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;
use kerosene_map::Mesh;
use kerosene_math::Aabb;

/// The face of a mesh that looks a given way: its id, its plane and its
/// corners.
fn face_of(mesh: &Mesh, normal: Vec3) -> (u32, Plane, Vec<Vec3>) {
    let at = (0..mesh.faces.len())
        .find(|&f| mesh.face_normal(f).dot(normal) > 0.9)
        .expect("there is a face that way");
    let plane = mesh.face_plane(at);
    let face = &mesh.faces[at];
    (face.id, plane, mesh.face_points(face))
}

/// A 64-unit cube, and its face that looks a given way.
fn cube_face(normal: Vec3) -> (Mesh, u32, Plane, Vec<Vec3>) {
    let mesh = Mesh::cube(Aabb::new(Vec3::ZERO, Vec3::splat(64.0)), "dev/grid");
    let (id, plane, points) = face_of(&mesh, normal);
    (mesh, id, plane, points)
}

fn face_mut(mesh: &mut Mesh, id: u32) -> &mut MeshFace {
    let at = mesh.face_index(id).expect("the face exists");
    &mut mesh.faces[at]
}

// ---- scale ---------------------------------------------------------------

#[test]
fn scaling_up_stretches_the_texture() {
    let (mut mesh, id, _, points) = cube_face(Vec3::Z);
    let before = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    scale_by(face_mut(&mut mesh, id), 2.0, 2.0);
    let after = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();

    let span = |b: ((f32, f32), (f32, f32))| (b.1.0 - b.0.0, b.1.1 - b.0.1);
    let (bu, bv) = span(before);
    let (au, av) = span(after);
    assert!((au - bu / 2.0).abs() < 1e-3, "{au} vs {bu}");
    assert!((av - bv / 2.0).abs() < 1e-3, "{av} vs {bv}");
}

#[test]
fn a_zero_scale_is_refused_rather_than_poisoning_the_compile() {
    // Dividing by it produces infinite texture coordinates, which reach the
    // lightmap packer several stages later as a much stranger bug.
    let (mut mesh, id, _, _) = cube_face(Vec3::Z);
    set_scale(face_mut(&mut mesh, id), 0.0, f32::NAN);
    let face = face_mut(&mut mesh, id);
    assert!(face.uaxis.scale.abs() > 1e-4, "{}", face.uaxis.scale);
    assert!(face.vaxis.scale.is_finite() && face.vaxis.scale.abs() > 1e-4);
}

#[test]
fn a_scale_is_clamped_to_something_a_map_can_hold() {
    let (mut mesh, id, _, _) = cube_face(Vec3::Z);
    set_scale(face_mut(&mut mesh, id), 1e9, -1e9);
    let face = face_mut(&mut mesh, id);
    assert!(face.uaxis.scale <= 1024.0);
    assert!(face.vaxis.scale >= -1024.0);
}

// ---- shift ---------------------------------------------------------------

#[test]
fn shifting_moves_the_texture_by_exactly_that_many_texels() {
    let (mut mesh, id, _, points) = cube_face(Vec3::Z);
    let before = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    shift_by(face_mut(&mut mesh, id), 16.0, -8.0);
    let after = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    assert!((after.0.0 - before.0.0 - 16.0).abs() < 1e-3);
    assert!((after.0.1 - before.0.1 + 8.0).abs() < 1e-3);
}

#[test]
fn a_shift_that_is_not_a_number_is_ignored() {
    let (mut mesh, id, _, _) = cube_face(Vec3::Z);
    set_shift(face_mut(&mut mesh, id), f32::NAN, f32::INFINITY);
    let face = face_mut(&mut mesh, id);
    assert_eq!((face.uaxis.offset, face.vaxis.offset), (0.0, 0.0));
}

// ---- rotate --------------------------------------------------------------

#[test]
fn rotating_turns_the_axes_within_the_face() {
    let (mut mesh, id, plane, points) = cube_face(Vec3::Z);
    let before = face_mut(&mut mesh, id).uaxis.axis;
    rotate_by(face_mut(&mut mesh, id), &plane, &points, 90.0);
    let after = face_mut(&mut mesh, id).uaxis.axis;

    assert!(
        before.dot(after).abs() < 1e-3,
        "not a quarter turn: {before:?} to {after:?}"
    );
    // Still in the face's plane: a texture axis with a normal component
    // projects the texture through the surface.
    assert!(
        after.dot(plane.normal).abs() < 1e-4,
        "the axis left the plane"
    );
}

#[test]
fn rotation_pivots_about_the_face_not_the_world_origin() {
    // A face a long way from the origin would otherwise fling its texture
    // somewhere unreachable the moment it was rotated.
    let mut mesh = Mesh::cube(
        Aabb::new(
            Vec3::new(4000.0, 4000.0, 0.0),
            Vec3::new(4064.0, 4064.0, 64.0),
        ),
        "dev/grid",
    );
    let (id, plane, points) = face_of(&mesh, Vec3::Z);

    let centre = points.iter().sum::<Vec3>() / points.len() as f32;
    let before = {
        let s = face_mut(&mut mesh, id);
        (
            centre.dot(s.uaxis.axis) / s.uaxis.safe_scale() + s.uaxis.offset,
            centre.dot(s.vaxis.axis) / s.vaxis.safe_scale() + s.vaxis.offset,
        )
    };
    rotate_by(face_mut(&mut mesh, id), &plane, &points, 37.0);
    let after = {
        let s = face_mut(&mut mesh, id);
        (
            centre.dot(s.uaxis.axis) / s.uaxis.safe_scale() + s.uaxis.offset,
            centre.dot(s.vaxis.axis) / s.vaxis.safe_scale() + s.vaxis.offset,
        )
    };
    assert!(
        (after.0 - before.0).abs() < 1e-2,
        "u moved: {before:?} to {after:?}"
    );
    assert!(
        (after.1 - before.1).abs() < 1e-2,
        "v moved: {before:?} to {after:?}"
    );
}

#[test]
fn four_quarter_turns_come_back_to_where_it_started() {
    let (mut mesh, id, plane, points) = cube_face(Vec3::X);
    let before = face_mut(&mut mesh, id).uaxis.axis;
    for _ in 0..4 {
        rotate_by(face_mut(&mut mesh, id), &plane, &points, 90.0);
    }
    let after = face_mut(&mut mesh, id).uaxis.axis;
    assert!((after - before).length() < 1e-3, "{before:?} to {after:?}");
}

// ---- alignment -----------------------------------------------------------

#[test]
fn aligning_to_the_world_restores_the_default_projection() {
    let (mut mesh, id, plane, points) = cube_face(Vec3::X);
    rotate_by(face_mut(&mut mesh, id), &plane, &points, 33.0);
    shift_by(face_mut(&mut mesh, id), 40.0, 12.0);
    align_to_world(face_mut(&mut mesh, id), &plane);

    let (expected_u, expected_v) = kerosene_map::texture::default_axes_for_plane(&plane, 0.25);
    let face = face_mut(&mut mesh, id);
    assert!((face.uaxis.axis - expected_u.axis).length() < 1e-4);
    assert!((face.vaxis.axis - expected_v.axis).length() < 1e-4);
    assert_eq!((face.uaxis.offset, face.vaxis.offset), (0.0, 0.0));
}

#[test]
fn aligning_to_the_world_keeps_the_scale_someone_chose() {
    let (mut mesh, id, plane, _) = cube_face(Vec3::X);
    set_scale(face_mut(&mut mesh, id), 0.5, 0.5);
    align_to_world(face_mut(&mut mesh, id), &plane);
    assert_eq!(face_mut(&mut mesh, id).uaxis.scale, 0.5);
}

#[test]
fn aligning_to_the_face_puts_both_axes_in_its_plane() {
    // On a slope the world projection foreshortens the texture; this is the
    // other option, and it has to actually lie in the surface.
    let plane = Plane::new(Vec3::new(0.6, 0.0, 0.8).normalize(), 0.0);
    let mut mesh = Mesh::cube(Aabb::new(Vec3::ZERO, Vec3::splat(64.0)), "dev/grid");
    let id = mesh.faces[0].id;
    align_to_face(face_mut(&mut mesh, id), &plane);

    let face = face_mut(&mut mesh, id);
    assert!(
        face.uaxis.axis.dot(plane.normal).abs() < 1e-4,
        "u left the plane"
    );
    assert!(
        face.vaxis.axis.dot(plane.normal).abs() < 1e-4,
        "v left the plane"
    );
    assert!(
        face.uaxis.axis.dot(face.vaxis.axis).abs() < 1e-4,
        "the axes are not square"
    );
    assert!((face.uaxis.axis.length() - 1.0).abs() < 1e-4);
}

#[test]
fn aligning_to_the_face_works_for_every_facing_including_straight_up() {
    // The helper vector has to be chosen so the cross product never vanishes.
    for normal in [
        Vec3::Z,
        -Vec3::Z,
        Vec3::X,
        -Vec3::Y,
        Vec3::new(1.0, 1.0, 1.0).normalize(),
    ] {
        let plane = Plane::new(normal, 0.0);
        let mut mesh = Mesh::cube(Aabb::new(Vec3::ZERO, Vec3::splat(64.0)), "dev/grid");
        let id = mesh.faces[0].id;
        align_to_face(face_mut(&mut mesh, id), &plane);
        let face = face_mut(&mut mesh, id);
        assert!(
            (face.uaxis.axis.length() - 1.0).abs() < 1e-3,
            "degenerate axes facing {normal:?}"
        );
    }
}

// ---- justify -------------------------------------------------------------

#[test]
fn fitting_makes_the_texture_span_the_face_exactly_once() {
    let (mut mesh, id, _, points) = cube_face(Vec3::Z);
    justify(face_mut(&mut mesh, id), &points, Justify::Fit, (256, 256));

    let (min, max) = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    assert!(
        min.0.abs() < 1e-2 && min.1.abs() < 1e-2,
        "not at the corner: {min:?}"
    );
    assert!(
        (max.0 - 256.0).abs() < 1e-1,
        "u spans {} texels",
        max.0 - min.0
    );
    assert!(
        (max.1 - 256.0).abs() < 1e-1,
        "v spans {} texels",
        max.1 - min.1
    );
}

#[test]
fn justifying_left_puts_the_texture_at_the_faces_edge() {
    let (mut mesh, id, _, points) = cube_face(Vec3::Z);
    shift_by(face_mut(&mut mesh, id), 137.0, 0.0);
    justify(face_mut(&mut mesh, id), &points, Justify::Left, (256, 256));
    let (min, _) = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    assert!(min.0.abs() < 1e-2, "{min:?}");
}

#[test]
fn justifying_right_puts_its_far_edge_on_the_textures() {
    let (mut mesh, id, _, points) = cube_face(Vec3::Z);
    justify(face_mut(&mut mesh, id), &points, Justify::Right, (256, 256));
    let (_, max) = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    assert!((max.0 - 256.0).abs() < 1e-2, "{max:?}");
}

#[test]
fn justifying_to_the_centre_leaves_equal_margins() {
    let (mut mesh, id, _, points) = cube_face(Vec3::Z);
    justify(
        face_mut(&mut mesh, id),
        &points,
        Justify::Centre,
        (256, 256),
    );
    let (min, max) = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    let left = min.0;
    let right = 256.0 - max.0;
    assert!((left - right).abs() < 1e-2, "left {left}, right {right}");
}

#[test]
fn justifying_only_touches_the_axis_it_is_about() {
    // Pushing a texture to the left edge should not move it vertically.
    let (mut mesh, id, _, points) = cube_face(Vec3::Z);
    shift_by(face_mut(&mut mesh, id), 0.0, 21.0);
    let before = face_mut(&mut mesh, id).vaxis.offset;
    justify(face_mut(&mut mesh, id), &points, Justify::Left, (256, 256));
    assert_eq!(face_mut(&mut mesh, id).vaxis.offset, before);
}

#[test]
fn fitting_a_face_that_is_not_square_still_fits_both_ways() {
    let mut mesh = Mesh::cube(
        Aabb::new(Vec3::ZERO, Vec3::new(256.0, 32.0, 64.0)),
        "dev/grid",
    );
    let (id, _, points) = face_of(&mesh, Vec3::Z);
    justify(face_mut(&mut mesh, id), &points, Justify::Fit, (256, 256));

    let (min, max) = texel_bounds(face_mut(&mut mesh, id), &points).unwrap();
    assert!(
        (max.0 - min.0 - 256.0).abs() < 1e-1,
        "u span {}",
        max.0 - min.0
    );
    assert!(
        (max.1 - min.1 - 256.0).abs() < 1e-1,
        "v span {}",
        max.1 - min.1
    );
}

#[test]
fn a_face_with_no_corners_covers_no_texels() {
    let (mut mesh, id, _, _) = cube_face(Vec3::Z);
    assert!(texel_bounds(face_mut(&mut mesh, id), &[]).is_none());
}
