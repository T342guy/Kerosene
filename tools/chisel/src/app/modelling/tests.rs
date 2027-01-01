// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::super::shortcuts::Action;
use super::super::viewports::PANE_HEADER;
use super::*;
use crate::viewport::ViewportKind;
use egui::{Event, Modifiers, Pos2};

/// The pane the tests work in, title and all.
const PANE: egui::Rect = egui::Rect {
    min: egui::pos2(0.0, 0.0),
    max: egui::pos2(640.0, 480.0),
};

/// Someone at the editor, with one pane of it in front of them.
struct Hands {
    app: ChiselApp,
    ctx: Context,
    pane: usize,
}

impl Hands {
    /// A 64-unit cube, selected, in the 3D pane or the one that looks down.
    fn on_a_cube(mode: SelectMode, kind: ViewportKind) -> Hands {
        let mut app = ChiselApp::new(PathBuf::from("/definitely/not/here"));
        app.document.map.world.meshes.clear();
        app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        app.document.grid.size = 8.0;
        app.gizmo_mode = None;
        app.set_select_mode(mode);
        let pane = app.viewports.iter().position(|v| v.kind == kind).unwrap();
        let middle = Vec3::splat(32.0);
        let viewport = &mut app.viewports[pane];
        viewport.center = middle;
        viewport.zoom = 2.0;
        viewport.eye = Vec3::new(-150.0, -110.0, 140.0);
        viewport.angles = kerosene_math::Angles::from_direction(middle - viewport.eye);
        let mut hands = Hands {
            app,
            ctx: Context::default(),
            pane,
        };
        hands.frame(Modifiers::NONE, Vec::new());
        hands
    }

    fn frame(&mut self, modifiers: Modifiers, mut events: Vec<Event>) {
        events.insert(0, Event::ModifiersChanged(modifiers));
        let input = egui::RawInput {
            screen_rect: Some(PANE),
            events,
            ..Default::default()
        };
        let (app, pane) = (&mut self.app, self.pane);
        kerosene_toolui::run_undrawn(&self.ctx, input, |ui| app.viewport_ui(ui, pane, PANE));
    }

    /// Where on the screen a place in the world is.
    fn see(&self, p: Vec3) -> Pos2 {
        let body = egui::Rect::from_min_max(egui::pos2(0.0, PANE_HEADER), PANE.max);
        self.app.project(self.pane, body, p).expect("it is in view")
    }

    fn button(&mut self, modifiers: Modifiers, pos: Pos2, pressed: bool) {
        let button = Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        self.frame(modifiers, vec![Event::PointerMoved(pos), button]);
    }

    fn click(&mut self, modifiers: Modifiers, at: Vec3) {
        let at = self.see(at);
        self.button(modifiers, at, true);
        self.button(modifiers, at, false);
    }

    fn drag(&mut self, modifiers: Modifiers, from: Pos2, to: Pos2) {
        self.button(modifiers, from, true);
        for step in 1..=4 {
            let at = from + (to - from) * (step as f32 / 4.0);
            self.frame(modifiers, vec![Event::PointerMoved(at)]);
        }
        self.button(modifiers, to, false);
    }

    fn act(&mut self, action: Action) {
        let ctx = self.ctx.clone();
        self.app.act(&ctx, action);
    }

    fn mesh(&self) -> &Mesh {
        &self.app.document.map.world.meshes[0]
    }

    fn picked(&self) -> Picked {
        let mut picked = self.app.document.picked();
        picked.pop().map(|(_, p)| p).unwrap_or_default()
    }

    /// Which way the one picked face looks.
    fn picked_normal(&self) -> Vec3 {
        let picked = self.picked();
        assert_eq!(picked.faces.len(), 1);
        self.mesh().face_normal(picked.faces[0])
    }
}

#[test]
fn seen_from_above_a_corner_is_the_two_that_are_one_over_the_other() {
    let mut hands = Hands::on_a_cube(SelectMode::Vertex, ViewportKind::Top);
    hands.click(Modifiers::NONE, Vec3::new(64.0, 64.0, 0.0));
    let picked = hands.picked().vertices;
    assert_eq!(picked.len(), 2);

    // Dragging one of them takes both, across and not up or down.
    let from = hands.see(Vec3::new(64.0, 64.0, 0.0));
    let to = hands.see(Vec3::new(97.0, 64.0, 0.0));
    hands.drag(Modifiers::NONE, from, to);
    let mesh = hands.mesh();
    for z in [0.0, 64.0] {
        let there = Vec3::new(96.0, 64.0, z);
        assert!(mesh.vertices.contains(&there), "{:?}", mesh.vertices);
    }
    assert!(mesh.is_closed());
    assert_eq!(hands.picked().vertices, picked, "and they are still picked");

    hands.app.document.undo();
    assert_eq!(hands.mesh().bounds().max, Vec3::splat(64.0), "one undo");
}

#[test]
fn shift_adds_to_what_is_picked_and_takes_out_of_it() {
    let mut hands = Hands::on_a_cube(SelectMode::Edge, ViewportKind::Top);
    hands.click(Modifiers::NONE, Vec3::new(32.0, 0.0, 0.0));
    assert_eq!(hands.picked().edges.len(), 2, "top and bottom");
    hands.click(Modifiers::SHIFT, Vec3::new(32.0, 64.0, 0.0));
    assert_eq!(hands.picked().edges.len(), 4);
    hands.click(Modifiers::SHIFT, Vec3::new(32.0, 0.0, 0.0));
    assert_eq!(hands.picked().edges.len(), 2);
    hands.click(Modifiers::NONE, Vec3::new(0.0, 32.0, 0.0));
    assert_eq!(hands.picked().edges.len(), 2, "a plain click starts again");
}

#[test]
fn a_face_is_pulled_out_along_the_way_it_looks() {
    let mut hands = Hands::on_a_cube(SelectMode::Face, ViewportKind::Perspective);
    let from = hands.see(Vec3::new(32.0, 0.0, 32.0));
    let to = hands.see(Vec3::new(32.0, -24.0, 32.0));
    hands.drag(Modifiers::NONE, from, to);
    assert!(hands.picked_normal().y < -0.99);
    let bounds = hands.mesh().bounds();
    assert_eq!(bounds.min, Vec3::new(0.0, -24.0, 0.0));
    assert_eq!(bounds.max, Vec3::splat(64.0));
    assert_eq!(hands.mesh().faces.len(), 6, "stretched, not grown");
}

#[test]
fn with_shift_it_grows_new_faces_behind_it() {
    let mut hands = Hands::on_a_cube(SelectMode::Face, ViewportKind::Perspective);
    let from = hands.see(Vec3::new(32.0, 32.0, 64.0));
    let to = hands.see(Vec3::new(32.0, 32.0, 96.0));
    hands.drag(Modifiers::SHIFT, from, to);
    assert!(hands.picked_normal().z > 0.99, "the end is what is picked");
    let mesh = hands.mesh();
    assert_eq!(mesh.faces.len(), 10);
    assert_eq!(mesh.bounds().max.z, 96.0);
    assert!(mesh.is_closed());
    let ids: std::collections::HashSet<u32> = mesh.faces.iter().map(|f| f.id).collect();
    assert_eq!(ids.len(), 10, "and every face has a number of its own");
}

#[test]
fn what_is_round_the_back_is_not_picked_through_the_front() {
    let mut hands = Hands::on_a_cube(SelectMode::Vertex, ViewportKind::Perspective);
    // The corner nearest the camera, and the one it hides.
    hands.click(Modifiers::NONE, Vec3::new(0.0, 0.0, 64.0));
    let at = hands.picked().vertices;
    assert_eq!(at.len(), 1);
    let corner = hands.mesh().vertices[at[0] as usize];
    assert_eq!(corner, Vec3::new(0.0, 0.0, 64.0));
}

#[test]
fn a_box_dragged_around_corners_picks_them() {
    let mut hands = Hands::on_a_cube(SelectMode::Vertex, ViewportKind::Top);
    let from = hands.see(Vec3::new(40.0, -20.0, 0.0));
    let to = hands.see(Vec3::new(90.0, 90.0, 0.0));
    hands.drag(Modifiers::NONE, from, to);
    let mesh = hands.mesh();
    let picked = hands.picked().vertices;
    assert_eq!(picked.len(), 4, "the whole of one side");
    assert!(picked.iter().all(|&v| mesh.vertices[v as usize].x == 64.0));
    assert!(hands.app.marquee.is_none());
}

#[test]
fn a_drag_that_would_flatten_it_changes_nothing_and_says_so() {
    let mut hands = Hands::on_a_cube(SelectMode::Face, ViewportKind::Perspective);
    let depth = hands.app.document.undo_depth();
    let from = hands.see(Vec3::new(32.0, 0.0, 32.0));
    let to = hands.see(Vec3::new(32.0, 64.0, 32.0));
    hands.drag(Modifiers::NONE, from, to);
    assert_eq!(hands.mesh().bounds().min, Vec3::ZERO);
    assert_eq!(hands.app.document.undo_depth(), depth);
    assert_eq!(hands.app.status, EditError::Flat.to_string());
}

#[test]
fn clicking_a_face_of_something_else_goes_to_work_on_that() {
    let mut hands = Hands::on_a_cube(SelectMode::Face, ViewportKind::Perspective);
    let min = Vec3::new(0.0, 96.0, 0.0);
    let cube = Mesh::cube(kerosene_math::Aabb::new(min, min + 64.0), "dev/grid");
    let other = hands.app.document.map.add_world_mesh(cube);
    hands.click(Modifiers::NONE, Vec3::new(32.0, 128.0, 64.0));
    assert_eq!(hands.app.document.selected_mesh_ids(), vec![other]);
    assert_eq!(hands.app.document.selection.faces.len(), 1);

    hands.click(Modifiers::SHIFT, Vec3::new(32.0, 32.0, 64.0));
    assert_eq!(hands.app.document.selected_mesh_ids().len(), 2);
    assert_eq!(hands.app.document.selection.faces.len(), 2);
}

#[test]
fn delete_takes_out_what_is_picked_and_not_the_mesh() {
    let mut hands = Hands::on_a_cube(SelectMode::Face, ViewportKind::Perspective);
    hands.click(Modifiers::NONE, Vec3::new(32.0, 32.0, 64.0));
    hands.act(Action::Delete);
    assert_eq!(hands.mesh().faces.len(), 5);
    assert!(!hands.app.document.selection.has_parts());
    // With nothing picked it is the mesh that goes.
    hands.act(Action::Delete);
    assert!(hands.app.document.map.world.meshes.is_empty());
}

#[test]
fn escape_lets_go_of_the_parts_and_then_of_the_mesh() {
    let mut hands = Hands::on_a_cube(SelectMode::Face, ViewportKind::Perspective);
    hands.click(Modifiers::NONE, Vec3::new(32.0, 32.0, 64.0));
    hands.act(Action::Cancel);
    assert!(!hands.app.document.selection.has_parts());
    assert!(!hands.app.document.selection.is_empty());
    hands.act(Action::Cancel);
    assert!(hands.app.document.selection.is_empty());
}

#[test]
fn the_gizmo_moves_what_is_picked_and_leaves_the_rest() {
    let mut hands = Hands::on_a_cube(SelectMode::Face, ViewportKind::Perspective);
    hands.click(Modifiers::NONE, Vec3::new(32.0, 32.0, 64.0));
    hands.app.gizmo_mode = Some(crate::gizmo::GizmoMode::Move);
    hands.frame(Modifiers::NONE, Vec::new());

    // Up its Z arm, which stands on the middle of the face.
    let (arm, up) = (Vec3::new(32.0, 32.0, 80.0), Vec3::new(32.0, 32.0, 112.0));
    let (from, to) = (hands.see(arm), hands.see(up));
    hands.drag(Modifiers::NONE, from, to);
    let bounds = hands.mesh().bounds();
    assert_eq!(bounds.min, Vec3::ZERO);
    assert_eq!(bounds.max, Vec3::new(64.0, 64.0, 96.0));
}
