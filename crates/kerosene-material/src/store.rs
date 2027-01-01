// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Every material on the GPU, once.
use kerosene_rhi::wgpu;

use crate::maps::{NeutralMaps, load_material_maps};
use crate::texture::fallback_texture;
use crate::{MaterialBindings, MaterialMode};
use kerosene_vfs::Vfs;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// A material ready to draw with.
pub struct GpuMaterial {
    /// Its maps and numbers, to bind.
    pub group: wgpu::BindGroup,
    /// How it is drawn.
    pub mode: MaterialMode,
    /// Whether it loaded. One that did not is a checkerboard.
    pub found: bool,
}

/// Every material that has been asked for, each loaded the once however many
/// scenes and models wear it.
///
/// A handle: clones are the same store. Loading one reads files and uploads
/// textures, which is the slow part of bringing in a scene, and may be done on
/// any thread. Threads that ask for the same one at the same time get the same
/// one, and it is read by the first.
#[derive(Clone)]
pub struct Materials(Arc<Store>);

struct Store {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bindings: MaterialBindings,
    neutrals: NeutralMaps,
    fallback: wgpu::TextureView,
    loaded: Mutex<HashMap<String, Arc<OnceLock<Arc<GpuMaterial>>>>>,
}

impl Materials {
    /// An empty store on `device`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Materials {
        let fallback = fallback_texture(device, queue);
        Materials(Arc::new(Store {
            device: device.clone(),
            queue: queue.clone(),
            bindings: MaterialBindings::new(device),
            neutrals: NeutralMaps::new(device, queue),
            fallback: fallback.create_view(&wgpu::TextureViewDescriptor::default()),
            loaded: Mutex::default(),
        }))
    }

    /// The layout every material's group has.
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.0.bindings.layout
    }

    /// A material, loaded now if this is the first time it has been asked
    /// for.
    pub fn get(&self, vfs: &Vfs, name: &str) -> Arc<GpuMaterial> {
        let store = &*self.0;
        let slot = {
            let mut loaded = store.loaded.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(loaded.entry(name.to_string()).or_default())
        };
        // Outside the lock, so that two different ones load side by side.
        let material = slot.get_or_init(|| {
            let maps = load_material_maps(&store.device, &store.queue, vfs, name);
            let found = maps.is_some();
            let maps = maps.unwrap_or_default();
            Arc::new(GpuMaterial {
                mode: maps.mode,
                group: maps.bind_group(
                    &store.device,
                    &store.bindings,
                    name,
                    &store.neutrals,
                    &store.fallback,
                ),
                found,
            })
        });
        Arc::clone(material)
    }

    /// Whether a material has been loaded, and would be had at once.
    pub fn has(&self, name: &str) -> bool {
        let loaded = self.0.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        loaded.get(name).is_some_and(|slot| slot.get().is_some())
    }

    /// Forget them all, so that each is read again when it is next asked for.
    /// What is being drawn with them goes on being.
    pub fn clear(&self) {
        let mut loaded = self.0.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        loaded.clear();
    }
}
