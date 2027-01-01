// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! One loaded section's GPU resources.
use kerosene_rhi::wgpu;

use super::*;
use kerosene_world::LightPage;

/// What the GPU holds of one section of a [`World`].
pub struct MapResources {
    /// The section's chunks that belong to no entity: see
    /// [`mesh::section_chunks`].
    pub chunks: Vec<u32>,
    pub(super) vertices: wgpu::Buffer,
    pub(super) indices: wgpu::Buffer,
    /// What to bind to draw something that takes no baked light, or has its
    /// own way with it: a prop, a line, a surface Radiance never lit.
    pub unlit: wgpu::BindGroup,
    /// And for what is lit by each of the section's lightmap pages.
    pub(super) pages: HashMap<u32, wgpu::BindGroup>,
    /// Indexed as the world does. Those no chunk of the section wears are
    /// left out.
    pub(super) materials: Vec<Option<Arc<GpuMaterial>>>,
    /// Materials that failed to load, so the engine can report them once.
    pub missing_materials: Vec<String>,
}

/// The names of the materials a section's chunks wear, each at its place in
/// the world's list.
pub fn worn_materials(world: &World, section: usize) -> Vec<Option<&str>> {
    let mut worn = vec![None; world.materials.len()];
    for chunk in &world.chunks {
        let material = world.materials.get(chunk.material as usize);
        if let Some(material) = material.filter(|_| chunk.section as usize == section) {
            worn[chunk.material as usize] = Some(&*material.name);
        }
    }
    worn
}

impl MapResources {
    /// A material, by its place in the world's list.
    pub fn material(&self, index: u32) -> Option<&GpuMaterial> {
        self.materials.get(index as usize)?.as_deref()
    }

    /// How a material is drawn: see [`MaterialMode`].
    pub fn material_mode(&self, index: u32) -> MaterialMode {
        self.material(index).map(|m| m.mode).unwrap_or_default()
    }

    /// What to bind to draw something lit by this page of the lightmap.
    pub fn lit_by(&self, page: u32) -> &wgpu::BindGroup {
        self.pages.get(&page).unwrap_or(&self.unlit)
    }

    /// Upload a section's geometry and lightmaps, and put its materials with
    /// them. Those that are not in the renderer's store yet are read from
    /// their files, which is most of the time this takes.
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &Renderer,
        world: &World,
        section: usize,
        probes: &GpuProbes,
        vfs: &Vfs,
    ) -> MapResources {
        let (vertices, indices) = world.sections.get(section).map_or((&[][..], &[][..]), |s| {
            let (v, i) = (s.first_vertex as usize, s.first_index as usize);
            (
                &world.vertices[v..v + s.vertex_count as usize],
                &world.indices[i..i + s.index_count as usize],
            )
        });
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("world vertices"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("world indices"),
            contents: bytemuck::cast_slice(indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        // Four bytes a texel, like RGBA8, but linear light with an exponent:
        // see `LIGHT_FORMAT`.
        let lit_by = |page: &LightPage| {
            let texture = upload_rgba_format(
                device,
                queue,
                "lightmap",
                page.width,
                page.height,
                bytemuck::cast_slice(&page.texels),
                LIGHT_FORMAT,
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            renderer.create_frame_bind_group(device, &view, probes)
        };
        let dark = LightPage {
            width: 1,
            height: 1,
            section: 0,
            texels: vec![0],
        };
        let unlit = lit_by(&dark);
        let pages = world
            .lightmaps
            .iter()
            .zip(0..)
            .filter(|(p, _)| p.section as usize == section && !p.texels.is_empty())
            .map(|(page, number)| (number, lit_by(page)))
            .collect();

        let materials: Vec<Option<Arc<GpuMaterial>>> = worn_materials(world, section)
            .into_iter()
            .map(|name| Some(renderer.materials.get(vfs, name?)))
            .collect();
        let missing_materials = materials
            .iter()
            .zip(&world.materials)
            .filter(|(loaded, _)| loaded.as_ref().is_some_and(|m| !m.found))
            .map(|(_, m)| m.name.clone())
            .collect();

        MapResources {
            chunks: mesh::section_chunks(world, section),
            vertices,
            indices,
            unlit,
            pages,
            materials,
            missing_materials,
        }
    }
}
