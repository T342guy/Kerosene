// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Shading a curve that has been cut into flats as a curve again.

use kerosene_math::Vec3;
use std::collections::HashMap;

/// Which way the surface looks at each corner of some flat pieces: the average
/// of the pieces around it that turn less than `degrees` from its own, each
/// counting for as much of it as there is.
///
/// Each piece is its corners and the way it looks. Cleave and the editor both
/// ask here, so that what one shows is what the other makes.
pub fn corner_normals(pieces: &[(&[Vec3], Vec3)], degrees: f32) -> Vec<Vec<Vec3>> {
    if degrees <= 0.0 {
        let flat = pieces
            .iter()
            .map(|(points, normal)| vec![*normal; points.len()]);
        return flat.collect();
    }
    let place = |p: Vec3| (p * 64.0).round().as_ivec3();
    let limit = (degrees + 0.1).min(180.0).to_radians().cos();
    let mut around: HashMap<_, Vec<(Vec3, f32)>> = HashMap::new();
    for (points, normal) in pieces {
        let n = points.len();
        let area = super::polygon_area(points);
        for (i, &p) in points.iter().enumerate() {
            let back = (points[(i + n - 1) % n] - p).normalize_or_zero();
            let on = (points[(i + 1) % n] - p).normalize_or_zero();
            let angle = back.dot(on).clamp(-1.0, 1.0).acos();
            let here = around.entry(place(p)).or_default();
            here.push((*normal, angle * area));
        }
    }
    let corner = |own: Vec3, p: Vec3| {
        around[&place(p)]
            .iter()
            .filter(|(n, _)| own.dot(*n) >= limit)
            .map(|(n, weight)| *n * *weight)
            .sum::<Vec3>()
            .normalize_or(own)
    };
    pieces
        .iter()
        .map(|(points, own)| points.iter().map(|&p| corner(*own, p)).collect())
        .collect()
}
