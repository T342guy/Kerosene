// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! How a light falls off, shared by the lights Radiance bakes and the ones the
//! renderer draws live.
//!
//! One copy on purpose. A `light_dynamic` next to a baked `light` with the
//! same keys has to read the same, or a designer cannot swap one for the other
//! -- and two copies of a falloff curve drift the first time someone tunes
//! one. The shaders carry the same arithmetic in WGSL; this is its reference.

use crate::Vec3;

/// The distance, in units, at which a light's brightness reads as written.
///
/// Brightness is "how bright at a normal room distance", as Source's is: a
/// `_light` of `255 255 255 200` delivers 200 at a hundred inches with the
/// default quadratic falloff, whatever the other terms are.
pub const ATTN_REFERENCE: f32 = 100.0;

/// Constant, linear and quadratic falloff, as `_constant_attn`,
/// `_linear_attn` and `_quadratic_attn` spell them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attenuation {
    /// Falloff that does not change with distance.
    pub constant: f32,
    /// Falloff in proportion to distance.
    pub linear: f32,
    /// Falloff in proportion to distance squared: how light really behaves.
    pub quadratic: f32,
}

impl Default for Attenuation {
    /// Quadratic: real light falls off with the square of distance, and
    /// anything else looks wrong in a room.
    fn default() -> Self {
        Attenuation {
            constant: 0.0,
            linear: 0.0,
            quadratic: 1.0,
        }
    }
}

impl Attenuation {
    /// The fraction of a light's brightness that reaches `dist` units away.
    /// The linear and quadratic terms are normalised at [`ATTN_REFERENCE`].
    pub fn falloff(&self, dist: f32) -> f32 {
        let d = dist.max(1.0);
        let denom = self.constant
            + self.linear * d / ATTN_REFERENCE
            + self.quadratic * (d * d) / (ATTN_REFERENCE * ATTN_REFERENCE);
        if denom <= 0.0 { 0.0 } else { 1.0 / denom }
    }

    /// Distance past which a light of peak brightness `peak` delivers less
    /// than `threshold`.
    ///
    /// Without a cutoff, every luxel fires a shadow ray at every light in the
    /// map and every pixel tests every light on screen.
    pub fn range(&self, peak: f32, threshold: f32) -> f32 {
        if peak <= 0.0 {
            return 0.0;
        }
        let (c, l, q) = (self.constant, self.linear, self.quadratic);
        if q > 0.0 {
            // peak * ref^2 / (q * d^2) = threshold
            (peak * ATTN_REFERENCE * ATTN_REFERENCE / (q * threshold)).sqrt()
        } else if l > 0.0 {
            peak * ATTN_REFERENCE / (l * threshold)
        } else if c > 0.0 {
            // No distance falloff at all; only the constant term limits it.
            if peak / c > threshold {
                f32::INFINITY
            } else {
                0.0
            }
        } else {
            f32::INFINITY
        }
    }
}

/// The light that reaches a point from all around it: how much, of what
/// colour, and mostly from where.
///
/// What a lamp and a room do to something that is not part of the level. Four
/// numbers to a colour, which is enough to say that it is bright to the left
/// and bluer from above, and not enough to say there are two lamps on the
/// left. Any number of these can be added up or mixed, and the result is what
/// adding up or mixing the light would have given.
///
/// On the lightmaps' scale: 1 is a surface lit to full.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Around {
    /// The light a surface here would receive, averaged over every way it
    /// could face.
    pub mean: Vec3,
    /// For each of red, green and blue, the way most of it comes from, and as
    /// long as how much of the mean comes that way rather than evenly.
    pub toward: [Vec3; 3],
}

impl Around {
    /// The same from every side.
    pub fn even(light: Vec3) -> Around {
        Around {
            mean: light,
            toward: [Vec3::ZERO; 3],
        }
    }

    /// Light all from one way, the unit vector `from`, that a surface turned
    /// square to it receives `light` of.
    pub fn from_one(from: Vec3, light: Vec3) -> Around {
        // Averaged over every facing a lamp gives a quarter of what it gives
        // straight on: half the facings are turned away, and the rest are
        // turned aside by half on average.
        let mean = light / 4.0;
        Around {
            mean,
            toward: [from * mean.x, from * mean.y, from * mean.z],
        }
    }

    /// Light on a surface facing `normal`.
    ///
    /// Right for an even glow and for a single lamp, and close between, where
    /// the simpler sum would put light on the far side of something lit from
    /// one side, or take it away from there. `model.wgsl` has the same.
    pub fn on(&self, normal: Vec3) -> Vec3 {
        let one = |mean: f32, toward: Vec3| {
            let length = toward.length();
            if mean <= 0.0 {
                return 0.0;
            }
            let pull = (length / mean).min(1.0);
            let facing = 0.5 + 0.5 * toward.dot(normal) / length.max(1e-9);
            let power = 1.0 + 2.0 * pull;
            let even = (1.0 - pull) / (1.0 + pull);
            mean * (even + (1.0 - even) * (power + 1.0) * facing.max(0.0).powf(power))
        };
        let [r, g, b] = self.toward;
        Vec3::new(
            one(self.mean.x, r),
            one(self.mean.y, g),
            one(self.mean.z, b),
        )
    }

    /// The same light where everything has been turned.
    pub fn turned(self, turn: impl Fn(Vec3) -> Vec3) -> Around {
        Around {
            mean: self.mean,
            toward: self.toward.map(turn),
        }
    }

    /// Part of the way from this to another.
    pub fn lerp(self, to: Around, by: f32) -> Around {
        self * (1.0 - by) + to * by
    }

    /// As the shaders read it: for each colour, which way and then the mean.
    pub fn to_rows(self) -> [[f32; 4]; 3] {
        let mean = self.mean.to_array();
        std::array::from_fn(|i| self.toward[i].extend(mean[i]).to_array())
    }
}

impl std::ops::Add for Around {
    type Output = Around;
    fn add(self, other: Around) -> Around {
        Around {
            mean: self.mean + other.mean,
            toward: std::array::from_fn(|i| self.toward[i] + other.toward[i]),
        }
    }
}

impl std::ops::AddAssign for Around {
    fn add_assign(&mut self, other: Around) {
        *self = *self + other;
    }
}

impl std::ops::Mul<f32> for Around {
    type Output = Around;
    fn mul(self, by: f32) -> Around {
        Around {
            mean: self.mean * by,
            toward: self.toward.map(|t| t * by),
        }
    }
}

/// How much of a spot light reaches a direction `cos_angle` off its axis.
///
/// Full inside the inner cone, nothing outside the outer, and between them a
/// ramp raised to `exponent` -- Source's `_inner_cone`, `_cone` and
/// `_exponent`. Angles are the half-angles, in degrees.
pub fn spot_cone(cos_angle: f32, outer_deg: f32, inner_deg: f32, exponent: f32) -> f32 {
    let cos_outer = outer_deg.to_radians().cos();
    if cos_angle < cos_outer {
        return 0.0;
    }
    let cos_inner = inner_deg.to_radians().cos();
    if cos_angle >= cos_inner {
        return 1.0;
    }
    let t = (cos_angle - cos_outer) / (cos_inner - cos_outer).max(1e-6);
    t.powf(exponent.max(0.01))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_reads_as_written_at_the_reference_distance() {
        let a = Attenuation::default();
        assert!((a.falloff(ATTN_REFERENCE) - 1.0).abs() < 1e-6);
        assert!((a.falloff(2.0 * ATTN_REFERENCE) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn a_light_right_on_a_surface_does_not_divide_by_zero() {
        assert!(Attenuation::default().falloff(0.0).is_finite());
    }

    #[test]
    fn the_range_is_where_the_light_drops_below_the_threshold() {
        let a = Attenuation::default();
        let r = a.range(200.0, 1.0);
        assert!((200.0 * a.falloff(r) - 1.0).abs() < 1e-3);
        assert_eq!(
            Attenuation {
                constant: 1.0,
                linear: 0.0,
                quadratic: 0.0
            }
            .range(200.0, 1.0),
            f32::INFINITY
        );
    }

    #[test]
    fn a_spot_is_full_inside_nothing_outside_and_ramps_between() {
        let full = spot_cone(1.0, 45.0, 30.0, 1.0);
        let edge = spot_cone(40f32.to_radians().cos(), 45.0, 30.0, 1.0);
        let out = spot_cone(50f32.to_radians().cos(), 45.0, 30.0, 1.0);
        assert_eq!(full, 1.0);
        assert!(edge > 0.0 && edge < 1.0, "{edge}");
        assert_eq!(out, 0.0);
    }

    /// Directions spread evenly over a ball.
    fn ways(n: usize) -> impl Iterator<Item = Vec3> {
        (0..n).map(move |i| {
            let z = 1.0 - (i as f32 + 0.5) * 2.0 / n as f32;
            let (sin, cos) = (i as f32 * 2.399_963).sin_cos();
            let out = (1.0 - z * z).sqrt();
            Vec3::new(out * cos, out * sin, z)
        })
    }

    #[test]
    fn an_even_glow_is_the_same_whichever_way_a_surface_faces() {
        let glow = Around::even(Vec3::new(0.5, 1.0, 2.0));
        for way in ways(50) {
            assert!((glow.on(way) - glow.mean).length() < 1e-5);
        }
    }

    #[test]
    fn a_lamp_lights_what_faces_it_as_it_would_light_a_wall() {
        let from = Vec3::new(1.0, -2.0, 0.5).normalize();
        let lamp = Around::from_one(from, Vec3::new(1.0, 0.5, 0.25));
        assert!((lamp.on(from) - Vec3::new(1.0, 0.5, 0.25)).length() < 1e-5);
        assert!(lamp.on(-from).length() < 1e-5);
        for way in ways(500) {
            let want = way.dot(from).max(0.0);
            let got = lamp.on(way).x;
            assert!((got - want).abs() < 0.14, "{got}, not {want}");
        }
    }

    #[test]
    fn light_from_everywhere_adds_up_to_an_even_glow() {
        let n = 1000;
        let mut all = Around::default();
        for way in ways(n) {
            all += Around::from_one(way, Vec3::splat(4.0 / n as f32));
        }
        for way in ways(20) {
            assert!((all.on(way) - 1.0).length() < 0.01, "{}", all.on(way));
        }
    }

    #[test]
    fn no_light_is_made_or_lost_by_coming_from_one_side() {
        for even in [0.0, 0.3, 2.0] {
            let light = Around::from_one(Vec3::Z, Vec3::ONE) + Around::even(Vec3::splat(even));
            let n = 20_000;
            let mean: f32 = ways(n).map(|w| light.on(w).x).sum::<f32>() / n as f32;
            assert!((mean - light.mean.x).abs() < 1e-3, "{mean}");
            assert!(ways(100).all(|w| light.on(w).min_element() >= 0.0));
        }
    }
}
