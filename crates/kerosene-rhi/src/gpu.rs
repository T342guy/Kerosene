// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Opening a GPU for the configured renderer.
//!
//! wgpu decides its backend when the instance is created, not when an adapter
//! is requested, so honouring `renderer` means creating an instance that only
//! sees that backend and, when no adapter is there, trying again with every
//! backend rather than refusing to start.

use std::fmt::Debug;
use std::sync::Arc;

use kerosene_config::Renderer;
use wgpu::rwh::{HasDisplayHandle, HasWindowHandle};

/// A surface and the adapter that will draw to it.
///
/// The instance is not kept: wgpu needs it only to create the surface and the
/// adapter, and a caller that had to store it would be storing a handle to
/// nothing it ever uses again.
pub struct Gpu {
    pub surface: wgpu::Surface<'static>,
    pub adapter: wgpu::Adapter,
}

/// Open a surface on `window` and pick an adapter, honouring `renderer`.
///
/// The configured backend is tried first, then everything, so a config that
/// asks for Vulkan on a machine without it still starts -- it just logs that
/// it fell back. Each attempt makes its own surface, because a surface
/// belongs to the instance that made it.
pub async fn open<W>(
    renderer: Renderer,
    power: wgpu::PowerPreference,
    window: &Arc<W>,
) -> Option<Gpu>
where
    W: HasWindowHandle + HasDisplayHandle + Debug + Send + Sync + 'static,
{
    let preferred = crate::backends(renderer);
    let mut attempts = vec![preferred];
    if preferred != wgpu::Backends::all() {
        attempts.push(wgpu::Backends::all());
    }

    for (fallback, backends) in attempts.into_iter().enumerate() {
        // The display is the instance's to know: OpenGL on Wayland picks how
        // it talks to the compositor before there is any window to ask.
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_with_display_handle(Box::new(Arc::clone(window)))
        });
        let Ok(surface) = instance.create_surface(Arc::clone(window)) else {
            continue;
        };
        let Ok(adapter) = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: power,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
        else {
            continue;
        };

        if fallback == 0 {
            log::info!("renderer: {}", adapter.get_info().backend);
        } else {
            log::warn!(
                "renderer {} is not available; using {}",
                renderer.label(),
                adapter.get_info().backend,
            );
        }
        return Some(Gpu { surface, adapter });
    }

    None
}

/// An adapter with no window to draw to: the one a game would get, for a
/// picture rendered to a texture or a report on the machine. `flags` are
/// wgpu's own, for a caller that wants its validation quiet.
pub async fn offscreen_adapter(flags: wgpu::InstanceFlags) -> Option<wgpu::Adapter> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        flags,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        })
        .await
        .ok()
}

/// A device with no window to draw to, for rendering to a texture. `None`
/// where the machine has no GPU wgpu can use, as a build server may not.
pub async fn offscreen() -> Option<(wgpu::Device, wgpu::Queue)> {
    let adapter = offscreen_adapter(wgpu::InstanceFlags::default()).await?;
    crate::request_device(&adapter).await.ok()
}
