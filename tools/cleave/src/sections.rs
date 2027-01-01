// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Which section each shape belongs to, and the cordon.
//!
//! A section is a part of a level whose geometry the engine loads and unloads
//! around the player. A prefab placed as `streamed` is one, and so is every
//! shape with the same `"section" "name"`. Section 0 is the rest, and is
//! always there.
//!
//! The cordon is the other thing the editor says about which shapes to
//! compile: a box, and only what is at least partly in it is built, with
//! walls around it so that a player cannot wander out.

use crate::Warning;
use kerosene_map::{Map, Mesh, Solid};
use kerosene_math::Aabb;

/// A part of a level loaded and unloaded as one.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub name: String,
    pub bounds: Aabb,
}

/// The sections of one compile.
#[derive(Debug)]
pub struct SectionTable {
    pub sections: Vec<Section>,
}

impl Default for SectionTable {
    fn default() -> Self {
        let world = Section {
            name: kerosene_world::WORLD_SECTION.into(),
            bounds: Aabb::EMPTY,
        };
        SectionTable {
            sections: vec![world],
        }
    }
}

impl SectionTable {
    /// The section a shape of the world is in, by its `section` key, growing
    /// that section's bounds to hold it.
    pub fn assign(&mut self, mesh: &Mesh) -> u16 {
        let Some(name) = mesh.get("section").map(str::trim).filter(|n| !n.is_empty()) else {
            return 0;
        };
        let known = self.sections[1..]
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name));
        let index = known.map_or(self.sections.len(), |i| i + 1);
        if index == self.sections.len() {
            self.sections.push(Section {
                name: name.to_string(),
                bounds: Aabb::EMPTY,
            });
        }
        let section = &mut self.sections[index];
        section.bounds = section.bounds.union(&mesh.bounds());
        index as u16
    }
}

/// The material the cordon's own walls wear: drawn by nothing, solid to
/// everything.
pub const CORDON_MATERIAL: &str = "tools/nodraw";

/// How thick the cordon's sealing walls are.
const CORDON_WALL: f32 = 16.0;

/// The map, with only what is at least partly in a box.
///
/// Shapes are kept whole, entities in the box are kept, and six walls go up
/// around it. An `info_player_start` survives whatever the box is: a map with
/// no start is a map that cannot be played, and a cordon is for playing a
/// corner of a map.
pub fn cordon(map: &Map, bounds: Aabb) -> (Map, Vec<Warning>) {
    let mut out = map.clone();
    let mut warnings = Vec::new();
    let mut started = false;
    let keep = |e: &mut kerosene_map::Entity| {
        e.solids.retain(|s| s.bounds().intersects(&bounds));
        e.meshes.retain(|m| m.bounds().intersects(&bounds));
        !e.solids.is_empty() || !e.meshes.is_empty()
    };
    keep(&mut out.world);
    out.entities.retain_mut(|e| {
        if !e.solids.is_empty() || !e.meshes.is_empty() {
            return keep(e);
        }
        // What a baked prefab hangs from costs nothing, and what is left of
        // the prefab looks for it.
        let inside = bounds.contains_point(e.origin()) || e.has("baked");
        started |= inside && e.classname() == "info_player_start";
        inside
    });
    if !started && let Some(start) = map.by_classname("info_player_start").next() {
        // Moved inside rather than lost, so the cordon is playable.
        let mut start = start.clone();
        start.set_origin(bounds.center());
        out.entities.push(start);
        warnings.push(Warning {
            id: 0,
            message: "info_player_start was outside the cordon and was moved to its centre".into(),
        });
    }

    // The walls: six slabs just outside the box.
    let outer = bounds.expanded(CORDON_WALL);
    for axis in 0..3 {
        let mut low = outer;
        low.max[axis] = bounds.min[axis];
        let mut high = outer;
        high.min[axis] = bounds.max[axis];
        for wall in [low, high] {
            out.add_world_solid(Solid::cube(wall, CORDON_MATERIAL));
        }
    }
    (out, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_math::Vec3;

    fn map_with_two_rooms() -> Map {
        let mut map = Map::new();
        map.add_world_solid(Solid::cube(
            Aabb::new(Vec3::ZERO, Vec3::new(256.0, 64.0, 64.0)),
            "dev/grid",
        ));
        let light = map.add_entity("light");
        light.set_origin(Vec3::new(32.0, 32.0, 32.0));
        let far = map.add_entity("light");
        far.set_origin(Vec3::new(500.0, 32.0, 32.0));
        let start = map.add_entity("info_player_start");
        start.set_origin(Vec3::new(500.0, 32.0, 32.0));
        map
    }

    #[test]
    fn a_cordon_keeps_what_is_inside_and_seals_it() {
        let map = map_with_two_rooms();
        let (cut, warnings) = cordon(&map, Aabb::new(Vec3::ZERO, Vec3::splat(128.0)));
        // The one brush, whole though half of it sticks out, and six walls.
        assert_eq!(cut.world.solids.len(), 7);
        assert_eq!(cut.world.solids[0].bounds().max.x, 256.0);
        assert!(
            cut.world.solids[1..]
                .iter()
                .all(|s| s.sides[0].material == CORDON_MATERIAL)
        );
        // The far light is gone; the start was moved in rather than lost.
        assert_eq!(cut.by_classname("light").count(), 1);
        let start = cut.by_classname("info_player_start").next().unwrap();
        assert!(Aabb::new(Vec3::ZERO, Vec3::splat(128.0)).contains_point(start.origin()));
        assert_eq!(warnings.len(), 1);
        // Everything still has a unique id.
        assert!(Map::parse(&cut.to_text()).is_ok());
    }

    #[test]
    fn a_section_is_everything_that_names_it() {
        let mut table = SectionTable::default();
        let at = |x: f32, section: &str| {
            let bounds = Aabb::new(Vec3::splat(x), Vec3::splat(x + 64.0));
            let mut mesh = Mesh::from_solid(&Solid::cube(bounds, "dev/grid"), || 0);
            mesh.set("section", section);
            mesh
        };
        assert_eq!(table.assign(&at(0.0, "Attic")), 1);
        assert_eq!(table.assign(&at(100.0, "")), 0);
        assert_eq!(table.assign(&at(200.0, "cellar")), 2);
        assert_eq!(table.assign(&at(300.0, "attic")), 1);
        let attic = &table.sections[1];
        assert_eq!(attic.name, "Attic");
        assert_eq!(attic.bounds, Aabb::new(Vec3::ZERO, Vec3::splat(364.0)));
    }
}
