// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! `.kscene`: a map as it is made, before it is compiled.
//!
//! It is what Chisel saves, what version control keeps, and what Cleave
//! compiles into a `.kscene_c`. It is KeyValues text, deliberately, so that a
//! map can be read in a diff and repaired in a text editor when a tool breaks
//! it. A prefab is a map like any other, placed in another one.
//!
//! ```text
//! versioninfo { "formatversion" "2" }
//! world
//! {
//!     "id" "1"
//!     "classname" "worldspawn"
//!     mesh
//!     {
//!         "id" "2"
//!         vertices { "v" "0 0 0" "v" "0 64 0" "v" "64 64 0" "v" "64 0 0" }
//!         face { "id" "3" "v" "0 1 2 3" "material" "dev/grid" }
//!     }
//! }
//! entity { "id" "9" "classname" "info_player_start" "origin" "0 0 32" }
//! ```
//!
//! **Every shape is a mesh**: points, and the polygons between them. See
//! [`mesh`] for what a face carries, [`shapes`] for ready-made ones, and
//! [`Mesh`]'s methods for changing them.
//!
//! Maps used to be called `.kmap` and be made of brushes, which were written as
//! the planes around them. [`Map::parse`] still reads those, as meshes.

pub mod editor;
mod entity;
pub mod mesh;
pub mod shapes;
mod solid;
pub mod starter;
pub mod texture;

pub use editor::{Cordon, EditorData, Group, ObjectId, VisGroup};
pub use entity::Entity;
pub use kerosene_kv::{Connection, ParseConnectionError};
pub use kerosene_walk::WalkmapRule;
pub use mesh::{Edge, EditError, Mesh, MeshError, MeshFace, Picked, Push, polygon_normal};
pub use solid::SolidError;
pub use texture::{TextureAxis, default_axes_for_plane, rotate_axes};

use kerosene_kv::{Entry, KeyValues};
use kerosene_math::{Aabb, Vec3};
use std::collections::HashMap;
use thiserror::Error;

/// What a map's file is called, after the dot.
pub const EXTENSION: &str = "kscene";

/// What it was called when it was made of brushes. Still read, never written.
pub const OLD_EXTENSION: &str = "kmap";

/// The version of the format written into every file, and the newest that can
/// be read.
pub const FORMAT_VERSION: u32 = 2;

/// Default lightmap resolution, in world units per luxel.
///
/// 16 matches Source. It is coarse -- a 512-unit wall gets 32 luxels across --
/// but lightmap memory grows with the square of this, and detail comes from
/// normal maps rather than from baked resolution.
pub const DEFAULT_LIGHTMAP_SCALE: f32 = 16.0;

#[derive(Debug, Error)]
pub enum MapError {
    #[error(transparent)]
    Kv(#[from] kerosene_kv::ParseError),
    #[error("map has no 'world' block")]
    NoWorld,
    #[error("format {0} is from a newer Kerosene; this one reads up to {FORMAT_VERSION}")]
    TooNew(u32),
    #[error("brush {id}: {source}")]
    Solid {
        id: u32,
        #[source]
        source: SolidError,
    },
    #[error("mesh {id}: {source}")]
    Mesh {
        id: u32,
        #[source]
        source: MeshError,
    },
    #[error("entity {id} ({classname}): {detail}")]
    Entity {
        id: u32,
        classname: String,
        detail: String,
    },
    #[error("{count} objects share id {id}; ids must be unique within a map")]
    DuplicateId { id: u32, count: usize },
}

/// A whole map: the world, and every entity in it.
#[derive(Clone, Debug)]
pub struct Map {
    pub editor_version: u32,
    /// The `worldspawn` entity. Its meshes are the level itself, which never
    /// moves and is compiled in one piece; every other entity's are its own.
    pub world: Entity,
    pub entities: Vec<Entity>,
    /// The editor's visgroup tree. Objects name their groups by id in their
    /// [`EditorData`].
    pub visgroups: Vec<VisGroup>,
    /// The editor's groups. Flat; membership is by id on each object.
    pub groups: Vec<Group>,
    /// A box the editor and compiler restrict themselves to, when active.
    pub cordon: Option<Cordon>,
    /// Highest id handed out so far, so [`Map::next_id`] never collides.
    next_id: u32,
}

impl Default for Map {
    fn default() -> Self {
        Self::new()
    }
}

impl Map {
    /// An empty map with a bare `worldspawn`.
    pub fn new() -> Self {
        let mut world = Entity::new(1, "worldspawn");
        world.set("skyname", "dev/sky_kero");
        Map {
            editor_version: 100,
            world,
            entities: Vec::new(),
            visgroups: Vec::new(),
            groups: Vec::new(),
            cordon: None,
            next_id: 2,
        }
    }

    /// Allocate an id that nothing in this map is using.
    pub fn next_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Every entity including `worldspawn`.
    pub fn all_entities(&self) -> impl Iterator<Item = &Entity> {
        std::iter::once(&self.world).chain(self.entities.iter())
    }

    /// Every mesh in the map, with the entity that owns it.
    pub fn all_meshes(&self) -> impl Iterator<Item = (&Entity, &Mesh)> {
        self.all_entities()
            .flat_map(|e| e.meshes.iter().map(move |m| (e, m)))
    }

    pub fn find_mesh(&self, id: u32) -> Option<&Mesh> {
        self.all_meshes().map(|(_, m)| m).find(|m| m.id == id)
    }

    pub fn find_mesh_mut(&mut self, id: u32) -> Option<&mut Mesh> {
        std::iter::once(&mut self.world)
            .chain(self.entities.iter_mut())
            .flat_map(|e| e.meshes.iter_mut())
            .find(|m| m.id == id)
    }

    pub fn mesh_count(&self) -> usize {
        self.all_entities().map(|e| e.meshes.len()).sum()
    }

    /// Entities with the given classname.
    pub fn by_classname<'a>(&'a self, class: &'a str) -> impl Iterator<Item = &'a Entity> + 'a {
        self.all_entities().filter(move |e| e.classname() == class)
    }

    /// Entity carrying a given `targetname`, which is how I/O connections
    /// address their targets.
    pub fn by_targetname<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Entity> + 'a {
        self.all_entities()
            .filter(move |e| e.get("targetname") == Some(name))
    }

    /// The box around every mesh in the map.
    pub fn bounds(&self) -> Aabb {
        self.all_entities()
            .fold(Aabb::EMPTY, |b, e| b.union(&e.mesh_bounds()))
    }

    // ---- parsing ---------------------------------------------------------

    pub fn parse(text: &str) -> Result<Map, MapError> {
        let root = KeyValues::parse(text)?;

        let version =
            |key: &str, or: u32| root.block("versioninfo").map_or(or, |v| v.get_or(key, or));
        // Reading what it can of a newer file would lose the rest on saving.
        let format = version("formatversion", FORMAT_VERSION);
        if format > FORMAT_VERSION {
            return Err(MapError::TooNew(format));
        }

        let world_kv = root.block("world").ok_or(MapError::NoWorld)?;
        let world = Entity::from_kv(world_kv)?;

        let mut entities = Vec::new();
        for kv in root.blocks("entity") {
            entities.push(Entity::from_kv(kv)?);
        }

        let visgroups = root
            .block("visgroups")
            .map(|vg| vg.blocks("visgroup").map(VisGroup::from_kv).collect())
            .unwrap_or_default();
        let groups = root.blocks("group").map(Group::from_kv).collect();
        let cordon = root.block("cordon").and_then(Cordon::from_kv);

        let mut map = Map {
            editor_version: version("editorversion", 100),
            world,
            entities,
            visgroups,
            groups,
            cordon,
            next_id: 1,
        };
        map.reseed_next_id();
        map.assign_missing_ids();
        map.check_unique_ids()?;
        Ok(map)
    }

    /// Give an id to every object that came in without one.
    ///
    /// A hand-written map need not number its meshes; `read_id` leaves
    /// those at 0, and two of them would otherwise be reported as a
    /// duplicate of an id nobody wrote. Called after [`Self::reseed_next_id`]
    /// so the fresh ids land past everything the file did number.
    fn assign_missing_ids(&mut self) {
        let mut next = self.next_id;
        let mut fill = |id: &mut u32| {
            if *id == 0 {
                *id = next;
                next += 1;
            }
        };
        for e in std::iter::once(&mut self.world).chain(self.entities.iter_mut()) {
            fill(&mut e.id);
            for m in &mut e.meshes {
                fill(&mut m.id);
                for face in &mut m.faces {
                    fill(&mut face.id);
                }
            }
        }
        for g in &mut self.groups {
            fill(&mut g.id);
        }
        fn fill_visgroups(groups: &mut [VisGroup], fill: &mut impl FnMut(&mut u32)) {
            for g in groups {
                fill(&mut g.id);
                fill_visgroups(&mut g.children, fill);
            }
        }
        fill_visgroups(&mut self.visgroups, &mut fill);
        self.next_id = next;
    }

    /// Point `next_id` past everything already in the map.
    ///
    /// Called after load so that ids handed out by the editor cannot collide
    /// with ids that came from the file.
    pub fn reseed_next_id(&mut self) {
        let mut max = 0;
        for id in self.all_ids() {
            max = max.max(id);
        }
        self.next_id = max + 1;
    }

    /// Every id in the map: entities, meshes, faces, groups and visgroups.
    fn all_ids(&self) -> Vec<u32> {
        let mut ids = Vec::new();
        for e in self.all_entities() {
            ids.push(e.id);
            for m in &e.meshes {
                ids.push(m.id);
                ids.extend(m.faces.iter().map(|face| face.id));
            }
        }
        ids.extend(self.groups.iter().map(|g| g.id));
        for root in &self.visgroups {
            ids.extend(root.walk().iter().map(|(g, _)| g.id));
        }
        ids
    }

    /// Reject duplicate ids.
    ///
    /// Ids address objects across undo history, entity I/O and editor
    /// selection; two objects sharing one is a corruption that produces
    /// baffling behaviour much later, so it is caught at load.
    fn check_unique_ids(&self) -> Result<(), MapError> {
        let mut seen: HashMap<u32, usize> = HashMap::new();
        for id in self.all_ids() {
            *seen.entry(id).or_default() += 1;
        }
        // The lowest offending id, so the report is the same every load.
        match seen
            .iter()
            .filter(|(_, n)| **n > 1)
            .min_by_key(|(id, _)| **id)
        {
            Some((id, count)) => Err(MapError::DuplicateId {
                id: *id,
                count: *count,
            }),
            None => Ok(()),
        }
    }

    /// Check every mesh is well formed, collecting all problems at once.
    ///
    /// Reporting every bad one in one pass rather than stopping at the first
    /// is the difference between one fix-compile cycle and twenty.
    pub fn validate(&self) -> Vec<MapError> {
        let mut problems = Vec::new();
        for (_, mesh) in self.all_meshes() {
            if let Err(source) = mesh.validate() {
                problems.push(MapError::Mesh {
                    id: mesh.id,
                    source,
                });
            }
        }
        for e in self.entities.iter() {
            if e.classname().is_empty() {
                problems.push(MapError::Entity {
                    id: e.id,
                    classname: String::new(),
                    detail: "entity has no classname".into(),
                });
            }
            if !e.has_meshes() && !e.has("origin") {
                problems.push(MapError::Entity {
                    id: e.id,
                    classname: e.classname().to_string(),
                    detail: "has neither a shape nor an origin".into(),
                });
            }
        }
        problems
    }

    // ---- writing ---------------------------------------------------------

    pub fn to_text(&self) -> String {
        let mut root = KeyValues::new("");
        let mut vi = KeyValues::new("versioninfo");
        vi.push_value("editorversion", self.editor_version);
        vi.push_value("formatversion", FORMAT_VERSION);
        root.push_block(vi);
        if !self.visgroups.is_empty() {
            let mut vg = KeyValues::new("visgroups");
            for g in &self.visgroups {
                vg.push_block(g.to_kv());
            }
            root.push_block(vg);
        }
        root.push_block(self.world.to_kv("world"));
        for e in &self.entities {
            root.push_block(e.to_kv("entity"));
        }
        for g in &self.groups {
            root.push_block(g.to_kv());
        }
        if let Some(cordon) = &self.cordon {
            root.push_block(cordon.to_kv());
        }
        root.to_document()
    }

    /// Add an entity, assigning it a fresh id.
    pub fn add_entity(&mut self, classname: &str) -> &mut Entity {
        let id = self.next_id();
        self.entities.push(Entity::new(id, classname));
        self.entities.last_mut().expect("just pushed")
    }

    /// Add a mesh to the world, with fresh ids for it and its faces.
    pub fn add_world_mesh(&mut self, mut mesh: Mesh) -> u32 {
        self.renumber(&mut mesh);
        let id = mesh.id;
        self.world.meshes.push(mesh);
        id
    }

    /// Give fresh ids to a mesh and its faces: one that is a copy, or part, of
    /// another.
    pub fn renumber(&mut self, mesh: &mut Mesh) {
        mesh.id = 0;
        for face in &mut mesh.faces {
            face.id = 0;
        }
        self.number(mesh);
    }

    /// Give ids to whatever of a mesh has none: the faces an edit made.
    pub fn number(&mut self, mesh: &mut Mesh) {
        for id in std::iter::once(&mut mesh.id).chain(mesh.faces.iter_mut().map(|f| &mut f.id)) {
            if *id == 0 {
                *id = self.next_id();
            }
        }
    }

    /// Remove an entity by id, reporting whether it was there.
    pub fn remove_entity(&mut self, id: u32) -> bool {
        let before = self.entities.len();
        self.entities.retain(|e| e.id != id);
        before != self.entities.len()
    }

    // ---- editor metadata -------------------------------------------------

    /// Every object the editor can address, in map order.
    pub fn object_ids(&self) -> Vec<ObjectId> {
        let mut ids: Vec<ObjectId> = self
            .world
            .meshes
            .iter()
            .map(|m| ObjectId::Mesh(m.id))
            .collect();
        for e in &self.entities {
            ids.push(ObjectId::Entity(e.id));
            ids.extend(e.meshes.iter().map(|m| ObjectId::Mesh(m.id)));
        }
        ids
    }

    pub fn editor_data(&self, id: ObjectId) -> Option<&EditorData> {
        match id {
            ObjectId::Mesh(id) => self.find_mesh(id).map(|m| &m.editor),
            ObjectId::Entity(id) => self.entities.iter().find(|e| e.id == id).map(|e| &e.editor),
        }
    }

    pub fn editor_data_mut(&mut self, id: ObjectId) -> Option<&mut EditorData> {
        match id {
            ObjectId::Mesh(id) => self.find_mesh_mut(id).map(|m| &mut m.editor),
            ObjectId::Entity(id) => self
                .entities
                .iter_mut()
                .find(|e| e.id == id)
                .map(|e| &mut e.editor),
        }
    }

    /// The entity a mesh belongs to, or `None` for one of the world's.
    pub fn owner_of(&self, mesh: u32) -> Option<&Entity> {
        self.entities
            .iter()
            .find(|e| e.meshes.iter().any(|m| m.id == mesh))
    }

    /// Every visgroup, depth first, with its depth.
    pub fn walk_visgroups(&self) -> Vec<(&VisGroup, usize)> {
        self.visgroups.iter().flat_map(|g| g.walk()).collect()
    }

    pub fn visgroup(&self, id: u32) -> Option<&VisGroup> {
        self.visgroups.iter().find_map(|g| g.find(id))
    }

    pub fn visgroup_mut(&mut self, id: u32) -> Option<&mut VisGroup> {
        self.visgroups.iter_mut().find_map(|g| g.find_mut(id))
    }

    /// Create a visgroup, under `parent` when given, and return its id.
    pub fn add_visgroup(&mut self, name: &str, parent: Option<u32>) -> u32 {
        let id = self.next_id();
        let group = VisGroup::new(id, name);
        match parent.and_then(|p| self.visgroup_mut(p)) {
            Some(parent) => parent.children.push(group),
            None => self.visgroups.push(group),
        }
        id
    }

    /// Delete a visgroup. Its children move up to where it was, and every
    /// object that was in it forgets it.
    pub fn remove_visgroup(&mut self, id: u32) -> bool {
        fn take(groups: &mut Vec<VisGroup>, id: u32) -> Option<VisGroup> {
            if let Some(i) = groups.iter().position(|g| g.id == id) {
                let removed = groups.remove(i);
                let children = removed.children.clone();
                for (offset, child) in children.into_iter().enumerate() {
                    groups.insert(i + offset, child);
                }
                return Some(removed);
            }
            groups.iter_mut().find_map(|g| take(&mut g.children, id))
        }
        let Some(_) = take(&mut self.visgroups, id) else {
            return false;
        };
        for object in self.object_ids() {
            if let Some(data) = self.editor_data_mut(object) {
                data.remove_from_visgroup(id);
            }
        }
        true
    }

    /// Whether a visgroup is shown: it and every ancestor must be visible.
    /// An id that names no visgroup is treated as visible, so a stale
    /// membership hides nothing.
    pub fn is_visgroup_visible(&self, id: u32) -> bool {
        fn visible_in(groups: &[VisGroup], id: u32) -> Option<bool> {
            for g in groups {
                if g.id == id {
                    return Some(g.visible);
                }
                if let Some(below) = visible_in(&g.children, id) {
                    return Some(g.visible && below);
                }
            }
            None
        }
        visible_in(&self.visgroups, id).unwrap_or(true)
    }

    /// The objects in a visgroup.
    pub fn visgroup_members(&self, id: u32) -> Vec<ObjectId> {
        self.object_ids()
            .into_iter()
            .filter(|&o| self.editor_data(o).is_some_and(|d| d.in_visgroup(id)))
            .collect()
    }

    /// The objects in a group.
    pub fn group_members(&self, id: u32) -> Vec<ObjectId> {
        self.object_ids()
            .into_iter()
            .filter(|&o| self.editor_data(o).is_some_and(|d| d.group == Some(id)))
            .collect()
    }
}

/// Helper used by the KeyValues readers to pull an id, defaulting to 0.
pub(crate) fn read_id(kv: &KeyValues) -> u32 {
    kv.get_or("id", 0u32)
}

/// Split a KeyValues block into its plain properties, skipping known
/// sub-blocks that have dedicated handling.
pub(crate) fn plain_properties(kv: &KeyValues) -> Vec<(String, String)> {
    kv.entries
        .iter()
        .filter_map(|e| match e {
            Entry::Pair(k, v) => Some((k.clone(), v.clone())),
            Entry::Block(_) => None,
        })
        .collect()
}

/// Format a `Vec3` the way map files spell it.
pub(crate) fn vec3_to_kv(v: Vec3) -> String {
    use kerosene_kv::format_float as f;
    format!("{} {} {}", f(v.x), f(v.y), f(v.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_mesh_survives_the_file_and_shares_the_id_space() {
        let text = r#"
world
{
    "id" "1"
    "classname" "worldspawn"
    mesh
    {
        "id" "2"
        vertices { "v" "0 0 0" "v" "0 64 0" "v" "64 64 0" "v" "64 0 0" }
        face { "id" "3" "v" "0 1 2 3" "material" "dev/floor" }
    }
}
"#;
        let map = Map::parse(text).unwrap();
        assert_eq!(map.world.meshes.len(), 1);
        assert!(map.validate().is_empty());
        let back = Map::parse(&map.to_text()).unwrap();
        assert_eq!(back.world.meshes, map.world.meshes);
        assert_eq!(back.find_mesh(2).unwrap().faces[0].material, "dev/floor");

        // Two meshes sharing an id is the corruption ids exist to catch.
        let clash = text.replace("    mesh", "    mesh { \"id\" \"2\" }\n    mesh");
        assert!(matches!(
            Map::parse(&clash),
            Err(MapError::DuplicateId { id: 2, .. })
        ));
    }

    /// A map from when they were made of brushes.
    const SAMPLE: &str = r#"
versioninfo { "editorversion" "100" "formatversion" "1" }
world
{
    "id" "1"
    "classname" "worldspawn"
    "skyname" "dev/sky_kero"
    solid
    {
        "id" "2"
        side { "id" "3"  "plane" "(64 0 64) (0 0 64) (0 64 64)" "material" "dev/grid" }
        side { "id" "4"  "plane" "(0 64 0) (0 0 0) (64 0 0)"     "material" "dev/grid" }
        side { "id" "5"  "plane" "(64 64 0) (64 0 0) (64 0 64)"  "material" "dev/grid" }
        side { "id" "6"  "plane" "(0 0 64) (0 0 0) (0 64 0)"     "material" "dev/grid" }
        side { "id" "7"  "plane" "(0 64 64) (0 64 0) (64 64 0)"  "material" "dev/grid" }
        side { "id" "8"  "plane" "(64 0 0) (0 0 0) (0 0 64)"     "material" "dev/grid" }
    }
}
entity
{
    "id" "9"
    "classname" "info_player_start"
    "origin" "32 32 80"
}
entity
{
    "id" "10"
    "classname" "door"
    "targetname" "door1"
    connections { "OnFullyOpen" "relay1,Trigger,,0.5,-1" }
}
"#;

    #[test]
    fn parses_world_and_entities() {
        let map = Map::parse(SAMPLE).unwrap();
        assert_eq!(map.world.classname(), "worldspawn");
        assert_eq!(map.world.get("skyname"), Some("dev/sky_kero"));
        assert_eq!(map.world.meshes.len(), 1);
        assert_eq!(map.entities.len(), 2);
        assert_eq!(map.by_classname("info_player_start").count(), 1);
    }

    #[test]
    fn round_trips_through_text() {
        let map = Map::parse(SAMPLE).unwrap();
        let again = Map::parse(&map.to_text()).unwrap();
        assert_eq!(map.world.meshes.len(), again.world.meshes.len());
        assert_eq!(map.entities.len(), again.entities.len());
        assert_eq!(again.entities[1].connections.len(), 1);
        assert_eq!(again.to_text(), map.to_text(), "writing must be stable");
    }

    #[test]
    fn an_old_map_opens_as_meshes_and_is_written_as_one() {
        let map = Map::parse(SAMPLE).unwrap();
        let mesh = &map.world.meshes[0];
        assert!(mesh.is_closed() && mesh.is_convex());
        assert_eq!((mesh.id, mesh.vertices.len(), mesh.faces.len()), (2, 8, 6));
        let text = map.to_text();
        assert!(!text.contains("solid") && !text.contains("plane"), "{text}");
        assert!(text.contains("\"formatversion\" \"2\""));
    }

    #[test]
    fn a_map_from_a_newer_kerosene_is_refused_rather_than_cut_down() {
        let newer = SAMPLE.replace("\"formatversion\" \"1\"", "\"formatversion\" \"3\"");
        assert!(matches!(Map::parse(&newer), Err(MapError::TooNew(3))));
    }

    #[test]
    fn a_missing_world_is_an_error() {
        assert!(matches!(
            Map::parse("versioninfo { }"),
            Err(MapError::NoWorld)
        ));
    }

    #[test]
    fn objects_written_without_ids_are_numbered_rather_than_rejected() {
        // Strip the side ids: a hand-written map need not number anything.
        let unnumbered = SAMPLE
            .replace("\"id\" \"3\"", "")
            .replace("\"id\" \"4\"", "");
        let map = Map::parse(&unnumbered).expect("missing ids are assigned, not duplicates");
        let faces = &map.world.meshes[0].faces;
        assert!(faces.iter().all(|f| f.id != 0));
        assert_ne!(faces[0].id, faces[1].id);
        assert!(faces[0].id > 10, "fresh ids land past the file's own");
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let bad = SAMPLE.replace("\"id\" \"9\"", "\"id\" \"1\"");
        assert!(matches!(
            Map::parse(&bad),
            Err(MapError::DuplicateId { id: 1, .. })
        ));
    }

    #[test]
    fn new_ids_never_collide_with_loaded_ones() {
        let mut map = Map::parse(SAMPLE).unwrap();
        let fresh = map.next_id();
        assert!(
            fresh > 10,
            "next id {fresh} must clear every id in the file"
        );
        assert!(map.all_entities().all(|e| e.id != fresh));
    }

    #[test]
    fn bounds_cover_the_world() {
        let map = Map::parse(SAMPLE).unwrap();
        let b = map.bounds();
        assert_eq!(b.min, Vec3::ZERO);
        assert_eq!(b.max, Vec3::splat(64.0));
    }

    #[test]
    fn validate_reports_every_bad_shape_not_just_the_first() {
        // Two brushes with too few faces to enclose anything.
        let src = r#"
world { "id" "1" "classname" "worldspawn"
  solid { "id" "2" side { "id" "3" "plane" "(0 0 0) (0 64 0) (64 64 0)" "material" "x" } }
  solid { "id" "4" side { "id" "5" "plane" "(0 0 0) (0 64 0) (64 64 0)" "material" "x" } }
}"#;
        let map = Map::parse(src).unwrap();
        assert_eq!(map.validate().len(), 2);
    }

    #[test]
    fn editor_blocks_round_trip_and_are_absent_when_unused() {
        let mut map = Map::parse(SAMPLE).unwrap();
        let plain = map.to_text();
        assert!(
            !plain
                .lines()
                .any(|l| matches!(l.trim(), "visgroups" | "editor" | "group" | "cordon")),
            "a map that uses none of the editor blocks must not grow any"
        );

        let cave = map.add_visgroup("Cave", None);
        let pool = map.add_visgroup("Pool", Some(cave));
        map.visgroup_mut(cave).unwrap().visible = false;
        let mesh = map.world.meshes[0].id;
        map.editor_data_mut(ObjectId::Mesh(mesh))
            .unwrap()
            .add_to_visgroup(pool);
        let group = map.next_id();
        map.groups.push(Group {
            id: group,
            editor: EditorData::default(),
        });
        map.editor_data_mut(ObjectId::Entity(9)).unwrap().group = Some(group);
        map.editor_data_mut(ObjectId::Entity(9)).unwrap().comments = "spawn".into();
        map.cordon = Some(Cordon {
            bounds: Aabb::new(Vec3::ZERO, Vec3::splat(128.0)),
            active: true,
        });

        let text = map.to_text();
        let again = Map::parse(&text).unwrap();
        assert_eq!(again.visgroups, map.visgroups);
        assert_eq!(again.groups, map.groups);
        assert_eq!(again.cordon, map.cordon);
        assert_eq!(again.world.meshes[0].editor.visgroups, vec![pool]);
        assert_eq!(again.entities[0].editor.group, Some(group));
        assert_eq!(again.entities[0].editor.comments, "spawn");
        assert_eq!(again.to_text(), text, "writing must be stable");

        // The editor block is not a property: it must not reach the game.
        assert!(
            again.entities[0]
                .properties
                .iter()
                .all(|(k, _)| k != "comments")
        );

        assert_eq!(again.visgroup_members(pool), vec![ObjectId::Mesh(mesh)]);
        assert_eq!(again.group_members(group), vec![ObjectId::Entity(9)]);
        assert!(
            !again.is_visgroup_visible(pool),
            "a child is hidden by its hidden parent"
        );
        assert!(again.is_visgroup_visible(9999), "a stale id hides nothing");
    }

    #[test]
    fn removing_a_visgroup_reparents_children_and_strips_members() {
        let mut map = Map::parse(SAMPLE).unwrap();
        let cave = map.add_visgroup("Cave", None);
        let pool = map.add_visgroup("Pool", Some(cave));
        let mesh = map.world.meshes[0].id;
        let data = map.editor_data_mut(ObjectId::Mesh(mesh)).unwrap();
        data.add_to_visgroup(cave);
        data.add_to_visgroup(pool);

        assert!(map.remove_visgroup(cave));
        assert!(!map.remove_visgroup(cave));
        assert_eq!(map.visgroups.len(), 1);
        assert_eq!(map.visgroups[0].id, pool, "the child moved up");
        assert_eq!(map.world.meshes[0].editor.visgroups, vec![pool]);
    }

    #[test]
    fn visgroup_and_group_ids_share_the_map_id_space() {
        let mut map = Map::parse(SAMPLE).unwrap();
        let vg = map.add_visgroup("A", None);
        let text = map.to_text();
        let again = Map::parse(&text).unwrap();
        assert!(again.all_ids().contains(&vg));
        let colliding = text.replacen(&format!("\"id\" \"{vg}\""), "\"id\" \"9\"", 1);
        assert!(matches!(
            Map::parse(&colliding),
            Err(MapError::DuplicateId { id: 9, .. })
        ));
    }

    #[test]
    fn the_starter_room_survives_a_round_trip_unchanged() {
        for with_pickup in [false, true] {
            let map = crate::starter::room(with_pickup);
            let again = Map::parse(&map.to_text()).unwrap();
            assert_eq!(again.to_text(), map.to_text());
            assert_eq!(again.mesh_count(), map.mesh_count());
            assert_eq!(again.entities.len(), map.entities.len());
        }
    }

    #[test]
    fn editing_helpers_keep_ids_unique() {
        let mut map = Map::new();
        let cube = Mesh::cube(Aabb::new(Vec3::ZERO, Vec3::splat(64.0)), "dev/grid");
        map.add_world_mesh(cube.clone());
        map.add_world_mesh(cube);
        map.add_entity("light");
        let ids = map.all_ids();
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "ids collided: {ids:?}");
    }
}
