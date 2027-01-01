// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Dynamic lights and the shadow pass.
use kerosene_rhi::wgpu;

use super::*;

/// The shadow maps and what draws into them.
pub(super) struct Shadows {
    /// Every layer, as one array the scene samples...
    pub(super) array: wgpu::TextureView,
    /// ...and each layer on its own, to render into.
    layers: Vec<wgpu::TextureView>,
    pub(super) sampler: wgpu::Sampler,
    /// One light view-projection per layer.
    views: Slots,
    /// Depth-only pipelines, by what they draw.
    world: wgpu::RenderPipeline,
    model: wgpu::RenderPipeline,
    instanced: wgpu::RenderPipeline,
}

impl Shadows {
    /// `models` and `bones` are the layouts of the slots that pose what
    /// casts the shadows.
    pub(super) fn new(
        device: &wgpu::Device,
        models: &wgpu::BindGroupLayout,
        bones: &wgpu::BindGroupLayout,
    ) -> Shadows {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow maps"),
            size: wgpu::Extent3d {
                width: SHADOW_SIZE,
                height: SHADOW_SIZE,
                depth_or_array_layers: SHADOW_LAYERS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let array = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("shadow maps"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layers = (0..SHADOW_LAYERS as u32)
            .map(|layer| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("shadow layer"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let views = Slots::new(
            device,
            "shadow views",
            SHADOW_LAYERS,
            bytemuck::bytes_of(&Mat4::IDENTITY.to_cols_array_2d()),
        );

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/shadow.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow"),
            bind_group_layouts: &[Some(&views.layout), Some(models)],
            immediate_size: 0,
        });
        let skinned_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow skinned"),
            bind_group_layouts: &[Some(&views.layout), Some(models), Some(bones)],
            immediate_size: 0,
        });

        // Only what moves a vertex: a position, and for a studio model the
        // bones it hangs from.
        const POSITION: wgpu::VertexAttribute = wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        };
        const SKINNED: [wgpu::VertexAttribute; 3] = [
            POSITION,
            wgpu::VertexAttribute {
                offset: std::mem::offset_of!(ModelVertex, bone_indices) as u64,
                shader_location: 8,
                format: wgpu::VertexFormat::Uint8x4,
            },
            wgpu::VertexAttribute {
                offset: std::mem::offset_of!(ModelVertex, bone_weights) as u64,
                shader_location: 9,
                format: wgpu::VertexFormat::Unorm8x4,
            },
        ];
        fn vertices<V>(
            attributes: &[wgpu::VertexAttribute],
        ) -> Option<wgpu::VertexBufferLayout<'_>> {
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<V>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes,
            })
        }
        let instances = Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ModelInstance>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        });

        let pipeline = |label, layout, entry, buffers: &[Option<wgpu::VertexBufferLayout<'_>>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(entry),
                    buffers,
                    compilation_options: Default::default(),
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    // Both sides: a brush wall is one-sided, and a light on
                    // its far side must still be stopped by it.
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: SHADOW_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    // Pushes the stored depth back a little, more on slopes,
                    // so a lit surface does not shadow itself in stripes.
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.5,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Shadows {
            world: pipeline(
                "shadow world",
                &layout,
                "vs_shadow",
                &[vertices::<WorldVertex>(&[POSITION])],
            ),
            model: pipeline(
                "shadow model",
                &skinned_layout,
                "vs_shadow_skinned",
                &[vertices::<ModelVertex>(&SKINNED)],
            ),
            instanced: pipeline(
                "shadow instanced",
                &layout,
                "vs_shadow_instanced",
                &[vertices::<ModelVertex>(&[POSITION]), instances],
            ),
            array,
            layers,
            // Linear with a comparison is hardware 2x2 percentage-closer
            // filtering: four depth tests, blended, for the price of one.
            sampler: clamped_sampler(
                device,
                "shadow compare",
                wgpu::MipmapFilterMode::Nearest,
                Some(wgpu::CompareFunction::LessEqual),
            ),
            views,
        }
    }
}

impl Renderer {
    /// Upload this frame's dynamic lights, their clusters and their shadow
    /// views. Before the shadow passes and the scene pass, like every other
    /// per-frame write.
    pub fn update_lights(&self, queue: &wgpu::Queue, frame: &LightFrame) {
        queue.write_buffer(&self.lights_buffer, 0, bytemuck::bytes_of(&frame.uniform));
        queue.write_buffer(
            &self.clusters_buffer,
            0,
            bytemuck::bytes_of(&frame.clusters),
        );
        self.shadows.views.write(
            queue,
            0,
            frame
                .shadow_views
                .iter()
                .map(|(view, _)| view.to_cols_array_2d()),
            &mut Vec::new(),
        );
    }

    /// Begin rendering shadow layer `layer`: depth only, cleared to far.
    pub fn begin_shadow_pass<'e>(
        &'e self,
        encoder: &'e mut wgpu::CommandEncoder,
        layer: usize,
    ) -> wgpu::RenderPass<'e> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadows.layers[layer.min(SHADOW_LAYERS - 1)],
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    /// Draw world or brush-model surfaces into a shadow layer, at the pose in
    /// model slot `model` (0 for the world). Sky casts no shadow.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_world_shadow<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        layer: usize,
        resources: &'a MapResources,
        mesh: &WorldMesh,
        surfaces: &[u32],
        model: usize,
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        if surfaces.is_empty() {
            return stats;
        }
        pass.set_pipeline(&self.shadows.world);
        pass.set_bind_group(
            0,
            &self.shadows.views.bind_group,
            &[self.shadows.views.offset(layer)],
        );
        pass.set_bind_group(1, &self.models.bind_group, &[self.models.offset(model)]);
        pass.set_vertex_buffer(0, resources.vertices.slice(..));
        pass.set_index_buffer(resources.indices.slice(..), wgpu::IndexFormat::Uint32);

        // Depth only, so the material does not matter and any two surfaces
        // adjacent in the index buffer are one draw.
        let mut run: Option<(u32, u32)> = None;
        for &index in surfaces {
            let Some(surface) = mesh.surfaces.get(index as usize) else {
                continue;
            };
            if surface.flags & surf::SKY != 0 {
                continue;
            }
            run = match run {
                Some((first, count)) if first + count == surface.first_index => {
                    Some((first, count + surface.index_count))
                }
                other => {
                    if let Some((f, c)) = other {
                        pass.draw_indexed(f..f + c, 0, 0..1);
                        stats.draw_calls += 1;
                    }
                    Some((surface.first_index, surface.index_count))
                }
            };
            stats.triangles += (surface.index_count / 3) as usize;
        }
        if let Some((f, c)) = run {
            pass.draw_indexed(f..f + c, 0, 0..1);
            stats.draw_calls += 1;
        }
        stats
    }

    /// Draw a studio model into a shadow layer, at the pose in model slot
    /// `slot`.
    pub fn draw_studio_shadow<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        layer: usize,
        gpu_model: &'a GpuModel,
        slot: usize,
        bones: usize,
    ) {
        if gpu_model.meshes.is_empty() {
            return;
        }
        pass.set_pipeline(&self.shadows.model);
        pass.set_bind_group(
            0,
            &self.shadows.views.bind_group,
            &[self.shadows.views.offset(layer)],
        );
        pass.set_bind_group(1, &self.models.bind_group, &[self.models.offset(slot)]);
        pass.set_bind_group(2, &self.bones.bind_group, &[self.bones.offset(bones)]);
        pass.set_vertex_buffer(0, gpu_model.vertex_buffer.slice(..));
        pass.set_index_buffer(gpu_model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for &(first, count, _) in &gpu_model.meshes {
            pass.draw_indexed(first..first + count, 0, 0..1);
        }
    }

    /// [`Renderer::draw_studio_instances`], into a shadow layer.
    pub fn draw_studio_shadow_instances<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        layer: usize,
        gpu_model: &'a GpuModel,
        first: u32,
        count: u32,
    ) {
        let Some(instances) = &self.instance_buffer else {
            return;
        };
        if gpu_model.meshes.is_empty() || count == 0 {
            return;
        }
        pass.set_pipeline(&self.shadows.instanced);
        pass.set_bind_group(
            0,
            &self.shadows.views.bind_group,
            &[self.shadows.views.offset(layer)],
        );
        pass.set_bind_group(1, &self.models.bind_group, &[0]);
        pass.set_vertex_buffer(0, gpu_model.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, instances.slice(..));
        pass.set_index_buffer(gpu_model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for &(index_first, index_count, _) in &gpu_model.meshes {
            pass.draw_indexed(
                index_first..index_first + index_count,
                0,
                first..first + count,
            );
        }
    }
}
