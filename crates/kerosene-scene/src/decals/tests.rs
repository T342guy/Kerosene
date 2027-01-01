use super::*;
use kerosene_world::{Chunk, Section};

/// A 256-unit floor at z = 0, as two triangles, normal up, its halves on
/// different pages of the lightmap.
fn floor() -> World {
    let v = |x: f32, y: f32| Vertex {
        position: [x, y, 0.0],
        normal: [0.0, 0.0, 1.0],
        uv: [0.0, 0.0],
        lightmap_uv: [x / 256.0, y / 256.0],
        tangent: [1.0, 0.0, 0.0, 1.0],
        probe: 0,
    };
    let half = |page: u32| Chunk {
        mins: [-128.0, -128.0, 0.0],
        maxs: [128.0, 128.0, 0.0],
        page,
        first_index: page * 3,
        index_count: 3,
        ..Default::default()
    };
    World {
        vertices: vec![
            // Another section's, which is not to be mixed up with this one's.
            v(900.0, 900.0),
            v(-128.0, -128.0),
            v(128.0, -128.0),
            v(128.0, 128.0),
            v(-128.0, 128.0),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        sections: vec![Section {
            first_vertex: 1,
            vertex_count: 4,
            index_count: 6,
            ..Default::default()
        }],
        chunks: vec![half(0), half(1)],
        ..Default::default()
    }
}

/// Everything that came of a decal, whatever it is lit by.
fn cut(spec: &DecalSpec) -> Vec<Vertex> {
    let cuts = build(&floor(), &[0, 1], spec);
    cuts.into_iter().flat_map(|c| c.vertices).collect()
}

#[test]
fn a_decal_is_clipped_to_its_square() {
    let spec = DecalSpec::new("decals/bullet", Vec3::new(10.0, 20.0, 0.0), Vec3::Z, 8.0);
    let tris = cut(&spec);
    assert!(!tris.is_empty() && tris.len().is_multiple_of(3));
    for v in &tris {
        assert!((v.position[0] - 10.0).abs() <= 4.001, "{v:?}");
        assert!((v.position[1] - 20.0).abs() <= 4.001);
        assert!((v.position[2] - LIFT).abs() < 1e-4, "lifted off the floor");
        assert!((0.0..=1.0).contains(&v.uv[0]) && (0.0..=1.0).contains(&v.uv[1]));
    }
    // The lightmap coordinate is the floor's, interpolated.
    let v = tris[0];
    assert!((v.lightmap_uv[0] - v.position[0] / 256.0).abs() < 1e-4);
}

#[test]
fn the_decal_covers_its_whole_area() {
    let spec = DecalSpec::new("d", Vec3::ZERO, Vec3::Z, 16.0);
    let tris = cut(&spec);
    let area: f32 = tris
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let p = t
                .iter()
                .map(|v| Vec3::from_array(v.position))
                .collect::<Vec<_>>();
            (p[1] - p[0]).cross(p[2] - p[0]).length() * 0.5
        })
        .sum();
    assert!((area - 256.0).abs() < 0.01, "{area}");
}

#[test]
fn a_piece_is_lit_by_the_page_of_what_it_lies_on() {
    // Across the diagonal, where the two halves meet.
    let spec = DecalSpec::new("d", Vec3::ZERO, Vec3::Z, 16.0);
    let cuts = build(&floor(), &[0, 1], &spec);
    assert_eq!(cuts.iter().map(|c| c.page).collect::<Vec<_>>(), [0, 1]);
    // Well inside one of them.
    let spec = DecalSpec::new("d", Vec3::new(60.0, -60.0, 0.0), Vec3::Z, 16.0);
    let cuts = build(&floor(), &[0, 1], &spec);
    assert_eq!(cuts.iter().map(|c| c.page).collect::<Vec<_>>(), [0]);
}

#[test]
fn surfaces_facing_away_or_out_of_reach_take_nothing() {
    for (why, at, normal) in [
        ("from below, the floor faces away", Vec3::ZERO, -Vec3::Z),
        ("too high above it", Vec3::new(0.0, 0.0, 64.0), Vec3::Z),
        ("past the edge", Vec3::new(500.0, 0.0, 0.0), Vec3::Z),
    ] {
        assert!(
            cut(&DecalSpec::new("d", at, normal, 8.0)).is_empty(),
            "{why}"
        );
    }
}

#[test]
fn the_basis_is_orthonormal_whatever_the_normal() {
    for n in [Vec3::Z, Vec3::X, Vec3::new(1.0, 1.0, 0.2), -Vec3::Z] {
        let mut spec = DecalSpec::new("d", Vec3::ZERO, n, 8.0);
        spec.rotation = 30.0;
        let (r, u, n) = spec.basis();
        assert!(r.dot(u).abs() < 1e-5 && r.dot(n).abs() < 1e-5 && u.dot(n).abs() < 1e-5);
        assert!((r.length() - 1.0).abs() < 1e-5 && (u.length() - 1.0).abs() < 1e-5);
    }
}
