// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What the loaded scenes keep on the GPU, section by section, and the decals
//! on them.
//!
//! Scenes that are copies of each other share what they have here, as they do
//! in the engine. What is slow about putting one on the GPU is reading its
//! materials, and that is done on the engine's workers: a scene that is added
//! is drawn from the first frame that has them all, which if it wears nothing
//! new is the first there is.
use super::*;
use crate::scenes::Scene;
use crate::streaming::SectionState;
use kerosene_render::gpu::{DecalOn, worn_materials};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Something being done on the engine's workers, in as many parts as there
/// are to it. Each holds the other end until it is done, and nothing is ever
/// sent.
pub(super) struct Coming(Receiver<()>);

impl Coming {
    /// Have the materials of a section ready, or on their way.
    fn section(world: &World, section: usize, materials: &Materials, engine: &Engine) -> Coming {
        let (send, receive) = channel();
        for name in worn_materials(world, section).into_iter().flatten() {
            if materials.has(name) {
                continue;
            }
            let (materials, vfs) = (materials.clone(), engine.vfs.clone());
            let (name, done) = (name.to_string(), send.clone());
            engine.spawn_job(move || {
                materials.get(&vfs, &name);
                drop(done);
            });
        }
        Coming(receive)
    }

    fn is_done(&self) -> bool {
        self.0.try_recv() == Err(TryRecvError::Disconnected)
    }

    fn wait(&self) {
        while self.0.recv().is_ok() {}
    }
}

/// A section of a scene.
enum Section {
    Gone,
    Coming(Coming),
    Here(Box<MapResources>),
}

/// One scene's file on the GPU, however many copies of the scene there are.
pub(super) struct LoadedWorld {
    pub(super) world: Arc<World>,
    /// The first is what belongs to no section, and is always wanted.
    sections: Vec<Section>,
    /// Its cubemap probes. For all of it rather than for a section: a probe
    /// is reflected by whatever can see it, loaded or not.
    probes: GpuProbes,
}

impl LoadedWorld {
    fn section(&self, section: usize) -> Option<&MapResources> {
        match self.sections.get(section)? {
            Section::Here(resources) => Some(resources),
            _ => None,
        }
    }

    /// What is always there, once it is.
    pub(super) fn base(&self) -> Option<&MapResources> {
        self.section(0)
    }

    /// The sections that are there.
    pub(super) fn loaded(&self) -> impl Iterator<Item = (usize, &MapResources)> {
        (0..self.sections.len()).filter_map(|i| Some((i, self.section(i)?)))
    }

    fn is(&self, scene: &Scene) -> bool {
        Arc::ptr_eq(&self.world, &scene.world)
    }
}

/// What every loaded scene has on the GPU.
#[derive(Default)]
pub(super) struct LoadedWorlds {
    /// The engine's load generation this was built for.
    generation: Option<u64>,
    pub(super) list: Vec<LoadedWorld>,
}

impl LoadedWorlds {
    /// Which of the list a scene is drawn from.
    pub(super) fn of(&self, scene: &Scene) -> Option<usize> {
        self.list.iter().position(|w| w.is(scene))
    }
}

impl App {
    /// Put on the GPU what has been loaded since the last frame, and drop
    /// what has gone.
    pub(super) fn sync_worlds(&mut self) {
        /// How long a frame may spend on it. At least one section goes up, or
        /// a slow machine would never get anywhere.
        const BUDGET: std::time::Duration = std::time::Duration::from_millis(3);

        let Some(gfx) = &self.gfx else {
            self.worlds = LoadedWorlds::default();
            return;
        };
        // By generation, not by name, so `map x` typed after recompiling x
        // shows the new geometry rather than colliding with it while drawing
        // the old.
        let generation = self
            .engine
            .has_scene()
            .then(|| self.engine.load_generation());
        let fresh = self.worlds.generation != generation;
        if fresh {
            self.worlds = LoadedWorlds {
                generation,
                list: Vec::new(),
            };
            // All read again: one that failed to load, and was then compiled,
            // gets its retry on the next load rather than on restart.
            gfx.renderer.materials.clear();
            self.models.clear();
            self.surroundings.clear();
            self.decal_cache = DecalCache::default();
            // The view is the host's -- it comes from the mouse -- so a new
            // map's spawn facing, a saved game's, or the one a level change
            // carried across, is taken here or never seen.
            self.engine.input.view_angles = self.engine.player.view_angles;
        }

        let scenes: Vec<Arc<World>> = self.engine.scenes().map(|s| s.world.clone()).collect();
        let list = &mut self.worlds.list;
        list.retain(|w| scenes.iter().any(|s| Arc::ptr_eq(s, &w.world)));
        for world in scenes {
            if list.iter().any(|w| Arc::ptr_eq(&w.world, &world)) {
                continue;
            }
            let (triangles, pages) = (world.indices.len() / 3, world.lightmaps.len());
            let said = format!(
                "{} surfaces, {triangles} triangles, {} materials, {pages} lightmaps",
                world.chunks.len(),
                world.materials.len(),
            );
            match list.is_empty() {
                true => self.engine.console.print(said),
                false => self.engine.console.developer(said),
            }
            list.push(LoadedWorld {
                sections: (0..world.section_count()).map(|_| Section::Gone).collect(),
                probes: GpuProbes::upload(&gfx.device, &gfx.queue, world.cubemaps.as_ref()),
                world,
            });
        }

        let started = Instant::now();
        let mut came = Vec::new();
        for loaded in list {
            for section in 0..loaded.sections.len() {
                let wanted = section == 0
                    || self.engine.scenes().any(|s| {
                        loaded.is(s) && s.streaming.state(section) != SectionState::Unloaded
                    });
                let now = &mut loaded.sections[section];
                if !wanted {
                    if !matches!(now, Section::Gone) {
                        *now = Section::Gone;
                        let said = format!("section {section} unloaded");
                        self.engine.console.developer(said);
                    }
                    continue;
                }
                if matches!(now, Section::Gone) {
                    let materials = &gfx.renderer.materials;
                    let coming = Coming::section(&loaded.world, section, materials, &self.engine);
                    *now = Section::Coming(coming);
                }
                if let Section::Coming(coming) = now {
                    // What the game starts with is there when it starts.
                    if fresh && section == 0 {
                        coming.wait();
                    } else if !coming.is_done() || started.elapsed() >= BUDGET {
                        continue;
                    }
                    let resources = MapResources::upload(
                        &gfx.device,
                        &gfx.queue,
                        &gfx.renderer,
                        &loaded.world,
                        section,
                        &loaded.probes,
                        &self.engine.vfs,
                    );
                    for missing in &resources.missing_materials {
                        let said = format!("missing material: {missing}");
                        self.engine.console.warn(said);
                    }
                    *now = Section::Here(Box::new(resources));
                }
                let waiting = self
                    .engine
                    .scenes()
                    .filter(|s| loaded.is(s) && s.streaming.state(section) == SectionState::Wanted);
                came.extend(waiting.map(|s| (s.id, section)));
            }
        }
        for (scene, section) in came {
            self.engine.section_loaded(scene, section);
            let said = format!("section {section} loaded");
            self.engine.console.developer(said);
        }
    }
}

/// Decals cut out of the loaded sections' geometry, by decal id: each is
/// cut once, when it first appears, not every frame.
#[derive(Default)]
pub(super) struct DecalCache {
    pub(super) cut: HashMap<u64, Vec<(DecalOn, Cut)>>,
    /// Goes up whenever `cut` changes.
    pub(super) revision: u64,
}

impl DecalCache {
    /// Cut any decal not cut yet out of the loaded sections of the scene it
    /// is on, and forget the ones that have gone.
    ///
    /// A section that streams in after a decal was placed does not get it: a
    /// decal is cut once, against what was resident, like Source's.
    pub(super) fn update(
        &mut self,
        engine: &Engine,
        worlds: &LoadedWorlds,
        decals: &crate::ui::Decals,
    ) {
        let before = self.cut.len();
        self.cut
            .retain(|id, _| decals.list.iter().any(|d| d.id == *id));
        self.revision += u64::from(self.cut.len() != before);
        for d in &decals.list {
            if self.cut.contains_key(&d.id) {
                continue;
            }
            let scene = engine.scenes.get(d.scene);
            let Some(loaded) = scene.and_then(|s| worlds.list.get(worlds.of(s)?)) else {
                continue;
            };
            if loaded.base().is_none() {
                continue;
            }
            let mut spec = DecalSpec::new(&d.material, d.origin, d.normal, d.size);
            spec.rotation = d.rotation;
            let pieces = loaded.loaded().flat_map(|(section, resources)| {
                let cuts = kerosene_render::decals::build(&loaded.world, &resources.chunks, &spec);
                cuts.into_iter().map(move |cut| {
                    let on = DecalOn {
                        scene: d.scene.0,
                        section,
                        page: cut.page,
                    };
                    (on, cut)
                })
            });
            self.cut.insert(d.id, pieces.collect());
            self.revision += 1;
        }
    }
}

/// Each streamed section's bounds as a wire box: green loaded, yellow on
/// its way, red unloaded. For a scene at `pose`.
pub(super) fn section_debug_lines(
    streaming: &crate::streaming::Streaming,
    pose: Pose,
) -> Vec<crate::physics::DebugLine> {
    let mut lines = Vec::new();
    for section in 1..streaming.section_count() {
        let b = streaming.bounds(section);
        if b.is_empty() {
            continue;
        }
        let color = match streaming.state(section) {
            SectionState::Loaded => [0.2, 1.0, 0.3],
            SectionState::Wanted => [1.0, 0.9, 0.2],
            SectionState::Unloaded => [1.0, 0.25, 0.25],
        };
        let corners = b.corners().map(|c| pose.to_world(c));
        for (a, b) in kerosene_math::Aabb::EDGES {
            lines.push(crate::physics::DebugLine {
                a: corners[a],
                b: corners[b],
                color,
            });
        }
    }
    lines
}
