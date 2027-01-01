// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Decals on the GPU.
use kerosene_rhi::wgpu;

use super::*;

/// Decals on the GPU: this frame's geometry, and how to draw it.
///
/// [`crate::decals`] cuts the geometry; this keeps it in one vertex buffer,
/// re-uploaded only when the set of decals changes, and draws it per
/// section, each piece lit by the lightmap page of what it was cut from.
#[derive(Default)]
pub struct GpuDecals {
    materials: HashMap<String, Arc<GpuMaterial>>,
    /// Materials that would not load, reported once each.
    pub missing: Vec<String>,
    vertices: Option<(wgpu::Buffer, u64)>,
    draws: Vec<Draw>,
    revision: Option<u64>,
}

/// Decals drawn together.
#[derive(PartialEq)]
struct Draw {
    on: DecalOn,
    material: String,
    vertices: std::ops::Range<u32>,
}

/// What a piece of a decal lies on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecalOn {
    /// The scene, by whatever number the caller knows it.
    pub scene: u32,
    /// The section of it.
    pub section: usize,
    /// The lightmap page it is lit by.
    pub page: u32,
}

/// One piece of a decal to draw: what it lies on, its material and its cut
/// geometry.
pub struct DecalDraw<'a> {
    pub on: DecalOn,
    pub material: &'a str,
    pub vertices: &'a [Vertex],
}

impl GpuDecals {
    /// Upload the decals, if `revision` says they changed since last time.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &Renderer,
        vfs: &Vfs,
        revision: u64,
        decals: &[DecalDraw<'_>],
    ) {
        if self.revision == Some(revision) {
            return;
        }
        self.revision = Some(revision);
        self.draws.clear();
        let mut vertices: Vec<Vertex> = Vec::new();
        for decal in decals {
            if decal.vertices.is_empty() {
                continue;
            }
            if !self.materials.contains_key(decal.material) {
                let material = renderer.materials.get(vfs, decal.material);
                if !material.found {
                    self.missing.push(decal.material.to_string());
                }
                self.materials.insert(decal.material.to_string(), material);
            }
            let first = vertices.len() as u32;
            vertices.extend_from_slice(decal.vertices);
            let draw = Draw {
                on: decal.on,
                material: decal.material.to_string(),
                vertices: first..vertices.len() as u32,
            };
            // Neighbours that differ only in where they are draw together.
            match self.draws.last_mut() {
                Some(last) if last.on == draw.on && last.material == draw.material => {
                    last.vertices.end = draw.vertices.end;
                }
                _ => self.draws.push(draw),
            }
        }
        if vertices.is_empty() {
            return;
        }
        let bytes = (vertices.len() * std::mem::size_of::<Vertex>()) as u64;
        if self.vertices.as_ref().is_none_or(|(_, cap)| *cap < bytes) {
            let capacity = bytes.next_power_of_two();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("decals"),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.vertices = Some((buffer, capacity));
        }
        if let Some((buffer, _)) = &self.vertices {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&vertices));
        }
    }

    /// Draw the decals on one section of a scene, which is at the pose in
    /// model slot `model`, inside the scene pass after the section itself.
    pub fn draw_section(
        &self,
        renderer: &Renderer,
        pass: &mut wgpu::RenderPass<'_>,
        resources: &MapResources,
        (scene, section): (u32, usize),
        model: usize,
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        let Some((buffer, _)) = &self.vertices else {
            return stats;
        };
        let Some(pipeline) = renderer.pipelines.get(&PipelineKey::from(Pass::Decal)) else {
            return stats;
        };
        let mut bound = false;
        let here = |d: &&Draw| (d.on.scene, d.on.section) == (scene, section);
        for draw in self.draws.iter().filter(here) {
            let Some(material) = self.materials.get(&draw.material) else {
                continue;
            };
            if !bound {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(
                    2,
                    &renderer.models.bind_group,
                    &[renderer.models.offset(model)],
                );
                pass.set_vertex_buffer(0, buffer.slice(..));
                bound = true;
            }
            pass.set_bind_group(0, resources.lit_by(draw.on.page), &[]);
            pass.set_bind_group(1, &material.group, &[]);
            pass.draw(draw.vertices.clone(), 0..1);
            stats.draw_calls += 1;
            stats.triangles += draw.vertices.len() / 3;
        }
        stats
    }
}
