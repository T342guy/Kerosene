// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Clip, carve, hollow, rotate, flip and align, on whatever is selected.
//!
//! The geometry itself is in `kerosene_map` ([`Mesh::clip`] and friends);
//! this is the part that knows what a selection is -- which meshes it
//! covers, that an entity's meshes go with it, that one which is only a place
//! turns with the rest -- and that every one of these is one undo step.

use super::{Document, move_origin};
use kerosene_map::{EditError, Mesh};
use kerosene_math::{Aabb, Plane, Quat, Vec3};

/// Which side of the clipping plane to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ClipMode {
    /// Keep what is in front of the plane (the side its normal points to).
    Front,
    /// Keep what is behind it.
    Back,
    /// Keep both, as two meshes.
    #[default]
    Both,
}

impl ClipMode {
    pub fn next(self) -> ClipMode {
        match self {
            ClipMode::Both => ClipMode::Front,
            ClipMode::Front => ClipMode::Back,
            ClipMode::Back => ClipMode::Both,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ClipMode::Front => "keep front",
            ClipMode::Back => "keep back",
            ClipMode::Both => "keep both",
        }
    }
}

impl Document {
    /// Replace each selected mesh with what `cut` makes of it. Returns how
    /// many pieces there are now.
    ///
    /// It is all worked out before anything changes, so that what cannot be
    /// done to one of them is done to none, and leaves nothing to undo.
    fn cut_selected(
        &mut self,
        label: &str,
        cut: impl Fn(&Mesh) -> Result<Vec<Mesh>, EditError>,
    ) -> Result<usize, EditError> {
        let mut swaps = Vec::new();
        for id in self.selected_mesh_ids() {
            if let Some(mesh) = self.map.find_mesh(id) {
                swaps.push((id, cut(mesh)?));
            }
        }
        if swaps.is_empty() {
            return Err(EditError::Nothing);
        }
        Ok(self.apply(label, |doc| doc.swap_meshes(swaps)))
    }

    /// Cut every selected mesh along `plane`. Returns how many pieces there
    /// are now: none if nothing was selected.
    pub fn clip_selection(&mut self, plane: Plane, mode: ClipMode) -> usize {
        let cut = self.cut_selected("clip", |mesh| {
            let (behind, front) = mesh.clip(&plane);
            Ok(match mode {
                ClipMode::Both => behind.into_iter().chain(front).collect(),
                ClipMode::Front => front.into_iter().collect(),
                ClipMode::Back => behind.into_iter().collect(),
            })
        });
        cut.unwrap_or(0)
    }

    /// Take the world's selected meshes out of every other visible one they
    /// reach into, then delete them. Returns how many were carved; if that is
    /// none, they stay.
    pub fn carve_selection(&mut self) -> Result<usize, EditError> {
        let world = self.map.world.id;
        let (carvers, rest): (Vec<&Mesh>, Vec<&Mesh>) = self
            .visible_meshes()
            .filter(|(owner, _)| owner.id == world)
            .map(|(_, mesh)| mesh)
            .partition(|mesh| self.selection.meshes.contains(&mesh.id));
        if carvers.is_empty() {
            return Err(EditError::Nothing);
        }
        let mut swaps = Vec::new();
        for mesh in rest {
            if !carvers.iter().any(|carver| mesh.reaches_into(carver)) {
                continue;
            }
            let mut pieces = vec![mesh.clone()];
            for carver in &carvers {
                let mut left = Vec::new();
                for piece in &pieces {
                    left.extend(piece.subtract(carver)?);
                }
                pieces = left;
            }
            swaps.push((mesh.id, pieces));
        }
        let carved = swaps.len();
        if carved == 0 {
            return Ok(0);
        }
        swaps.extend(carvers.iter().map(|carver| (carver.id, Vec::new())));
        self.apply("carve", |doc| doc.swap_meshes(swaps));
        Ok(carved)
    }

    /// Turn each selected mesh into walls.
    pub fn hollow_selection(&mut self, thickness: f32) -> Result<usize, EditError> {
        self.cut_selected("hollow", |mesh| mesh.hollow(thickness))
    }

    /// Turn the selection about a point.
    pub fn rotate_selection(&mut self, pivot: Vec3, rotation: Quat) {
        if self.selection.is_empty() || rotation == Quat::IDENTITY {
            return;
        }
        self.change_selected(
            "rotate",
            |mesh| mesh.rotate(pivot, rotation),
            |entity| {
                move_origin(entity, |origin| pivot + rotation * (origin - pivot));
                // A turn about the up axis is a yaw; anything else has no
                // honest expression in pitch/yaw/roll for every class, so the
                // entity keeps facing the way it did.
                let (axis, angle) = rotation.to_axis_angle();
                if axis.z.abs() > 0.999 && entity.has("angles") {
                    let mut angles = entity.angles();
                    angles.yaw += angle.to_degrees() * axis.z.signum();
                    entity.set_angles(angles);
                }
            },
        );
    }

    /// Mirror the selection across its centre, along one axis.
    pub fn flip_selection(&mut self, axis: usize) {
        let Some(centre) = self.selection_centre() else {
            return;
        };
        let mut factor = Vec3::ONE;
        factor[axis] = -1.0;
        self.scale_selected("flip", centre, factor);
    }

    /// Move the selection so its lowest corner sits on the grid.
    pub fn align_selection_to_grid(&mut self) -> Vec3 {
        let Some(bounds) = self.selection_bounds() else {
            return Vec3::ZERO;
        };
        let grid = self.grid.size;
        let target = (bounds.min / grid).round() * grid;
        let delta = target - bounds.min;
        if delta.length() < 1e-4 {
            return Vec3::ZERO;
        }
        let snap = std::mem::replace(&mut self.grid.snap, false);
        self.move_selection(delta);
        self.grid.snap = snap;
        delta
    }

    /// The bounds of the selection, for a pivot.
    pub fn selection_centre(&self) -> Option<Vec3> {
        self.selection_bounds().as_ref().map(Aabb::center)
    }
}
