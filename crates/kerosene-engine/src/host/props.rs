// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Which props a frame draws, and which of them each view can see.

use super::*;
use kerosene_entity::EntityId;
use kerosene_math::{Aabb, Angles, Mat4, Vec3};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Uploaded `.kmdl` models, by the name an entity refers to them by.
///
/// Read on the engine's workers, so that the first of something to be spawned
/// does not stop the game: it is drawn a frame or two later. What the game
/// starts with is waited for.
#[derive(Default)]
pub(super) struct ModelCache {
    models: HashMap<String, Loading>,
    /// Whether the game has started.
    started: bool,
}

enum Loading {
    Coming(Receiver<Option<GpuModel>>),
    Here(Option<Box<GpuModel>>),
}

impl ModelCache {
    /// A model, if it is there.
    pub(super) fn get(&self, name: &str) -> Option<&GpuModel> {
        match self.models.get(name)? {
            Loading::Here(model) => model.as_deref(),
            Loading::Coming(_) => None,
        }
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.models.contains_key(name)
    }

    /// Have these loaded. Returns the names of those that turned out not to
    /// be there, each of them once.
    pub(super) fn want(&mut self, names: Vec<String>, gfx: &Gfx, engine: &Engine) -> Vec<String> {
        for name in names {
            self.models.entry(name.clone()).or_insert_with(|| {
                let (send, receive) = channel();
                let (device, vfs) = (gfx.device.clone(), engine.vfs.clone());
                let materials = gfx.renderer.materials.clone();
                engine.spawn_job(move || {
                    _ = send.send(load_model(&device, &materials, &vfs, &name));
                });
                Loading::Coming(receive)
            });
        }
        let wait = !std::mem::replace(&mut self.started, true);
        let mut missing = Vec::new();
        for (name, model) in &mut self.models {
            let Loading::Coming(coming) = model else {
                continue;
            };
            let came = match wait {
                true => coming.recv().ok().flatten(),
                false => match coming.try_recv() {
                    Err(TryRecvError::Empty) => continue,
                    came => came.ok().flatten(),
                },
            };
            if came.is_none() {
                missing.push(name.clone());
            }
            *model = Loading::Here(came.map(Box::new));
        }
        missing
    }

    pub(super) fn clear(&mut self) {
        *self = ModelCache::default();
    }
}

/// A prop drawn on its own: a physics prop, or an animated one.
pub(super) struct Prop {
    /// Where its pose is in the model uniforms.
    pub(super) slot: usize,
    pub(super) model: String,
    /// Where its bones are; 0, the rest pose, for one that is not animated.
    pub(super) bones: usize,
    /// The box around it in the world, as posed.
    pub(super) bounds: Aabb,
}

/// Where a model held `offset` from the eye and turned by `angles` goes, for it
/// to look the way a camera of `fov` degrees would see it.
///
/// A gun drawn with a wide view is stretched out of shape and a long way off,
/// so it has a field of view of its own. Squeezing it toward the line of sight
/// by as much as the two views differ comes out the same as another camera
/// would, and needs no other camera.
pub(super) fn held_transform(camera: &Camera, offset: Vec3, angles: Angles, fov: f32) -> Mat4 {
    let spread = |fov: f32| (fov.clamp(1.0, 179.0).to_radians() * 0.5).tan();
    let squeeze = spread(camera.fov) / spread(fov);
    Pose::new(camera.position, camera.angles).to_mat4()
        * Mat4::from_scale(Vec3::new(1.0, squeeze, squeeze))
        * Pose::new(offset, angles).to_mat4()
}

/// Every copy of one static model.
pub(super) struct StaticGroup {
    pub(super) model: String,
    /// The box around the model itself.
    pub(super) bounds: Aabb,
    pub(super) copies: Vec<(Pose, u32)>,
}

/// A run of the instance buffer, all one model.
#[derive(Debug, PartialEq)]
pub(super) struct StaticRange {
    pub(super) model: String,
    pub(super) first: u32,
    pub(super) count: u32,
}

/// The static props each view can see, as one list of instances and each
/// view's ranges of it. Where each copy is given is from `eye`.
///
/// An instanced draw takes a run of the buffer, so what one view can see has
/// to lie together: each gets a list of its own, and a prop that three views
/// can see is in it three times. A view with no frustum sees everything.
pub(super) fn cull_statics(
    groups: &[StaticGroup],
    views: &[Option<Frustum>],
    eye: Vec3,
) -> (Vec<ModelInstance>, Vec<Vec<StaticRange>>) {
    // Once each, not once per view: turning a box is the expensive half.
    let boxes: Vec<Vec<Aabb>> = groups
        .iter()
        .map(|g| {
            g.copies
                .iter()
                .map(|(p, _)| p.bounds_of(g.bounds))
                .collect()
        })
        .collect();
    let mut instances = Vec::new();
    let ranges = views
        .iter()
        .map(|view| {
            let mut ranges = Vec::new();
            for (group, boxes) in groups.iter().zip(&boxes) {
                let first = instances.len() as u32;
                let seen = group
                    .copies
                    .iter()
                    .zip(boxes)
                    .filter(|(_, bounds)| in_view(view.as_ref(), bounds));
                instances.extend(
                    seen.map(|((pose, probe), _)| ModelInstance::new(from_eye(pose, eye), *probe)),
                );
                let count = instances.len() as u32 - first;
                if count > 0 {
                    ranges.push(StaticRange {
                        model: group.model.clone(),
                        first,
                        count,
                    });
                }
            }
            ranges
        })
        .collect();
    (instances, ranges)
}

/// A pose, as it is from the eye: what the GPU is given. See
/// [`Renderer::update_models`].
pub(super) fn from_eye(pose: &Pose, eye: Vec3) -> Pose {
    Pose::new(pose.origin - eye, pose.angles)
}

/// Whether any of a box is in a view. Everything is in no view at all, which
/// is what `r_novis` asks for.
pub(super) fn in_view(view: Option<&Frustum>, bounds: &Aabb) -> bool {
    view.is_none_or(|frustum| frustum.intersects_box(bounds.min, bounds.max))
}

/// The box around a model in the pose its bones are in.
///
/// Around every bone's copy of the whole model. A vertex is a blend of where
/// its bones would put it, so it cannot be outside that, whichever bones it
/// hangs from; an arm flung out of the box the model was compiled with is
/// still in this one.
pub(super) fn posed_bounds(model: Aabb, palette: &[Mat4]) -> Aabb {
    let corners = model.corners();
    let mut bounds = model;
    for bone in palette {
        for corner in corners {
            bounds.add_point(bone.transform_point3(corner));
        }
    }
    bounds
}

/// How far a prop goes before the probe it reflects is chosen again. Probes
/// are metres apart, so a foot late is not seen.
const PROBE_STEP: f32 = 16.0;

/// The probe each prop reflects, and where it was when that was chosen.
///
/// Choosing means tracing a line to probe after probe until one is in sight.
/// Most props are where they were last frame, and the rest have hardly moved.
#[derive(Default)]
pub(super) struct ProbeCache(HashMap<EntityId, (Vec3, u32)>);

impl ProbeCache {
    /// The probe for `id`, now at `origin`; asks `choose` if it has to.
    pub(super) fn get(
        &mut self,
        id: EntityId,
        origin: Vec3,
        choose: impl FnOnce(Vec3) -> u32,
    ) -> u32 {
        match self.0.get(&id) {
            Some((at, probe)) if at.distance(origin) < PROBE_STEP => *probe,
            _ => {
                let probe = choose(origin);
                self.0.insert(id, (origin, probe));
                probe
            }
        }
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_render::NO_PROBE;

    /// A view from the origin down one of the horizontal axes.
    fn looking(yaw: f32) -> Option<Frustum> {
        let camera = Camera {
            angles: Angles::new(0.0, yaw, 0.0),
            ..Default::default()
        };
        Some(camera.frustum())
    }

    #[test]
    fn what_is_held_looks_as_a_camera_of_its_own_would_see_it() {
        let eye = Camera {
            position: Vec3::new(100.0, -40.0, 64.0),
            angles: Angles::new(20.0, 130.0, 9.0),
            fov: 110.0,
            aspect: 16.0 / 9.0,
            ..Default::default()
        };
        let (offset, turned) = (Vec3::new(14.0, -6.0, -7.0), Angles::new(5.0, 10.0, 0.0));
        let own = Camera { fov: 60.0, ..eye };
        let plain =
            Pose::new(eye.position, eye.angles).to_mat4() * Pose::new(offset, turned).to_mat4();
        let held = held_transform(&eye, offset, turned, 60.0);
        for corner in Aabb::new(Vec3::splat(-4.0), Vec3::splat(4.0)).corners() {
            let ours = eye
                .view_projection()
                .project_point3(held.transform_point3(corner));
            let theirs = own
                .view_projection()
                .project_point3(plain.transform_point3(corner));
            assert!((ours - theirs).length() < 1e-3, "{ours} and {theirs}");
        }
    }

    fn crates_at(places: &[Vec3]) -> StaticGroup {
        StaticGroup {
            model: "props/crate".into(),
            bounds: Aabb::new(Vec3::splat(-16.0), Vec3::splat(16.0)),
            copies: places
                .iter()
                .map(|&at| (Pose::new(at, Angles::ZERO), NO_PROBE))
                .collect(),
        }
    }

    const AHEAD: Vec3 = Vec3::new(500.0, 0.0, 0.0);
    const BEHIND: Vec3 = Vec3::new(-500.0, 0.0, 0.0);

    fn count(ranges: &[StaticRange]) -> u32 {
        ranges.iter().map(|r| r.count).sum()
    }

    #[test]
    fn each_view_draws_the_props_in_front_of_it() {
        let groups = [crates_at(&[AHEAD, BEHIND, AHEAD * 2.0])];
        let (instances, views) = cull_statics(&groups, &[looking(0.0), looking(180.0)], Vec3::ZERO);
        assert_eq!(count(&views[0]), 2);
        assert_eq!(count(&views[1]), 1);
        // And each range really is the ones that view sees.
        let x = |r: &StaticRange| -> Vec<f32> {
            let run = r.first as usize..(r.first + r.count) as usize;
            instances[run].iter().map(|i| i.transform[3][0]).collect()
        };
        assert_eq!(x(&views[0][0]), [500.0, 1000.0]);
        assert_eq!(x(&views[1][0]), [-500.0]);
    }

    #[test]
    fn a_copy_is_drawn_where_it_is_from_the_eye() {
        let far = Vec3::new(120_000.0, -90_000.0, 64.0);
        let group = crates_at(&[far + AHEAD]);
        let (instances, _) = cull_statics(&[group], &[None], far);
        let at = instances[0].transform[3];
        assert_eq!(Vec3::new(at[0], at[1], at[2]), AHEAD);
    }

    #[test]
    fn a_model_no_view_has_is_not_drawn_at_all() {
        let (instances, views) = cull_statics(&[crates_at(&[BEHIND])], &[looking(0.0)], Vec3::ZERO);
        assert!(instances.is_empty());
        assert!(views[0].is_empty());
    }

    #[test]
    fn a_prop_half_in_view_is_drawn() {
        let seen = |x: f32, yaw: f32| {
            let mut group = crates_at(&[]);
            let pose = Pose::new(Vec3::new(x, 0.0, 0.0), Angles::new(0.0, yaw, 0.0));
            group.copies.push((pose, NO_PROBE));
            let (_, views) = cull_statics(&[group], &[looking(0.0)], Vec3::ZERO);
            count(&views[0]) == 1
        };
        // Its middle is behind the eye and its near side is not.
        assert!(seen(-8.0, 0.0));
        // From further back its side falls short, and its corner does not.
        assert!(!seen(-16.0, 0.0));
        assert!(seen(-16.0, 45.0));
    }

    #[test]
    fn a_view_of_everything_sees_everything() {
        let (_, views) = cull_statics(&[crates_at(&[AHEAD, BEHIND])], &[None], Vec3::ZERO);
        assert_eq!(count(&views[0]), 2);
    }

    #[test]
    fn an_animated_model_is_in_view_as_far_as_its_bones_reach() {
        let model = Aabb::new(Vec3::splat(-16.0), Vec3::splat(16.0));
        let reach = Mat4::from_translation(Vec3::new(100.0, 0.0, 0.0));
        let bounds = posed_bounds(model, &[Mat4::IDENTITY, reach]);
        assert_eq!(bounds.min, model.min);
        assert_eq!(bounds.max, Vec3::new(116.0, 16.0, 16.0));
    }

    #[test]
    fn a_probe_is_chosen_again_only_once_the_prop_has_gone_somewhere() {
        let mut cache = ProbeCache::default();
        let id = EntityId {
            index: 3,
            generation: 1,
        };
        let mut chosen = 0;
        let mut at = |x: f32| {
            let mut new = false;
            let probe = cache.get(id, Vec3::new(x, 0.0, 0.0), |_| {
                new = true;
                chosen += 1;
                chosen
            });
            (probe, new)
        };
        assert_eq!(at(0.0), (1, true));
        assert_eq!(at(0.0), (1, false));
        assert_eq!(at(10.0), (1, false));
        assert_eq!(at(20.0), (2, true));
        assert_eq!(at(25.0), (2, false));
    }
}
