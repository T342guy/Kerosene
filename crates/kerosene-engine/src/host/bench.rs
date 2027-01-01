// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Frame times: what `r_speeds` shows, and the `bench` command.
//!
//! Frames per second is one number for three things. This keeps them apart:
//! the whole frame, the work the CPU did in it, and the work the GPU did.
//! Waiting for the display is in the first and neither of the others.

use crate::engine::Engine;
use std::time::Duration;

/// What one frame cost, in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct FrameCost {
    /// From the frame's start to its commands being handed over, less the
    /// wait for somewhere to draw them.
    pub(super) cpu: f32,
    /// The newest frame the GPU has reported, a few behind. 0 where it
    /// cannot say.
    pub(super) gpu: f32,
}

/// A `bench` in progress.
pub(super) struct Bench {
    name: String,
    /// Leave the game when done: for a script, which has no other way to
    /// know that it is.
    pub(super) quit: bool,
    seconds: f32,
    elapsed: f32,
    /// Where the view began, when it is this that turns it.
    yaw: Option<f32>,
    frame: Vec<f32>,
    cpu: Vec<f32>,
    gpu: Vec<f32>,
    draws: usize,
    triangles: usize,
}

/// The longest a `bench` runs, so a mistyped one ends.
const LONGEST: f32 = 600.0;

impl Bench {
    /// From the command's arguments: `<seconds> [name] [quit]`.
    pub(super) fn start(args: &str, engine: &Engine) -> Option<Bench> {
        let mut words = args.split_whitespace();
        let seconds: f32 = words.next()?.parse().ok()?;
        if seconds.is_nan() || seconds <= 0.0 {
            return None;
        }
        let name = words.next().or(engine.scene_name()).unwrap_or("bench");
        Some(Bench {
            name: name.to_string(),
            quit: words.next() == Some("quit"),
            seconds: seconds.min(LONGEST),
            elapsed: 0.0,
            yaw: (!engine.playing_demo()).then_some(engine.input.view_angles.yaw),
            frame: Vec::new(),
            cpu: Vec::new(),
            gpu: Vec::new(),
            draws: 0,
            triangles: 0,
        })
    }

    /// Before the frame: turn the view, once round over the run, so what is
    /// measured is the whole of a place and not whichever wall was ahead.
    pub(super) fn steer(&self, engine: &mut Engine) {
        if let Some(yaw) = self.yaw {
            engine.input.view_angles.yaw = yaw + 360.0 * (self.elapsed / self.seconds);
        }
    }

    /// After the frame. The result, when this was the last.
    pub(super) fn record(
        &mut self,
        real_dt: f32,
        cost: FrameCost,
        gpu: &[f32],
        stats: &kerosene_render::FrameStats,
        device: Option<&kerosene_rhi::wgpu::Device>,
    ) -> Option<String> {
        self.elapsed += real_dt;
        self.frame.push(real_dt * 1000.0);
        self.cpu.push(cost.cpu);
        self.gpu.extend_from_slice(gpu);
        self.draws += stats.draw_calls;
        self.triangles += stats.triangles;
        (self.elapsed >= self.seconds).then(|| self.result(device))
    }

    fn result(&mut self, device: Option<&kerosene_rhi::wgpu::Device>) -> String {
        let gpu_memory = device
            .and_then(kerosene_rhi::wgpu::Device::generate_allocator_report)
            .map(|report| report.total_allocated_bytes as f64 / 1e6);
        let frames = self.frame.len().max(1);
        let json = serde_json::json!({
            "name": self.name,
            "frames": self.frame.len(),
            "seconds": self.elapsed,
            "frame_ms": spread(&mut self.frame),
            "cpu_ms": spread(&mut self.cpu),
            "gpu_ms": spread(&mut self.gpu),
            "draw_calls": self.draws / frames,
            "triangles": self.triangles / frames,
            "memory_mb": crate::memory_mb(),
            "gpu_memory_mb": gpu_memory,
        });
        serde_json::to_string_pretty(&json).unwrap_or_default()
    }

    /// Where the result is written, in the player's directory.
    pub(super) fn path(&self) -> String {
        format!("bench/{}.json", self.name)
    }
}

/// The middle and the worst of a run. The mean hides a stutter, and the
/// single worst frame is whatever else the machine was doing.
fn spread(times: &mut [f32]) -> serde_json::Value {
    if times.is_empty() {
        return serde_json::Value::Null;
    }
    times.sort_by(f32::total_cmp);
    let at = |q: f32| times[((times.len() - 1) as f32 * q).round() as usize];
    serde_json::json!({
        "mean": times.iter().sum::<f32>() / times.len() as f32,
        "median": at(0.5),
        "p99": at(0.99),
    })
}

/// `a` in milliseconds.
pub(super) fn ms(a: Duration) -> f32 {
    a.as_secs_f32() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spread_is_the_middle_and_the_tail() {
        let mut times: Vec<f32> = (0..=100).rev().map(|n| n as f32).collect();
        let s = spread(&mut times);
        assert_eq!(s["median"], 50.0);
        assert_eq!(s["p99"], 99.0);
        assert_eq!(s["mean"], 50.0);
        assert!(spread(&mut []).is_null());
    }
}
