// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Studio models on the GPU.
use kerosene_rhi::wgpu;

use super::*;

/// One studio model uploaded to the GPU, ready to draw.
pub struct GpuModel {
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    /// `(first_index, index_count, material_index)` per mesh.
    pub(super) meshes: Vec<(u32, u32, u32)>,
    pub(super) materials: Vec<Arc<GpuMaterial>>,
    /// The model's compiled bounds, for culling and hull fitting.
    pub bounds: kerosene_math::Aabb,
}

/// Load and upload a `.kmdl` model by the name an entity refers to it by.
///
/// Returns `None` when the model is missing or malformed -- a missing prop
/// should be a logged warning and nothing drawn, not a crash.
///
/// It reads files, and can be called on any thread.
pub fn load_model(
    device: &wgpu::Device,
    materials: &Materials,
    vfs: &Vfs,
    name: &str,
) -> Option<GpuModel> {
    let path = kerosene_asset::model_path(name);
    let bytes = vfs.read(&path).ok()?;
    let model = Model::from_bytes(&bytes).ok()?;

    let vertices: Vec<ModelVertex> = model
        .vertices
        .iter()
        .map(|v| ModelVertex {
            position: v.position,
            normal: v.normal,
            uv: v.uv,
            bone_indices: v.bone_indices,
            bone_weights: v.bone_weights,
        })
        .collect();
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("model vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("model indices"),
        contents: bytemuck::cast_slice(&model.indices),
        usage: wgpu::BufferUsages::INDEX,
    });

    let mut names: Vec<&str> = Vec::new();
    let mut meshes = Vec::with_capacity(model.meshes.len());
    for (i, mesh) in model.meshes.iter().enumerate() {
        let name = model.mesh_material(i);
        let at = names.iter().position(|&n| n == name).unwrap_or_else(|| {
            names.push(name);
            names.len() - 1
        });
        meshes.push((mesh.first_index, mesh.index_count, at as u32));
    }

    Some(GpuModel {
        vertex_buffer,
        index_buffer,
        meshes,
        materials: names.iter().map(|name| materials.get(vfs, name)).collect(),
        bounds: model.bounds,
    })
}

/// The view matrix a camera would use, exposed for tools that want it without
/// building a whole renderer.
pub fn view_projection(camera: &Camera) -> Mat4 {
    camera.view_projection()
}
