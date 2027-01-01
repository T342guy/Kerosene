// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Uniforms that come one per thing drawn, in one buffer.
use kerosene_rhi::wgpu;

use super::*;

/// A uniform buffer of equal entries, one of them bound at a time.
///
/// Written once a frame, before any pass, and then addressed by dynamic
/// offset: a buffer written during a pass is not read by the draws in it, so
/// every draw would see whichever entry was written last. It grows to hold
/// whatever it is given.
pub(super) struct Slots {
    label: &'static str,
    pub(super) layout: wgpu::BindGroupLayout,
    pub(super) bind_group: wgpu::BindGroup,
    buffer: wgpu::Buffer,
    /// Distance between two entries. They have to start on the device's
    /// uniform alignment, which is 256 bytes on most hardware.
    stride: usize,
    /// How many entries there is room for.
    capacity: usize,
    /// How many were written last, slot 0 always among them. What is past
    /// them is left over from a busier frame.
    used: usize,
    /// What slot 0 starts as, to put back when the buffer is replaced.
    first: Vec<u8>,
    /// Where entries are spread out to the stride before the upload, kept so
    /// a write every frame does not allocate every frame.
    staging: Vec<u8>,
}

impl Slots {
    /// Room for `capacity` entries the size of `first`, which is what slot 0
    /// starts as.
    pub(super) fn new(
        device: &wgpu::Device,
        label: &'static str,
        capacity: usize,
        first: &[u8],
    ) -> Slots {
        let alignment = device.limits().min_uniform_buffer_offset_alignment.max(1) as usize;
        let stride = first.len().next_multiple_of(alignment);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(first.len() as u64),
                },
                count: None,
            }],
        });
        let (buffer, bind_group) = storage(device, label, &layout, stride * capacity, first);
        Slots {
            label,
            layout,
            bind_group,
            buffer,
            stride,
            capacity,
            used: 1,
            first: first.to_vec(),
            staging: Vec::new(),
        }
    }

    /// The dynamic offset that binds `slot`. One that was not written this
    /// frame binds slot 0 rather than what some earlier frame left there.
    pub(super) fn offset(&self, slot: usize) -> u32 {
        let slot = if slot < self.used { slot } else { 0 };
        (slot * self.stride) as u32
    }

    /// Write this frame's entries into consecutive slots, starting at `from`:
    /// 0, or 1 to leave slot 0 as it started.
    pub(super) fn write<T: Pod>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        from: usize,
        entries: impl IntoIterator<Item = T>,
    ) {
        self.staging.clear();
        for entry in entries {
            let end = self.staging.len() + self.stride;
            self.staging.extend_from_slice(bytemuck::bytes_of(&entry));
            self.staging.resize(end, 0);
        }
        let end = from + self.staging.len() / self.stride;
        self.used = end.max(1);
        if end > self.capacity {
            // Doubled, so a map that adds props as it plays replaces the
            // buffer a handful of times rather than every frame.
            self.capacity = end.next_power_of_two();
            (self.buffer, self.bind_group) = storage(
                device,
                self.label,
                &self.layout,
                self.stride * self.capacity,
                &self.first,
            );
        }
        if !self.staging.is_empty() {
            let at = (from * self.stride) as u64;
            queue.write_buffer(&self.buffer, at, &self.staging);
        }
    }
}

/// A buffer of `size` bytes that starts with `first`, and the group that binds
/// one entry of it.
fn storage(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    size: usize,
    first: &[u8],
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let mut contents = vec![0u8; size];
    contents[..first.len()].copy_from_slice(first);
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: &contents,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: 0,
                size: wgpu::BufferSize::new(first.len() as u64),
            }),
        }],
    });
    (buffer, bind_group)
}
