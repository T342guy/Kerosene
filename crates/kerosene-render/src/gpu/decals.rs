// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Decals on the GPU.
use kerosene_rhi::wgpu;

use super::*;

/// Decals on the GPU: their materials, and this frame's geometry.
///
/// [`crate::decals`] cuts the geometry; this keeps it in one vertex buffer,
/// re-uploaded only when the set of decals changes, and draws it per
/// section, each piece lit by the lightmap page of what it was cut from.
pub struct GpuDecals {
    pub(super) neutrals: NeutralMaps,
    pub(super) fallback_view: wgpu::TextureView,
    pub(super) textures: Vec<wgpu::Texture>,
    pub(super) materials: HashMap<String, (wgpu::BindGroup, wgpu::Buffer)>,
    /// Materials that would not load, reported once each.
    pub missing: Vec<String>,
    pub(super) vertices: Option<(wgpu::Buffer, u64)>,
    pub(super) draws: Vec<Draw>,
    pub(super) revision: Option<u64>,
}

/// Decals drawn together.
#[derive(PartialEq)]
pub(super) struct Draw {
    section: usize,
    page: u32,
    material: String,
    vertices: std::ops::Range<u32>,
}

/// One piece of a decal to draw: what it lies on, its material and its cut
/// geometry.
pub struct DecalDraw<'a> {
    pub section: usize,
    /// The lightmap page it is lit by.
    pub page: u32,
    pub material: &'a str,
    pub vertices: &'a [Vertex],
}

impl GpuDecals {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> GpuDecals {
        let fallback = fallback_texture(device, queue);
        let fallback_view = fallback.create_view(&wgpu::TextureViewDescriptor::default());
        GpuDecals {
            neutrals: NeutralMaps::new(device, queue),
            fallback_view,
            textures: vec![fallback],
            materials: HashMap::new(),
            missing: Vec::new(),
            vertices: None,
            draws: Vec::new(),
            revision: None,
        }
    }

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
                let loaded = load_material_maps(device, queue, vfs, decal.material);
                if loaded.is_none() && !self.missing.iter().any(|m| m == decal.material) {
                    self.missing.push(decal.material.to_string());
                }
                let entry = loaded.unwrap_or_default().bind_group(
                    device,
                    &renderer.materials,
                    decal.material,
                    &self.neutrals,
                    &self.fallback_view,
                    &mut self.textures,
                );
                self.materials.insert(decal.material.to_string(), entry);
            }
            let first = vertices.len() as u32;
            vertices.extend_from_slice(decal.vertices);
            let draw = Draw {
                section: decal.section,
                page: decal.page,
                material: decal.material.to_string(),
                vertices: first..vertices.len() as u32,
            };
            // Neighbours that differ only in where they are draw together.
            match self.draws.last_mut() {
                Some(last)
                    if (last.section, last.page) == (draw.section, draw.page)
                        && last.material == draw.material =>
                {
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

    /// Draw one section's decals, inside the scene pass after its world.
    pub fn draw_section(
        &self,
        renderer: &Renderer,
        pass: &mut wgpu::RenderPass<'_>,
        resources: &MapResources,
        section: usize,
    ) -> FrameStats {
        let mut stats = FrameStats::default();
        let Some((buffer, _)) = &self.vertices else {
            return stats;
        };
        let Some(pipeline) = renderer.pipelines.get(&PipelineKey::from(Pass::Decal)) else {
            return stats;
        };
        let mut bound = false;
        for draw in self.draws.iter().filter(|d| d.section == section) {
            let Some((material, _)) = self.materials.get(&draw.material) else {
                continue;
            };
            if !bound {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(2, &renderer.models.bind_group, &[renderer.models.offset(0)]);
                pass.set_vertex_buffer(0, buffer.slice(..));
                bound = true;
            }
            pass.set_bind_group(0, resources.lit_by(draw.page), &[]);
            pass.set_bind_group(1, material, &[]);
            pass.draw(draw.vertices.clone(), 0..1);
            stats.draw_calls += 1;
            stats.triangles += draw.vertices.len() / 3;
        }
        stats
    }
}
