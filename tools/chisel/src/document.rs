// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The document being edited: a map, a selection, and an undo history.
//!
//! Every change goes through [`Document::apply`], which is what makes undo
//! work. An editor where some operations are undoable and others are not is
//! worse than one with no undo at all, because you stop trusting it.
//!
//! Undo is implemented by snapshotting the map. That is the unglamorous
//! choice -- a command pattern with inverse operations is more elegant and
//! uses far less memory -- but the map of a large level is a few megabytes,
//! and correctness here is worth more than the memory. An inverse operation
//! that is subtly wrong corrupts the level silently.

use crate::grid::Grid;
use kerosene_map::{Edge, EditError, Entity, Map, Mesh, MeshFace, WalkmapRule};
use kerosene_math::{Aabb, Plane, Vec3};
use std::collections::HashSet;
use std::path::PathBuf;

mod geometry;
mod parts;
mod visibility;
pub use geometry::ClipMode;
pub use parts::{Part, SelectMode, corners, place};
pub use visibility::AutoGroup;

/// How many undo steps to keep.
pub const MAX_UNDO: usize = 128;

/// What is currently selected: whole objects, and parts of meshes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    /// Meshes, by id. One that belongs to an entity is usually selected by
    /// its entity instead.
    pub meshes: HashSet<u32>,
    pub entities: HashSet<u32>,
    /// Single faces: `(mesh id, face id)`.
    pub faces: HashSet<(u32, u32)>,
    /// Single edges: the mesh's id, and the corners at the edge's ends.
    pub edges: HashSet<(u32, Edge)>,
    /// Single corners: the mesh's id, and the corner's place in its list.
    pub vertices: HashSet<(u32, u32)>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.len() == 0 && !self.has_parts()
    }

    /// Whether anything less than a whole object is picked.
    pub fn has_parts(&self) -> bool {
        !(self.faces.is_empty() && self.edges.is_empty() && self.vertices.is_empty())
    }

    /// How many things are selected. Edges and corners are not counted: they
    /// are only ever picked on a mesh that is.
    pub fn len(&self) -> usize {
        self.entities.len() + self.meshes.len() + self.faces.len()
    }

    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    /// Let go of faces, edges and corners, and keep the objects.
    pub fn clear_parts(&mut self) {
        self.faces.clear();
        self.edges.clear();
        self.vertices.clear();
    }

    /// Let go of one mesh's faces, edges and corners.
    pub fn clear_parts_of(&mut self, mesh: u32) {
        self.faces.retain(|(m, _)| *m != mesh);
        self.edges.retain(|(m, _)| *m != mesh);
        self.vertices.retain(|(m, _)| *m != mesh);
    }
}

/// Objects copied out of a map, ready to paste into it or another.
#[derive(Clone, Debug, Default)]
pub struct Clipboard {
    /// The world's own meshes.
    pub meshes: Vec<Mesh>,
    /// Whole entities, with their meshes.
    pub entities: Vec<Entity>,
    /// Single meshes picked out of an entity, with that entity's id.
    pub entity_meshes: Vec<(u32, Mesh)>,
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.meshes.len() + self.entities.len() + self.entity_meshes.len()
    }
}

/// What an edit did, for the undo history and the status bar.
#[derive(Clone, Debug, PartialEq)]
pub struct EditLabel(pub String);

impl EditLabel {
    pub fn new(text: impl Into<String>) -> Self {
        EditLabel(text.into())
    }
}

struct Snapshot {
    map: Map,
    selection: Selection,
    label: EditLabel,
}

/// The editor's state.
pub struct Document {
    pub map: Map,
    pub selection: Selection,
    pub grid: Grid,
    pub path: Option<PathBuf>,
    /// Material put on whatever is made next.
    pub current_material: String,
    /// Auto visgroups switched off this session. See [`AutoGroup`].
    pub auto_hidden: HashSet<AutoGroup>,
    /// Hammer's "ignore groups": pick one member without the rest.
    pub ignore_groups: bool,
    /// The cordon box is being sized by its grips rather than the selection.
    pub editing_cordon: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// How deep the undo stack was when the map was last saved (or loaded),
    /// or `None` when that state can no longer be reached by undoing.
    ///
    /// A depth rather than a flag: the map is clean whenever the undo stack
    /// is back at this depth, so undoing an edit to where the file is
    /// takes the `*` off the title again, and redoing puts it back.
    saved_at: Option<usize>,
    /// Bumped whenever the map changes, by an edit or by undo.
    ///
    /// The UI holds edit buffers -- a half-typed property value is not in the
    /// document yet -- and needs to know when what it is buffering has gone
    /// stale underneath it. Comparing the whole map would work and would cost
    /// a clone per frame.
    revision: u64,
}

impl Default for Document {
    fn default() -> Self {
        Document::new()
    }
}

impl Document {
    pub fn new() -> Self {
        Document {
            map: Map::new(),
            selection: Selection::default(),
            grid: Grid::default(),
            path: None,
            current_material: "dev/grid".to_string(),
            auto_hidden: HashSet::new(),
            ignore_groups: false,
            editing_cordon: false,
            undo: Vec::new(),
            redo: Vec::new(),
            saved_at: Some(0),
            revision: 0,
        }
    }

    pub fn open(path: PathBuf) -> anyhow::Result<Document> {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
        let map =
            Map::parse(&text).map_err(|e| anyhow::anyhow!("parsing {}: {e}", path.display()))?;
        if !is_old(&path) {
            return Ok(Document {
                map,
                path: Some(path),
                ..Document::new()
            });
        }
        // A map from when they were made of brushes. It is saved beside
        // itself under the new extension, and until it is there is work to
        // save -- unless a map of that name is there already, and then saving
        // asks what to call it.
        let new = path.with_extension(kerosene_map::EXTENSION);
        Ok(Document {
            map,
            path: (!new.exists()).then_some(new),
            saved_at: None,
            ..Document::new()
        })
    }

    pub fn save(&mut self, path: Option<PathBuf>) -> anyhow::Result<PathBuf> {
        let target = path
            .or_else(|| self.path.clone())
            .ok_or_else(|| anyhow::anyhow!("no path to save to"))?;
        // The old extension is a promise of brushes, and there are none.
        let target = if is_old(&target) {
            target.with_extension(kerosene_map::EXTENSION)
        } else {
            target
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| anyhow::anyhow!("creating {}: {e}", parent.display()))?;
        }
        // Atomically: a map is a day's work, and a crash mid-write must not
        // leave half of it on disk in place of all of it.
        kerosene_vfs::write_atomic(&target, self.map.to_text().as_bytes())
            .map_err(|e| anyhow::anyhow!("writing {}: {e}", target.display()))?;
        self.path = Some(target.clone());
        self.saved_at = Some(self.undo.len());
        // What the autosave was guarding is on disk now.
        crate::autosave::remove(&crate::autosave::path_for(Some(&target), &target));
        Ok(target)
    }

    pub fn is_modified(&self) -> bool {
        self.saved_at != Some(self.undo.len())
    }

    /// Treat the map as it stands as a starting point rather than as work.
    ///
    /// The starter room is built by the same calls a designer would make, so
    /// it arrives looking like unsaved changes. Without this, a fresh editor
    /// asks whether to throw away a room nobody made, every time -- and a
    /// question that is always wrong is one people learn to click through,
    /// including the time it is right.
    pub fn mark_clean(&mut self) {
        self.saved_at = Some(self.undo.len());
    }

    /// A counter that changes whenever the map does. See [`Document::revision`].
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Name of the change that would be undone next.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.0.as_str())
    }

    /// Every undoable step, oldest first.
    pub fn undo_labels(&self) -> Vec<&str> {
        self.undo.iter().map(|s| s.label.0.as_str()).collect()
    }

    /// Every redoable step, next-to-redo first.
    pub fn redo_labels(&self) -> Vec<&str> {
        self.redo.iter().rev().map(|s| s.label.0.as_str()).collect()
    }

    /// Undo or redo until the undo stack is `depth` deep. Returns how far
    /// it moved: negative for steps undone, positive for steps redone.
    pub fn undo_to(&mut self, depth: usize) -> i32 {
        let mut moved = 0;
        while self.undo.len() > depth && self.undo().is_some() {
            moved -= 1;
        }
        while self.undo.len() < depth && self.redo().is_some() {
            moved += 1;
        }
        moved
    }

    /// Run an edit, recording it in the history.
    ///
    /// The snapshot is taken *before* the closure runs, so undo restores the
    /// state the user was looking at when they started.
    pub fn apply<T>(
        &mut self,
        label: impl Into<String>,
        edit: impl FnOnce(&mut Document) -> T,
    ) -> T {
        // An edit made from below the saved depth starts a new branch: the
        // saved state is on the branch that was just abandoned.
        if self.saved_at.is_some_and(|depth| depth > self.undo.len()) {
            self.saved_at = None;
        }
        self.undo.push(Snapshot {
            map: self.map.clone(),
            selection: self.selection.clone(),
            label: EditLabel::new(label),
        });
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
            // The stack shifted down by one under the saved mark.
            self.saved_at = self.saved_at.and_then(|d| d.checked_sub(1));
        }
        // A new edit invalidates anything that was redoable.
        self.redo.clear();
        self.revision += 1;
        edit(self)
    }

    /// Run an edit as more of the last one, for a value that is being dragged:
    /// one undo takes back the whole drag. With nothing to be more of, it is
    /// an edit of its own.
    fn apply_more<T>(&mut self, label: &str, edit: impl FnOnce(&mut Document) -> T) -> T {
        if self.undo_label() != Some(label) || !self.redo.is_empty() {
            return self.apply(label, edit);
        }
        self.revision += 1;
        edit(self)
    }

    pub fn undo(&mut self) -> Option<String> {
        let snapshot = self.undo.pop()?;
        self.redo.push(Snapshot {
            map: std::mem::replace(&mut self.map, snapshot.map),
            selection: std::mem::replace(&mut self.selection, snapshot.selection),
            label: snapshot.label.clone(),
        });
        self.revision += 1;
        Some(snapshot.label.0)
    }

    pub fn redo(&mut self) -> Option<String> {
        let snapshot = self.redo.pop()?;
        self.undo.push(Snapshot {
            map: std::mem::replace(&mut self.map, snapshot.map),
            selection: std::mem::replace(&mut self.selection, snapshot.selection),
            label: snapshot.label.clone(),
        });
        self.revision += 1;
        Some(snapshot.label.0)
    }

    // ---- editing ---------------------------------------------------------

    /// Make a box, snapped to the grid, and select it.
    pub fn create_block(&mut self, min: Vec3, max: Vec3) -> u32 {
        let (lo, hi) = self.grid.snap_box(min.min(max), min.max(max));
        let mesh = Mesh::cube(Aabb::new(lo, hi), &self.current_material);
        self.create_mesh(mesh, "block")
    }

    /// Add a mesh to the world, and select it.
    pub fn create_mesh(&mut self, mesh: Mesh, label: &str) -> u32 {
        self.apply(format!("create {label}"), move |doc| {
            let id = doc.map.add_world_mesh(mesh);
            doc.selection.clear();
            doc.selection.meshes.insert(id);
            id
        })
    }

    /// Create an entity at a position.
    pub fn create_entity(&mut self, classname: &str, position: Vec3) -> u32 {
        self.create_entity_with(classname, position, &[])
    }

    /// [`Self::create_entity`], starting with some keys already set -- a
    /// model picked from the browser -- as the same one undo step.
    pub fn create_entity_with(
        &mut self,
        classname: &str,
        position: Vec3,
        keys: &[(String, String)],
    ) -> u32 {
        let position = self.grid.snap_point(position);
        self.apply(format!("create {classname}"), |doc| {
            let id = doc.map.next_id();
            let mut entity = Entity::new(id, classname);
            entity.set_origin(position);
            for (key, value) in keys {
                entity.set(key, value.clone());
            }
            doc.map.entities.push(entity);
            doc.selection.clear();
            doc.selection.entities.insert(id);
            id
        })
    }

    /// Put other meshes where some were, in the world or the entity that had
    /// them: the number of each mesh replaced, and what to put there.
    ///
    /// The first keeps the numbers it came with, so that one mesh changed
    /// into another is still the same one to whatever refers to it. Those
    /// that were selected leave what they became selected. Returns how many
    /// were put.
    fn swap_meshes(&mut self, swaps: Vec<(u32, Vec<Mesh>)>) -> usize {
        let mut put = 0;
        for (id, mut meshes) in swaps {
            for (i, mesh) in meshes.iter_mut().enumerate() {
                if i == 0 {
                    mesh.id = id;
                    self.map.number(mesh);
                } else {
                    self.map.renumber(mesh);
                }
            }
            put += meshes.len();
            self.selection.clear_parts_of(id);
            if self.selection.meshes.remove(&id) {
                self.selection.meshes.extend(meshes.iter().map(|m| m.id));
            }
            for entity in all_entities_mut(&mut self.map) {
                if let Some(at) = entity.meshes.iter().position(|m| m.id == id) {
                    entity.meshes.splice(at..=at, meshes);
                    break;
                }
            }
        }
        self.drop_emptied();
        put
    }

    /// Take away the entities that had a shape and have none left. A door
    /// with nothing to it is not a door.
    fn drop_emptied(&mut self) {
        let had: HashSet<u32> = self.undo.last().map_or_else(HashSet::new, |before| {
            let shaped = before.map.entities.iter().filter(|e| e.has_meshes());
            shaped.map(|e| e.id).collect()
        });
        let gone = |e: &Entity| !e.has_meshes() && had.contains(&e.id);
        let selected = &mut self.selection.entities;
        for e in self.map.entities.iter().filter(|e| gone(e)) {
            selected.remove(&e.id);
        }
        self.map.entities.retain(|e| !gone(e));
    }

    /// Put edited meshes back where they were, by id, as one undo step.
    pub fn replace_meshes(&mut self, label: impl Into<String>, meshes: Vec<Mesh>) -> usize {
        if meshes.is_empty() {
            return 0;
        }
        self.apply(label, move |doc| {
            doc.swap_meshes(meshes.into_iter().map(|m| (m.id, vec![m])).collect())
        })
    }

    /// The angle under which each selected mesh shades as one surface.
    pub fn selected_smoothing(&self) -> Vec<f32> {
        let ids = self.selected_mesh_ids();
        let meshes = ids.iter().filter_map(|id| self.map.find_mesh(*id));
        meshes.map(Mesh::smoothing).collect()
    }

    /// Set it for all of them. `more` makes it part of the last step, when
    /// that was the same.
    pub fn set_smoothing(&mut self, degrees: f32, more: bool) {
        let ids = self.selected_mesh_ids();
        if ids.is_empty() {
            return;
        }
        let edit = |doc: &mut Document| {
            for mesh in all_meshes_mut(&mut doc.map).filter(|m| ids.contains(&m.id)) {
                match degrees > 0.0 {
                    true => mesh.set("smoothing", kerosene_kv::format_float(degrees)),
                    false => {
                        mesh.remove("smoothing");
                        continue;
                    }
                };
            }
        };
        match more {
            true => self.apply_more("smoothing", edit),
            false => self.apply("smoothing", edit),
        }
    }

    /// Make one mesh of those selected. The first keeps its number and
    /// whatever it belonged to; the rest go.
    pub fn join_selection(&mut self) -> Result<u32, EditError> {
        let ids = self.selected_mesh_ids();
        let (Some(&keep), true) = (ids.first(), ids.len() > 1) else {
            return Err(EditError::Nothing);
        };
        let meshes: Vec<&Mesh> = ids
            .iter()
            .filter_map(|id| self.map.find_mesh(*id))
            .collect();
        let joined = Mesh::join(&meshes)?;
        self.apply("join meshes", move |doc| {
            let mut swaps: Vec<(u32, Vec<Mesh>)> =
                ids[1..].iter().map(|id| (*id, Vec::new())).collect();
            swaps.push((keep, vec![joined]));
            doc.swap_meshes(swaps);
        });
        Ok(keep)
    }

    /// Delete everything selected.
    pub fn delete_selection(&mut self) -> usize {
        let count = self.selection.entities.len() + self.selection.meshes.len();
        if count == 0 {
            return 0;
        }
        self.apply("delete", |doc| {
            let selection = std::mem::take(&mut doc.selection);
            for entity in all_entities_mut(&mut doc.map) {
                entity.meshes.retain(|m| !selection.meshes.contains(&m.id));
            }
            doc.map
                .entities
                .retain(|e| !selection.entities.contains(&e.id));
            doc.drop_emptied();
        });
        count
    }

    /// Select every visible mesh and entity in the map.
    pub fn select_all(&mut self) -> usize {
        let world = self.map.world.id;
        let meshes = self.visible_meshes();
        let meshes = meshes.filter(|(owner, _)| owner.id == world);
        let entities = self.map.entities.iter().filter(|e| self.entity_visible(e));
        self.selection = Selection {
            meshes: meshes.map(|(_, m)| m.id).collect(),
            entities: entities.map(|e| e.id).collect(),
            ..Selection::default()
        };
        self.selection.len()
    }

    /// What is selected, as something that can be pasted.
    ///
    /// Meshes picked out of an entity remember which entity, so a paste into
    /// the same map puts them back in it; a paste that finds it gone (cut,
    /// then pasted) puts them in the world instead.
    pub fn copy_selection(&self) -> Clipboard {
        let sel = &self.selection;
        let picked = |e: &Entity| {
            let meshes = e.meshes.iter().filter(|m| sel.meshes.contains(&m.id));
            meshes.cloned().collect::<Vec<_>>()
        };
        let mut clip = Clipboard {
            meshes: picked(&self.map.world),
            ..Clipboard::default()
        };
        for entity in &self.map.entities {
            if sel.entities.contains(&entity.id) {
                clip.entities.push(entity.clone());
            } else {
                let picked = picked(entity).into_iter();
                clip.entity_meshes.extend(picked.map(|m| (entity.id, m)));
            }
        }
        clip
    }

    /// Copy the selection, then delete it.
    pub fn cut_selection(&mut self) -> Clipboard {
        let clip = self.copy_selection();
        self.delete_selection();
        clip
    }

    /// Add a copy of the clipboard's contents, offset by `delta`, and select
    /// the copies. Returns how many objects were added.
    ///
    /// Copies get fresh ids throughout -- a mesh, its faces, an entity --
    /// because ids are how undo, I/O and selection tell objects apart, and a
    /// paste that shared one would be the same object to all three. A copied
    /// entity keeps its keyvalues but not its `targetname`, which names one
    /// thing; two would make `ent_fire` fire both.
    pub fn paste(&mut self, clip: &Clipboard, delta: Vec3, label: &str) -> usize {
        if clip.is_empty() {
            return 0;
        }
        self.apply(label, |doc| {
            let map = &mut doc.map;
            let mut selection = Selection::default();
            let fresh = |map: &mut Map, mesh: &Mesh| {
                let mut copy = mesh.clone();
                copy.translate(delta);
                map.renumber(&mut copy);
                copy
            };

            for mesh in &clip.meshes {
                let copy = fresh(map, mesh);
                selection.meshes.insert(copy.id);
                map.world.meshes.push(copy);
            }
            for entity in &clip.entities {
                let mut copy = entity.clone();
                copy.id = map.next_id();
                copy.remove("targetname");
                for mesh in &mut copy.meshes {
                    *mesh = fresh(map, mesh);
                }
                if let Some(origin) = copy.get_vec3("origin") {
                    copy.set_origin(origin + delta);
                }
                selection.entities.insert(copy.id);
                map.entities.push(copy);
            }
            for (owner, mesh) in &clip.entity_meshes {
                let copy = fresh(map, mesh);
                selection.meshes.insert(copy.id);
                match map.entities.iter_mut().find(|e| e.id == *owner) {
                    Some(entity) => entity.meshes.push(copy),
                    None => map.world.meshes.push(copy),
                }
            }

            doc.selection = selection;
            doc.selection.len()
        })
    }

    /// Copy everything selected, offset by `delta`, and select the copies.
    ///
    /// Hammer's shift-drag: a copy and a paste in one step.
    pub fn duplicate_selection(&mut self, delta: Vec3) -> usize {
        let clip = self.copy_selection();
        self.paste(&clip, delta, "duplicate")
    }

    /// Do one thing to everything selected, as one undo step: `shape` to each
    /// mesh, and `place` to each entity that is somewhere.
    ///
    /// An entity's meshes go with it when it is what is selected, or one by
    /// one when they are.
    fn change_selected(
        &mut self,
        label: &str,
        shape: impl Fn(&mut Mesh),
        place: impl Fn(&mut Entity),
    ) {
        self.apply(label, |doc| {
            for entity in all_entities_mut(&mut doc.map) {
                let whole = doc.selection.entities.contains(&entity.id);
                for mesh in &mut entity.meshes {
                    if whole || doc.selection.meshes.contains(&mesh.id) {
                        shape(mesh);
                    }
                }
                if whole {
                    place(entity);
                }
            }
        });
    }

    /// Move everything selected.
    pub fn move_selection(&mut self, delta: Vec3) {
        if self.selection.is_empty() || delta == Vec3::ZERO {
            return;
        }
        let delta = self.grid.snap_point(delta);
        if delta == Vec3::ZERO {
            return;
        }
        self.change_selected(
            "move",
            |mesh| mesh.translate(delta),
            |entity| move_origin(entity, |origin| origin + delta),
        );
    }

    /// Scale everything selected about a point.
    ///
    /// The counterpart to [`Document::move_selection`], and the thing a
    /// resize handle does. A factor of exactly one on an axis leaves that
    /// axis alone, which is what dragging an edge handle rather than a corner
    /// asks for.
    ///
    /// An entity that is only a place has no size, so it is *moved* by the
    /// same transform rather than scaled: scaling a group of lights should
    /// spread them out, not leave them where they were while the walls slide
    /// past.
    pub fn scale_selection(&mut self, anchor: Vec3, factor: Vec3) {
        if self.selection.is_empty() || factor == Vec3::ONE {
            return;
        }
        // Zero collapses a shape to nothing, and there is no undoing that in
        // any way a person would recognise as undoing -- it is still there,
        // and infinitely thin.
        if factor.x == 0.0 || factor.y == 0.0 || factor.z == 0.0 {
            return;
        }
        self.scale_selected("resize", anchor, factor);
    }

    fn scale_selected(&mut self, label: &str, anchor: Vec3, factor: Vec3) {
        self.change_selected(
            label,
            |mesh| mesh.scale(anchor, factor),
            |entity| move_origin(entity, |origin| anchor + (origin - anchor) * factor),
        );
    }

    /// Change every face that is picked, or every face of everything
    /// selected when none are. Returns how many.
    ///
    /// A selected *entity* counts too: selecting a `door` and applying a
    /// material should retexture the door, not silently do nothing.
    fn change_faces(&mut self, label: String, change: impl Fn(&mut MeshFace)) -> usize {
        let whole = match self.selection.faces.is_empty() {
            true => self.selected_mesh_ids(),
            false => Vec::new(),
        };
        self.apply(label, |doc| {
            let mut changed = 0;
            for mesh in all_meshes_mut(&mut doc.map) {
                let all = whole.contains(&mesh.id);
                for face in &mut mesh.faces {
                    if all || doc.selection.faces.contains(&(mesh.id, face.id)) {
                        change(face);
                        changed += 1;
                    }
                }
            }
            changed
        })
    }

    /// Put the current material on what is picked.
    pub fn apply_material(&mut self) -> usize {
        let material = self.current_material.clone();
        self.change_faces(format!("apply {material}"), |face| {
            face.material = material.clone()
        })
    }

    /// Say whether NPCs may walk on what is picked.
    pub fn apply_walkmap(&mut self, rule: WalkmapRule) -> usize {
        self.change_faces(format!("walkmap {rule}"), |face| face.walkmap = rule)
    }

    // ---- face editing ----------------------------------------------------

    pub fn selected_face_count(&self) -> usize {
        self.selection.faces.len()
    }

    /// The selected faces, each with its plane and its corners.
    ///
    /// Copies rather than borrows, because every caller is a panel that wants
    /// to read the numbers and then hand back an edit -- and holding a borrow
    /// across that is the shape of code that cannot compile.
    pub fn selected_face_specs(&self) -> Vec<FaceSpec> {
        let mut out = Vec::with_capacity(self.selection.faces.len());
        for &(mesh_id, face_id) in &self.selection.faces {
            if let Some(mesh) = self.map.find_mesh(mesh_id)
                && let Some(at) = mesh.face_index(face_id)
            {
                out.push(FaceSpec {
                    mesh: mesh_id,
                    face: mesh.faces[at].clone(),
                    plane: mesh.face_plane(at),
                    points: mesh.face_points(&mesh.faces[at]),
                });
            }
        }
        // Stable order, so a panel showing "the first selected face" shows the
        // same one from frame to frame.
        out.sort_by_key(|f| (f.mesh, f.face.id));
        out
    }

    /// Change how every selected face looks, as one undo step.
    ///
    /// One step for the whole selection rather than one per face: a designer
    /// who nudged a texture across six faces means one nudge, and six presses
    /// of ctrl-Z to take it back is a bug in everything but name.
    ///
    /// The edit is given the face's plane and corners, because lining a
    /// texture up with a face needs its shape.
    pub fn edit_faces(
        &mut self,
        label: impl Into<String>,
        edit: impl Fn(&mut MeshFace, &Plane, &[Vec3]),
    ) -> usize {
        let mut faces = self.selected_face_specs();
        if faces.is_empty() {
            return 0;
        }
        for f in &mut faces {
            edit(&mut f.face, &f.plane, &f.points);
        }
        self.apply(label, |doc| {
            let count = faces.len();
            for f in faces {
                if let Some(mesh) = doc.map.find_mesh_mut(f.mesh)
                    && let Some(at) = mesh.face_index(f.face.id)
                {
                    mesh.faces[at] = f.face;
                }
            }
            count
        })
    }

    /// Every mesh the current selection is about.
    ///
    /// Either the ones picked directly, or those of a picked entity --
    /// clicking a door selects the door, and "what am I editing" has to mean
    /// the same thing either way.
    pub fn selected_mesh_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.selection.meshes.iter().copied().collect();
        for entity in &self.map.entities {
            if self.selection.entities.contains(&entity.id) {
                ids.extend(entity.meshes.iter().map(|m| m.id));
            }
        }
        ids.sort();
        ids.dedup();
        ids
    }

    /// The entity the selected meshes belong to, if it is exactly one.
    pub fn selected_mesh_class(&self) -> Option<(u32, String)> {
        let ids = self.selected_mesh_ids();
        let mut owners = self
            .map
            .entities
            .iter()
            .filter(|e| e.meshes.iter().any(|m| ids.contains(&m.id)));
        let owner = owners.next()?;
        // Two different entities: no single answer.
        owners
            .next()
            .is_none()
            .then(|| (owner.id, owner.classname().to_string()))
    }

    /// Set what the selected meshes *are*: build a door's shape in the world,
    /// then make it a `door`.
    ///
    /// `None` puts them back in the world. This is one operation rather than
    /// taking them out of one entity and then putting them in another, because
    /// a designer changing a trigger into a door is doing one thing and
    /// expects one press of ctrl-Z to undo it.
    ///
    /// Keys the new class does not have are kept rather than dropped. A
    /// `targetname` should survive changing a door into a platform, and the
    /// compiler ignores keys nothing reads -- whereas throwing away a name
    /// silently breaks every output wired to it.
    pub fn set_mesh_class(&mut self, class: Option<&str>) -> bool {
        let ids = self.selected_mesh_ids();
        if ids.is_empty() {
            return false;
        }
        match (class, &self.selected_mesh_class()) {
            // Already what it is.
            (Some(want), Some((_, have))) if want == have => return false,
            (None, None) => return false,
            _ => {}
        }

        let label = match class {
            Some(class) => format!("make it a {class}"),
            None => "make it part of the world".to_string(),
        };
        self.apply(label, |doc| {
            // Collect the meshes wherever they are, and leave nothing behind:
            // an entity emptied of them is a ghost that still shows up in the
            // compiled scene.
            let mut moved: Vec<Mesh> = Vec::new();
            let mut was: Option<Entity> = None;
            let mut take = |e: &mut Entity| {
                let (mine, rest) = std::mem::take(&mut e.meshes)
                    .into_iter()
                    .partition(|m| ids.contains(&m.id));
                e.meshes = rest;
                moved.extend::<Vec<Mesh>>(mine);
            };
            take(&mut doc.map.world);
            doc.map.entities.retain_mut(|e| {
                let had = e.has_meshes();
                take(e);
                let emptied = had && !e.has_meshes();
                if emptied {
                    // Its keys and wiring come with its shape.
                    was = Some(e.clone());
                }
                !emptied
            });

            doc.selection.clear();
            let Some(class) = class else {
                doc.selection.meshes.extend(moved.iter().map(|m| m.id));
                doc.map.world.meshes.append(&mut moved);
                return true;
            };
            // A class that knows what its shape should look like says so now,
            // rather than leaving a trigger visible and solid until someone
            // remembers to texture it.
            if let Some(material) = crate::about::material_for_class(class) {
                for mesh in &mut moved {
                    mesh.set_material(material)
                }
            }
            let id = doc.map.next_id();
            let mut entity = Entity::new(id, class);
            if let Some(was) = was {
                for (key, value) in was.properties {
                    if key != "classname" {
                        entity.set(&key, value);
                    }
                }
                entity.connections = was.connections;
            }
            entity.meshes = moved;
            doc.map.entities.push(entity);
            doc.selection.entities.insert(id);
            true
        })
    }

    // ---- queries ---------------------------------------------------------

    /// Bounds of everything selected.
    pub fn selection_bounds(&self) -> Option<Aabb> {
        let mut bounds = Aabb::EMPTY;
        for (entity, mesh) in self.map.all_meshes() {
            if self.selection.meshes.contains(&mesh.id)
                || self.selection.entities.contains(&entity.id)
            {
                bounds = bounds.union(&mesh.bounds());
            }
        }
        for entity in &self.map.entities {
            if self.selection.entities.contains(&entity.id) && !entity.has_meshes() {
                // What is only a place gets a small box to select and drag by.
                let o = entity.origin();
                bounds = bounds.union(&Aabb::from_center_half(o, Vec3::splat(8.0)));
            }
        }
        (!bounds.is_empty()).then_some(bounds)
    }

    /// Bounds of the selection when it is something that can be resized.
    ///
    /// Only meshes resize. What is only a place has no size to scale, and an
    /// entity with a shape is a door or trigger to be configured, not a box to
    /// be stretched -- so neither shows resize grips. The move still works for
    /// either; only the grips are gated on this.
    pub fn resizable_bounds(&self) -> Option<Aabb> {
        if self.selection.meshes.is_empty() || !self.selection.entities.is_empty() {
            return None;
        }
        self.selection_bounds()
    }

    /// Select what `query` names: an object's id (the number Cleave prints
    /// in `mesh 12`), or part of an entity's name or class. Returns how
    /// many objects were selected; the selection is left alone when nothing
    /// matches.
    pub fn go_to(&mut self, query: &str) -> usize {
        let query = query.trim().trim_start_matches('#');
        if query.is_empty() {
            return 0;
        }
        let mut found = Selection::default();
        if let Ok(id) = query.parse::<u32>() {
            if self.map.find_mesh(id).is_some() {
                found.meshes.insert(id);
            }
            if self.map.entities.iter().any(|e| e.id == id) {
                found.entities.insert(id);
            }
        } else {
            let needle = query.to_lowercase();
            for e in &self.map.entities {
                let name = e.get("targetname").unwrap_or("").to_lowercase();
                if name.contains(&needle) || e.classname().to_lowercase().contains(&needle) {
                    found.entities.insert(e.id);
                }
            }
        }
        let n = found.len();
        if n > 0 {
            self.selection = found;
        }
        n
    }

    pub fn find_mesh(&self, id: u32) -> Option<&Mesh> {
        self.map.find_mesh(id)
    }

    pub fn find_entity(&self, id: u32) -> Option<&Entity> {
        self.map.all_entities().find(|e| e.id == id)
    }

    pub fn find_entity_mut(&mut self, id: u32) -> Option<&mut Entity> {
        all_entities_mut(&mut self.map).find(|e| e.id == id)
    }

    /// Problems that would stop the map compiling, for the status bar.
    pub fn problems(&self) -> Vec<String> {
        self.map.validate().iter().map(|p| p.to_string()).collect()
    }

    /// A one-line summary for the title bar.
    ///
    /// A map with no path is "untitled", not "untitled.kscene": the second
    /// looks like a file, and a name that looks like a file is why saving
    /// appeared to have already happened.
    pub fn title(&self) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "untitled".to_string());
        if self.is_modified() {
            format!("{name} *")
        } else {
            name
        }
    }
}

/// One selected face, with everything a panel needs to describe it.
#[derive(Clone, Debug)]
pub struct FaceSpec {
    pub mesh: u32,
    pub face: MeshFace,
    pub plane: Plane,
    /// Its corners, in order.
    pub points: Vec<Vec3>,
}

/// Whether a file is called what maps were when they were made of brushes.
fn is_old(path: &std::path::Path) -> bool {
    kerosene_vfs::ext::is(path, kerosene_map::OLD_EXTENSION)
}

fn all_entities_mut(map: &mut Map) -> impl Iterator<Item = &mut Entity> {
    std::iter::once(&mut map.world).chain(map.entities.iter_mut())
}

fn all_meshes_mut(map: &mut Map) -> impl Iterator<Item = &mut Mesh> {
    all_entities_mut(map).flat_map(|e| e.meshes.iter_mut())
}

/// Move an entity that says where it is. One that does not is where its
/// shape is, and goes with that.
fn move_origin(entity: &mut Entity, to: impl Fn(Vec3) -> Vec3) {
    if let Some(origin) = entity.get_vec3("origin") {
        entity.set_origin(to(origin));
    }
}

#[cfg(test)]
mod tests;
