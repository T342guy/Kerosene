// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Which section each shape belongs to, and the cordon.
//!
//! A section is a visgroup the designer marked as streamed; the engine loads
//! and unloads its geometry around the player. Cleave numbers them in the
//! order the visgroup tree lists them, section 0 being the world -- every
//! shape in no streamed group -- and tags each shape with its number. A shape
//! can also name its section outright with `"section" "name"`, for a map
//! written by hand or by a tool that has no visgroups.
//!
//! The cordon is the other thing the editor says about which shapes to
//! compile: a box, and only what is at least partly in it is built, with
//! walls around it so that a player cannot wander out.

use crate::Warning;
use kerosene_map::{Map, Mesh, Solid};
use kerosene_math::Aabb;
use std::collections::HashMap;

/// A part of a level loaded and unloaded as one.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub name: String,
    pub bounds: Aabb,
}

/// The sections of one compile.
#[derive(Debug, Default)]
pub struct SectionTable {
    pub sections: Vec<Section>,
    by_visgroup: HashMap<u32, u16>,
    by_name: HashMap<String, u16>,
}

impl SectionTable {
    /// One section per streamed visgroup, depth first, after the world.
    pub fn of(map: &Map) -> SectionTable {
        let mut table = SectionTable {
            sections: vec![Section {
                name: kerosene_world::WORLD_SECTION.into(),
                bounds: Aabb::EMPTY,
            }],
            ..Default::default()
        };
        for group in map.sections() {
            let index = table.sections.len() as u16;
            table.sections.push(Section {
                name: group.name.clone(),
                bounds: Aabb::EMPTY,
            });
            table.by_visgroup.insert(group.id, index);
            table
                .by_name
                .entry(group.name.to_ascii_lowercase())
                .or_insert(index);
        }
        table
    }

    /// The section a shape of the world is in, growing that section's bounds
    /// to hold it. One in two streamed groups takes the first and is
    /// reported; a `section` key names one by name, making it if need be.
    pub fn assign(&mut self, mesh: &Mesh, warnings: &mut Vec<Warning>) -> u16 {
        let mut index = 0u16;
        let mut groups = mesh
            .editor
            .visgroups
            .iter()
            .filter_map(|id| self.by_visgroup.get(id).copied());
        if let Some(first) = groups.next() {
            index = first;
            if groups.next().is_some() {
                warnings.push(Warning {
                    id: mesh.id,
                    message: format!(
                        "is in more than one streamed visgroup; compiled into '{}'",
                        self.sections[first as usize].name
                    ),
                });
            }
        }
        if index == 0
            && let Some(name) = mesh.get("section").map(str::trim).filter(|n| !n.is_empty())
        {
            let key = name.to_ascii_lowercase();
            index = match self.by_name.get(&key) {
                Some(&i) => i,
                None => {
                    let i = self.sections.len() as u16;
                    self.sections.push(Section {
                        name: name.to_string(),
                        bounds: Aabb::EMPTY,
                    });
                    self.by_name.insert(key, i);
                    i
                }
            };
        }
        if index != 0 {
            let section = &mut self.sections[index as usize];
            section.bounds = section.bounds.union(&mesh.bounds());
        }
        index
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
        let inside = bounds.contains_point(e.origin());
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
    fn sections_come_from_streamed_visgroups_and_section_keys() {
        let mut map = Map::new();
        let cave = map.add_visgroup("Cave", None);
        map.visgroup_mut(cave).unwrap().stream = true;
        let plain = map.add_visgroup("Not streamed", None);
        let mut a = Solid::cube(Aabb::new(Vec3::ZERO, Vec3::splat(64.0)), "dev/grid");
        a.editor.add_to_visgroup(plain);
        a.editor.add_to_visgroup(cave);
        let mut b = Solid::cube(
            Aabb::new(Vec3::splat(128.0), Vec3::splat(192.0)),
            "dev/grid",
        );
        b.set("section", "Attic");
        let c = Solid::cube(
            Aabb::new(Vec3::splat(256.0), Vec3::splat(300.0)),
            "dev/grid",
        );

        let mut table = SectionTable::of(&map);
        let mut warnings = Vec::new();
        let [a, b, c] = [a, b, c].map(|s| Mesh::from_solid(&s, || 0));
        assert_eq!(table.assign(&a, &mut warnings), 1);
        assert_eq!(
            table.assign(&b, &mut warnings),
            2,
            "a named section is made"
        );
        assert_eq!(table.assign(&c, &mut warnings), 0);
        assert!(warnings.is_empty());
        assert_eq!(table.sections.len(), 3);
        assert_eq!(table.sections[1].name, "Cave");
        assert_eq!(table.sections[1].bounds, a.bounds());
        assert_eq!(table.sections[2].name, "Attic");
    }
}
