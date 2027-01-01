// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The renderer.
//!
//! Draws a compiled world with its baked lighting. *What* to draw is mostly
//! settled long before anything reaches the GPU, by what the level's own
//! visibility data says can be seen.
//!
//! Each frame:
//!
//! 1. Find which cell of open space the viewer is in.
//! 2. Take its row: a bit for each cell that can possibly be seen from it.
//! 3. Keep the chunks that face one of those and are in front of the camera.
//! 4. Draw them, neighbours of one material together.
//!
//! Steps 1-3 are pure logic over data structures ([`mesh::View`]) and are
//! tested without a GPU. Step 4 is a thin wgpu layer in [`gpu`].
use kerosene_rhi::wgpu;

pub mod gpu;
pub mod ui;

// The CPU-side data the renderer draws lives in `kerosene-scene`; these
// re-exports keep the paths callers already use.
pub use kerosene_scene::{Fog, brdf, camera, decals, lights, mesh, probes};

pub use camera::{Camera, Frustum, vertical_fov};
pub use mesh::{NO_PROBE, View};

/// A lightmap's texel format.
///
/// Shared-exponent float: three 9-bit mantissas and one 5-bit exponent in 32
/// bits. Light is HDR by nature -- a lamp against a wall bakes to many times
/// what a lit floor does -- and squeezed into 8-bit unorm it would be
/// compressed once there and again by the frame's own tone-mapper. This keeps
/// it linear in the same four bytes a texel, and every GPU wgpu runs on can
/// filter it.
pub const LIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgb9e5Ufloat;

/// Statistics for a frame, for the `r_speeds`-style overlay.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStats {
    /// Chunks of the world, and how many of them were drawn.
    pub surfaces_drawn: usize,
    pub surfaces_total: usize,
    pub triangles: usize,
    pub draw_calls: usize,
    /// The cell the viewer is in, if they are in the world.
    pub cluster: Option<u16>,
    /// Dynamic lights drawn, and shadow layers rendered for them.
    pub lights: usize,
    pub shadow_views: usize,
    /// Props in the map, and how many of them the camera's view had in it.
    pub props_total: usize,
    pub props_drawn: usize,
}

/// What one draw came to, added to a frame's.
impl std::ops::AddAssign for FrameStats {
    fn add_assign(&mut self, drawn: FrameStats) {
        self.surfaces_drawn += drawn.surfaces_drawn;
        self.triangles += drawn.triangles;
        self.draw_calls += drawn.draw_calls;
    }
}

impl FrameStats {
    /// Fraction of the world's surfaces that were culled away.
    pub fn culled_fraction(&self) -> f32 {
        if self.surfaces_total == 0 {
            return 0.0;
        }
        1.0 - self.surfaces_drawn as f32 / self.surfaces_total as f32
    }
}
