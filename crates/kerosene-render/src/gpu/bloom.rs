// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Bloom: the glow around what is brighter than the picture can show.
use kerosene_rhi::wgpu;

use super::*;

/// The most times the scene is halved. Six from 1080p ends at a row of
/// sixteen pixels, and a glow about a third of the screen wide.
const MAX_LEVELS: u32 = 6;

/// How many halvings a target this size gets: until a side would be too short
/// to blur.
pub(super) fn levels_for(width: u32, height: u32) -> u32 {
    let side = width.min(height);
    (1..=MAX_LEVELS)
        .take_while(|level| side >> level >= 4)
        .last()
        .unwrap_or(1)
}

/// The passes that spread the light. See `shaders/bloom.wgsl`.
pub(super) struct Bloom {
    layout: wgpu::BindGroupLayout,
    pub(super) sampler: wgpu::Sampler,
    /// Scene to the first level, which also steadies single bright pixels.
    first: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
}

/// One size of window's worth of halved scenes.
pub(super) struct BloomChain {
    /// Each level to draw into, half the size of the one before.
    levels: Vec<wgpu::TextureView>,
    /// What reads the scene, and what reads each level.
    read_scene: wgpu::BindGroup,
    read_level: Vec<wgpu::BindGroup>,
}

impl BloomChain {
    /// Where the spread light ends up.
    pub(super) fn result(&self) -> &wgpu::TextureView {
        &self.levels[0]
    }
}

impl Bloom {
    pub(super) fn new(device: &wgpu::Device) -> Bloom {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bloom"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/bloom.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bloom"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(1, wgpu::SamplerBindingType::Filtering),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bloom"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fullscreen"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Bloom {
            first: pipeline("fs_first", None),
            down: pipeline("fs_down", None),
            up: pipeline("fs_up", Some(wgpu::BlendState::ALPHA_BLENDING)),
            sampler: clamped_sampler(device, "bloom", wgpu::MipmapFilterMode::Nearest, None),
            layout,
        }
    }

    /// The chain for a scene of this size.
    pub(super) fn chain(
        &self,
        device: &wgpu::Device,
        scene: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> BloomChain {
        let count = levels_for(width, height);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bloom"),
            size: wgpu::Extent3d {
                width: (width / 2).max(1),
                height: (height / 2).max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let levels: Vec<wgpu::TextureView> = (0..count)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("bloom level"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let read = |view| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bloom"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            })
        };
        BloomChain {
            read_scene: read(scene),
            read_level: levels.iter().map(read).collect(),
            levels,
        }
    }

    /// Fill `chain` from the scene it was made for.
    pub(super) fn run(&self, encoder: &mut wgpu::CommandEncoder, chain: &BloomChain) {
        let mut draw = |label, pipeline, from: &wgpu::BindGroup, to: usize, load| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &chain.levels[to],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, from, &[]);
            pass.draw(0..3, 0..1);
        };
        // Every pixel of a level is written on the way down, so there is
        // nothing to load; on the way up the glow goes over what is there.
        let fresh = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        draw("bloom first", &self.first, &chain.read_scene, 0, fresh);
        for level in 1..chain.levels.len() {
            let from = &chain.read_level[level - 1];
            draw("bloom down", &self.down, from, level, fresh);
        }
        for level in (1..chain.levels.len()).rev() {
            let from = &chain.read_level[level];
            draw("bloom up", &self.up, from, level - 1, wgpu::LoadOp::Load);
        }
    }
}
