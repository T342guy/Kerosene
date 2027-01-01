// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What a loaded map keeps on the GPU, section by section, and its decals.
use super::*;

/// Decals cut out of the loaded sections' geometry, by decal id: each is
/// cut once, when it first appears, not every frame. A piece is the section
/// it lies on and what was cut of it.
#[derive(Default)]
pub(super) struct DecalCache {
    pub(super) generation: Option<u64>,
    pub(super) cut: HashMap<u64, Vec<(usize, Cut)>>,
}

/// Geometry for the currently loaded map.
pub(super) struct LoadedMap {
    /// The engine's load generation these resources were built from.
    pub(super) generation: u64,
    pub(super) world: Arc<World>,
    /// Per section; `None` while not resident. Section 0, the world, is
    /// built with the map and never dropped.
    pub(super) sections: Vec<Option<MapResources>>,
    /// The map's cubemap probes. Map-wide rather than per section: a probe
    /// is reflected by whatever can see it, loaded or not.
    pub(super) probes: GpuProbes,
}

impl LoadedMap {
    /// The section that is always there.
    pub(super) fn base(&self) -> Option<&MapResources> {
        self.sections.first().and_then(Option::as_ref)
    }

    pub(super) fn loaded(&self) -> impl Iterator<Item = (usize, &MapResources)> {
        self.sections
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.as_ref().map(|s| (i, s)))
    }
}

/// Each streamed section's bounds as a wire box: green loaded, yellow on
/// its way, red unloaded.
pub(super) fn section_debug_lines(
    streaming: &crate::streaming::Streaming,
) -> Vec<crate::physics::DebugLine> {
    use crate::streaming::SectionState;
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
        let corners = b.corners();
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

/// Cut any decal not cut yet out of the loaded sections, and forget the ones
/// that have gone.
///
/// A section that streams in after a decal was placed does not get it: a
/// decal is cut once, against what was resident, like Source's.
pub(super) fn cut_decals(cache: &mut DecalCache, map: &LoadedMap, decals: &crate::ui::Decals) {
    if cache.generation != Some(map.generation) {
        cache.cut.clear();
        cache.generation = Some(map.generation);
    }
    cache
        .cut
        .retain(|id, _| decals.list.iter().any(|d| d.id == *id));
    for d in &decals.list {
        if cache.cut.contains_key(&d.id) {
            continue;
        }
        let mut spec = DecalSpec::new(&d.material, d.origin, d.normal, d.size);
        spec.rotation = d.rotation;
        let pieces = map
            .loaded()
            .flat_map(|(index, section)| {
                let cuts = kerosene_render::decals::build(&map.world, &section.chunks, &spec);
                cuts.into_iter().map(move |cut| (index, cut))
            })
            .collect();
        cache.cut.insert(d.id, pieces);
    }
}
