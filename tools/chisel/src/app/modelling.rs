// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Working on a mesh by its corners, edges and faces.
//!
//! The select tool's modes, as Hammer 5 has them: *object* picks whole meshes
//! and entities; *vertex*, *edge* and *face* pick parts of the selected
//! meshes, which can be dragged and worked on. What an edit does to a mesh is
//! in `kerosene_map`, and what it does to the selection in
//! [`crate::document`]; this is finding what is under the pointer, turning a
//! drag into a move, and drawing both.
//!
//! In a flat view a drag moves in the plane of the view, and what lies one
//! behind the other is picked together: the corner of a box seen from above
//! is two corners. In the 3D view a face is pushed and pulled along the way
//! it looks, and anything else slides in whichever plane of the world faces
//! the camera most.

use super::*;
use crate::document::Part;
use kerosene_map::{EditError, Mesh, Picked, Push};
use kerosene_toolui::theme::colors;

/// How a drag of some parts moves them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Path {
    /// In the plane of a flat view.
    Flat,
    /// Along a line: a face, the way it looks.
    Along(Vec3),
    /// In the plane with this normal.
    Across(Vec3),
}

/// A drag of whatever is picked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PartDrag {
    pane: usize,
    /// Where the grabbed part was when the drag began.
    grabbed: Vec3,
    /// How far from its middle it was taken hold of, so that it does not jump
    /// to the pointer.
    held: Vec3,
    path: Path,
    /// Grow new faces behind what is dragged, rather than stretching those
    /// there are.
    extrude: bool,
    /// How far it has gone, snapped.
    pub(super) delta: Vec3,
}

/// A box being dragged around parts to pick them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Marquee {
    pane: usize,
    from: egui::Pos2,
    to: egui::Pos2,
}

/// A part of a selected mesh, as one pane shows it.
struct Shown {
    part: Part,
    /// Its corners: one, two, or those of the face.
    points: Vec<Vec3>,
    /// Whether it is on a side of the mesh that looks at the viewer.
    facing: bool,
}

impl Shown {
    fn middle(&self) -> Vec3 {
        self.points.iter().sum::<Vec3>() / self.points.len().max(1) as f32
    }
}

/// How close, in pixels, a click must be to a part to take it.
const REACH: f32 = 8.0;

impl ChiselApp {
    /// Whether the select tool is picking parts of meshes.
    pub(super) fn picks_parts(&self) -> bool {
        self.tool.kind == ToolKind::Select && self.tool.select_mode != SelectMode::Object
    }

    /// Change what a click takes hold of, and what is picked with it: the
    /// faces that were become their corners, and so on.
    pub fn set_select_mode(&mut self, mode: SelectMode) {
        self.tool.set_kind(ToolKind::Select);
        self.tool.select_mode = mode;
        self.part_drag = None;
        self.marquee = None;
        self.document.convert_parts(mode);
    }

    /// Every part of the selected meshes there is to pick, as a pane shows
    /// them.
    fn shown_parts(&self, index: usize) -> Vec<Shown> {
        let mut out = Vec::new();
        if !self.picks_parts() {
            return out;
        }
        let viewport = &self.viewports[index];
        for id in self.document.selected_mesh_ids() {
            let Some(mesh) = self.document.find_mesh(id) else {
                continue;
            };
            let facing: Vec<bool> = (0..mesh.faces.len())
                .map(|f| viewport.sees(mesh.face_centre(f), mesh.face_normal(f)))
                .collect();
            let facing_at = |holds: &dyn Fn(&kerosene_map::MeshFace) -> bool| {
                let mut faces = mesh.faces.iter().zip(&facing);
                faces.any(|(face, facing)| *facing && holds(face))
            };
            match self.tool.select_mode {
                SelectMode::Object => {}
                SelectMode::Vertex => {
                    let corners = mesh.vertices.iter().enumerate();
                    out.extend(corners.map(|(at, p)| Shown {
                        part: Part::Vertex(id, at as u32),
                        points: vec![*p],
                        facing: facing_at(&|face| face.indices.contains(&(at as u32))),
                    }));
                }
                SelectMode::Edge => out.extend(mesh.edges().into_iter().filter_map(|edge| {
                    let (a, b) = mesh.edge_points(edge)?;
                    Some(Shown {
                        part: Part::Edge(id, edge),
                        points: vec![a, b],
                        facing: facing_at(&|face| face.edges().any(|e| e == edge)),
                    })
                })),
                SelectMode::Face => {
                    let faces = mesh.faces.iter().zip(&facing);
                    out.extend(faces.map(|(face, &facing)| Shown {
                        part: Part::Face(id, face.id),
                        points: mesh.face_points(face),
                        facing,
                    }));
                }
            }
        }
        out
    }

    /// Where a world point lands in a pane, in screen points.
    pub(super) fn project(&self, index: usize, rect: egui::Rect, p: Vec3) -> Option<egui::Pos2> {
        let viewport = &self.viewports[index];
        let (x, y) = match viewport.kind.is_2d() {
            true => viewport.world_to_screen(p),
            false => crate::gizmo::project(viewport, p)?,
        };
        Some(egui::pos2(rect.min.x + x, rect.min.y + y))
    }

    /// The parts under a screen point, and where the nearest is. More than
    /// one only in a flat view, which cannot tell one from another behind it.
    pub(super) fn parts_at(
        &self,
        index: usize,
        rect: egui::Rect,
        pointer: egui::Pos2,
    ) -> Option<(Vec<Part>, Vec3)> {
        let viewport = &self.viewports[index];
        let flat = viewport.kind.is_2d();
        if self.picks_parts() && self.tool.select_mode == SelectMode::Face && !flat {
            // Any face at all: taking hold of one selects its mesh too.
            let (x, y) = (pointer.x - rect.min.x, pointer.y - rect.min.y);
            let (origin, direction) = viewport.pick_ray(x, y);
            let hit = crate::tools::pick_face_3d(&self.document, origin, direction)?;
            let mesh = self.document.find_mesh(hit.mesh)?;
            let middle = mesh.face_centre(mesh.face_index(hit.face)?);
            return Some((vec![Part::Face(hit.mesh, hit.face)], middle));
        }

        let shown = self.shown_parts(index);
        let at = |part: &Shown| -> Option<Vec<egui::Pos2>> {
            let middle = [part.middle()];
            let points = match part.part {
                Part::Face(..) => &middle[..],
                _ => &part.points[..],
            };
            points
                .iter()
                .map(|p| self.project(index, rect, *p))
                .collect()
        };
        let near = |points: &[egui::Pos2]| match points {
            [a, b] => {
                crate::gizmo::point_segment_distance(pointer.x, pointer.y, (a.x, a.y), (b.x, b.y))
            }
            [a, ..] => a.distance(pointer),
            [] => f32::INFINITY,
        };
        // Those on this side of the mesh come before those on the far side,
        // and an edge seen end on, which is under its own corner, last.
        let end_on =
            |points: &[egui::Pos2]| points.len() == 2 && points[0].distance(points[1]) < 1.0;
        let (nearest, there) = shown
            .iter()
            .filter_map(|part| Some((part, at(part)?)))
            .filter(|(_, points)| near(points) <= REACH)
            .min_by(|(a, p), (b, q)| {
                (!a.facing, end_on(p))
                    .cmp(&(!b.facing, end_on(q)))
                    .then(near(p).total_cmp(&near(q)))
            })?;
        if !flat || self.tool.select_mode == SelectMode::Face {
            return Some((vec![nearest.part], nearest.middle()));
        }
        let same = |points: &[egui::Pos2]| {
            let on = |a: &egui::Pos2| points.iter().any(|b| a.distance(*b) < 0.5);
            points.len() == there.len() && there.iter().all(on)
        };
        let all = shown
            .iter()
            .filter(|part| at(part).is_some_and(|points| same(&points)));
        Some((all.map(|part| part.part).collect(), nearest.middle()))
    }

    /// The parts there are to pick, those that are, and a drag's result.
    pub(super) fn draw_parts(&self, painter: &egui::Painter, index: usize, rect: egui::Rect) {
        if !self.picks_parts() {
            return;
        }
        let flat = self.viewports[index].kind.is_2d();
        let hovered = painter
            .ctx()
            .pointer_hover_pos()
            .filter(|p| rect.contains(*p) && self.part_drag.is_none() && self.marquee.is_none())
            .and_then(|p| self.parts_at(index, rect, p))
            .map_or_else(Vec::new, |(parts, _)| parts);

        for shown in self.shown_parts(index) {
            let picked = self.document.selection.has_part(shown.part);
            let hot = hovered.contains(&shown.part);
            // What is round the back of a mesh is in the way, unless it is
            // picked.
            if !flat && !shown.facing && !picked {
                continue;
            }
            let color = match (picked, hot) {
                (true, _) => colors::ACCENT,
                (false, true) => colors::TEXT,
                (false, false) => colors::BG_FIELD,
            };
            let line = egui::Stroke::new(2.5_f32, color);
            match shown.part {
                Part::Vertex(..) => {
                    let Some(pos) = self.project(index, rect, shown.points[0]) else {
                        continue;
                    };
                    let size = egui::Vec2::splat(if hot { 8.0 } else { 6.0 });
                    let square = egui::Rect::from_center_size(pos, size);
                    let edge = if picked {
                        colors::ON_ACCENT
                    } else {
                        colors::TEXT
                    };
                    painter.rect_filled(square, 0.0, color);
                    painter.rect_stroke(
                        square,
                        0.0,
                        egui::Stroke::new(1.0_f32, edge),
                        egui::StrokeKind::Middle,
                    );
                }
                Part::Edge(..) | Part::Face(..) if picked || hot => {
                    self.outline(painter, index, rect, &shown.points, line);
                }
                Part::Edge(..) => {}
                Part::Face(..) => {
                    if flat && let Some(pos) = self.project(index, rect, shown.middle()) {
                        let edge = egui::Stroke::new(1.0_f32, colors::TEXT);
                        painter.circle(pos, 3.0, color, edge);
                    }
                }
            }
        }

        if let Some(marquee) = self.marquee.filter(|m| m.pane == index) {
            let around = egui::Rect::from_two_pos(marquee.from, marquee.to);
            painter.rect_filled(around, 0.0, colors::ACCENT.gamma_multiply(0.12));
            painter.rect_stroke(
                around,
                0.0,
                egui::Stroke::new(1.0_f32, colors::ACCENT),
                egui::StrokeKind::Middle,
            );
        }

        // What the drag would make, drawn where it would be.
        let Some(edit) = self.pending_edit() else {
            return;
        };
        match edit {
            Ok(meshes) => {
                let stroke = egui::Stroke::new(1.5_f32, draw::colors::TOOL_PREVIEW);
                for (mesh, _) in &meshes {
                    for edge in mesh.edges() {
                        if let Some((a, b)) = mesh.edge_points(edge) {
                            self.outline(painter, index, rect, &[a, b], stroke);
                        }
                    }
                }
            }
            Err(why) => {
                painter.text(
                    rect.left_bottom() + egui::vec2(8.0, -8.0),
                    egui::Align2::LEFT_BOTTOM,
                    why.to_string(),
                    egui::FontId::proportional(12.0),
                    colors::ERR,
                );
            }
        }
    }

    /// Draw a line, or around a polygon, in any pane.
    fn outline(
        &self,
        painter: &egui::Painter,
        index: usize,
        rect: egui::Rect,
        points: &[Vec3],
        stroke: egui::Stroke,
    ) {
        let viewport = &self.viewports[index];
        let polygon = [points.to_vec()];
        match viewport.kind.is_2d() {
            true => draw::stroke_polygons(painter, rect, viewport, &polygon, stroke),
            false => draw::stroke_polygons_3d(painter, viewport, rect, &polygon, stroke),
        }
    }

    /// What the drag in progress, of the parts or of the gizmo on them, would
    /// make of the meshes.
    fn pending_edit(&self) -> Option<Result<Vec<(Mesh, Picked)>, EditError>> {
        use crate::gizmo::GizmoUpdate;
        let document = &self.document;
        if let Some(drag) = self.part_drag.filter(|d| d.delta != Vec3::ZERO) {
            return Some(document.try_parts(|m, p| drag_parts(m, p, drag.delta, drag.extrude)));
        }
        if !document.selection.has_parts() {
            return None;
        }
        Some(match self.gizmo_preview? {
            GizmoUpdate::Move(delta) => {
                let delta = document.grid.snap_point(delta);
                document.try_parts(|m, p| drag_parts(m, p, delta, false))
            }
            GizmoUpdate::Rotate(pivot, turn) => document
                .try_parts(|m, p| crate::document::place(m, p, |v| pivot + turn * (v - pivot))),
        })
    }

    /// Say how an edit went.
    pub(super) fn report_edit(&mut self, done: &str, result: Result<(), EditError>) -> bool {
        self.status = match &result {
            Ok(()) => done.to_string(),
            Err(why) => why.to_string(),
        };
        result.is_ok()
    }

    /// Move what is picked, as one undo step. Returns whether it moved.
    pub fn move_parts(&mut self, delta: Vec3) -> bool {
        if delta == Vec3::ZERO {
            return false;
        }
        let done = format!("moved the {}", self.tool.select_mode.label());
        let result = self.document.move_parts(delta);
        self.report_edit(&done, result)
    }

    /// Push the picked faces out by a distance, or grow faces off the picked
    /// edges.
    pub fn extrude(&mut self, distance: f32) -> bool {
        let result = self.document.edit_parts("extrude", |mesh, picked| {
            mesh.extrude(&picked.faces, Push::Out(distance))
        });
        self.report_edit("extruded", result)
    }

    /// Make one mesh of the selected ones.
    pub fn join_meshes(&mut self) {
        let result = self.document.join_selection().map(|_| ());
        self.report_edit("joined into one mesh", result);
    }

    /// A press, click or drag in a pane while parts are being picked.
    /// Returns whether it was taken, which it is unless there is nothing to
    /// do with it here.
    pub(super) fn part_input(
        &mut self,
        index: usize,
        rect: egui::Rect,
        response: &egui::Response,
        ui: &egui::Ui,
    ) -> bool {
        if !self.picks_parts() {
            self.part_drag = None;
            self.marquee = None;
            return false;
        }
        let add = ui.input(|i| i.modifiers.shift);
        let pointer = response.interact_pointer_pos();

        if let Some(mut drag) = self.part_drag.filter(|d| d.pane == index) {
            if let Some(pos) = pointer
                && let Some(delta) = self.drag_delta(&drag, rect, pos)
            {
                drag.delta = delta;
                self.part_drag = Some(drag);
            }
            if !response.dragged() {
                self.part_drag = None;
                self.finish_drag(drag);
            }
            return true;
        }
        if let Some(mut marquee) = self.marquee.filter(|m| m.pane == index) {
            if let Some(pos) = pointer {
                marquee.to = pos;
                self.marquee = Some(marquee);
            }
            if !response.dragged() {
                self.marquee = None;
                self.pick_inside(marquee, rect, add);
            }
            return true;
        }

        if response.drag_started_by(egui::PointerButton::Primary) {
            // Where the button went down, which is not quite where the
            // pointer is by the time it counts as a drag.
            let pressed = ui.input(|i| i.pointer.press_origin());
            let Some(from) = pressed.or(pointer) else {
                return true;
            };
            let Some((parts, grabbed)) = self.parts_at(index, rect, from) else {
                self.marquee = Some(Marquee {
                    pane: index,
                    from,
                    to: from,
                });
                return true;
            };
            // Dragging something that is picked takes everything picked with
            // it; dragging something else picks that.
            if !parts.iter().any(|p| self.document.selection.has_part(*p)) {
                self.pick_parts(&parts, false);
            }
            let mut drag = PartDrag {
                pane: index,
                grabbed,
                held: Vec3::ZERO,
                path: self.path_of(index, parts[0]),
                extrude: add && self.tool.select_mode != SelectMode::Vertex,
                delta: Vec3::ZERO,
            };
            if let Some(at) = self.drag_point(&drag, rect, from) {
                drag.held = at - grabbed;
            }
            self.part_drag = Some(drag);
            return true;
        }
        if response.clicked()
            && let Some(pos) = pointer
        {
            match self.parts_at(index, rect, pos) {
                Some((parts, _)) => self.pick_parts(&parts, add),
                None => {
                    // Nothing here to take hold of: let go of what is picked,
                    // and pick a mesh to work on instead.
                    if !add {
                        self.document.selection.clear_parts();
                    }
                    let (x, y) = (pos.x - rect.min.x, pos.y - rect.min.y);
                    self.select_at(index, x, y, add);
                }
            }
            return true;
        }
        false
    }

    /// Pick parts, or with `add` put them with what is picked already -- or
    /// take them out, if they all are.
    fn pick_parts(&mut self, parts: &[Part], add: bool) {
        // Taking hold of a face of something else selects that.
        for part in parts {
            if let Part::Face(mesh, _) = *part
                && !self.document.selected_mesh_ids().contains(&mesh)
            {
                if !add {
                    self.document.selection.clear();
                }
                self.document.select_mesh(mesh);
            }
        }
        let selection = &mut self.document.selection;
        if !add {
            selection.clear_parts();
        }
        if add && parts.iter().all(|p| selection.has_part(*p)) {
            parts.iter().for_each(|p| selection.remove_part(*p));
        } else {
            parts.iter().for_each(|p| selection.add_part(*p));
        }
    }

    /// Pick every part whose middle is in a box. Of what is in a 3D view,
    /// only what can be seen.
    fn pick_inside(&mut self, marquee: Marquee, rect: egui::Rect, add: bool) {
        let around = egui::Rect::from_two_pos(marquee.from, marquee.to);
        let flat = self.viewports[marquee.pane].kind.is_2d();
        let inside: Vec<Part> = self
            .shown_parts(marquee.pane)
            .into_iter()
            .filter(|part| flat || part.facing)
            .filter(|part| {
                let mut at = part.points.iter();
                at.all(|p| {
                    let at = self.project(marquee.pane, rect, *p);
                    at.is_some_and(|p| around.contains(p))
                })
            })
            .map(|part| part.part)
            .collect();
        if !add {
            self.document.selection.clear_parts();
        }
        for part in &inside {
            self.document.selection.add_part(*part);
        }
        self.status = format!("{} picked", inside.len());
    }

    /// How a part moves when it is dragged in a pane.
    fn path_of(&self, index: usize, part: Part) -> Path {
        let viewport = &self.viewports[index];
        if viewport.kind.is_2d() {
            return Path::Flat;
        }
        if let Part::Face(mesh, face) = part
            && let Some(mesh) = self.document.find_mesh(mesh)
            && let Some(at) = mesh.face_index(face)
        {
            return Path::Along(mesh.face_normal(at));
        }
        let look = viewport.angles.forward();
        let most = [Vec3::X, Vec3::Y, Vec3::Z]
            .into_iter()
            .max_by(|a, b| a.dot(look).abs().total_cmp(&b.dot(look).abs()));
        Path::Across(most.unwrap_or(Vec3::Z))
    }

    /// Where on a drag's path the pointer is.
    fn drag_point(&self, drag: &PartDrag, rect: egui::Rect, pos: egui::Pos2) -> Option<Vec3> {
        let viewport = &self.viewports[drag.pane];
        let (x, y) = (pos.x - rect.min.x, pos.y - rect.min.y);
        let (origin, direction) = viewport.pick_ray(x, y);
        match drag.path {
            Path::Flat => {
                let depth = drag.grabbed[viewport.kind.axes().2];
                Some(viewport.screen_to_world(x, y, depth))
            }
            Path::Along(way) => {
                let along = crate::gizmo::axis_parameter(origin, direction, drag.grabbed, way)?;
                Some(drag.grabbed + way * along)
            }
            Path::Across(normal) => {
                crate::gizmo::plane_hit(origin, direction, drag.grabbed, normal)
            }
        }
    }

    /// How far a drag has gone when the pointer is somewhere, on the grid:
    /// the part that was grabbed lands on it, and the rest keep their places
    /// around it.
    fn drag_delta(&self, drag: &PartDrag, rect: egui::Rect, pos: egui::Pos2) -> Option<Vec3> {
        let to = self.drag_point(drag, rect, pos)? - drag.held;
        let grid = &self.document.grid;
        let moved = |axes: &[usize]| {
            let on_grid = grid.snap_point(to);
            let mut delta = Vec3::ZERO;
            for &axis in axes {
                delta[axis] = on_grid[axis] - drag.grabbed[axis];
            }
            delta
        };
        Some(match drag.path {
            Path::Flat => {
                let (h, v, _) = self.viewports[drag.pane].kind.axes();
                moved(&[h, v])
            }
            Path::Across(normal) => {
                let axes = [0, 1, 2].map(|i| (i, normal[i].abs() < 0.5));
                let axes: Vec<usize> = axes.iter().filter(|(_, on)| *on).map(|a| a.0).collect();
                moved(&axes)
            }
            Path::Along(way) => match (0..3).find(|&i| way[i].abs() > 0.999) {
                Some(axis) => moved(&[axis]),
                // At a slant there is no grid to land on, so it goes in steps.
                None => {
                    let far = (to - drag.grabbed).dot(way);
                    way * grid.snap_point(Vec3::new(far, 0.0, 0.0)).x
                }
            },
        })
    }

    fn finish_drag(&mut self, drag: PartDrag) {
        if drag.delta == Vec3::ZERO {
            return;
        }
        if !drag.extrude {
            self.move_parts(drag.delta);
            return;
        }
        let result = self
            .document
            .edit_parts("extrude", |m, p| drag_parts(m, p, drag.delta, true));
        self.report_edit("extruded", result);
    }
}

/// Move the picked parts of a mesh, or grow new faces behind them.
fn drag_parts(
    mesh: &mut Mesh,
    picked: &Picked,
    delta: Vec3,
    extrude: bool,
) -> Result<Picked, EditError> {
    match extrude {
        true if !picked.faces.is_empty() => mesh.extrude(&picked.faces, Push::By(delta)),
        true if !picked.edges.is_empty() => mesh.extrude_edges(&picked.edges, delta),
        _ => crate::document::place(mesh, picked, |p| p + delta),
    }
}

#[cfg(test)]
mod tests;
