// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! How long the GPU spent on a frame.
//!
//! The CPU's clock cannot say: it sees commands handed over, not done. The
//! GPU writes its own clock at the start and end of the frame's commands, and
//! the two are read back a few frames later, whenever they are ready, so
//! measuring never makes the frame wait for the answer.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// What a device needs to time its frames. Asked for where the adapter has
/// it, and gone without where it does not.
pub const FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);

/// Frames that can be on their way back at once. The display is never more
/// than two behind, so a slot is always free by the time it comes round.
const SLOTS: usize = 4;
/// Two timestamps of eight bytes.
const BYTES: u64 = 16;

const FREE: u8 = 0;
const WAITING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;

struct Slot {
    queries: wgpu::QuerySet,
    readback: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

/// Times each frame's commands on the GPU.
pub struct FrameTimer {
    slots: Vec<Slot>,
    resolve: wgpu::Buffer,
    /// Nanoseconds in one tick of the GPU's clock.
    period: f32,
    next: usize,
    /// The slot this frame is being timed in.
    current: Option<usize>,
}

impl FrameTimer {
    /// `None` on a device that cannot be timed.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<FrameTimer> {
        if !device.features().contains(FEATURES) {
            return None;
        }
        let slots = (0..SLOTS)
            .map(|_| Slot {
                queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("frame time"),
                    ty: wgpu::QueryType::Timestamp,
                    count: 2,
                }),
                readback: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("frame time readback"),
                    size: BYTES,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                state: Arc::new(AtomicU8::new(FREE)),
            })
            .collect();
        Some(FrameTimer {
            slots,
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("frame time resolve"),
                size: BYTES,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            period: queue.get_timestamp_period(),
            next: 0,
            current: None,
        })
    }

    /// Before the frame's first command. A frame with no free slot goes
    /// untimed.
    pub fn begin(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let index = self.next;
        let slot = &self.slots[index];
        if slot.state.load(Ordering::Acquire) != FREE {
            self.current = None;
            return;
        }
        encoder.write_timestamp(&slot.queries, 0);
        self.current = Some(index);
        self.next = (index + 1) % SLOTS;
    }

    /// After the frame's last command.
    pub fn end(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(index) = self.current else { return };
        let slot = &self.slots[index];
        encoder.write_timestamp(&slot.queries, 1);
        encoder.resolve_query_set(&slot.queries, 0..2, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &slot.readback, 0, BYTES);
    }

    /// Once the commands are submitted: ask for the answer.
    pub fn submitted(&mut self) {
        let Some(index) = self.current.take() else {
            return;
        };
        let slot = &self.slots[index];
        slot.state.store(WAITING, Ordering::Release);
        let state = Arc::clone(&slot.state);
        slot.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let done = if result.is_ok() { READY } else { FAILED };
                state.store(done, Ordering::Release);
            });
    }

    /// The frames that have finished since this was last asked, in
    /// milliseconds.
    pub fn collect(&mut self, device: &wgpu::Device) -> Vec<f32> {
        // Without waiting: what is not ready is next frame's to find.
        let _ = device.poll(wgpu::PollType::Poll);
        let mut out = Vec::new();
        for slot in &self.slots {
            match slot.state.load(Ordering::Acquire) {
                READY => {
                    if let Ok(bytes) = slot.readback.slice(..).get_mapped_range() {
                        let read = |at: usize| {
                            let mut b = [0u8; 8];
                            b.copy_from_slice(&bytes[at..at + 8]);
                            u64::from_le_bytes(b)
                        };
                        let ticks = read(8).saturating_sub(read(0));
                        out.push((ticks as f64 * f64::from(self.period) / 1e6) as f32);
                    }
                    slot.readback.unmap();
                    slot.state.store(FREE, Ordering::Release);
                }
                FAILED => slot.state.store(FREE, Ordering::Release),
                _ => {}
            }
        }
        out
    }
}
