// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::super::shortcuts::{Action, CHORDS};
use super::*;
use crate::document::Part;
use kerosene_map::Edge;

/// An editor with a 64-unit cube selected, working on its parts.
fn on_a_cube(mode: SelectMode) -> ChiselApp {
    let mut app = ChiselApp::new(PathBuf::from("/definitely/not/here"));
    app.document.map.world.meshes.clear();
    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    app.set_select_mode(mode);
    app
}

fn cube(app: &ChiselApp) -> &Mesh {
    &app.document.map.world.meshes[0]
}

/// Pick the faces of the cube that look a way.
fn pick_facing(app: &mut ChiselApp, ways: &[Vec3]) {
    let mesh = cube(app);
    let faces = mesh.faces.iter().enumerate();
    let looks = |f: usize| ways.iter().any(|w| mesh.face_normal(f).dot(*w) > 0.99);
    let parts: Vec<Part> = faces
        .filter(|(f, _)| looks(*f))
        .map(|(_, face)| Part::Face(mesh.id, face.id))
        .collect();
    assert_eq!(parts.len(), ways.len());
    app.document.selection.clear_parts();
    for part in parts {
        app.document.selection.add_part(part);
    }
}

/// Pick an edge of the cube by its two ends.
fn pick_edge(app: &mut ChiselApp, a: Vec3, b: Vec3) {
    let mesh = cube(app);
    let at = |p: Vec3| mesh.vertices.iter().position(|v| *v == p).unwrap() as u32;
    let part = Part::Edge(mesh.id, Edge::new(at(a), at(b)));
    app.document.selection.add_part(part);
}

fn volume(app: &ChiselApp) -> f32 {
    assert!(cube(app).is_closed());
    cube(app).volume()
}

const WHOLE: f32 = 64.0 * 64.0 * 64.0;
const SIDE: Vec3 = Vec3::new(64.0, 0.0, 0.0);

#[test]
fn each_tool_is_one_undo_step_and_says_what_it_did() {
    let mut app = on_a_cube(SelectMode::Face);
    app.mesh_numbers.extrude = 32.0;
    for tool in [
        MeshTool::Extrude,
        MeshTool::Inset,
        MeshTool::Bevel,
        MeshTool::Split,
        MeshTool::Flip,
    ] {
        pick_facing(&mut app, &[Vec3::Z]);
        let before = cube(&app).clone();
        let depth = app.document.undo_depth();
        assert!(app.use_mesh_tool(tool), "{tool:?}: {}", app.status);
        assert_eq!(app.status, tool.done());
        assert_eq!(app.document.undo_depth(), depth + 1);
        assert_eq!(app.document.undo_label(), Some(tool.label()));
        assert_ne!(*cube(&app), before, "{tool:?} did something");
        app.document.undo();
        assert_eq!(*cube(&app), before, "{tool:?} is undone in one");
    }
}

#[test]
fn the_numbers_beside_a_tool_are_how_far_it_goes() {
    let mut app = on_a_cube(SelectMode::Edge);
    app.mesh_numbers.bevel = 16.0;
    pick_edge(&mut app, SIDE, SIDE + Vec3::Z * 64.0);
    assert!(app.use_mesh_tool(MeshTool::Bevel), "{}", app.status);
    assert!((volume(&app) - (WHOLE - 16.0 * 16.0 * 0.5 * 64.0)).abs() < 1.0);
    assert_eq!(cube(&app).faces.len(), 7);
    let selection = &app.document.selection;
    assert!(
        selection.faces.is_empty(),
        "no faces are left picked among the edges"
    );

    app.document.undo();
    app.mesh_numbers.segments = 4;
    assert!(app.use_mesh_tool(MeshTool::Bevel));
    assert_eq!(cube(&app).faces.len(), 10);
    assert!(cube(&app).smoothing() > 0.0, "and a curve shades as one");
}

#[test]
fn two_edges_of_one_loop_are_cut_once() {
    // Seen from above, a click on the side of a box takes the edge at the top
    // and the one under it, which are two edges of the same loop.
    let mut app = on_a_cube(SelectMode::Edge);
    for z in [0.0, 64.0] {
        let up = Vec3::Z * z;
        pick_edge(&mut app, up, SIDE + up);
    }
    assert!(app.use_mesh_tool(MeshTool::LoopCut), "{}", app.status);
    assert_eq!(cube(&app).faces.len(), 10, "four faces became eight");
    assert_eq!(app.document.selection.edges.len(), 4, "the loop is picked");

    // And two that cross are both cut: the picked loop, across its own way.
    app.document.undo();
    app.document.selection.clear_parts();
    pick_edge(&mut app, Vec3::ZERO, SIDE);
    pick_edge(&mut app, Vec3::ZERO, Vec3::Z * 64.0);
    assert!(app.use_mesh_tool(MeshTool::LoopCut), "{}", app.status);
    assert_eq!(volume(&app), WHOLE);
    let mesh = cube(&app);
    let edges = mesh.edges();
    for (_, edge) in &app.document.selection.edges {
        assert!(edges.contains(edge), "what is picked is there");
    }
}

#[test]
fn a_bridge_between_two_sides_is_a_hole_through() {
    let mut app = on_a_cube(SelectMode::Face);
    app.mesh_numbers.inset = 16.0;
    pick_facing(&mut app, &[Vec3::X, Vec3::NEG_X]);
    assert!(app.use_mesh_tool(MeshTool::Inset));
    assert!(app.use_mesh_tool(MeshTool::Bridge), "{}", app.status);
    assert_eq!(volume(&app), WHOLE - 32.0 * 32.0 * 64.0);
    assert!(!cube(&app).is_convex());
}

#[test]
fn a_bridge_is_not_between_two_meshes() {
    let mut app = on_a_cube(SelectMode::Face);
    let min = Vec3::X * 128.0;
    app.document.create_block(min, min + 64.0);
    app.document.select_all();
    let ids = app.document.selected_mesh_ids();
    for id in ids {
        let face = app.document.find_mesh(id).unwrap().faces[0].id;
        app.document.selection.add_part(Part::Face(id, face));
    }
    assert!(!app.use_mesh_tool(MeshTool::Bridge));
    assert!(app.status.contains("join"), "{}", app.status);
}

#[test]
fn a_tool_that_cannot_be_used_says_what_it_wants() {
    let mut app = on_a_cube(SelectMode::Vertex);
    let depth = app.document.undo_depth();
    for (tool, says) in [
        (MeshTool::Bevel, "bevel works on edges and faces"),
        (MeshTool::Merge, "pick 2 corners first"),
    ] {
        assert!(!app.can_use(tool));
        assert!(!app.use_mesh_tool(tool));
        assert_eq!(app.status, says);
    }
    assert_eq!(app.document.undo_depth(), depth);

    app.document.pick_all(SelectMode::Vertex);
    assert!(app.can_use(MeshTool::Merge));
    assert!(!app.use_mesh_tool(MeshTool::Merge), "a box in one corner");
    assert_eq!(app.status, EditError::Flat.to_string());
}

#[test]
fn everything_is_every_part_of_what_is_selected() {
    let mut app = on_a_cube(SelectMode::Face);
    let ctx = Context::default();
    app.act(&ctx, Action::SelectAll);
    assert_eq!(app.document.selection.faces.len(), 6);
    // Turned inside out, a box is a room.
    app.act(&ctx, Action::Mesh(MeshTool::Flip));
    assert_eq!(cube(&app).volume(), -WHOLE);
    app.set_select_mode(SelectMode::Edge);
    app.act(&ctx, Action::SelectAll);
    assert_eq!(app.document.selection.edges.len(), 12);
}

#[test]
fn dragging_the_smoothing_angle_is_one_undo_step() {
    let mut app = on_a_cube(SelectMode::Object);
    let depth = app.document.undo_depth();
    app.document.set_smoothing(10.0, false);
    app.document.set_smoothing(20.0, true);
    app.document.set_smoothing(40.0, true);
    assert_eq!(app.document.selected_smoothing(), [40.0]);
    assert_eq!(app.document.undo_depth(), depth + 1);
    app.document.undo();
    assert_eq!(app.document.selected_smoothing(), [0.0]);

    app.document.set_smoothing(40.0, false);
    app.document.set_smoothing(0.0, false);
    assert_eq!(cube(&app).get("smoothing"), None, "0 is what it is without");
}

/// Draw the strip under the toolbar, with the pointer somewhere.
fn strip(app: &mut ChiselApp, ctx: &Context, pointer: egui::Pos2) {
    let size = egui::vec2(1600.0, 200.0);
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events: vec![egui::Event::PointerMoved(pointer)],
            ..Default::default()
        };
        kerosene_toolui::run_undrawn(ctx, input, |ui| app.tool_options(ui));
    }
}

#[test]
fn pointing_at_a_button_tries_it_and_changes_nothing() {
    let mut app = on_a_cube(SelectMode::Face);
    pick_facing(&mut app, &[Vec3::Z]);
    let depth = app.document.undo_depth();
    let ctx = Context::default();
    let mut tried = Vec::new();
    for x in (0..1600).step_by(6) {
        strip(&mut app, &ctx, egui::pos2(x as f32, 15.0));
        if let Some(tool) = app.trying
            && !tried.contains(&tool)
        {
            tried.push(tool);
        }
    }
    for tool in [MeshTool::Extrude, MeshTool::Inset, MeshTool::Bevel] {
        assert!(tried.contains(&tool), "{tool:?} is not among {tried:?}");
    }
    assert!(!tried.contains(&MeshTool::Merge), "there is only one face");
    assert!(!tried.contains(&MeshTool::Connect), "nor any corners");
    strip(&mut app, &ctx, egui::pos2(800.0, 150.0));
    assert_eq!(app.trying, None, "and not once it points elsewhere");
    assert_eq!(app.document.undo_depth(), depth);
}

#[test]
fn every_tool_has_a_key_that_is_on_the_sheet_and_does_not_fly() {
    let sheet = dialogs::SHORTCUTS
        .iter()
        .find(|(title, _)| *title == "parts of meshes");
    let (_, rows) = sheet.expect("the sheet has them");
    for tool in MeshTool::ALL {
        let (shortcut, label) = (tool.shortcut(), tool.label());
        let row = rows
            .iter()
            .find(|(keys, _)| keys.split(" / ").any(|k| k == shortcut));
        let (_, what) = row.unwrap_or_else(|| panic!("{shortcut} is not on the sheet"));
        assert!(what.contains(label), "{shortcut} is {label}, not {what}");
        let chord = (Modifiers::ALT, tool.key(), Action::Mesh(tool));
        assert!(CHORDS.contains(&chord));
        let flies = [Key::W, Key::A, Key::S, Key::D, Key::Q, Key::E];
        assert!(!flies.contains(&tool.key()), "{tool:?} would fly as well");
    }
}
