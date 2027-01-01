// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What the map says the listener's surroundings sound like.
//!
//! Resonance wrote a room record per region of the map; the mixer's reverb
//! wants a [`ReverbParams`]; this is the walk from the first to the second,
//! every tick. It is a lookup and a copy, plus one refinement: near a
//! boundary between two rooms the two are blended by how close the boundary
//! is, so stepping through a doorway is a slide rather than a switch. The
//! mixer smooths on top of that, but its smoothing is in time and this is
//! in space -- standing still in a doorway should sound like a doorway.
//!
//! Occlusion lives here too: whether a sound can reach the ear at all, and
//! how much wall is in the way. Both are map questions, and the map is the
//! engine's, not the mixer's.

use kerosene_audio::ReverbParams;
use kerosene_math::{Aabb, Basis, Vec3};
use kerosene_world::{AcousticRoom, VisKind, World, contents};

/// How close to a room boundary the blend towards the next room begins,
/// in units. A couple of paces.
pub const BLEND_DISTANCE: f32 = 64.0;

/// The mixer's description of a room.
pub fn params_for(room: &AcousticRoom) -> ReverbParams {
    ReverbParams {
        rt60: room.rt60,
        predelay: room.predelay,
        diffusion: room.diffusion,
        wet: room.wet,
        enabled: true,
    }
}

/// Where the listener is, acoustically.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surroundings {
    /// The room the listener stands in.
    pub room: u16,
    /// The room's figures, blended towards a neighbour when near one.
    pub params: ReverbParams,
    /// The neighbouring room being blended towards, and how much.
    pub blending: Option<(u16, f32)>,
}

/// The listener's surroundings, or `None` if the map has no acoustics or
/// the listener is somewhere nothing was measured.
pub fn surroundings(world: &World, eye: Vec3) -> Option<Surroundings> {
    let acoustics = world.acoustics.as_ref()?;
    let (room, record) = world.room_at(eye)?;
    let mut params = params_for(record);

    // Look a couple of paces each way, as far as there is nothing in the
    // way, for somewhere that is another room. The nearest such wins.
    let mut nearest: Option<(u16, f32)> = None;
    for way in [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z] {
        let end = eye + way * BLEND_DISTANCE;
        let clear = world.trace_ray(eye, end, contents::MASK_SOLID).fraction * BLEND_DISTANCE;
        let other = |far: f32| {
            let (other, _) = world.room_at(eye + way * far)?;
            (other != room).then_some(other)
        };
        let steps = (1..=4).map(|i| i as f32 * BLEND_DISTANCE / 4.0);
        let Some((mut far, mut found)) = steps
            .take_while(|far| *far <= clear)
            .find_map(|far| Some((far, other(far)?)))
        else {
            continue;
        };
        // Then where the boundary is, to within a unit: a step at a time
        // would be heard as steps.
        let mut near = far - BLEND_DISTANCE / 4.0;
        while far - near > 1.0 {
            let middle = (near + far) * 0.5;
            match other(middle) {
                Some(room) => (far, found) = (middle, room),
                None => near = middle,
            }
        }
        if nearest.is_none_or(|(_, d)| far < d) {
            nearest = Some((found, far));
        }
    }

    let blending = nearest.map(|(other, distance)| {
        // Half way at the boundary itself, so the two sides agree there.
        let t = 0.5 * (1.0 - distance / BLEND_DISTANCE);
        let towards = params_for(&acoustics.rooms[other as usize]);
        params = blend(&params, &towards, t);
        (other, t)
    });

    Some(Surroundings {
        room,
        params,
        blending,
    })
}

/// `t` of the way from `a` to `b`. Decay times blend geometrically, the way
/// the ear hears them.
pub fn blend(a: &ReverbParams, b: &ReverbParams, t: f32) -> ReverbParams {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    let mut rt60 = [0.0; 4];
    for (i, r) in rt60.iter_mut().enumerate() {
        *r = (a.rt60[i].max(1e-3).ln() + (b.rt60[i].max(1e-3).ln() - a.rt60[i].max(1e-3).ln()) * t)
            .exp();
    }
    ReverbParams {
        rt60,
        predelay: lerp(a.predelay, b.predelay),
        diffusion: lerp(a.diffusion, b.diffusion),
        wet: lerp(a.wet, b.wet),
        enabled: a.enabled || b.enabled,
    }
}

/// What lies between a sound and the ear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// Nothing the map knows of: heard as is.
    Clear,
    /// Some wall in the way: `0` is none, `1` is fully behind one.
    Occluded(f32),
    /// Not audible from here at all -- no path sound could take.
    Unreachable,
}

/// How much wall lies between a sound at `source` and an ear at `eye`.
///
/// Three questions, cheapest first. Is the source in the listener's
/// *potentially audible set* -- what can be seen from anywhere that can be seen
/// from here, which Umbra works out? If not, no path exists and the sound is
/// not heard. Otherwise, how many of three lines from the ear to the source,
/// one straight and one to each side of it, are blocked? A wall blocks all
/// three; a doorway lets one or two through, and the sound comes round it
/// thinned rather than cut. Being in the same room halves the result: a pillar
/// between two people in a hall is not a wall.
///
/// `here` is the cluster the eye is in, which is the same for every sound.
pub fn reach(world: &World, eye: Vec3, here: Option<u16>, basis: &Basis, source: Vec3) -> Reach {
    let there = world.cluster_at(source);
    // A source inside the rock has no way out. The ear inside it -- noclip
    // through a wall -- is left hearing everything rather than nothing.
    if !world.visibility.is_empty() && there.is_none() {
        return Reach::Unreachable;
    }
    if !world.reaches(here, there, VisKind::Pas) {
        return Reach::Unreachable;
    }

    let mask = contents::SOLID | contents::MOVEABLE | contents::WINDOW;
    let side = basis.right * 40.0;
    let mut blocked = 0;
    for end in [source, source + side, source - side] {
        if world.trace_ray(eye, end, mask).fraction < 1.0 {
            blocked += 1;
        }
    }
    if blocked == 0 {
        return Reach::Clear;
    }
    let mut occlusion = blocked as f32 / 3.0;
    let room = |cluster: Option<u16>| {
        let acoustics = world.acoustics.as_ref()?;
        Some(acoustics.room_of_cluster(cluster? as usize)?.0)
    };
    let same_room = room(here).is_some_and(|r| room(there) == Some(r));
    if same_room {
        occlusion *= 0.5;
    }
    Reach::Occluded(occlusion)
}

/// How far from the eye room boxes are drawn, in units. Beyond it the
/// overlay is a haze of lines with nothing to learn from.
const DEBUG_RANGE: f32 = 2048.0;

/// Wireframes for `snd_acoustics_debug 2`: every cell near the eye boxed
/// in its room's colour -- blue for a dead room, red for a live one -- and a
/// line from the eye to every followed sound, green where it gets through
/// and red where it does not.
pub fn debug_lines(
    world: &World,
    eye: Vec3,
    voices: impl Iterator<Item = (Vec3, Option<f32>)>,
) -> Vec<crate::physics::DebugLine> {
    use crate::physics::DebugLine;
    let mut lines = Vec::new();
    if let Some(acoustics) = &world.acoustics {
        for (i, cluster) in world.cells.clusters.iter().enumerate() {
            let Some((_, room)) = acoustics.room_of_cluster(i) else {
                continue;
            };
            let bounds = Aabb::new(
                Vec3::from_array(cluster.mins),
                Vec3::from_array(cluster.maxs),
            );
            if bounds.center().distance(eye) > DEBUG_RANGE {
                continue;
            }
            // Blue at a fifth of a second, red at three seconds, on a log
            // scale between.
            let t = ((room.rt60[1].max(0.01).ln() - 0.2f32.ln()) / (3.0f32.ln() - 0.2f32.ln()))
                .clamp(0.0, 1.0);
            let color = [t, 0.2, 1.0 - t];
            let corners = bounds.corners();
            for (a, b) in Aabb::EDGES {
                lines.push(DebugLine {
                    a: corners[a],
                    b: corners[b],
                    color,
                });
            }
        }
    }
    for (position, occlusion) in voices {
        let color = match occlusion {
            None => [1.0, 0.0, 0.0],
            Some(o) => [o, 1.0 - o, 0.0],
        };
        lines.push(DebugLine {
            a: eye,
            b: position,
            color,
        });
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(rt: f32, wet: f32) -> ReverbParams {
        ReverbParams {
            rt60: [rt; 4],
            predelay: 0.01,
            diffusion: 0.5,
            wet,
            enabled: true,
        }
    }

    #[test]
    fn blending_is_geometric_in_decay_and_linear_in_level() {
        let a = params(1.0, 0.2);
        let b = params(4.0, 0.6);
        let mid = blend(&a, &b, 0.5);
        assert!((mid.rt60[0] - 2.0).abs() < 1e-4, "{}", mid.rt60[0]);
        assert!((mid.wet - 0.4).abs() < 1e-6);
        assert_eq!(blend(&a, &b, 0.0), a);
        assert_eq!(blend(&a, &b, 1.0), b);
        assert_eq!(blend(&a, &b, 7.0), b, "clamped");
    }

    #[test]
    fn a_map_without_acoustics_has_no_surroundings() {
        assert_eq!(surroundings(&World::default(), Vec3::ZERO), None);
    }
}
