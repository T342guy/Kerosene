// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Picking the corners, edges and faces of the selected meshes, and changing
//! what they belong to.
//!
//! What can be done to a mesh is in `kerosene_map`, which says what is picked
//! once it is done. This is what turns that into a selection, and every edit
//! into one undo step: to all the meshes something is picked of, or, if one of
//! them refuses, to none.

use super::{Document, Selection};
use kerosene_map::{Edge, EditError, Mesh, Picked};
use kerosene_math::{Quat, Vec3};
use std::collections::BTreeSet;

/// What a click in the select tool takes hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectMode {
    /// Whole meshes and entities.
    #[default]
    Object,
    Vertex,
    Edge,
    Face,
}

impl SelectMode {
    pub fn all() -> [SelectMode; 4] {
        [
            SelectMode::Object,
            SelectMode::Vertex,
            SelectMode::Edge,
            SelectMode::Face,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            SelectMode::Object => "object",
            SelectMode::Vertex => "vertex",
            SelectMode::Edge => "edge",
            SelectMode::Face => "face",
        }
    }

    pub fn plural(self) -> &'static str {
        match self {
            SelectMode::Object => "objects",
            SelectMode::Vertex => "corners",
            SelectMode::Edge => "edges",
            SelectMode::Face => "faces",
        }
    }

    /// How to use it, for the strip under the toolbar.
    pub fn hint(self) -> &'static str {
        match self {
            SelectMode::Object => "Click to select; drag to move. Shift adds to the selection.",
            SelectMode::Vertex => "Click a corner, or drag a box around some; drag one to move it.",
            SelectMode::Edge => {
                "Click an edge; drag to move it. Shift-drag grows a face from an open one."
            }
            SelectMode::Face => {
                "Drag a face to push or pull it. Shift-drag grows new faces behind it."
            }
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            SelectMode::Object => "Pick whole meshes and entities.  shift-1",
            SelectMode::Vertex => "Pick and drag the corners of the selected meshes.  shift-2",
            SelectMode::Edge => "Pick and drag the edges of the selected meshes.  shift-3",
            SelectMode::Face => "Pick and drag faces.  shift-4",
        }
    }
}

/// A corner, an edge or a face. The first number is the mesh's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// By its place in the mesh's list of corners.
    Vertex(u32, u32),
    Edge(u32, Edge),
    /// By its id.
    Face(u32, u32),
}

impl Selection {
    pub fn has_part(&self, part: Part) -> bool {
        match part {
            Part::Vertex(mesh, at) => self.vertices.contains(&(mesh, at)),
            Part::Edge(mesh, edge) => self.edges.contains(&(mesh, edge)),
            Part::Face(mesh, face) => self.faces.contains(&(mesh, face)),
        }
    }

    pub fn add_part(&mut self, part: Part) {
        match part {
            Part::Vertex(mesh, at) => self.vertices.insert((mesh, at)),
            Part::Edge(mesh, edge) => self.edges.insert((mesh, edge)),
            Part::Face(mesh, face) => self.faces.insert((mesh, face)),
        };
    }

    pub fn remove_part(&mut self, part: Part) {
        match part {
            Part::Vertex(mesh, at) => self.vertices.remove(&(mesh, at)),
            Part::Edge(mesh, edge) => self.edges.remove(&(mesh, edge)),
            Part::Face(mesh, face) => self.faces.remove(&(mesh, face)),
        };
    }

    /// Let go of every part that is not of one kind.
    pub fn keep_only(&mut self, mode: SelectMode) {
        if mode != SelectMode::Vertex {
            self.vertices.clear();
        }
        if mode != SelectMode::Edge {
            self.edges.clear();
        }
        if mode != SelectMode::Face {
            self.faces.clear();
        }
    }

    fn pick(&mut self, mesh: &Mesh, picked: &Picked) {
        let id = mesh.id;
        self.vertices
            .extend(picked.vertices.iter().map(|v| (id, *v)));
        self.edges.extend(picked.edges.iter().map(|e| (id, *e)));
        let faces = picked.faces.iter().filter_map(|&f| mesh.faces.get(f));
        self.faces.extend(faces.map(|f| (id, f.id)));
    }
}

/// Every corner that is picked, by itself or by what it is a corner of.
pub fn corners(mesh: &Mesh, picked: &Picked) -> Vec<u32> {
    let mut corners: BTreeSet<u32> = mesh.corners_of(&picked.faces).into_iter().collect();
    corners.extend(&picked.vertices);
    corners.extend(picked.edges.iter().flat_map(|e| [e.0, e.1]));
    corners.into_iter().collect()
}

/// Put the picked corners somewhere else, and keep the same things picked.
pub fn place(
    mesh: &mut Mesh,
    picked: &Picked,
    to: impl Fn(Vec3) -> Vec3,
) -> Result<Picked, EditError> {
    let before = mesh.vertices.len();
    let faces: Vec<u32> = picked.faces.iter().map(|&f| mesh.faces[f].id).collect();
    let moved = mesh.place_vertices(&corners(mesh, picked), to)?;
    if mesh.vertices.len() == before {
        return Ok(picked.clone());
    }
    // Corners have run together, and the numbers are not what they were.
    Ok(Picked {
        faces: faces.iter().filter_map(|&id| mesh.face_index(id)).collect(),
        edges: match picked.edges.is_empty() {
            true => Vec::new(),
            false => between(mesh, &moved.vertices),
        },
        vertices: match picked.vertices.is_empty() {
            true => Vec::new(),
            false => moved.vertices,
        },
    })
}

/// The edges that go from one of some corners to another.
fn between(mesh: &Mesh, corners: &[u32]) -> Vec<Edge> {
    let mut edges = mesh.edges();
    edges.retain(|e| corners.contains(&e.0) && corners.contains(&e.1));
    edges
}

impl Document {
    /// What is picked of each mesh, lowest id first.
    pub fn picked(&self) -> Vec<(&Mesh, Picked)> {
        let selection = &self.selection;
        let mut ids: BTreeSet<u32> = selection.vertices.iter().map(|(m, _)| *m).collect();
        ids.extend(selection.edges.iter().map(|(m, _)| *m));
        ids.extend(selection.faces.iter().map(|(m, _)| *m));
        ids.into_iter()
            .filter_map(|id| {
                let mesh = self.map.find_mesh(id)?;
                let of = |m: &u32| *m == id;
                let vertices = selection.vertices.iter().filter(|(m, _)| of(m));
                let edges = selection.edges.iter().filter(|(m, _)| of(m));
                let faces = selection.faces.iter().filter(|(m, _)| of(m));
                let mut picked = Picked {
                    vertices: vertices.map(|(_, v)| *v).collect(),
                    edges: edges.map(|(_, e)| *e).collect(),
                    faces: faces.filter_map(|(_, f)| mesh.face_index(*f)).collect(),
                };
                // In order, so that an edit comes out the same every time.
                picked.vertices.sort_unstable();
                picked.edges.sort_unstable();
                picked.faces.sort_unstable();
                Some((mesh, picked))
            })
            .collect()
    }

    /// What an edit would make of each mesh something is picked of, and what
    /// would be picked of it then. Nothing is changed.
    pub fn try_parts(
        &self,
        edit: impl Fn(&mut Mesh, &Picked) -> Result<Picked, EditError>,
    ) -> Result<Vec<(Mesh, Picked)>, EditError> {
        let mut out = Vec::new();
        for (mesh, picked) in self.picked() {
            let mut mesh = mesh.clone();
            let picked = edit(&mut mesh, &picked)?;
            out.push((mesh, picked));
        }
        match out.is_empty() {
            true => Err(EditError::Nothing),
            false => Ok(out),
        }
    }

    /// Do something to each mesh something is picked of, as one undo step.
    /// What it leaves picked is what is picked afterwards.
    pub fn edit_parts(
        &mut self,
        label: impl Into<String>,
        edit: impl Fn(&mut Mesh, &Picked) -> Result<Picked, EditError>,
    ) -> Result<(), EditError> {
        let edited = self.try_parts(edit)?;
        self.apply(label, |doc| {
            for (mut mesh, picked) in edited {
                let id = mesh.id;
                doc.map.number(&mut mesh);
                let left = match mesh.faces.is_empty() {
                    true => Vec::new(),
                    false => vec![mesh.clone()],
                };
                doc.swap_meshes(vec![(id, left)]);
                doc.selection.pick(&mesh, &picked);
            }
        });
        Ok(())
    }

    /// Move what is picked.
    pub fn move_parts(&mut self, delta: Vec3) -> Result<(), EditError> {
        self.edit_parts("move", |mesh, picked| place(mesh, picked, |p| p + delta))
    }

    /// Turn what is picked about a point.
    pub fn rotate_parts(&mut self, pivot: Vec3, rotation: Quat) -> Result<(), EditError> {
        self.edit_parts("rotate", |mesh, picked| {
            place(mesh, picked, |p| pivot + rotation * (p - pivot))
        })
    }

    /// The middle of everything picked.
    pub fn parts_centre(&self) -> Option<Vec3> {
        let mut bounds = kerosene_math::Aabb::EMPTY;
        for (mesh, picked) in self.picked() {
            for corner in corners(mesh, &picked) {
                if let Some(p) = mesh.vertices.get(corner as usize) {
                    bounds.add_point(*p);
                }
            }
        }
        (!bounds.is_empty()).then(|| bounds.center())
    }

    /// Pick the parts of another kind that go with what is picked: a face's
    /// corners, or the faces whose every corner is picked.
    pub fn convert_parts(&mut self, to: SelectMode) {
        let mut converted = self.selection.clone();
        converted.clear_parts();
        for (mesh, picked) in self.picked() {
            let corners = corners(mesh, &picked);
            let parts = match to {
                SelectMode::Object => Picked::default(),
                SelectMode::Vertex => Picked::vertices(corners),
                SelectMode::Edge if picked.faces.is_empty() => {
                    Picked::edges(between(mesh, &corners))
                }
                SelectMode::Edge => {
                    let faces = picked.faces.iter().map(|&f| &mesh.faces[f]);
                    Picked::edges(faces.flat_map(|f| f.edges()))
                }
                SelectMode::Face => {
                    let whole = |f: &usize| {
                        let mut at = mesh.faces[*f].indices.iter();
                        at.all(|i| corners.contains(i))
                    };
                    Picked::faces((0..mesh.faces.len()).filter(whole))
                }
            };
            converted.pick(mesh, &parts);
        }
        self.selection = converted;
    }

    /// Pick every part of one kind there is of the selected meshes. Returns
    /// how many.
    pub fn pick_all(&mut self, mode: SelectMode) -> usize {
        self.selection.clear_parts();
        let mut count = 0;
        for id in self.selected_mesh_ids() {
            let Some(mesh) = self.map.find_mesh(id) else {
                continue;
            };
            let all = match mode {
                SelectMode::Object => Picked::default(),
                SelectMode::Vertex => Picked::vertices(0..mesh.vertices.len() as u32),
                SelectMode::Edge => Picked::edges(mesh.edges()),
                SelectMode::Face => Picked::faces(0..mesh.faces.len()),
            };
            count += all.vertices.len() + all.edges.len() + all.faces.len();
            self.selection.pick(mesh, &all);
        }
        count
    }

    /// Take out what is picked. A mesh all of whose faces are goes with them.
    pub fn delete_parts(&mut self) -> Result<(), EditError> {
        self.edit_parts("delete", |mesh, picked| {
            if picked.faces.len() == mesh.faces.len() {
                mesh.faces.clear();
            } else if !picked.faces.is_empty() {
                mesh.delete_faces(&picked.faces)?;
            } else if !picked.edges.is_empty() {
                return mesh.delete_edges(&picked.edges);
            } else {
                mesh.delete_vertices(&picked.vertices)?;
            }
            Ok(Picked::default())
        })
    }
}

#[cfg(test)]
mod tests;
