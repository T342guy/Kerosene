// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Camera and model uniforms, and the draw calls.
use kerosene_rhi::wgpu;

use super::*;
use crate::mesh::Light;

impl Renderer {
    pub fn update_camera(&self, queue: &wgpu::Queue, uniform: &CameraUniform) {
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(uniform));
    }

    /// Tell the GPU where each entity's model has got to.
    ///
    /// Written once per frame, before the pass, because a buffer written
    /// during a pass is not read by the draws in it -- every draw would see
    /// whichever value was written last, and the doors would all move
    /// together.
    ///
    /// What they are relative to is the caller's to choose, so long as the
    /// camera, the lights and everything else a frame has is relative to the
    /// same. The engine has the eye at the origin: what is near it is then
    /// where it should be to the last bit, however large the world is.
    pub fn update_models(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, poses: &[Pose]) {
        let entries: Vec<ModelUniform> = poses.iter().map(|&p| p.into()).collect();
        self.update_model_uniforms(device, queue, &entries);
    }

    /// [`Renderer::update_models`], with what lights each slot as well.
    pub fn update_model_uniforms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entries: &[ModelUniform],
    ) {
        self.models.write(device, queue, 0, entries.iter().copied());
    }

    /// Draw one uploaded studio model, at the pose in model slot `slot`.
    ///
    /// Physics props and other dynamic models are drawn through here: the
    /// geometry comes from a `.kmdl` and not from the level, and the transform
    /// from the same model buffer as a door's.
    ///
    /// `bones` is the palette slot from [`Renderer::update_palettes`] -- 0,
    /// the identity, for a model that is not animated.
    pub fn draw_studio_model(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_bind_group: &wgpu::BindGroup,
        gpu_model: &GpuModel,
        slot: usize,
        bones: usize,
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        if gpu_model.meshes.is_empty() {
            return stats;
        }

        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_bind_group(2, &self.models.bind_group, &[self.models.offset(slot)]);
        pass.set_bind_group(3, &self.bones.bind_group, &[self.bones.offset(bones)]);
        pass.set_vertex_buffer(0, gpu_model.vertex_buffer.slice(..));
        pass.set_index_buffer(gpu_model.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_pipeline(&self.pipelines[&PipelineKey::from(Pass::Model)]);

        let mut current_material = u32::MAX;
        for &(first, count, material) in &gpu_model.meshes {
            if material != current_material
                && let Some(m) = gpu_model.materials.get(material as usize)
            {
                pass.set_bind_group(1, &m.group, &[]);
                current_material = material;
            }
            pass.draw_indexed(first..first + count, 0, 0..1);
            stats.draw_calls += 1;
            stats.triangles += (count / 3) as usize;
        }
        stats
    }

    /// Draw a studio model in front of everything the scene pass draws, no
    /// matter what is nearer: what the player is holding, which would
    /// otherwise go into every wall they walked up to.
    ///
    /// It gets the nearest tenth of the depth range to itself, so it still
    /// hides its own far side. Anything drawn later is behind it too.
    pub fn draw_view_model(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_bind_group: &wgpu::BindGroup,
        gpu_model: &GpuModel,
        slot: usize,
    ) -> FrameStats {
        let Some(targets) = &self.targets else {
            return FrameStats::default();
        };
        let (width, height) = (targets.width as f32, targets.height as f32);
        pass.set_viewport(0.0, 0.0, width, height, 0.9, 1.0);
        let stats = self.draw_studio_model(pass, frame_bind_group, gpu_model, slot, 0);
        pass.set_viewport(0.0, 0.0, width, height, 0.0, 1.0);
        stats
    }

    /// Draw debug wireframe lines.
    ///
    /// `vertex_buffer` holds [`LineVertex`] pairs (two vertices per segment)
    /// and `vertex_count` is how many to draw. The caller uploads the buffer
    /// once per frame; the debug overlay is small and changes every frame.
    pub fn draw_lines(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_bind_group: &wgpu::BindGroup,
        vertex_buffer: &wgpu::Buffer,
        vertex_count: u32,
    ) {
        if vertex_count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipelines[&PipelineKey::from(Pass::Lines)]);
        pass.set_bind_group(0, frame_bind_group, &[]);
        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
        pass.draw(0..vertex_count, 0..1);
    }

    /// Everything a frame's draws share for one page of the lightmap: the
    /// camera, that page, and the level's probes.
    pub fn create_frame_bind_group(
        &self,
        device: &wgpu::Device,
        lightmap_view: &wgpu::TextureView,
        probes: &GpuProbes,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame"),
            layout: &self.frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(lightmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.lightmap_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&probes.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.probe_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: self.lights_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.clusters_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&self.shadows.array),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.shadows.sampler),
                },
            ],
        })
    }

    /// Draw `chunks` of a section, at the pose in model slot `model`, less
    /// those that can be seen through.
    ///
    /// They should be in the order the file has them, which is by material:
    /// those that are neighbours in it are one draw call.
    pub fn draw_world(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        world: &World,
        resources: &MapResources,
        chunks: &[u32],
        model: usize,
    ) -> FrameStats {
        let solid = chunks.iter().copied().filter(|&i| {
            let material = world.chunks[i as usize].material;
            !resources.material_mode(material).translucent
        });
        self.draw_chunks(pass, world, resources, solid, model)
    }

    /// Draw those of `chunks` that [`draw_world`](Renderer::draw_world) left
    /// out, farthest from `eye` first. Call it after everything solid, so
    /// that glass is blended over what is behind it.
    ///
    /// `eye` is in the chunks' own space: for a door, where the camera is
    /// from the door.
    ///
    /// Each pane goes by its middle. Two that cross each other can still come
    /// out in the wrong order, which is the usual price.
    pub fn draw_world_translucent(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        world: &World,
        resources: &MapResources,
        chunks: &[u32],
        model: usize,
        eye: Vec3,
    ) -> FrameStats {
        let mut glass: Vec<(f32, u32)> = chunks
            .iter()
            .map(|&i| (&world.chunks[i as usize], i))
            .filter(|(c, _)| resources.material_mode(c.material).translucent)
            .map(|(c, i)| (c.bounds().center().distance_squared(eye), i))
            .collect();
        glass.sort_by(|a, b| b.0.total_cmp(&a.0));
        self.draw_chunks(
            pass,
            world,
            resources,
            glass.into_iter().map(|(_, i)| i),
            model,
        )
    }

    fn draw_chunks(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        world: &World,
        resources: &MapResources,
        chunks: impl Iterator<Item = u32>,
        model: usize,
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        // What the last chunk was drawn with, and those drawn with the same
        // that have yet to be: they are one run of the index buffer.
        let mut bound: Option<(Pass, u32, u32)> = None;
        let mut run = 0..0;

        for index in chunks {
            let chunk = &world.chunks[index as usize];
            let Some(material) = resources.material(chunk.material) else {
                continue;
            };
            let mode = material.mode;
            let how = match (mesh::light_of(world, chunk), mode) {
                _ if mesh::is_sky(world, chunk) => Pass::Sky,
                (Light::Baked, m) if m.translucent => Pass::Translucent,
                (Light::Baked, m) if m.two_sided => Pass::WorldTwoSided,
                (Light::Baked, _) => Pass::World,
                (Light::None, m) if m.translucent => Pass::TranslucentUnlit,
                (Light::None, m) if m.two_sided => Pass::UnlitTwoSided,
                (Light::None, _) => Pass::Unlit,
                (Light::AsProp, m) if m.translucent => Pass::TranslucentLoose,
                (Light::AsProp, m) if m.two_sided => Pass::LooseTwoSided,
                (Light::AsProp, _) => Pass::Loose,
            };
            let wanted = (how, chunk.page, chunk.material);
            if bound != Some(wanted) || run.end != chunk.first_index {
                flush(pass, &mut run, &mut stats);
            }
            if bound.is_none() {
                pass.set_bind_group(2, &self.models.bind_group, &[self.models.offset(model)]);
                pass.set_vertex_buffer(0, resources.vertices.slice(..));
                pass.set_index_buffer(resources.indices.slice(..), wgpu::IndexFormat::Uint32);
            }
            if bound.is_none_or(|(h, ..)| h != how) {
                pass.set_pipeline(&self.pipelines[&PipelineKey::from(how)]);
            }
            if bound.is_none_or(|(_, page, _)| page != chunk.page) {
                pass.set_bind_group(0, resources.lit_by(chunk.page), &[]);
            }
            if bound.is_none_or(|(.., m)| m != chunk.material) {
                pass.set_bind_group(1, &material.group, &[]);
            }
            bound = Some(wanted);
            if run.is_empty() {
                run = chunk.first_index..chunk.first_index;
            }
            run.end += chunk.index_count;
            stats.surfaces_drawn += 1;
        }
        flush(pass, &mut run, &mut stats);
        stats
    }
}

/// Draw a run of the index buffer, if there is one.
pub(super) fn flush(
    pass: &mut wgpu::RenderPass<'_>,
    run: &mut std::ops::Range<u32>,
    stats: &mut FrameStats,
) {
    let run = std::mem::take(run);
    if !run.is_empty() {
        stats.draw_calls += 1;
        stats.triangles += run.len() / 3;
        pass.draw_indexed(run, 0, 0..1);
    }
}
