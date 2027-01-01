// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;
use crate::camera::Camera;
use kerosene_math::{Aabb, Angles};
use kerosene_world::cells::{BLOCK, CLEAR};
use kerosene_world::{Cells, LightPage, Material, Model, VisBuilder};

fn chunk(model: u32, section: u32, at: Aabb) -> Chunk {
    Chunk {
        mins: at.min.to_array(),
        maxs: at.max.to_array(),
        page: NO_PAGE,
        model,
        section,
        index_count: 3,
        ..Default::default()
    }
}

fn block(x: f32, y: f32) -> Aabb {
    let at = Vec3::new(x, y, 0.0);
    Aabb::new(at - Vec3::splat(16.0), at + Vec3::splat(16.0))
}

/// Two blocks ahead, one of them in a streamed section, one behind, and a
/// door that is a block about its own origin.
fn world() -> World {
    let mut world = World {
        chunks: vec![
            chunk(0, 1, block(200.0, 64.0)),
            chunk(0, 0, block(200.0, 0.0)),
            chunk(0, 0, block(-200.0, 0.0)),
            chunk(1, 0, block(0.0, 0.0)),
        ],
        ..Default::default()
    };
    for (first_chunk, chunk_count, bounds) in [
        (0, 3, Aabb::new(Vec3::splat(-256.0), Vec3::splat(256.0))),
        (3, 1, block(0.0, 0.0)),
        (4, 0, block(0.0, 0.0)),
    ] {
        world.models.push(Model {
            mins: bounds.min.to_array(),
            maxs: bounds.max.to_array(),
            first_chunk,
            chunk_count,
            ..Default::default()
        });
    }
    world
}

/// From the origin, along +X.
fn view(world: &World) -> View {
    let camera = Camera {
        position: Vec3::ZERO,
        angles: Angles::new(0.0, 0.0, 0.0),
        ..Default::default()
    };
    View::new(world, camera.position, camera.frustum())
}

#[test]
fn chunks_are_those_of_their_section_and_of_no_door() {
    let world = world();
    assert_eq!(section_chunks(&world, 0), [1, 2]);
    assert_eq!(section_chunks(&world, 1), [0]);
    assert_eq!(section_chunks(&world, 7), []);
    assert_eq!(model_chunks(&world, 1), [3]);
    assert_eq!(model_chunks(&world, 9), []);
}

#[test]
fn what_is_behind_the_camera_is_left_out() {
    let world = world();
    assert_eq!(view(&world).chunks(&world, &[0, 1, 2]), [0, 1]);
    assert_eq!(View::everything().chunks(&world, &[2, 0, 1]), [2, 0, 1]);
}

#[test]
fn what_faces_only_space_out_of_sight_is_left_out() {
    let mut world = world();
    // Two halves of space, either side of y = 64, the camera in the first.
    world.cells = Cells::pack(Vec3::splat(-256.0), 64.0, [1; 3], |i| {
        CLEAR | u16::from(i / BLOCK % BLOCK > 4)
    });
    world.cells.clusters = vec![Default::default(); 2];
    assert_eq!(world.cluster_at(Vec3::ZERO), Some(0));
    assert_eq!(world.cluster_at(Vec3::new(0.0, 80.0, 0.0)), Some(1));

    // The block ahead faces the first, and the other faces the second.
    world.chunk_cells = vec![0, 1];
    for (i, first) in [(1, 0), (0, 1)] {
        world.chunks[i].first_cell = first;
        world.chunks[i].cell_count = 1;
    }
    let mut vis = VisBuilder::new(2);
    vis.set_visible(0, 0);
    vis.set_visible(1, 1);
    world.visibility = vis.build();
    assert_eq!(view(&world).chunks(&world, &[0, 1]), [1]);

    // One that nobody knows the whereabouts of is drawn.
    world.chunks[0].cell_count = 0;
    assert_eq!(view(&world).chunks(&world, &[0, 1]), [0, 1]);

    // And so is everything once the two can see each other.
    world.chunks[0].cell_count = 1;
    vis.set_visible(0, 1);
    world.visibility = vis.build();
    assert_eq!(view(&world).chunks(&world, &[0, 1]), [0, 1]);
}

#[test]
fn a_model_is_seen_where_it_has_got_to() {
    let world = world();
    let view = view(&world);
    assert!(view.sees_model(&world, 1, Pose::at(Vec3::new(200.0, 0.0, 0.0))));
    assert!(!view.sees_model(&world, 1, Pose::at(Vec3::new(-200.0, 0.0, 0.0))));
    assert!(View::everything().sees_model(&world, 1, Pose::at(Vec3::new(-200.0, 0.0, 0.0))));
    // A model with nothing to draw, and one there is not.
    assert!(!view.sees_model(&world, 2, Pose::at(Vec3::new(200.0, 0.0, 0.0))));
    assert!(!view.sees_model(&world, 9, Pose::IDENTITY));
}

#[test]
fn a_turned_model_is_seen_by_the_space_it_takes_up_now() {
    let mut world = world();
    // A long plank that reaches out to one side of its hinge.
    world.models[1].mins = [0.0, -4.0, -4.0];
    world.models[1].maxs = [400.0, 4.0, 4.0];
    let view = view(&world);
    let hinge = Vec3::new(-40.0, 0.0, 0.0);
    assert!(view.sees_model(&world, 1, Pose::new(hinge, Angles::ZERO)));
    let away = Angles::new(0.0, 180.0, 0.0);
    assert!(!view.sees_model(&world, 1, Pose::new(hinge, away)));
}

#[test]
fn light_is_baked_or_it_is_not() {
    let mut world = world();
    world.lightmaps = vec![
        LightPage {
            texels: vec![1],
            ..Default::default()
        },
        LightPage::default(),
    ];
    for (page, light) in [(0, Light::Baked), (1, Light::None), (NO_PAGE, Light::None)] {
        world.chunks[0].page = page;
        assert_eq!(light_of(&world, &world.chunks[0]), light, "page {page}");
    }
    // A prefab has none of its own, and takes what there is where it is put.
    let mut prefab = world.clone();
    prefab.cells = Default::default();
    prefab.charts.clear();
    for (flags, light) in [(0, Light::AsProp), (surf::NOLIGHT, Light::None)] {
        prefab.materials = vec![Material {
            name: "x".into(),
            size: (1, 1),
            reflectivity: [0.5; 3],
            flags,
        }];
        assert_eq!(light_of(&prefab, &prefab.chunks[0]), light);
    }
    for (flags, sky) in [(0, false), (surf::SKY, true)] {
        world.materials = vec![Material {
            name: "x".into(),
            size: (1, 1),
            reflectivity: [0.5; 3],
            flags,
        }];
        assert_eq!(is_sky(&world, &world.chunks[0]), sky);
    }
}
