// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;

fn bounds() -> Aabb {
    Aabb::new(Vec3::new(-64.0, 32.0, 16.0), Vec3::new(64.0, 224.0, 112.0))
}

fn every() -> impl Iterator<Item = (Shape, usize, Options)> {
    Shape::ALL.into_iter().flat_map(|shape| {
        (0..3).flat_map(move |axis| {
            [3, 4, 7, 16, 33].into_iter().flat_map(move |sides| {
                [25.0, 90.0, 180.0, 270.0, 360.0]
                    .into_iter()
                    .map(move |arc| {
                        let options = Options {
                            sides,
                            rings: sides.min(9),
                            arc,
                            ..Options::default()
                        };
                        (shape, axis, options)
                    })
            })
        })
    })
}

#[test]
fn every_shape_is_sound_closed_and_the_right_way_out() {
    for (shape, axis, options) in every() {
        let what = format!("{shape:?} along {axis} with {options:?}");
        let mesh = build(shape, bounds(), axis, &options, "dev/wall").expect(&what);
        assert_eq!(mesh.validate(), Ok(()), "{what}");
        assert!(mesh.is_closed(), "{what}");
        assert!(mesh.volume() > 0.0, "{what}: {}", mesh.volume());
        assert!(mesh.faces.iter().all(|f| f.material == "dev/wall"));
    }
}

#[test]
fn every_shape_fills_the_box_it_was_given() {
    for (shape, axis, options) in every() {
        let mesh = build(shape, bounds(), axis, &options, "dev/wall").unwrap();
        let (want, got) = (bounds(), mesh.bounds());
        let off = (want.min - got.min).abs().max((want.max - got.max).abs());
        // A ball's corners, and an arch's top, only come near the box when
        // there is no corner right at the end of them.
        let near = match shape {
            Shape::Arch | Shape::Sphere | Shape::Torus => bounds().size() * 0.3,
            _ => Vec3::splat(0.01),
        };
        assert!(
            off.cmple(near).all(),
            "{shape:?} along {axis} with {options:?}: {got:?}"
        );
        assert!(got.min.cmpge(want.min - 0.01).all() && got.max.cmple(want.max + 0.01).all());
    }
}

#[test]
fn the_shapes_without_dents_collide_as_what_they_are() {
    for shape in [
        Shape::Box,
        Shape::Wedge,
        Shape::Cylinder,
        Shape::Cone,
        Shape::Sphere,
    ] {
        let mesh = build(shape, bounds(), 2, &Options::default(), "dev/wall").unwrap();
        assert!(mesh.is_convex(), "{shape:?}");
    }
    for shape in [Shape::Pipe, Shape::Arch, Shape::CurvedRamp, Shape::Stairs] {
        let mesh = build(shape, bounds(), 2, &Options::default(), "dev/wall").unwrap();
        assert!(!mesh.is_convex(), "{shape:?}");
    }
}

#[test]
fn volumes_are_what_geometry_says() {
    let size = bounds().size();
    let whole = size.x * size.y * size.z;
    let fine = Options {
        sides: 64,
        rings: 64,
        arc: 90.0,
        wall: 16.0,
        smooth: true,
    };
    let share = |shape| build(shape, bounds(), 2, &fine, "x").unwrap().volume() / whole;
    let pi = std::f32::consts::PI;
    for (shape, want) in [
        (Shape::Box, 1.0),
        (Shape::Wedge, 0.5),
        (Shape::Cylinder, pi / 4.0),
        (Shape::Cone, pi / 12.0),
        (Shape::Sphere, pi / 6.0),
        // What is under a quarter of a circle that curves up from the floor.
        (Shape::CurvedRamp, 1.0 - pi / 4.0),
        (Shape::Stairs, 0.5 + 0.5 / 64.0),
    ] {
        let got = share(shape);
        assert!((got - want).abs() < 0.01, "{shape:?}: {got} for {want}");
    }
}

#[test]
fn a_cylinders_texture_goes_round_it_without_a_break() {
    let mesh = build(Shape::Cylinder, bounds(), 2, &Options::default(), "x").unwrap();
    let sides: Vec<&MeshFace> = mesh.faces.iter().filter(|f| f.indices.len() == 4).collect();
    assert_eq!(sides.len(), 16);
    let mut breaks = 0;
    for (i, a) in sides.iter().enumerate() {
        let b = sides[(i + 1) % sides.len()];
        for v in a.indices.iter().filter(|v| b.indices.contains(v)) {
            let p = mesh.vertices[*v as usize];
            assert!((a.vaxis.project(p) - b.vaxis.project(p)).abs() < 0.1);
            if (a.uaxis.project(p) - b.uaxis.project(p)).abs() > 0.1 {
                breaks += 1;
            }
        }
    }
    assert_eq!(breaks, 2, "only where it meets itself, top and bottom");
}

#[test]
fn a_walls_texture_lines_up_with_a_box_beside_it() {
    // Up and down, a curve's texture lies as it does on everything else.
    let pillar = build(Shape::Cylinder, bounds(), 2, &Options::default(), "x").unwrap();
    let wall = Mesh::cube(bounds(), "x");
    let side = |m: &Mesh| {
        let f = m.faces.iter().position(|f| {
            let normal = crate::polygon_normal(&m.face_points(f));
            normal.z.abs() < 0.1
        });
        m.faces[f.unwrap()].vaxis
    };
    let p = Vec3::new(0.0, 0.0, 48.0);
    assert!((side(&pillar).project(p) - side(&wall).project(p)).abs() < 0.01);
}

#[test]
fn only_curves_are_smoothed_and_only_when_asked() {
    let mesh = |shape, smooth| {
        let options = Options {
            smooth,
            ..Options::default()
        };
        build(shape, bounds(), 2, &options, "x").unwrap()
    };
    assert!(mesh(Shape::Cylinder, true).smoothing() > 360.0 / 16.0);
    assert!(mesh(Shape::Cylinder, true).smoothing() < 90.0);
    assert_eq!(mesh(Shape::Cylinder, false).smoothing(), 0.0);
    assert_eq!(mesh(Shape::Stairs, true).smoothing(), 0.0);
}

#[test]
fn a_box_with_no_room_in_it_makes_nothing() {
    let flat = Aabb::new(Vec3::ZERO, Vec3::new(64.0, 64.0, 0.0));
    for shape in Shape::ALL {
        assert!(build(shape, flat, 2, &Options::default(), "x").is_none());
    }
}
