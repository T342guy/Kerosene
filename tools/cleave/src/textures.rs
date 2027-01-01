// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What the compile needs to know of each material, read from the compiled
//! content the way the engine will read it.
//!
//! Through the VFS rather than the source PNG, for the reason Chisel gives:
//! the engine draws the `.ktex`, and a size read from anything else is a guess
//! about what Alchemy did.

use crate::compile::Texture;
use kerosene_map::Map;
use kerosene_vfs::Vfs;
use std::collections::HashMap;
use std::path::Path;

/// Every material a map wears, by its name in lower case. One with no compiled
/// texture behind it is left out, and the compile warns about it by name.
pub fn of_map(map: &Map, content: &Path) -> HashMap<String, Texture> {
    let vfs = Vfs::of_content(content);
    let mut found = HashMap::new();
    let worn = map
        .all_solids()
        .flat_map(|(_, s)| s.sides.iter().map(|side| &side.material))
        .chain(
            map.all_meshes()
                .flat_map(|(_, m)| m.faces.iter().map(|face| &face.material)),
        );
    for name in worn {
        let key = name.to_ascii_lowercase();
        if !found.contains_key(&key)
            && let Some(texture) = read(&vfs, name)
        {
            found.insert(key, texture);
        }
    }
    found
}

fn read(vfs: &Vfs, name: &str) -> Option<Texture> {
    let text = vfs
        .read_string(&kerosene_asset::material_source_path(name))
        .ok()?;
    let material = kerosene_asset::Material::parse(&text).ok()?;
    let texture = material.drawn_texture(vfs, name)?;
    Some(Texture {
        size: (texture.width(), texture.height()),
        reflectivity: (texture.reflectivity * material.color_tint()).to_array(),
        see_through: material.is_translucent(),
    })
}
