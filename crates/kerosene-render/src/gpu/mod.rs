// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The wgpu layer.
//!
//! Deliberately thin: every decision about *what* to draw has already been
//! made by a [`crate::mesh::View`], so this is buffer management, pipeline
//! setup, and a draw loop.
//!
//! Materials each get their own bind group, and the world's chunks arrive
//! sorted by material, so the loop rebinds only when something changes.

use crate::Fog;
use crate::FrameStats;
use crate::LIGHT_FORMAT;
use crate::camera::Camera;
use crate::lights::{ClusterMasks, LightFrame, LightsUniform, SHADOW_LAYERS, SHADOW_SIZE};
use crate::mesh::{self, NO_PROBE, Vertex, World};
use crate::probes::ProbeChain;
use bytemuck::{Pod, Zeroable};
use kerosene_asset::Model;
use kerosene_material::upload_rgba_format;
pub use kerosene_material::{
    GpuMaterial, MAP_BINDING_BASE, MAP_COUNT, MAP_KINDS, MATERIAL_ALPHA_TEST, MATERIAL_TRANSLUCENT,
    MaterialMode, MaterialUniform, Materials,
};
use kerosene_math::light::Around;
use kerosene_math::{Mat4, Pose, Vec3};
use kerosene_rhi::wgpu::util::DeviceExt;
use kerosene_vfs::Vfs;
use std::collections::HashMap;
use std::sync::Arc;

mod bindings;
mod bloom;
mod decals;
mod draw;
mod frame;
mod map;
mod model;
mod pipelines;
mod probes;
mod renderer;
mod shadow;
mod slots;
#[cfg(test)]
mod tests;
mod tonemap;
mod uniforms;

use bindings::*;
use bloom::{Bloom, BloomChain};
pub use decals::*;
pub use map::*;
pub use model::*;
pub use pipelines::*;
pub use probes::*;
pub use renderer::*;
use shadow::Shadows;
use slots::Slots;
pub use tonemap::Display;
use tonemap::ToneMap;
pub use uniforms::*;
