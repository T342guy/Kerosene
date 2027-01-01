// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use crate::{Aabb, MAX_MAP_COORD, ON_EPSILON, Plane, PlaneSide, major_axis};
use glam::Vec3;

/// A convex polygon in 3D, stored as an ordered ring of points.
///
/// Windings are the working currency of the map compiler: every brush face
/// starts as an infinite plane, gets cut down to a polygon by its sibling
/// faces, and may be cut again where something covers part of it.
///
/// **Point order is clockwise when viewed from the front** (the side the
/// normal points at), matching the `.map`/`.kmap` brush convention. Renderers
/// that want counter-clockwise triangles must reverse, and
/// [`Winding::triangulate_ccw`] does exactly that.
#[derive(Clone, Debug, PartialEq)]
pub struct Winding {
    /// The corners, in order around the polygon.
    pub points: Vec<Vec3>,
}

/// Edges shorter than this do not count toward a winding being real geometry.
const EDGE_LENGTH: f32 = 0.2;

impl Winding {
    /// A polygon with these corners.
    pub fn new(points: Vec<Vec3>) -> Self {
        Self { points }
    }

    /// How many corners.
    pub fn len(&self) -> usize {
        self.points.len()
    }
    /// Whether it has no corners at all.
    pub fn is_empty(&self) -> bool {
        self.points.len() < 3
    }

    /// The faces of the convex solid behind all of `planes`, in their order;
    /// `None` for one that bounds nothing.
    ///
    /// Each starts as a polygon bigger than the solid, and is cut by every
    /// other plane. Cutting a polygon as big as the world down to a doorstep
    /// costs most of a float's precision, so that is done only to find out
    /// where the solid is, and then again from polygons its own size.
    pub fn faces_of(planes: &[Plane]) -> Vec<Option<Winding>> {
        let cut = |near: Vec3, reach: f32| -> Vec<Option<Winding>> {
            let face = |(i, plane): (usize, &Plane)| {
                let mut face = Winding::on_plane(plane, near, reach);
                for (_, other) in planes.iter().enumerate().filter(|(j, _)| *j != i) {
                    // The half inside: the other plane, turned to point in.
                    face = face.clipped(&other.flipped(), ON_EPSILON)?;
                }
                face.remove_collinear();
                (!face.is_tiny()).then_some(face)
            };
            planes.iter().enumerate().map(face).collect()
        };
        // Generous enough to cover the world cube from any orientation.
        let rough = cut(Vec3::ZERO, MAX_MAP_COORD * 2.0);
        let bounds = rough.iter().flatten();
        let bounds = bounds.fold(Aabb::EMPTY, |b, w| b.union(&w.bounds()));
        if bounds.is_empty() {
            return rough;
        }
        let mut faces = cut(bounds.center(), bounds.size().length() + 16.0);
        // Corners are drawn on a grid; where rounding left one beside it, it
        // is put back, so that editing a corner does not creep.
        for p in faces.iter_mut().flatten().flat_map(|f| &mut f.points) {
            let on_grid = (*p * 64.0).round() / 64.0;
            let close = (*p - on_grid).abs().cmplt(Vec3::splat(0.001));
            *p = Vec3::select(close, on_grid, *p);
        }
        faces
    }

    /// A square on `plane`, `reach` to each side of the place nearest `near`.
    fn on_plane(plane: &Plane, near: Vec3, reach: f32) -> Self {
        let n = plane.normal;
        // Pick any axis not parallel to the normal, then orthogonalise it.
        let mut up = match major_axis(n) {
            0 | 1 => Vec3::Z,
            _ => Vec3::X,
        };
        up -= n * up.dot(n);
        let up = up.normalize();
        let right = up.cross(n);

        let mut org = near + n * (plane.dist - n.dot(near));
        if plane.kind().is_axial() {
            // Exactly on it, not within rounding of it.
            let axis = major_axis(n);
            org[axis] = n[axis] * plane.dist;
        }
        let (up, right) = (up * reach, right * reach);

        Self::new(vec![
            org - right + up,
            org + right + up,
            org + right - up,
            org - right - up,
        ])
    }

    /// Plane this winding lies in, derived from its first three points.
    pub fn plane(&self) -> Option<Plane> {
        if self.points.len() < 3 {
            return None;
        }
        // Scan for a non-degenerate triple; the first three points can be
        // nearly collinear on a sliver that survived clipping.
        let p0 = self.points[0];
        for i in 1..self.points.len() - 1 {
            if let Some(p) = Plane::from_map_points(p0, self.points[i], self.points[i + 1]) {
                return Some(p);
            }
        }
        None
    }

    /// The box around every corner.
    pub fn bounds(&self) -> Aabb {
        Aabb::from_points(&self.points)
    }

    /// The average of the corners: inside, for a convex polygon.
    pub fn center(&self) -> Vec3 {
        if self.points.is_empty() {
            return Vec3::ZERO;
        }
        self.points.iter().copied().sum::<Vec3>() / self.points.len() as f32
    }

    /// Surface area, via a triangle fan from the first vertex.
    pub fn area(&self) -> f32 {
        let mut total = 0.0;
        for i in 2..self.points.len() {
            let a = self.points[i - 1] - self.points[0];
            let b = self.points[i] - self.points[0];
            total += a.cross(b).length() * 0.5;
        }
        total
    }

    /// Reverse the ring, flipping which side counts as the front.
    pub fn reverse(&mut self) {
        self.points.reverse();
    }

    /// The same polygon, facing the other way.
    pub fn reversed(&self) -> Self {
        let mut w = self.clone();
        w.reverse();
        w
    }

    /// Classify the whole winding against a plane.
    pub fn classify(&self, plane: &Plane, epsilon: f32) -> PlaneSide {
        let (mut front, mut back) = (false, false);
        for &p in &self.points {
            let d = plane.distance_to(p);
            if d > epsilon {
                front = true;
            } else if d < -epsilon {
                back = true;
            }
            if front && back {
                return PlaneSide::Cross;
            }
        }
        match (front, back) {
            (true, false) => PlaneSide::Front,
            (false, true) => PlaneSide::Back,
            (false, false) => PlaneSide::On,
            (true, true) => PlaneSide::Cross,
        }
    }

    /// Split into the parts in front of and behind `plane`.
    ///
    /// This is Quake's `ClipWindingEpsilon`, kept faithful down to the
    /// axial-snap in the interpolation: when the cutting plane is axis
    /// aligned, the generated point takes the plane's coordinate *exactly*
    /// rather than an interpolated approximation of it. Without that, a
    /// polygon that gets split a dozen times drifts off its own plane and
    /// gaps open between it and its neighbours.
    pub fn split(&self, plane: &Plane, epsilon: f32) -> (Option<Winding>, Option<Winding>) {
        let n = self.points.len();
        if n < 3 {
            return (None, None);
        }

        let mut dists = Vec::with_capacity(n + 1);
        let mut sides = Vec::with_capacity(n + 1);
        let (mut counts_front, mut counts_back) = (0usize, 0usize);

        for &p in &self.points {
            let d = plane.distance_to(p);
            let s = if d > epsilon {
                counts_front += 1;
                PlaneSide::Front
            } else if d < -epsilon {
                counts_back += 1;
                PlaneSide::Back
            } else {
                PlaneSide::On
            };
            dists.push(d);
            sides.push(s);
        }
        // Wrap-around sentinel so the edge loop can look at `i + 1` freely.
        sides.push(sides[0]);
        dists.push(dists[0]);

        if counts_front == 0 {
            return (None, Some(self.clone()));
        }
        if counts_back == 0 {
            return (Some(self.clone()), None);
        }

        let mut front = Vec::with_capacity(n + 4);
        let mut back = Vec::with_capacity(n + 4);

        for i in 0..n {
            let p1 = self.points[i];
            match sides[i] {
                PlaneSide::On => {
                    front.push(p1);
                    back.push(p1);
                    continue;
                }
                PlaneSide::Front => front.push(p1),
                PlaneSide::Back => back.push(p1),
                PlaneSide::Cross => unreachable!("per-point classification is never Cross"),
            }

            // Only emit a crossing point when this edge actually changes side.
            if sides[i + 1] == PlaneSide::On || sides[i + 1] == sides[i] {
                continue;
            }

            let p2 = self.points[(i + 1) % n];
            let t = dists[i] / (dists[i] - dists[i + 1]);
            let mut mid = Vec3::ZERO;
            for axis in 0..3 {
                mid[axis] = if plane.normal[axis] == 1.0 {
                    plane.dist
                } else if plane.normal[axis] == -1.0 {
                    -plane.dist
                } else {
                    p1[axis] + t * (p2[axis] - p1[axis])
                };
            }
            front.push(mid);
            back.push(mid);
        }

        let f = (front.len() >= 3).then(|| Winding::new(front));
        let b = (back.len() >= 3).then(|| Winding::new(back));
        (f, b)
    }

    /// Keep only the part in front of `plane`. Returns `None` if nothing is left.
    pub fn clipped(&self, plane: &Plane, epsilon: f32) -> Option<Winding> {
        self.split(plane, epsilon).0
    }

    /// Clip in place, reporting whether anything survived.
    pub fn clip(&mut self, plane: &Plane, epsilon: f32) -> bool {
        match self.clipped(plane, epsilon) {
            Some(w) => {
                *self = w;
                true
            }
            None => {
                self.points.clear();
                false
            }
        }
    }

    /// Drop vertices that sit on the straight line between their neighbours.
    ///
    /// Repeated splitting leaves behind points that no longer turn a corner.
    /// They are harmless geometrically but they inflate every downstream lump,
    /// so the compiler sheds them before writing faces out.
    pub fn remove_collinear(&mut self) {
        if self.points.len() < 3 {
            return;
        }
        let mut out: Vec<Vec3> = Vec::with_capacity(self.points.len());
        let n = self.points.len();
        for i in 0..n {
            let prev = self.points[(i + n - 1) % n];
            let cur = self.points[i];
            let next = self.points[(i + 1) % n];
            let a = (cur - prev).normalize_or_zero();
            let b = (next - cur).normalize_or_zero();
            // Keep the vertex if the direction actually changes there.
            if a.dot(b) < 0.999_99 {
                out.push(cur);
            }
        }
        if out.len() >= 3 {
            self.points = out;
        }
    }

    /// Whether this winding is too small to be real geometry.
    ///
    /// A polygon needs three edges of meaningful length; anything less is a
    /// sliver thrown off by a near-tangent split and is discarded rather than
    /// carried through the compile.
    pub fn is_tiny(&self) -> bool {
        let n = self.points.len();
        if n < 3 {
            return true;
        }
        let mut edges = 0;
        for i in 0..n {
            let d = self.points[(i + 1) % n] - self.points[i];
            if d.length() > EDGE_LENGTH {
                edges += 1;
                if edges == 3 {
                    return false;
                }
            }
        }
        true
    }

    /// Triangle indices into `points`, wound counter-clockwise from the front.
    ///
    /// Windings are stored clockwise (the brush-file convention) but GPUs
    /// default to counter-clockwise front faces, so the fan is emitted in
    /// reverse here rather than making every call site remember.
    pub fn triangulate_ccw(&self) -> Vec<[u32; 3]> {
        (2..self.points.len())
            .map(|i| [0u32, i as u32, (i - 1) as u32])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_square() -> Winding {
        // Clockwise seen from +Z, i.e. facing up.
        Winding::new(vec![
            Vec3::new(0.0, 16.0, 0.0),
            Vec3::new(16.0, 16.0, 0.0),
            Vec3::new(16.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
        ])
    }

    #[test]
    fn a_square_on_a_plane_faces_as_it_does() {
        for n in [
            Vec3::Z,
            -Vec3::Z,
            Vec3::X,
            Vec3::new(1.0, 1.0, 1.0).normalize(),
        ] {
            let plane = Plane::new(n, 32.0);
            let w = Winding::on_plane(&plane, Vec3::new(5.0, -3.0, 90.0), 64.0);
            assert_eq!(w.len(), 4);
            let derived = w.plane().unwrap();
            assert!(
                (derived.normal - n).length() < 1e-4,
                "{:?} vs {n:?}",
                derived.normal
            );
            assert!((derived.dist - 32.0).abs() < 1e-2);
        }
    }

    #[test]
    fn winding_order_is_clockwise_from_front() {
        let w = unit_square();
        assert_eq!(w.plane().unwrap().normal, Vec3::Z);
    }

    #[test]
    fn area_of_square() {
        assert!((unit_square().area() - 256.0).abs() < 1e-3);
    }

    #[test]
    fn split_halves_a_square() {
        let w = unit_square();
        let plane = Plane::new(Vec3::X, 8.0);
        let (front, back) = w.split(&plane, ON_EPSILON);
        let (front, back) = (front.unwrap(), back.unwrap());
        assert!((front.area() - 128.0).abs() < 1e-3, "{}", front.area());
        assert!((back.area() - 128.0).abs() < 1e-3, "{}", back.area());
        // The two halves must add back up to the original.
        assert!((front.area() + back.area() - 256.0).abs() < 1e-3);
    }

    #[test]
    fn split_that_misses_returns_the_whole_thing() {
        let w = unit_square();
        let (f, b) = w.split(&Plane::new(Vec3::X, -100.0), ON_EPSILON);
        assert!(f.is_some() && b.is_none());
        let (f, b) = w.split(&Plane::new(Vec3::X, 100.0), ON_EPSILON);
        assert!(f.is_none() && b.is_some());
    }

    #[test]
    fn split_points_land_exactly_on_axial_planes() {
        let w = Winding::new(vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 100.0, 0.0),
            Vec3::new(97.3, 100.0, 0.0),
            Vec3::new(97.3, 0.0, 0.0),
        ]);
        let plane = Plane::new(Vec3::X, 31.0);
        let (front, _) = w.split(&plane, ON_EPSILON);
        for p in &front.unwrap().points {
            assert!(p.x >= 31.0 - 1e-6, "point drifted behind the cut: {p:?}");
        }
    }

    #[test]
    fn repeated_splits_stay_on_plane() {
        // The failure this guards: drift off the source plane after many cuts.
        let plane = Plane::new(Vec3::Z, 0.0);
        let mut w = Winding::on_plane(&plane, Vec3::ZERO, 32_768.0);
        for i in 1..40 {
            let cut = Plane::new(Vec3::new(1.0, (i as f32) * 0.05, 0.0).normalize(), i as f32);
            w = w.clipped(&cut, ON_EPSILON).expect("should still have area");
        }
        for p in &w.points {
            assert!(p.z.abs() < 1e-3, "drifted off plane after 40 splits: {p:?}");
        }
    }

    #[test]
    fn collinear_points_are_dropped() {
        let mut w = Winding::new(vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(8.0, 0.0, 0.0), // sits on the edge 0 -> 16
            Vec3::new(16.0, 0.0, 0.0),
            Vec3::new(16.0, 16.0, 0.0),
            Vec3::new(0.0, 16.0, 0.0),
        ]);
        w.remove_collinear();
        assert_eq!(w.len(), 4);
    }

    #[test]
    fn tiny_windings_are_detected() {
        assert!(Winding::new(vec![Vec3::ZERO, Vec3::X * 0.01, Vec3::Y * 0.01]).is_tiny());
        assert!(!unit_square().is_tiny());
    }

    /// Eight walls round `center`, 64 out, and a floor and a ceiling.
    fn pillar(center: Vec3) -> Vec<Plane> {
        let wall = |i: usize| {
            let turn = i as f32 * std::f32::consts::FRAC_PI_4 + 0.3;
            let out = Vec3::new(turn.cos(), turn.sin(), 0.0);
            Plane::from_point_normal(center + out * 64.0, out)
        };
        let ends = [Vec3::Z, -Vec3::Z].map(|n| Plane::from_point_normal(center + n * 32.0, n));
        (0..8).map(wall).chain(ends).collect()
    }

    #[test]
    fn a_box_has_six_square_faces() {
        let out = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z];
        let planes = out.map(|n| Plane::new(n, 32.0));
        for (plane, face) in planes.iter().zip(Winding::faces_of(&planes)) {
            let face = face.expect("every side is a face");
            assert_eq!(face.len(), 4);
            assert!((face.area() - 64.0 * 64.0).abs() < 1e-2, "{}", face.area());
            assert_eq!(face.plane().unwrap().normal, plane.normal);
            assert!(face.points.iter().all(|p| plane.distance_to(*p) == 0.0));
        }
    }

    #[test]
    fn a_plane_that_bounds_nothing_has_no_face() {
        let mut planes = pillar(Vec3::ZERO);
        planes.push(Plane::new(Vec3::X, 500.0));
        let faces = Winding::faces_of(&planes);
        assert_eq!(faces.iter().flatten().count(), 10);
        assert!(faces[10].is_none());
    }

    #[test]
    fn a_solid_is_as_true_at_the_edge_of_the_world_as_in_the_middle() {
        let far = Vec3::new(-MAX_MAP_COORD + 100.0, MAX_MAP_COORD - 100.0, 1000.0);
        let (near, far_off) = (pillar(Vec3::ZERO), pillar(far));
        let near = Winding::faces_of(&near);
        for (a, b) in near.iter().zip(Winding::faces_of(&far_off)) {
            let (a, b) = (a.as_ref().unwrap(), b.unwrap());
            assert_eq!(a.len(), b.len());
            for (p, q) in a.points.iter().zip(&b.points) {
                // What is left is how finely a float measures out there.
                assert!((*p + far).distance(*q) < 0.06, "{p:?} {q:?}");
            }
        }
    }
}
