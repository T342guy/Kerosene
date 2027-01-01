// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;
use kerosene_map::MeshFace;
use kerosene_map::Solid;
use kerosene_world::{contents::SOLID, triangle_flags};

fn cube(lo: [f32; 3], hi: [f32; 3]) -> Solid {
    Solid::cube(Aabb::new(Vec3::from(lo), Vec3::from(hi)), "dev/wall")
}

/// A sealed room, `size` across inside and standing on the origin.
fn room(map: &mut Map, at: Vec3, size: Vec3) {
    let (lo, hi) = (at - Vec3::splat(16.0), at + size + Vec3::splat(16.0));
    for axis in 0..3 {
        let (mut a, mut b) = (hi, lo);
        a[axis] = lo[axis] + 16.0;
        b[axis] = hi[axis] - 16.0;
        map.add_world_solid(Solid::cube(Aabb::new(lo, a), "dev/wall"));
        map.add_world_solid(Solid::cube(Aabb::new(b, hi), "dev/wall"));
    }
}

fn start(map: &mut Map, at: [f32; 3]) {
    let [x, y, z] = at;
    map.add_entity("info_player_start")
        .set("origin", format!("{x} {y} {z}"));
}

/// An upright cylinder, smooth around and flat on top.
fn cylinder(sides: u32, radius: f32, height: f32) -> Mesh {
    let mut mesh = Mesh::new(500);
    for z in [0.0, height] {
        for i in 0..sides {
            let (sin, cos) = (i as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
            mesh.vertices.push(Vec3::new(cos * radius, sin * radius, z));
        }
    }
    let mut face = |indices: Vec<u32>| {
        let points: Vec<Vec3> = indices.iter().map(|i| mesh.vertices[*i as usize]).collect();
        mesh.faces
            .push(MeshFace::new(0, indices, &points, "dev/wall"));
    };
    // Clockwise from outside.
    for i in 0..sides {
        let j = (i + 1) % sides;
        face(vec![i, i + sides, j + sides, j]);
    }
    face((0..sides).rev().map(|i| i + sides).collect());
    face((0..sides).collect());
    mesh.set("smoothing", "40");
    mesh
}

fn world(map: &Map) -> World {
    let out = compile(map, &Options::default()).unwrap();
    out.world.validate().unwrap();
    out.world
}

/// Every triangle of a model, as points and normals.
fn triangles(w: &World, model: u32) -> Vec<[Vertex; 3]> {
    w.chunks
        .iter()
        .filter(|c| c.model == model)
        .flat_map(|c| {
            let base = w.sections[c.section as usize].first_vertex;
            let first = c.first_index as usize;
            w.indices[first..first + c.index_count as usize]
                .chunks(3)
                .map(move |t| [t[0], t[1], t[2]].map(|i| w.vertices[(base + i) as usize]))
        })
        .collect()
}

fn area(t: &[Vertex; 3]) -> f32 {
    let [a, b, c] = t.map(|v| Vec3::from(v.position));
    (b - a).cross(c - a).length() * 0.5
}

#[test]
fn a_sealed_room_keeps_its_inside_and_loses_its_outside() {
    let mut map = Map::new();
    room(&mut map, Vec3::ZERO, Vec3::splat(256.0));
    start(&mut map, [128.0, 128.0, 8.0]);
    let out = compile(&map, &Options::default()).unwrap();
    assert!(!out.stats.open);
    let inside: f32 = triangles(&out.world, 0).iter().map(area).sum();
    assert!((inside - 6.0 * 256.0 * 256.0).abs() < 1.0, "{inside}");
    // Every one of them counter-clockwise from the side it faces.
    for t in triangles(&out.world, 0) {
        let [a, b, c] = t.map(|v| Vec3::from(v.position));
        let n = (b - a).cross(c - a).normalize();
        assert!(n.dot(Vec3::from(t[0].normal)) > 0.999);
    }
    assert_eq!(out.world.walk.faces.len(), 1);
}

#[test]
fn a_hole_is_not_an_error() {
    let mut map = Map::new();
    room(&mut map, Vec3::ZERO, Vec3::splat(256.0));
    // Take a wall out.
    map.world.solids.remove(0);
    start(&mut map, [128.0, 128.0, 8.0]);
    let out = compile(&map, &Options::default()).unwrap();
    assert!(out.stats.open);
    // Its outside can be seen now, and so is kept.
    let all: f32 = triangles(&out.world, 0).iter().map(area).sum();
    assert!(all > 6.0 * 256.0 * 256.0 * 1.5, "{all}");
}

#[test]
fn flush_shapes_leave_one_surface_and_no_seam() {
    let mut map = Map::new();
    map.add_world_solid(cube([0.0, 0.0, 0.0], [64.0, 64.0, 64.0]));
    map.add_world_solid(cube([64.0, 0.0, 0.0], [128.0, 64.0, 64.0]));
    // And one that shares a stretch of their tops.
    map.add_world_solid(cube([32.0, 0.0, 32.0], [96.0, 64.0, 64.0]));
    let all: f32 = triangles(&world(&map), 0).iter().map(area).sum();
    let hull = 2.0 * (128.0 * 64.0 * 2.0 + 64.0 * 64.0);
    assert!((all - hull).abs() < 1.0, "{all}, not {hull}");
}

/// The edge of every triangle is the edge of another: nothing behind it
/// shows through.
#[test]
fn surfaces_cut_differently_still_meet() {
    let mut map = Map::new();
    room(&mut map, Vec3::ZERO, Vec3::new(1500.0, 300.0, 256.0));
    map.add_world_solid(cube([100.0, 100.0, -8.0], [164.0, 139.0, 60.0]));
    map.add_world_solid(cube([700.0, -8.0, -8.0], [790.0, 139.0, 77.0]));
    let mut pillar = cylinder(16, 40.0, 300.0);
    pillar.translate(Vec3::new(1023.0, 150.0, -20.0));
    map.world.meshes.push(pillar);
    start(&mut map, [50.0, 50.0, 8.0]);
    let w = world(&map);
    let key = |v: &Vertex| v.position.map(f32::to_bits);
    let mut edges: HashMap<_, i32> = HashMap::new();
    let all = triangles(&w, 0);
    for t in &all {
        for i in 0..3 {
            let (a, b) = (key(&t[i]), key(&t[(i + 1) % 3]));
            let (edge, way) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
            *edges.entry(edge).or_default() += way;
        }
    }
    let loose = edges.values().filter(|n| **n != 0).count();
    assert_eq!(loose, 0, "{loose} of {} edges are loose", edges.len());
    assert!(all.iter().all(|t| area(t) > 1e-3));
}

#[test]
fn a_cylinder_is_smooth_around_and_unrolls_into_one_chart() {
    let mut map = Map::new();
    map.world.meshes.push(cylinder(24, 64.0, 128.0));
    let w = world(&map);
    let mut round = 0;
    for v in triangles(&w, 0).iter().flatten() {
        let (p, n) = (Vec3::from(v.position), Vec3::from(v.normal));
        if n.z.abs() < 0.5 {
            round += 1;
            assert!(n.dot(p.with_z(0.0).normalize()) > 0.9999, "{n} at {p}");
        } else {
            assert_eq!(n.z.abs(), 1.0);
        }
    }
    assert_eq!(round, 24 * 6);
    // The side, the top and the bottom.
    assert_eq!(w.charts.len(), 3);
    let side = w
        .charts
        .iter()
        .max_by_key(|c| c.width.max(c.height))
        .unwrap();
    // As long as it is around, a luxel for every 16 units.
    let around = 64.0 * std::f32::consts::TAU / 16.0;
    assert!((side.width as f32 - around).abs() < 2.5, "{side:?}");
    assert_eq!(side.height, 128 / 16 + 1);
    // And it is solid: planes, being convex.
    assert_eq!(w.collision.hulls.len(), 1);
    assert!(w.is_solid(Vec3::new(63.0, 0.0, 60.0)));
}

/// However a surface is laid out, a luxel is the same size all over it.
#[test]
fn charts_are_true_to_size_and_stay_on_their_own_ground() {
    let mut map = Map::new();
    map.world.meshes.push(cylinder(24, 64.0, 128.0));
    map.add_world_solid(cube([200.0, 0.0, 0.0], [1700.0, 400.0, 50.0]));
    let w = world(&map);
    for c in &w.charts {
        let page = &w.lightmaps[c.page as usize];
        let base = w.sections[c.section as usize].first_vertex;
        let first = c.first_index as usize;
        for t in w.indices[first..first + c.index_count as usize].chunks(3) {
            let v = [t[0], t[1], t[2]].map(|i| w.vertices[(base + i) as usize]);
            let at = v.map(|v| {
                let [x, y] = v.lightmap_uv;
                Vec3::new(x * page.width as f32, y * page.height as f32, 0.0)
            });
            for p in at {
                let inside = |v: f32, lo: u32, size: u32| {
                    v > lo as f32 + 0.49 && v < (lo + size) as f32 - 0.49
                };
                assert!(inside(p.x, c.x, c.width) && inside(p.y, c.y, c.height));
            }
            let flat = (at[1] - at[0]).cross(at[2] - at[0]);
            assert!(flat.z > 0.0, "laid face down");
            let ratio = area(&v) / (flat.z * 0.5);
            assert!((ratio - 256.0).abs() < 2.0, "{ratio}");
        }
    }
    for (i, a) in w.charts.iter().enumerate() {
        for b in &w.charts[..i] {
            let apart = a.page != b.page
                || a.x >= b.x + b.width
                || b.x >= a.x + a.width
                || a.y >= b.y + b.height
                || b.y >= a.y + a.height;
            assert!(apart, "{a:?} is over {b:?}");
        }
    }
}

#[test]
fn a_door_is_a_model_about_its_hinge() {
    let mut map = Map::new();
    room(&mut map, Vec3::ZERO, Vec3::splat(256.0));
    start(&mut map, [128.0, 128.0, 8.0]);
    let door = map.add_entity("door_rotating");
    door.solids
        .push(cube([64.0, 96.0, 0.0], [72.0, 160.0, 100.0]));
    door.set("origin", "68 96 50");
    let lift = map.add_entity("platform");
    lift.solids
        .push(cube([180.0, 180.0, 0.0], [220.0, 220.0, 8.0]));
    let w = world(&map);
    assert_eq!(w.models.len(), 3);
    assert_eq!(w.models[1].origin, [68.0, 96.0, 50.0]);
    assert_eq!(w.models[1].bounds().min, Vec3::new(-4.0, 0.0, -50.0));
    // With no origin of its own, a model is about its middle.
    assert_eq!(w.models[2].origin, [200.0, 200.0, 4.0]);
    assert_eq!(w.models[2].bounds().max, Vec3::new(20.0, 20.0, 4.0));
    let kv = w.entities_kv().unwrap();
    let lift = kv
        .blocks("entity")
        .find(|e| e.get("classname") == Some("platform"))
        .unwrap();
    assert_eq!(lift.get("model"), Some("*2"));
    assert_eq!(lift.get("origin"), Some("200 200 4"));
    // The floor under the door is whole: the door opens.
    let floor: f32 = triangles(&w, 0)
        .iter()
        .filter(|t| t[0].normal[2] == 1.0)
        .map(area)
        .sum();
    assert!((floor - 256.0 * 256.0).abs() < 1.0);
    // Hit where it stands, asked in its own space.
    let t = w.trace_model(
        1,
        Vec3::new(-40.0, 30.0, 0.0),
        Vec3::new(40.0, 30.0, 0.0),
        Vec3::ZERO,
        Vec3::ZERO,
        contents::MASK_SOLID,
    );
    assert!((t.endpos.x + 4.0).abs() < 0.1, "{t:?}");
}

#[test]
fn space_is_cut_at_walls_and_joined_at_doorways() {
    let mut map = Map::new();
    room(&mut map, Vec3::ZERO, Vec3::new(512.0, 256.0, 128.0));
    // A wall down the middle with a doorway at one end.
    map.add_world_solid(cube([250.0, 64.0, 0.0], [262.0, 256.0, 128.0]));
    start(&mut map, [50.0, 128.0, 8.0]);
    let w = world(&map);
    let near = |x: f32, y: f32| w.cluster_at(Vec3::new(x, y, 50.0)).unwrap();
    assert_ne!(near(240.0, 200.0), near(272.0, 200.0));
    // Right up against either side of the wall is still the right side.
    assert_eq!(near(249.5, 200.0), near(200.0, 200.0));
    assert_eq!(near(262.5, 200.0), near(300.0, 200.0));
    // And there is a way from every cluster to every other.
    let mut reached = vec![false; w.cells.clusters.len()];
    reached[0] = true;
    for _ in 0..reached.len() {
        for l in &w.cells.links {
            let (a, b) = (l.a as usize, l.b as usize);
            let either = reached[a] || reached[b];
            (reached[a], reached[b]) = (either, either);
        }
    }
    assert!(reached.iter().all(|r| *r));
    // Nothing of it is outside.
    assert_eq!(w.cluster_at(Vec3::new(-200.0, 0.0, 50.0)), None);
}

#[test]
fn a_surface_knows_which_space_it_is_in_front_of() {
    let mut map = Map::new();
    room(&mut map, Vec3::ZERO, Vec3::new(512.0, 256.0, 128.0));
    map.add_world_solid(cube([250.0, 0.0, 0.0], [262.0, 256.0, 128.0]));
    start(&mut map, [50.0, 128.0, 8.0]);
    start(&mut map, [400.0, 128.0, 8.0]);
    let w = world(&map);
    let here = w.cluster_at(Vec3::new(200.0, 128.0, 50.0)).unwrap();
    for c in &w.chunks {
        assert!(c.cell_count > 0);
        // One surface of the middle wall faces here, and no surface does
        // that is wholly in the other room.
        if c.mins[0] >= 262.0 {
            assert!(!w.cells_of(c).contains(&here));
        }
    }
    assert!(w.chunks.iter().any(|c| w.cells_of(c).contains(&here)));
}

#[test]
fn a_bowl_is_solid_triangles_and_hollow() {
    // A box with a smaller one cut down into its top: closed, not convex.
    let (o, i) = (100.0, 60.0);
    let mut mesh = Mesh::new(9);
    for (r, z) in [(o, 0.0), (o, 100.0), (i, 100.0), (i, 40.0)] {
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            mesh.vertices.push(Vec3::new(x * r, y * r, z));
        }
    }
    let mut faces = vec![vec![0, 1, 2, 3], vec![15, 14, 13, 12]];
    for ring in 0..3 {
        for k in 0..4 {
            let (a, b) = (ring * 4 + k, ring * 4 + (k + 1) % 4);
            faces.push(vec![a, a + 4, b + 4, b]);
        }
    }
    for f in faces {
        let points: Vec<Vec3> = f.iter().map(|i| mesh.vertices[*i as usize]).collect();
        mesh.faces.push(MeshFace::new(0, f, &points, "dev/wall"));
    }
    let mut map = Map::new();
    map.world.meshes.push(mesh);
    let w = world(&map);
    assert!(w.collision.hulls.is_empty());
    assert!(
        w.collision
            .triangles
            .iter()
            .all(|t| t.flags & triangle_flags::OPEN == 0)
    );
    assert!(w.is_solid(Vec3::new(80.0, 0.0, 50.0)));
    assert!(w.is_solid(Vec3::new(0.0, 0.0, 20.0)));
    assert!(!w.is_solid(Vec3::new(0.0, 0.0, 70.0)));
    // Something dropped in lands on the bottom.
    let t = w.trace_box(
        Vec3::new(0.0, 0.0, 300.0),
        Vec3::ZERO,
        Vec3::new(-16.0, -16.0, 0.0),
        Vec3::new(16.0, 16.0, 72.0),
        SOLID,
    );
    assert!((t.endpos.z - 40.0).abs() < 0.1, "{t:?}");
}

#[test]
fn a_texture_that_was_found_sizes_what_wears_it() {
    let mut map = Map::new();
    map.add_world_solid(cube([0.0; 3], [64.0; 3]));
    let options = Options {
        textures: HashMap::from([(
            "dev/wall".to_string(),
            Texture {
                size: (128, 64),
                reflectivity: [0.2, 0.3, 0.4],
                see_through: false,
            },
        )]),
        ..Default::default()
    };
    let out = compile(&map, &options).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.world.materials[0].size, (128, 64));
    assert_eq!(out.world.materials[0].reflectivity, [0.2, 0.3, 0.4]);
    // 64 units at a quarter of a unit to the texel is 256 texels: twice
    // across a texture 128 wide.
    let top = triangles(&out.world, 0)
        .into_iter()
        .flatten()
        .filter(|v| v.normal[2] == 1.0);
    let across = top.fold((f32::MAX, f32::MIN), |(lo, hi), v| {
        (lo.min(v.uv[0]), hi.max(v.uv[0]))
    });
    assert_eq!(across.1 - across.0, 2.0);
    let missing = compile(&map, &Options::default()).unwrap();
    assert_eq!(missing.warnings.len(), 1);
}

#[test]
fn a_section_keeps_its_triangles_together() {
    let mut map = Map::new();
    room(&mut map, Vec3::ZERO, Vec3::splat(256.0));
    start(&mut map, [128.0, 128.0, 8.0]);
    let mut crate_ = cube([32.0, 32.0, 0.0], [64.0, 64.0, 32.0]);
    crate_.set("section", "attic");
    map.add_world_solid(crate_);
    let w = world(&map);
    let names: Vec<&str> = w.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["world", "attic"]);
    assert_eq!(w.sections[1].index_count, 5 * 6);
    for c in &w.chunks {
        let s = &w.sections[c.section as usize];
        assert!(c.first_index >= s.first_index);
        assert!(c.first_index + c.index_count <= s.first_index + s.index_count);
    }
    assert_eq!(w.model_chunks(0).1.len(), w.chunks.len());
}

#[test]
fn glass_stops_people_and_not_light() {
    let mut map = Map::new();
    map.add_world_solid(Solid::cube(
        Aabb::new(Vec3::ZERO, Vec3::new(8.0, 128.0, 128.0)),
        "dev/glass",
    ));
    let options = Options {
        textures: HashMap::from([(
            "dev/glass".to_string(),
            Texture {
                see_through: true,
                ..UNKNOWN_TEXTURE
            },
        )]),
        ..Default::default()
    };
    let w = compile(&map, &options).unwrap().world;
    let (a, b) = (Vec3::new(-50.0, 60.0, 60.0), Vec3::new(50.0, 60.0, 60.0));
    assert!(w.trace_ray(a, b, contents::MASK_PLAYER_SOLID).hit());
    assert!(w.trace_ray(a, b, contents::MASK_SHOT).hit());
    assert!(!w.trace_ray(a, b, contents::MASK_OPAQUE).hit());
    // And the same place is open on both sides of it.
    assert!(w.is_visible_between(a, b, kerosene_world::cells::BLOCKS_SPACE));
    // A pane to a chunk, so that they can be drawn farthest first.
    assert_eq!(w.chunks.len(), 6);
    assert!(w.chunks.iter().all(|c| c.index_count == 6));
}

/// Two rooms with a wall between, a doorway this wide in the middle of it.
fn two_rooms(doorway: f32, at: f32) -> World {
    let mut map = Map::new();
    let (x, y, z) = (1024.0, 512.0, 192.0);
    let (near, far) = (y / 2.0 - doorway / 2.0, y / 2.0 + doorway / 2.0);
    for (lo, hi) in [
        ([-16.0, -16.0, -16.0], [x + 16.0, y + 16.0, 0.0]),
        ([-16.0, -16.0, z], [x + 16.0, y + 16.0, z + 16.0]),
        ([-16.0, -16.0, 0.0], [0.0, y + 16.0, z]),
        ([x, -16.0, 0.0], [x + 16.0, y + 16.0, z]),
        ([0.0, -16.0, 0.0], [x, 0.0, z]),
        ([0.0, y, 0.0], [x, y + 16.0, z]),
        ([at, 0.0, 0.0], [at + 8.0, near, z]),
        ([at, far, 0.0], [at + 8.0, y, z]),
        ([at, near, 112.0], [at + 8.0, far, z]),
    ] {
        map.add_world_solid(Solid::cube(Aabb::new(lo.into(), hi.into()), "dev/wall"));
    }
    map.add_entity("info_player_start")
        .set("origin", "64 64 20");
    compile(&map, &Options::default()).unwrap().world
}

#[test]
fn a_doorway_divides_space_wherever_it_is() {
    // Wherever the wall falls on the grid, nothing is in both rooms.
    for at in [400.0f32, 417.0, 433.0, 471.0, 512.0, 530.0, 590.0] {
        let w = two_rooms(64.0, at);
        for c in &w.cells.clusters {
            let (lo, hi) = (c.mins[0], c.maxs[0]);
            assert!(
                hi < at + 40.0 || lo > at - 40.0,
                "a wall at {at} is in the middle of {lo}..{hi}"
            );
        }
        // And they still open onto one another.
        let side = |c: u32| w.cells.clusters[c as usize].centre[0] > at;
        assert!(w.cells.links.iter().any(|l| side(l.a) != side(l.b)));
    }
}

#[test]
fn an_open_side_divides_nothing() {
    // Most of the wall is missing, so what is either side of it is one place.
    let w = two_rooms(400.0, 500.0);
    let spans = |c: &&kerosene_world::Cluster| c.mins[0] < 480.0 && c.maxs[0] > 530.0;
    assert!(w.cells.clusters.iter().filter(spans).count() > 0);
}

#[test]
fn a_prefab_is_compiled_without_space_or_light() {
    let mut map = Map::new();
    map.world.set("prefab", "1");
    map.add_world_solid(cube([0.0; 3], [64.0; 3]));
    let w = world(&map);
    assert_eq!(w.models[0].chunk_count as usize, w.chunks.len());
    assert!(w.cells.clusters.is_empty());
    assert!(w.charts.is_empty() && w.lightmaps.is_empty());
    assert!(w.chunks.iter().all(|c| c.page == NO_PAGE));
    // All six sides, though nothing says which is the inside.
    assert_eq!(w.indices.len(), 6 * 6);
    assert!(w.is_solid(Vec3::splat(32.0)));

    // One with nothing but entities is a prefab too; an empty one is not.
    map.world.solids.clear();
    assert!(compile(&map, &Options::default()).is_err());
    start(&mut map, [0.0; 3]);
    assert!(compile(&map, &Options::default()).is_ok());
}
