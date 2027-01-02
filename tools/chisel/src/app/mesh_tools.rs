// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The mesh tools: what there is to do to the corners, edges and faces that
//! are picked.
//!
//! One list, which the strip under the toolbar, the Mesh menu, the keys and
//! the sheet of shortcuts all read, so a tool added here is in all of them.
//! What each does to a mesh is in `kerosene_map`. Pointing at a tool's button,
//! or changing its numbers, draws what it would do before it is done.

use super::*;
use crate::document::corners;
use kerosene_map::{EditError, Mesh, Picked, Push};
use kerosene_toolui::theme::{self, colors};
use kerosene_toolui::widgets;

/// Something to do to what is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshTool {
    Extrude,
    Inset,
    Bevel,
    LoopCut,
    Split,
    Connect,
    Bridge,
    Merge,
    Flip,
}

/// How far, how wide and how many.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshNumbers {
    /// How far extruding goes.
    pub extrude: f32,
    /// How far in from its edges an inset face is.
    pub inset: f32,
    /// How far back from an edge a bevel begins.
    pub bevel: f32,
    /// How many faces a bevel has across it: one is a slope, more a curve.
    pub segments: u32,
    /// How many loops are cut at once.
    pub cuts: u32,
}

impl Default for MeshNumbers {
    fn default() -> MeshNumbers {
        MeshNumbers {
            extrude: 64.0,
            inset: 8.0,
            bevel: 8.0,
            segments: 1,
            cuts: 1,
        }
    }
}

impl MeshTool {
    pub const ALL: [MeshTool; 9] = [
        MeshTool::Extrude,
        MeshTool::Inset,
        MeshTool::Bevel,
        MeshTool::LoopCut,
        MeshTool::Split,
        MeshTool::Connect,
        MeshTool::Bridge,
        MeshTool::Merge,
        MeshTool::Flip,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MeshTool::Extrude => "extrude",
            MeshTool::Inset => "inset",
            MeshTool::Bevel => "bevel",
            MeshTool::LoopCut => "loop cut",
            MeshTool::Split => "split",
            MeshTool::Connect => "connect",
            MeshTool::Bridge => "bridge",
            MeshTool::Merge => "merge",
            MeshTool::Flip => "flip",
        }
    }

    /// What the edit is called in the undo history and the status bar.
    fn done(self) -> &'static str {
        match self {
            MeshTool::Extrude => "extruded",
            MeshTool::Inset => "inset",
            MeshTool::Bevel => "bevelled",
            MeshTool::LoopCut => "cut a loop",
            MeshTool::Split => "split",
            MeshTool::Connect => "connected",
            MeshTool::Bridge => "bridged",
            MeshTool::Merge => "merged",
            MeshTool::Flip => "flipped",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            MeshTool::Extrude => {
                "Push the picked faces out, with new ones behind, or grow a face from each \
                 open edge. Shift-dragging does the same by hand."
            }
            MeshTool::Inset => "Draw a smaller copy of each picked face inside it.",
            MeshTool::Bevel => {
                "Take the edge off: one segment for a slope, more for a curve. Of a face, \
                 every edge around it."
            }
            MeshTool::LoopCut => {
                "Cut across an edge, and across the face opposite, and so on all the way \
                 round. Drag what it leaves picked to slide it."
            }
            MeshTool::Split => {
                "Halve each edge and join the middles up, or cut each face into four-sided \
                 ones around its middle."
            }
            MeshTool::Connect => "Cut the faces between the picked corners, from one to the next.",
            MeshTool::Bridge => {
                "Join two faces of a mesh by a tunnel, which is how to make a hole through a \
                 wall, or two open edges by a face."
            }
            MeshTool::Merge => {
                "Make one corner of those picked, in the middle; or one face of faces that \
                 lie flat together."
            }
            MeshTool::Flip => {
                "Turn the picked faces to look the other way. All of a box's make it a room."
            }
        }
    }

    /// Its key, which is held with alt. None of them fly the camera, for
    /// which alt means slowly.
    pub fn key(self) -> Key {
        match self {
            MeshTool::Extrude => Key::X,
            MeshTool::Inset => Key::I,
            MeshTool::Bevel => Key::B,
            MeshTool::LoopCut => Key::L,
            MeshTool::Split => Key::P,
            MeshTool::Connect => Key::C,
            MeshTool::Bridge => Key::R,
            MeshTool::Merge => Key::M,
            MeshTool::Flip => Key::F,
        }
    }

    pub fn shortcut(self) -> String {
        format!("alt-{}", self.key().name())
    }

    /// What it works on.
    pub fn modes(self) -> &'static [SelectMode] {
        use SelectMode::{Edge, Face, Vertex};
        match self {
            MeshTool::Inset | MeshTool::Flip => &[Face],
            MeshTool::LoopCut => &[Edge],
            MeshTool::Connect => &[Vertex],
            MeshTool::Extrude | MeshTool::Bevel | MeshTool::Split | MeshTool::Bridge => {
                &[Edge, Face]
            }
            MeshTool::Merge => &[Vertex, Edge, Face],
        }
    }

    /// How many parts have to be picked before there is anything to do.
    fn least(self, mode: SelectMode) -> usize {
        match self {
            MeshTool::Connect | MeshTool::Bridge => 2,
            MeshTool::Merge if mode != SelectMode::Edge => 2,
            _ => 1,
        }
    }

    /// What is missing, for a tool that cannot be used yet.
    fn wants(self, mode: SelectMode) -> String {
        if !self.modes().contains(&mode) {
            let on: Vec<&str> = self.modes().iter().map(|m| m.plural()).collect();
            return format!("{} works on {}", self.label(), on.join(" and "));
        }
        match self.least(mode) {
            1 => format!("pick some {} first", mode.plural()),
            n => format!("pick {n} {} first", mode.plural()),
        }
    }

    /// Do it to one mesh.
    pub fn work(
        self,
        mesh: &mut Mesh,
        picked: &Picked,
        numbers: &MeshNumbers,
    ) -> Result<Picked, EditError> {
        let by_face = !picked.faces.is_empty();
        match self {
            MeshTool::Extrude if by_face => mesh.extrude(&picked.faces, Push::Out(numbers.extrude)),
            MeshTool::Extrude => mesh.extrude_edges(&picked.edges, Push::Out(numbers.extrude)),
            MeshTool::Inset => mesh.inset(&picked.faces, numbers.inset),
            MeshTool::Bevel => {
                let around = picked.faces.iter().flat_map(|&f| mesh.faces[f].edges());
                let edges: Vec<_> = picked.edges.iter().copied().chain(around).collect();
                mesh.bevel(&edges, numbers.bevel, numbers.segments)
            }
            MeshTool::LoopCut => {
                let mut left = Vec::new();
                for &edge in &picked.edges {
                    // One that an earlier loop went through has been cut.
                    if mesh.edges().contains(&edge) {
                        left.extend(mesh.loop_cut(edge, numbers.cuts, 0.5)?.edges);
                    }
                }
                let there = mesh.edges();
                left.retain(|edge| there.contains(edge));
                match left.is_empty() {
                    true => Err(EditError::Nothing),
                    false => Ok(Picked::edges(left)),
                }
            }
            MeshTool::Split if by_face => mesh.split_faces(&picked.faces),
            MeshTool::Split => {
                let left = mesh.split_edges(&picked.edges)?;
                Ok(Picked::edges(left.edges))
            }
            MeshTool::Connect => {
                mesh.connect(&picked.vertices)?;
                Ok(picked.clone())
            }
            MeshTool::Bridge => match (&picked.faces[..], &picked.edges[..]) {
                (&[one, other], _) => mesh.bridge_faces(one, other),
                (_, &[one, other]) => {
                    mesh.bridge_edges(one, other)?;
                    Ok(Picked::default())
                }
                _ => Err(EditError::NoBridge),
            },
            MeshTool::Merge if by_face => mesh.merge_faces(&picked.faces),
            MeshTool::Merge => {
                let left = mesh.merge_vertices(&corners(mesh, picked))?;
                Ok(match picked.vertices.is_empty() {
                    true => Picked::default(),
                    false => left,
                })
            }
            MeshTool::Flip => mesh.flip_faces(&picked.faces),
        }
    }
}

impl ChiselApp {
    /// How many parts are picked.
    pub(super) fn parts_picked(&self) -> usize {
        let selection = &self.document.selection;
        selection.faces.len() + selection.edges.len() + selection.vertices.len()
    }

    /// Whether there is enough picked for a tool to work on.
    pub(super) fn can_use(&self, tool: MeshTool) -> bool {
        let mode = self.tool.select_mode;
        self.picks_parts()
            && tool.modes().contains(&mode)
            && self.parts_picked() >= tool.least(mode)
    }

    /// Use a mesh tool on what is picked, as one undo step. Returns whether
    /// anything was done; the status bar says what, or why not.
    pub fn use_mesh_tool(&mut self, tool: MeshTool) -> bool {
        if !self.can_use(tool) {
            self.status = tool.wants(self.tool.select_mode);
            return false;
        }
        if tool == MeshTool::Bridge && self.document.picked().len() > 1 {
            self.status = "a bridge is between two parts of one mesh: join the meshes first".into();
            return false;
        }
        let numbers = self.mesh_numbers;
        let result = self
            .document
            .edit_parts(tool.label(), |m, p| tool.work(m, p, &numbers));
        // A strip of faces is what a bevelled edge leaves, and there is no
        // picking faces among edges.
        let mode = self.tool.select_mode;
        self.document.selection.keep_only(mode);
        self.report_edit(tool.done(), result)
    }

    /// The tools for what is being picked, each with its numbers.
    pub(super) fn mesh_tools(&mut self, ui: &mut egui::Ui) {
        let mode = self.tool.select_mode;
        let tools = MeshTool::ALL.into_iter();
        for tool in tools.filter(|t| t.modes().contains(&mode)) {
            let ready = self.can_use(tool);
            let button = ui
                .add_enabled(ready, egui::Button::new(tool.label()))
                .on_hover_text(format!("{}  {}", tool.describe(), tool.shortcut()))
                .on_disabled_hover_text(format!("{}\n\n{}", tool.describe(), tool.wants(mode)));
            let mut pointed = button.hovered();
            for number in self.tool_numbers(ui, tool) {
                pointed |= number.hovered() || number.dragged() || number.has_focus();
            }
            if button.clicked() {
                self.use_mesh_tool(tool);
            } else if pointed && ready {
                self.trying = Some(tool);
            }
        }
    }

    /// The fields beside a tool's button.
    fn tool_numbers(&mut self, ui: &mut egui::Ui, tool: MeshTool) -> Vec<egui::Response> {
        let step = self.document.grid.size.max(1.0) * 0.1;
        let numbers = &mut self.mesh_numbers;
        let far = |value| {
            egui::DragValue::new(value)
                .range(0.125..=4096.0)
                .speed(step)
        };
        match tool {
            MeshTool::Extrude => vec![ui.add(far(&mut numbers.extrude)).on_hover_text("how far")],
            MeshTool::Inset => vec![ui.add(far(&mut numbers.inset)).on_hover_text("how far in")],
            MeshTool::Bevel => {
                let most = kerosene_map::mesh::MAX_SEGMENTS;
                let segments = egui::DragValue::new(&mut numbers.segments).range(1..=most);
                vec![
                    ui.add(far(&mut numbers.bevel)).on_hover_text("how wide"),
                    ui.add(segments.speed(0.05))
                        .on_hover_text("how many faces across: one is a slope, more a curve"),
                ]
            }
            MeshTool::LoopCut => {
                let cuts = egui::DragValue::new(&mut numbers.cuts).range(1..=64);
                vec![ui.add(cuts.speed(0.05)).on_hover_text("how many")]
            }
            _ => Vec::new(),
        }
    }

    /// The angle under which the faces of the selected meshes shade as one
    /// curved surface.
    pub(super) fn smoothing_option(&mut self, ui: &mut egui::Ui) {
        let angles = self.document.selected_smoothing();
        let Some(&first) = angles.first() else {
            return;
        };
        ui.label(theme::caption("smooth"));
        let mut angle = first;
        let mixed = angles.iter().any(|a| *a != first);
        let mut field = egui::DragValue::new(&mut angle)
            .range(0.0..=180.0)
            .speed(0.5)
            .suffix("°")
            .update_while_editing(false);
        if mixed {
            field = field.custom_formatter(|_, _| "mixed".to_string());
        }
        let response = ui.add(field).on_hover_text(
            "Faces that meet at less than this shade as one curved surface. 0 is all flat; \
             40 is a good start for something round.",
        );
        if response.changed() {
            // One undo step for the whole of a drag.
            self.document.set_smoothing(angle, self.smoothing_drag);
            self.smoothing_drag = response.dragged();
            self.status = match angle {
                0.0 => "flat faces".to_string(),
                _ => format!("faces that meet at less than {angle:.0}° are smooth"),
            };
        }
        if !response.dragged() {
            self.smoothing_drag = false;
        }
    }

    pub(super) fn mesh_menu(&mut self, ui: &mut egui::Ui) {
        use widgets::{menu_item, menu_item_enabled};
        for (mode, digit) in SelectMode::all().into_iter().zip(1..) {
            let on = self.tool.kind == ToolKind::Select && self.tool.select_mode == mode;
            let item = egui::Button::new(format!("Pick {}", mode.plural()))
                .selected(on)
                .shortcut_text(theme::mono(format!("shift-{digit}")).color(colors::TEXT_FAINT));
            if ui.add(item).on_hover_text(mode.describe()).clicked() {
                self.set_select_mode(mode);
                ui.close();
            }
        }
        ui.separator();
        for tool in MeshTool::ALL {
            let label = options_bar::capitalise(tool.label());
            let ready = self.can_use(tool);
            if menu_item_enabled(ui, ready, &label, Some(&tool.shortcut()))
                .on_hover_text(tool.describe())
                .on_disabled_hover_text(format!(
                    "{}\n\n{}",
                    tool.describe(),
                    tool.wants(self.tool.select_mode)
                ))
                .clicked()
            {
                self.use_mesh_tool(tool);
                ui.close();
            }
        }
        ui.separator();
        let meshes = self.document.selected_mesh_ids().len();
        if menu_item_enabled(ui, meshes > 1, "Join meshes", None)
            .on_hover_text("Make one mesh of the selected ones, without the faces between them.")
            .clicked()
        {
            self.join_meshes();
            ui.close();
        }
        if menu_item(ui, "Clip tool", Some("6"))
            .on_hover_text("Drag a line in a 2D pane, then Enter. 6 again cycles what is kept.")
            .clicked()
        {
            self.tool.set_kind(ToolKind::Clip);
            ui.close();
        }
        if menu_item_enabled(ui, meshes > 0, "Carve", Some("ctrl-shift-C"))
            .on_hover_text(
                "Take the selected meshes out of everything they reach into, and delete them.",
            )
            .clicked()
        {
            self.carve();
            ui.close();
        }
        if menu_item_enabled(ui, meshes > 0, "Hollow...", Some("ctrl-shift-H")).clicked() {
            self.show_hollow = true;
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests;
