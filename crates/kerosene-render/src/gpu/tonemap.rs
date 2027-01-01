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
        // The pass reads the resolved scene by texel, so it needs no sampler:
        // the source and the target are the same size.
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

    /// The group that reads `scene`, remade whenever the scene target is.
    pub(super) fn bind(&self, device: &wgpu::Device, scene: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tonemap"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.buffer.as_entire_binding(),
                },
            ],
        })
    }
}

impl Renderer {
    /// Set the exposure and curve the next [`Renderer::tonemap`] applies.
    pub fn update_tonemap(&self, queue: &wgpu::Queue, exposure: f32, operator: ToneMapOperator) {
        self.update_display(queue, exposure, operator, 1.0);
    }

    /// [`update_tonemap`](Renderer::update_tonemap), with a gamma adjustment
    /// for the display: see [`ToneMapUniform::gamma`].
    pub fn update_display(
        &self,
        queue: &wgpu::Queue,
        exposure: f32,
        operator: ToneMapOperator,
        gamma: f32,
    ) {
        let uniform = ToneMapUniform {
            exposure: exposure.max(0.0),
            curve: operator as u32,
            gamma: gamma.clamp(0.1, 4.0),
            ..Default::default()
        };
        queue.write_buffer(&self.tone_map.buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Fold the HDR scene down into `output`, the swapchain image.
    ///
    /// Overwrites all of `output`; anything drawn after this -- the UI --
    /// loads what it leaves.
    pub fn tonemap(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        let Some(targets) = &self.targets else {
            return;
        };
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
