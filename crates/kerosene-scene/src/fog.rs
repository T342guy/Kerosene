// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Distance fog: a map's air, as thick as its designer says.

use kerosene_math::Vec3;

/// Fog that thickens evenly between two distances from the eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    /// What everything fades to, in linear light.
    pub color: Vec3,
    /// Nothing nearer than this is fogged.
    pub start: f32,
    /// Everything from here on is as fogged as it gets.
    pub end: f32,
    /// How fogged that is: 1 hides it completely.
    pub max_density: f32,
}

impl Fog {
    /// The fog a map asks for, from a colour as a designer picks it: sRGB,
    /// 0 to 255.
    pub fn new(color: Vec3, start: f32, end: f32, max_density: f32) -> Fog {
        let start = distance(start);
        let linear = |c: f32| {
            let c = unit(c / 255.0);
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        Fog {
            color: Vec3::new(linear(color.x), linear(color.y), linear(color.z)),
            start,
            // Never nothing between the two: the shader divides by it.
            end: distance(end).max(start + 1.0),
            max_density: unit(max_density),
        }
    }

    /// How much of something this far away is fog. The shaders' `fogged`
    /// computes the same.
    pub fn at(&self, distance: f32) -> f32 {
        ((distance - self.start) / (self.end - self.start)).clamp(0.0, 1.0) * self.max_density
    }
}

/// A keyvalue as a distance: from nothing to well past the largest map.
fn distance(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1e6)
    }
}

/// A keyvalue as 0 to 1. One that is not a number is 0: `clamp` would let it
/// through, and the shader would draw the whole level with it.
fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_thickens_from_start_to_end_and_no_further() {
        let fog = Fog::new(Vec3::splat(255.0), 100.0, 300.0, 0.8);
        assert_eq!(fog.at(0.0), 0.0);
        assert_eq!(fog.at(100.0), 0.0);
        assert!((fog.at(200.0) - 0.4).abs() < 1e-6);
        assert!((fog.at(300.0) - 0.8).abs() < 1e-6);
        assert!((fog.at(9000.0) - 0.8).abs() < 1e-6);
    }

    #[test]
    fn a_picked_colour_becomes_linear_light() {
        let fog = Fog::new(Vec3::new(0.0, 127.5, 255.0), 0.0, 1.0, 1.0);
        assert_eq!(fog.color.x, 0.0);
        assert!((fog.color.y - 0.2140).abs() < 1e-3, "{:?}", fog.color);
        assert!((fog.color.z - 1.0).abs() < 1e-6);
    }

    #[test]
    fn nonsense_from_a_keyvalue_is_still_fog() {
        for n in [-50.0, 900.0, f32::NAN, f32::INFINITY] {
            let fog = Fog::new(Vec3::splat(n), n, -n, n);
            assert!((0.0..=1.0).contains(&fog.color.x), "{fog:?}");
            for d in [0.0, 0.5, 1.0, 100.0] {
                assert!((0.0..=1.0).contains(&fog.at(d)), "{fog:?} at {d}");
            }
        }
    }
}
