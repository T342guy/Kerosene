// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Uniforms that come one per thing drawn, in one buffer.
use kerosene_rhi::wgpu;

use super::*;

/// A uniform buffer of equal entries, one of them bound at a time.
///
/// Written once a frame, before any pass, and then addressed by dynamic
/// offset: a buffer written during a pass is not read by the draws in it, so
/// every draw would see whichever entry was written last.
pub(super) struct Slots {
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) bind_group: wgpu::BindGroup,
    buffer: wgpu::Buffer,
    /// Distance between two entries. They have to start on the device's
    /// uniform alignment, which is 256 bytes on most hardware.
    stride: usize,
    count: usize,
}

impl Slots {
    /// Room for `count` entries the size of `first`, which is what slot 0
    /// starts as. The rest start as zeroes.
    pub(super) fn new(device: &wgpu::Device, label: &str, count: usize, first: &[u8]) -> Slots {
        let size = first.len();
        let alignment = device.limits().min_uniform_buffer_offset_alignment.max(1) as usize;
        let stride = size.next_multiple_of(alignment);
        let mut contents = vec![0u8; stride * count];
        contents[..size].copy_from_slice(first);
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: &contents,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let size = wgpu::BufferSize::new(size as u64);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: size,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size,
                }),
            }],
        });
        Slots {
            layout,
            bind_group,
            buffer,
            stride,
            count,
        }
    }

    /// The dynamic offset that binds `slot`. One that does not exist binds
    /// slot 0 rather than whatever its offset would land on.
    pub(super) fn offset(&self, slot: usize) -> u32 {
        let slot = if slot < self.count { slot } else { 0 };
        (slot * self.stride) as u32
    }

    /// Write entries into consecutive slots, starting at `first`. Any past
    /// the last slot are dropped.
    ///
    /// `staging` is where they are spread out to the stride before the
    /// upload, and is the caller's so that a large write every frame does not
    /// allocate one every frame.
    pub(super) fn write<T: Pod>(
        &self,
        queue: &wgpu::Queue,
        first: usize,
        entries: impl IntoIterator<Item = T>,
        staging: &mut Vec<u8>,
    ) {
        staging.clear();
        for entry in entries.into_iter().take(self.count.saturating_sub(first)) {
            let end = staging.len() + self.stride;
            staging.extend_from_slice(bytemuck::bytes_of(&entry));
            staging.resize(end, 0);
        }
        if !staging.is_empty() {
            queue.write_buffer(&self.buffer, (first * self.stride) as u64, staging);
        }
    }
}
