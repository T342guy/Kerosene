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
    /// One bind group per material, indexed as the world does. Those no
    /// chunk of the section wears are not loaded.
    pub(super) material_bind_groups: Vec<Option<wgpu::BindGroup>>,
    /// How each material is drawn, indexed the same way.
    pub(super) material_modes: Vec<MaterialMode>,
    /// Materials that failed to load, so the engine can report them once.
    pub missing_materials: Vec<String>,
    /// Keeps every uploaded texture alive alongside its bind group.
    pub(super) _textures: Vec<wgpu::Texture>,
    /// And the per-material presence uniforms, for the same reason.
    pub(super) _buffers: Vec<wgpu::Buffer>,
}

impl MapResources {
    pub fn material_bind_group(&self, index: u32) -> Option<&wgpu::BindGroup> {
        self.material_bind_groups.get(index as usize)?.as_ref()
    }

    /// How a material is drawn: see [`MaterialMode`].
    pub fn material_mode(&self, index: u32) -> MaterialMode {
        self.material_modes
            .get(index as usize)
            .copied()
            .unwrap_or_default()
    }

    /// What to bind to draw something lit by this page of the lightmap.
    pub fn lit_by(&self, page: u32) -> &wgpu::BindGroup {
        self.pages.get(&page).unwrap_or(&self.unlit)
    }

    /// Upload a section's geometry, lightmaps and materials.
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

        // A flat texture stands in for anything that will not load, so a
        // missing material is a visibly wrong surface rather than a crash.
        let fallback = fallback_texture(device, queue);
        let fallback_view = fallback.create_view(&wgpu::TextureViewDescriptor::default());
        let mut textures = vec![fallback];

        // Four bytes a texel, like RGBA8, but linear light with an exponent:
        // see `LIGHT_FORMAT`.
        let mut lit_by = |page: &LightPage| {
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
            textures.push(texture);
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

        // Neutral stand-ins for the maps a material does not have. A missing
        // normal map is a flat surface, not an error: most materials have
        // none, and the checkerboard is reserved for the one map whose
        // absence really is a mistake -- the colour.
        let neutrals = NeutralMaps::new(device, queue);

        let mut worn = vec![false; world.materials.len()];
        for chunk in &world.chunks {
            if chunk.section as usize == section {
                worn[chunk.material as usize] = true;
            }
        }
        let mut material_bind_groups = Vec::with_capacity(worn.len());
        let mut material_modes = Vec::with_capacity(worn.len());
        let mut missing_materials = Vec::new();
        let mut buffers = Vec::new();
        for (material, worn) in world.materials.iter().zip(worn) {
            if !worn {
                material_bind_groups.push(None);
                material_modes.push(MaterialMode::default());
                continue;
            }
            let loaded = load_material_maps(device, queue, vfs, &material.name);
            if loaded.is_none() {
                missing_materials.push(material.name.clone());
            }
            let loaded = loaded.unwrap_or_default();
            material_modes.push(loaded.mode);

            let (group, buffer) = loaded.bind_group(
                device,
                &renderer.materials,
                &material.name,
                &neutrals,
                &fallback_view,
                &mut textures,
            );
            material_bind_groups.push(Some(group));
            buffers.push(buffer);
        }

        textures.extend(neutrals.into_textures());

        MapResources {
            chunks: mesh::section_chunks(world, section),
            vertices,
            indices,
            unlit,
            pages,
            material_bind_groups,
            material_modes,
            missing_materials,
            _textures: textures,
            _buffers: buffers,
        }
    }
}
