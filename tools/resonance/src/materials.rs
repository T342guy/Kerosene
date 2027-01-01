// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What each surface in the map does to sound.
//!
//! A ray that hits a wall needs to know how much of it comes back, per band,
//! and the wall is a number. This is the table from one to the other, built
//! once from the map's material names and the `.kmat` files behind
//! them, so the hot loop is an array lookup.

use kerosene_asset::{AcousticProfile, Material, SurfaceProperty, material_source_path};
use kerosene_world::World;
use std::path::Path;

/// Absorption by the material a trace says it hit.
pub struct Absorption {
    by_index: Vec<[f32; 4]>,
    fallback: [f32; 4],
    /// Material names that could not be read, for the report.
    pub missing: Vec<String>,
}

impl Absorption {
    /// Build the table by asking `lookup` for each material the map names.
    /// A material `lookup` cannot find gets the default profile and is
    /// listed in `missing`.
    pub fn build(
        world: &World,
        mut lookup: impl FnMut(&str) -> Option<AcousticProfile>,
    ) -> Absorption {
        let fallback = AcousticProfile::of(&SurfaceProperty::Default).0;
        let mut missing = std::collections::BTreeSet::new();
        let by_index = world
            .materials
            .iter()
            .map(|material| {
                let name = material.name.as_str();
                let profile = if name.is_empty() { None } else { lookup(name) };
                if profile.is_none() && !name.is_empty() {
                    missing.insert(name.to_string());
                }
                profile.map_or(fallback, |p| [0, 1, 2, 3].map(|band| p.band(band)))
            })
            .collect();
        Absorption {
            by_index,
            fallback,
            missing: missing.into_iter().collect(),
        }
    }

    /// The table for a level whose materials are all in one content tree.
    pub fn from_content(world: &World, content: &Path) -> Absorption {
        Absorption::build(world, reader(content))
    }

    /// Every surface the default: for a map with no content tree, or a test.
    pub fn uniform(world: &World, profile: AcousticProfile) -> Absorption {
        Absorption::build(world, |_| Some(profile))
    }

    /// Absorption per band of the surface a trace hit.
    #[inline]
    pub fn of(&self, index: Option<usize>) -> [f32; 4] {
        index
            .and_then(|i| self.by_index.get(i))
            .copied()
            .unwrap_or(self.fallback)
    }
}

/// What a material in a content tree does to sound.
///
/// Reads each `.kmat` through the VFS the way the engine will, so a material
/// in a `.vault` counts as much as one on disk.
fn reader(content: &Path) -> impl FnMut(&str) -> Option<AcousticProfile> + use<> {
    let mut vfs = kerosene_vfs::Vfs::new();
    vfs.add_directory(content, "GAME");
    for archive in std::fs::read_dir(content)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| kerosene_vfs::ext::is(p, kerosene_vfs::ext::ARCHIVE))
    {
        let _ = vfs.mount_archive(&archive, "GAME");
    }
    move |name| {
        let text = vfs.read_string(&material_source_path(name)).ok()?;
        Material::parse(&text).ok().map(|m| m.acoustics())
    }
}
