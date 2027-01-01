// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What the shaders' bind groups are made of.
use kerosene_rhi::wgpu;

use super::*;

/// A uniform buffer of `size` bytes at `binding`.
pub(super) fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    size: usize,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size as u64),
        },
        count: None,
    }
}

/// A single-sampled texture the fragment shader reads at `binding`.
pub(super) fn texture_entry(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

/// A sampler the fragment shader uses at `binding`.
pub(super) fn sampler_entry(
    binding: u32,
    kind: wgpu::SamplerBindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(kind),
        count: None,
    }
}

/// Group 0 of the scene shaders: everything a frame's draws share. See
/// [`Renderer::create_frame_bind_group`], which fills it.
pub(super) fn frame_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::{SamplerBindingType, ShaderStages, TextureViewDimension};
    let filterable = wgpu::TextureSampleType::Float { filterable: true };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("frame"),
        entries: &[
            uniform_entry(
                0,
                ShaderStages::VERTEX_FRAGMENT,
                std::mem::size_of::<CameraUniform>(),
            ),
            // The section's lightmap atlas.
            texture_entry(1, filterable, TextureViewDimension::D2),
            sampler_entry(2, SamplerBindingType::Filtering),
            // The map's cubemap probes, six layers each.
            texture_entry(3, filterable, TextureViewDimension::D2Array),
            sampler_entry(4, SamplerBindingType::Filtering),
            // Dynamic lights, then the cluster masks that say which of them
            // each part of the view can see.
            uniform_entry(
                5,
                ShaderStages::FRAGMENT,
                std::mem::size_of::<LightsUniform>(),
            ),
            uniform_entry(
                6,
                ShaderStages::FRAGMENT,
                std::mem::size_of::<ClusterMasks>(),
            ),
            // The shadow maps, compared in hardware.
            texture_entry(
                7,
                wgpu::TextureSampleType::Depth,
                TextureViewDimension::D2Array,
            ),
            sampler_entry(8, SamplerBindingType::Comparison),
        ],
    })
}

/// A sampler that blends between texels and stops at the edge. A lightmap
/// patch that wrapped would sample whatever was packed on the far side of the
/// atlas, and a cube face its own far edge.
pub(super) fn clamped_sampler(
    device: &wgpu::Device,
    label: &str,
    mipmap_filter: wgpu::MipmapFilterMode,
    compare: Option<wgpu::CompareFunction>,
) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter,
        compare,
        ..Default::default()
    })
}

/// A uniform buffer holding `contents`, to be rewritten each frame.
pub(super) fn uniform_buffer<T: Pod>(
    device: &wgpu::Device,
    label: &str,
    contents: &T,
) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(contents),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    })
}
