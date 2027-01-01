// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Which of a compiled world's triangles to draw.
//!
//! The compiler has done the rest: a [`World`] holds its triangles as a GPU
//! takes them, in [`Chunk`]s sorted so that neighbours in the file are
//! neighbours in the draw. All that is left for a frame is to leave out the
//! chunks that cannot be seen, which is what a [`View`] is for.

use crate::camera::Frustum;
use kerosene_math::{Pose, Vec3};
pub use kerosene_world::{Chunk, NO_PAGE, NO_PROBE, Vertex, World};
use kerosene_world::{surf, vis};

/// The chunks of a section that belong to no entity, in the order to draw
/// them.
pub fn section_chunks(world: &World, section: usize) -> Vec<u32> {
    let (first, chunks) = world.model_chunks(0);
    chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| c.section as usize == section)
        .map(|(i, _)| (first + i) as u32)
        .collect()
}

/// The chunks of an entity's model, in the order to draw them.
pub fn model_chunks(world: &World, model: usize) -> Vec<u32> {
    let (first, chunks) = world.model_chunks(model);
    (first as u32..(first + chunks.len()) as u32).collect()
}

/// Whether a chunk is sky, and so a hole in the world and not a thing in it.
pub fn is_sky(world: &World, chunk: &Chunk) -> bool {
    let material = world.materials.get(chunk.material as usize);
    material.is_some_and(|m| m.flags & surf::SKY != 0)
}

/// Where the light on a chunk comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    /// It was baked: see [`Chunk::page`].
    Baked,
    /// From nowhere, and it is drawn at full brightness: its material takes
    /// none, or Radiance has yet to run.
    None,
    /// From wherever it has been put, as on a prop: it is part of a prefab.
    AsProp,
}

/// Where the light on a chunk comes from.
pub fn light_of(world: &World, chunk: &Chunk) -> Light {
    let page = world.lightmaps.get(chunk.page as usize);
    if page.is_some_and(|p| !p.texels.is_empty()) {
        return Light::Baked;
    }
    let material = world.materials.get(chunk.material as usize);
    let takes_it = material.is_some_and(|m| m.flags & surf::NOLIGHT == 0);
    match world.is_prefab() && takes_it {
        true => Light::AsProp,
        false => Light::None,
    }
}

/// What can be seen from somewhere, looking some way.
///
/// Two things are asked of each chunk, and both matter: whether it faces any
/// of the space that can be seen from here, which leaves out whole rooms, and
/// whether it is in front of the camera, which leaves out what is behind it.
/// Neither covers for the other.
#[derive(Clone, Debug, Default)]
pub struct View {
    /// A bit for each cluster that can be seen; `None` for all of them.
    seen: Option<Vec<u8>>,
    frustum: Option<Frustum>,
}

impl View {
    /// From a camera, or a light, at `eye`.
    pub fn new(world: &World, eye: Vec3, frustum: Frustum) -> View {
        View {
            seen: world.visible_from(world.cluster_at(eye)),
            frustum: Some(frustum),
        }
    }

    /// Everything, wherever it is: `r_novis`.
    pub fn everything() -> View {
        View::default()
    }

    /// Those of `chunks` that can be seen, in the order they came.
    ///
    /// For the world's own chunks. An entity's are wherever it has moved to:
    /// see [`View::sees_model`].
    pub fn chunks(&self, world: &World, chunks: &[u32]) -> Vec<u32> {
        let sees = |&&i: &&u32| {
            let chunk = &world.chunks[i as usize];
            let cells = world.cells_of(chunk);
            let open = self.seen.as_ref().is_none_or(|row| {
                // One that faces nowhere known is never left out.
                cells.is_empty() || cells.iter().any(|&c| vis::row_test(row, c as usize))
            });
            open && self.frustum.as_ref().is_none_or(|f| {
                let bounds = chunk.bounds();
                f.intersects_box(bounds.min, bounds.max)
            })
        };
        chunks.iter().filter(sees).copied().collect()
    }

    /// Whether an entity's model, where it has got to, could be on screen.
    ///
    /// By the frustum only. There are a handful of them in a level and they
    /// are what the player walks up to and presses buttons on: to leave one
    /// out wrongly costs far more than to draw it.
    pub fn sees_model(&self, world: &World, model: usize, pose: Pose) -> bool {
        let (_, chunks) = world.model_chunks(model);
        if chunks.is_empty() {
            return false;
        }
        // The box around the turned box, which is not the turned box: a
        // frustum is asked about boxes that are square to the world.
        let bounds = pose.bounds_of(world.models[model].bounds());
        let frustum = self.frustum.as_ref();
        frustum.is_none_or(|f| f.intersects_box(bounds.min, bounds.max))
    }
}

#[cfg(test)]
mod tests;
