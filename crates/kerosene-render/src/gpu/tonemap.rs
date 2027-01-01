// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The last pass over the scene: from HDR to what the display shows.
use kerosene_rhi::wgpu;

use super::*;

/// What folds the HDR scene down into the swapchain image.
pub(super) struct ToneMap {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    buffer: wgpu::Buffer,
}

impl ToneMap {
    /// `format` is the swapchain's.
    pub(super) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> ToneMap {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tonemap"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/tonemap.wgsl").into()),
        });
        // The pass reads the resolved scene by texel, since the source and the
        // target are the same size. The bloom is half that, so it is sampled.
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tonemap"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::TextureSampleType::Float { filterable: false },
                    wgpu::TextureViewDimension::D2,
                ),
                uniform_entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    std::mem::size_of::<ToneMapUniform>(),
                ),
                texture_entry(
                    2,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
                sampler_entry(3, wgpu::SamplerBindingType::Filtering),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tonemap"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tonemap"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_tonemap"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        ToneMap {
            pipeline,
            layout,
            buffer: uniform_buffer(device, "tonemap", &ToneMapUniform::default()),
        }
    }

    /// The group that reads `scene` and its `bloom`, remade whenever they are.
    pub(super) fn bind(
        &self,
        device: &wgpu::Device,
        scene: &wgpu::TextureView,
        bloom: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        use wgpu::BindingResource::{Sampler, TextureView};
        let resources = [
            TextureView(scene),
            self.buffer.as_entire_binding(),
            TextureView(bloom),
            Sampler(sampler),
        ];
        let entries: Vec<wgpu::BindGroupEntry> = (0u32..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tonemap"),
            layout: &self.layout,
            entries: &entries,
        })
    }
}

/// How a finished frame is put on the display.
#[derive(Clone, Copy, Debug)]
pub struct Display {
    /// Multiplies the scene before the curve: overall brightness.
    pub exposure: f32,
    pub curve: ToneMapOperator,
    /// See [`ToneMapUniform::gamma`].
    pub gamma: f32,
    /// How much light spreads from what is bright, 0 to 1. At 0 the bloom
    /// passes are not run at all.
    pub bloom: f32,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            exposure: 1.0,
            curve: ToneMapOperator::default(),
            gamma: 1.0,
            bloom: 0.0,
        }
    }
}

impl Renderer {
    /// Say how the next [`Renderer::tonemap`] puts the frame on the display.
    pub fn update_display(&mut self, queue: &wgpu::Queue, display: &Display) {
        let uniform = ToneMapUniform {
            exposure: display.exposure.max(0.0),
            curve: display.curve as u32,
            gamma: display.gamma.clamp(0.1, 4.0),
            bloom: display.bloom.clamp(0.0, 1.0),
        };
        self.blooming = uniform.bloom > 0.0;
        queue.write_buffer(&self.tone_map.buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Fold the HDR scene down into `output`, the swapchain image.
    ///
    /// The bloom is made first, if there is to be any. Overwrites all of
    /// `output`; anything drawn after this -- the UI --
    /// loads what it leaves.
    pub fn tonemap(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        let Some(targets) = &self.targets else {
            return;
        };
        if self.blooming {
            self.bloom.run(encoder, &targets.bloom);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tonemap"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Every pixel is written, so there is nothing to load.
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.tone_map.pipeline);
        pass.set_bind_group(0, &targets.tonemap_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
