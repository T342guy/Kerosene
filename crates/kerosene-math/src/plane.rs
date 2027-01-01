// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use crate::{NORMAL_EPSILON, ON_EPSILON, PLANE_DIST_EPSILON, major_axis, snap_normal};
use glam::Vec3;

/// Which side of a plane something lies on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlaneSide {
    /// Entirely in the plane's positive half-space (the direction the normal points).
    Front,
    /// Entirely in the negative half-space.
    Back,
    /// Coplanar within [`ON_EPSILON`].
    On,
    /// Straddles the plane -- only ever returned for extended shapes.
    Cross,
}

/// A plane's orientation, cached so traces can take axial fast paths.
///
/// The overwhelming majority of planes in a brush-built map are axis-aligned,
/// and knowing that up front turns a dot product into a single component read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum PlaneKind {
    /// Facing along X: `x = dist`.
    X = 0,
    /// Facing along Y: `y = dist`.
    Y = 1,
    /// Facing along Z: `z = dist`.
    Z = 2,
    /// Non-axial, leaning most on X.
    AnyX = 3,
    /// Non-axial, leaning most on Y.
    AnyY = 4,
    /// Non-axial, leaning most on Z.
    AnyZ = 5,
}

impl PlaneKind {
    /// Whether the plane faces straight along an axis.
    #[inline]
    pub fn is_axial(self) -> bool {
        (self as u8) < 3
    }
}

/// An infinite plane: the set of points `p` where `normal . p == dist`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Plane {
    /// Which way the plane faces. Unit length.
    pub normal: Vec3,
    /// How far the plane is from the origin along its normal: a point `p` is on
    /// it when `normal.dot(p) == dist`.
    pub dist: f32,
}

impl Plane {
    /// A plane facing `normal`, `dist` from the origin.
    #[inline]
    pub const fn new(normal: Vec3, dist: f32) -> Self {
        Self { normal, dist }
    }

    /// Plane through `point` facing along `normal`.
    #[inline]
    pub fn from_point_normal(point: Vec3, normal: Vec3) -> Self {
        Self {
            normal,
            dist: normal.dot(point),
        }
    }

    /// Plane from three points in the `.kmap` / Quake `.map` brush convention.
    ///
    /// The three points are listed **clockwise when viewed from the front of
    /// the face**, so the normal comes out as `(p0 - p1) x (p2 - p1)`. This
    /// looks like the wrong cross product and is not: every brush face ever
    /// written to a `.map`-lineage file depends on exactly this ordering.
    ///
    /// Returns `None` if the points are collinear.
    pub fn from_map_points(p0: Vec3, p1: Vec3, p2: Vec3) -> Option<Self> {
        let n = (p0 - p1).cross(p2 - p1);
        if n.length_squared() < 1e-12 {
            return None;
        }
        let n = snap_normal(n.normalize());
        Some(Self {
            normal: n,
            dist: n.dot(p1),
        })
    }

    /// Plane from three points wound counter-clockwise about the normal --
    /// the usual convention everywhere outside brush files.
    pub fn from_points_ccw(p0: Vec3, p1: Vec3, p2: Vec3) -> Option<Self> {
        let n = (p1 - p0).cross(p2 - p0);
        if n.length_squared() < 1e-12 {
            return None;
        }
        let n = snap_normal(n.normalize());
        Some(Self {
            normal: n,
            dist: n.dot(p0),
        })
    }

    /// Signed distance from `p` to the plane; positive is in front.
    #[inline]
    pub fn distance_to(&self, p: Vec3) -> f32 {
        self.normal.dot(p) - self.dist
    }

    /// Classify a single point, with [`ON_EPSILON`] slack.
    #[inline]
    pub fn classify_point(&self, p: Vec3) -> PlaneSide {
        let d = self.distance_to(p);
        if d > ON_EPSILON {
            PlaneSide::Front
        } else if d < -ON_EPSILON {
            PlaneSide::Back
        } else {
            PlaneSide::On
        }
    }

    /// The same plane facing the other way.
    #[inline]
    pub fn flipped(&self) -> Self {
        Self {
            normal: -self.normal,
            dist: -self.dist,
        }
    }

    /// Project `p` onto the plane.
    #[inline]
    pub fn project(&self, p: Vec3) -> Vec3 {
        p - self.normal * self.distance_to(p)
    }

    /// Where the segment `a -> b` crosses the plane, as a parameter in `[0,1]`.
    ///
    /// Returns `None` when the segment is parallel to the plane.
    pub fn intersect_segment_t(&self, a: Vec3, b: Vec3) -> Option<f32> {
        let da = self.distance_to(a);
        let db = self.distance_to(b);
        let denom = da - db;
        if denom.abs() < 1e-9 {
            return None;
        }
        Some(da / denom)
    }

    /// The point where the segment `a -> b` crosses the plane.
    pub fn intersect_segment(&self, a: Vec3, b: Vec3) -> Option<Vec3> {
        let t = self.intersect_segment_t(a, b)?;
        // Interpolate per-axis, and take the plane's own value on any axis the
        // plane is exactly aligned to. Without this, a long edge crossing an
        // axial plane lands a fraction of a unit off it and the error
        // compounds through every later split.
        let mut p = a + (b - a) * t;
        for axis in 0..3 {
            if self.normal[axis] == 1.0 {
                p[axis] = self.dist;
            } else if self.normal[axis] == -1.0 {
                p[axis] = -self.dist;
            }
        }
        Some(p)
    }

    /// Cached orientation, used to pick trace fast paths and split axes.
    pub fn kind(&self) -> PlaneKind {
        let n = self.normal;
        if n.x == 1.0 || n.x == -1.0 {
            return PlaneKind::X;
        }
        if n.y == 1.0 || n.y == -1.0 {
            return PlaneKind::Y;
        }
        if n.z == 1.0 || n.z == -1.0 {
            return PlaneKind::Z;
        }
        match major_axis(n) {
            0 => PlaneKind::AnyX,
            1 => PlaneKind::AnyY,
            _ => PlaneKind::AnyZ,
        }
    }

    /// Distance from the plane to the nearest corner of a box, measured along
    /// the normal. Returns `(min, max)` -- if `min > 0` the box is fully in
    /// front, if `max < 0` fully behind.
    ///
    /// This is the standard "push the box extents onto the normal" test, which
    /// avoids testing all eight corners.
    #[inline]
    pub fn box_distances(&self, center: Vec3, half: Vec3) -> (f32, f32) {
        let d = self.distance_to(center);
        let r = half.x * self.normal.x.abs()
            + half.y * self.normal.y.abs()
            + half.z * self.normal.z.abs();
        (d - r, d + r)
    }

    /// Whether two planes are the same plane, within the dedup tolerances.
    pub fn approx_eq(&self, other: &Plane) -> bool {
        (self.normal.x - other.normal.x).abs() < NORMAL_EPSILON
            && (self.normal.y - other.normal.y).abs() < NORMAL_EPSILON
            && (self.normal.z - other.normal.z).abs() < NORMAL_EPSILON
            && (self.dist - other.dist).abs() < PLANE_DIST_EPSILON
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_points_face_outward() {
        // The +Z face of a box. Listed clockwise as seen from the front,
        // i.e. from above looking down -- which reads counter-clockwise on a
        // page with X right and Y up, and is exactly the trap this checks.
        let p = Plane::from_map_points(
            Vec3::new(0.0, 0.0, 64.0),
            Vec3::new(0.0, 64.0, 64.0),
            Vec3::new(64.0, 64.0, 64.0),
        )
        .unwrap();
        assert_eq!(p.normal, Vec3::Z);
        assert_eq!(p.dist, 64.0);
    }

    #[test]
    fn distance_sign_matches_normal() {
        let p = Plane::new(Vec3::Z, 10.0);
        assert!(p.distance_to(Vec3::new(0.0, 0.0, 20.0)) > 0.0);
        assert!(p.distance_to(Vec3::ZERO) < 0.0);
        assert_eq!(p.classify_point(Vec3::new(5.0, 5.0, 10.0)), PlaneSide::On);
    }

    #[test]
    fn segment_intersection_snaps_to_axial_planes() {
        let p = Plane::new(Vec3::Z, 32.0);
        let hit = p
            .intersect_segment(Vec3::new(0.0, 0.0, 0.0), Vec3::new(100.0, 7.0, 64.0))
            .unwrap();
        // Exactly on the plane, not merely near it.
        assert_eq!(hit.z, 32.0);
    }

    #[test]
    fn box_distances_bracket_the_corners() {
        let p = Plane::new(Vec3::new(1.0, 1.0, 0.0).normalize(), 0.0);
        let (lo, hi) = p.box_distances(Vec3::ZERO, Vec3::splat(8.0));
        assert!(lo < 0.0 && hi > 0.0, "box straddling the plane: {lo} {hi}");
        let (lo, _) = p.box_distances(Vec3::new(100.0, 100.0, 0.0), Vec3::splat(8.0));
        assert!(lo > 0.0, "box fully in front");
    }
}
