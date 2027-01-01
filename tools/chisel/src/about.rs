// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What the selected meshes are, as the compiler will see them.
//!
//! A mesh has next to no keyvalues -- everything about it lives in its faces
//! and its shape -- so for a long time selecting one showed a page headed
//! "properties" that contained nothing but a list of entity classes to tie it
//! to. That is not what its properties are, and it left the one thing a
//! designer most needs to know unanswerable without compiling the map: *what
//! will this actually be?*
//!
//! The answer comes from Cleave's own material table rather than from a copy
//! of it here. An editor that explained tool textures differently from the
//! tool that acts on them would be worse than one that did not explain them.

use crate::document::Document;
use kerosene_map::Mesh;
use kerosene_math::Aabb;

/// Everything the inspector shows for selected meshes.
#[derive(Clone, Debug, PartialEq)]
pub struct About {
    pub meshes: usize,
    pub faces: usize,
    /// The extent of the whole selection.
    pub bounds: Aabb,
    /// Every material used, once each, in the order first seen.
    pub materials: Vec<String>,
    /// What they compile as, in words.
    pub compiles_as: String,
    /// The class of the entity they belong to, if it is not the world.
    pub classname: Option<String>,
    /// One of them has faces that do not all wear the same material.
    pub mixed_materials: bool,
    /// How they collide, in words.
    pub collides_as: &'static str,
}

impl About {
    /// Describe whatever meshes are selected, or `None` if none are.
    pub fn selection(document: &Document) -> Option<About> {
        // Whatever the selection is *about*: the meshes picked directly, or
        // those of a picked entity. Clicking a door selects the door, and a
        // panel that then said "nothing selected" would be the same split
        // this panel exists to remove.
        let selected = document.selected_mesh_ids();
        let world = document.map.world.id;
        let mut bounds = Aabb::EMPTY;
        let mut materials: Vec<String> = Vec::new();
        let mut owners: Vec<Option<&str>> = Vec::new();
        let mut faces = 0;
        let mut mixed = false;
        let mut exact = true;

        for (entity, mesh) in document.map.all_meshes() {
            if !selected.contains(&mesh.id) {
                continue;
            }
            faces += mesh.faces.len();
            bounds = bounds.union(&mesh.bounds());

            // The world is not a class. Calling a wall a "worldspawn" would be
            // true and useless -- nobody thinks of a wall as an entity, and
            // the word would only invite tying it to something.
            owners.push((entity.id != world).then(|| entity.classname()));

            mixed |= !all_one_material(mesh);
            exact &= mesh.is_closed() && mesh.is_convex();
            for face in &mesh.faces {
                if !materials.iter().any(|m| m == &face.material) {
                    materials.push(face.material.clone());
                }
            }
        }

        // Only when every selected mesh agrees. A selection spanning a door
        // and a wall has no single class, and naming one of them would be a
        // worse answer than naming none.
        let first = owners.first()?;
        let classname = match owners.iter().all(|o| o == first) {
            true => first.map(str::to_string),
            false => None,
        };

        let compiles_as = cleave::material::describe_mesh(&materials, classname.as_deref());
        Some(About {
            meshes: owners.len(),
            faces,
            bounds,
            materials,
            compiles_as,
            classname,
            mixed_materials: mixed,
            collides_as: match exact {
                true => "as one solid piece",
                false => "face by face",
            },
        })
    }

    /// What each material in the selection does, paired with its name.
    pub fn material_meanings(&self) -> Vec<(&str, &'static str)> {
        self.materials
            .iter()
            .map(|m| (m.as_str(), cleave::material::describe(m)))
            .collect()
    }

    /// Materials that are `tools/` names the compiler does not recognise.
    ///
    /// A typo here does not fail the compile: the mesh silently becomes an
    /// ordinary part of the world, which is how a doorway gets walled off by a
    /// misspelling nobody sees.
    pub fn unknown_tools(&self) -> Vec<&str> {
        self.materials
            .iter()
            .filter(|m| m.to_lowercase().starts_with("tools/"))
            .filter(|m| !cleave::material::is_known_tool(m))
            .map(String::as_str)
            .collect()
    }
}

/// The material a class wants its meshes to wear, if it wants one.
///
/// A trigger has to be invisible: it is a region, not a wall, and one you can
/// see is one drawn across the middle of a room for no reason. In Hammer you
/// texture it yourself and the map compiles wrong -- as a solid block in a
/// doorway -- if you forget. There is no reason for that to be a thing anyone
/// has to remember, because the class already says what the mesh is for.
///
/// `None` means the class has no opinion and whatever is on the faces stays.
/// A door is textured like a door, and only a designer knows which door.
pub fn material_for_class(classname: &str) -> Option<&'static str> {
    let lower = classname.to_lowercase();
    if lower.starts_with("trigger_") {
        return Some("tools/trigger");
    }
    match lower.as_str() {
        // A ladder is invisible by definition, so texturing it by hand is a
        // step with exactly one right answer -- which is a step to remove.
        "ladder" => Some("tools/ladder"),
        _ => None,
    }
}

fn all_one_material(mesh: &Mesh) -> bool {
    let mut faces = mesh.faces.iter();
    let Some(first) = faces.next() else {
        return true;
    };
    faces.all(|f| f.material == first.material)
}

#[cfg(test)]
mod tests;
