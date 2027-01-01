// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Tests of the editor window: what its gestures do to a map, and that it
//! draws.

use super::*;
use crate::viewport::ViewportKind;

#[test]
fn the_starter_map_is_a_sealed_room_that_compiles() {
    let document = starter_document();
    assert!(document.problems().is_empty(), "{:?}", document.problems());
    assert_eq!(document.map.world.meshes.len(), 6);
    assert!(document.map.by_classname("info_player_start").count() == 1);
    assert!(document.map.by_classname("light").count() == 1);
}

#[test]
fn the_preview_cache_key_tracks_face_selection() {
    // Picking one face tints it without editing the map, so the cache key
    // must include the face selection -- otherwise the 3D pane keeps the
    // stale image until the camera moves and invalidates it by accident.
    let mut app = ChiselApp::new(std::path::PathBuf::from("/definitely/not/here"));
    let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    let side = app.document.find_mesh(id).unwrap().faces[0].id;

    let before = app.preview_key(0, 160, 120);
    app.document.selection.faces.insert((id, side));
    let after = app.preview_key(0, 160, 120);

    assert_ne!(
        before, after,
        "selecting a face must invalidate the 3D preview"
    );
}

#[test]
fn object_properties_targets_the_mesh_itself_and_the_world_when_nothing_is_selected() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    app.document.selection.clear();
    assert_eq!(
        app.properties_targets(),
        vec![TargetId::Entity(app.document.map.world.id)]
    );
    app.document.selection.meshes.insert(id);
    assert_eq!(app.properties_targets(), vec![TargetId::Mesh(id)]);
}

#[test]
fn object_properties_opens_on_the_entity_with_a_shape_not_the_world() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    app.document.selection.clear();
    app.document.selection.meshes.insert(id);
    app.document.set_mesh_class(Some("door"));

    let [TargetId::Entity(target)] = app.properties_targets()[..] else {
        panic!("the entity with a shape is the target");
    };
    assert_ne!(target, app.document.map.world.id);
    assert_eq!(
        app.document.find_entity(target).unwrap().classname(),
        "door"
    );
}

#[test]
fn a_world_mesh_can_carry_an_arbitrary_keyvalue() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    app.document.selection.clear();
    app.document.selection.meshes.insert(id);

    app.open_property_window();
    let window = app.property_window.as_mut().unwrap();
    assert_eq!(window.edit.targets, vec![TargetId::Mesh(id)]);
    assert!(window.edit.rows.is_empty(), "a fresh mesh carries no keys");

    // A mapper can add a key the game has no name for, the way
    // `playercollision` lands on a Source mesh -- on the mesh itself,
    // not on the world.
    add_key(&mut window.edit, "playercollision", "1".into());
    app.commit_property_window();

    let mesh = app.document.map.find_mesh(id).unwrap();
    assert_eq!(mesh.get("playercollision"), Some("1"));
    assert_eq!(app.document.map.world.get("playercollision"), None);

    // With nothing selected the popup is on the world, whose keys are
    // revealed set or not.
    app.document.selection.clear();
    app.open_property_window();
    let window = app.property_window.as_ref().unwrap();
    let keys: Vec<&str> = window.edit.rows.iter().map(|r| r.key.as_str()).collect();
    assert!(
        keys.contains(&"skyname"),
        "world keys are revealed: {keys:?}"
    );
}

#[test]
fn two_entities_are_edited_at_once_through_the_object_tab() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let a = app.document.create_entity("light", Vec3::ZERO);
    let b = app
        .document
        .create_entity("light", Vec3::new(64.0, 0.0, 0.0));
    app.document
        .find_entity_mut(a)
        .unwrap()
        .set("_light", "255 0 0 200");
    app.document.selection.clear();
    app.document.selection.entities.insert(a);
    app.document.selection.entities.insert(b);

    // Drawing the tab points the buffer at both.
    let ctx = Context::default();
    let _ = kerosene_toolui::run_undrawn(&ctx, egui::RawInput::default(), |ui| app.ui(ui));
    let edit = app.properties.as_mut().unwrap();
    assert_eq!(edit.targets.len(), 2);
    let light = edit.rows.iter_mut().find(|r| r.key == "_light").unwrap();
    assert!(light.mixed, "one has a colour and the other has not");

    // Typing over the mixed row lands on both; the rest is untouched.
    light.set(Some("0 0 255 100".into()));
    edit.dirty = true;
    app.commit_properties();
    for id in [a, b] {
        let e = app.document.find_entity(id).unwrap();
        assert_eq!(e.get("_light"), Some("0 0 255 100"));
        assert_eq!(
            e.properties.len(),
            3,
            "classname, origin, _light and nothing more"
        );
    }
}

#[test]
fn a_face_carries_its_own_keys() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    let side = app.document.map.find_mesh(id).unwrap().faces[0].id;
    app.document.selection.clear();
    app.document.selection.faces.insert((id, side));

    assert_eq!(app.properties_targets(), vec![TargetId::Face(id, side)]);
    app.open_property_window();
    let window = app.property_window.as_mut().unwrap();
    add_key(&mut window.edit, "smoothing_hint", "1".into());
    app.commit_property_window();
    let face = &app.document.map.find_mesh(id).unwrap().faces[0];
    assert_eq!(face.get("smoothing_hint"), Some("1"));
    assert_eq!(face.material, "dev/grid", "the typed fields are untouched");
}

#[test]
fn comments_and_colour_reach_the_editor_block_not_the_keys() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_entity("light", Vec3::ZERO);
    app.document.selection.clear();
    app.document.selection.entities.insert(id);

    app.open_property_window();
    let window = app.property_window.as_mut().unwrap();
    window.edit.comments = "the lamp over the door".into();
    window.edit.color = Some([1, 2, 3]);
    window.edit.editor_dirty = true;
    app.commit_property_window();

    let e = app.document.find_entity(id).unwrap();
    assert_eq!(e.editor.comments, "the lamp over the door");
    assert_eq!(e.editor.color, Some([1, 2, 3]));
    assert!(e.properties.iter().all(|(k, _)| k != "comments"));
}

#[test]
fn the_object_properties_popup_edits_outputs_as_well_as_keys() {
    // The popup used to be keyvalues only, so wiring a door from it meant
    // closing it and reaching for the docked panel. Both halves of
    // Hammer's dialog now live in the one window.
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_entity("door", Vec3::ZERO);
    app.document.selection.clear();
    app.document.selection.entities.insert(id);

    app.open_property_window();
    let window = app.property_window.as_mut().unwrap();
    assert_eq!(window.edit.targets[0], TargetId::Entity(id));
    assert!(
        window.edit.connections.is_empty(),
        "a fresh door is wired to nothing"
    );

    window
        .edit
        .connections
        .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
    window.edit.dirty = true;
    app.commit_property_window();

    let door = app.document.find_entity(id).unwrap();
    assert_eq!(door.connections.len(), 1);
    assert_eq!(door.connections[0].target, "lift");
    assert_eq!(door.connections[0].input, "Trigger");
}

#[test]
fn committing_the_popup_leaves_the_keys_and_the_wiring_both_intact() {
    // The two buffers are written back in one step. Writing either one
    // through a path that rebuilt the entity would silently drop the
    // other, and a lost output is not something a mapper notices until
    // the level is running.
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_entity("door", Vec3::ZERO);
    app.document.selection.clear();
    app.document.selection.entities.insert(id);

    app.open_property_window();
    let window = app.property_window.as_mut().unwrap();
    window
        .edit
        .rows
        .iter_mut()
        .find(|r| r.key == "speed")
        .unwrap()
        .value = Some("250".into());
    window
        .edit
        .connections
        .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
    window.edit.dirty = true;
    app.commit_property_window();

    let door = app.document.find_entity(id).unwrap();
    assert_eq!(door.get("speed"), Some("250"), "the keyvalue survived");
    assert_eq!(door.connections.len(), 1, "and so did the output");

    // One undo step, not two: the popup writes both halves together.
    app.document.undo();
    let door = app.document.find_entity(id).unwrap();
    assert_eq!(door.get("speed"), None);
    assert!(door.connections.is_empty());
}

#[test]
fn the_popup_refreshes_its_wiring_when_the_document_moves_under_it() {
    // An undo, or an edit made from the docked panel, must reach the
    // popup. Otherwise closing it writes a stale buffer back and quietly
    // undoes the undo.
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let id = app.document.create_entity("door", Vec3::ZERO);
    app.document.selection.clear();
    app.document.selection.entities.insert(id);
    app.open_property_window();

    app.document.apply("wire it from elsewhere", |doc| {
        if let Some(e) = doc.find_entity_mut(id) {
            e.connections
                .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
        }
    });
    app.sync_property_window();

    let window = app.property_window.as_ref().unwrap();
    assert_eq!(
        window.edit.connections.len(),
        1,
        "the popup shows what the map actually says"
    );
}

#[test]
fn the_popup_draws_its_wiring_alongside_the_docked_panel() {
    // Both editors can be open on the same entity at once, and they share
    // their widget-building code. If they also shared widget ids, egui
    // would collapse the two into one and typing in either would move the
    // other's caret.
    let (mut app, root) = app_in("popup-outputs");
    let id = app.document.create_entity("door", Vec3::ZERO);
    if let Some(e) = app.document.find_entity_mut(id) {
        e.connections
            .push(Connection::new("OnFullyOpen", "lift", "Trigger"));
    }
    app.document.selection.clear();
    app.document.selection.entities.insert(id);
    app.open_property_window();

    let output = draw_a_frame(&mut app);
    assert!(!output.shapes.is_empty());
    assert!(app.property_window.is_some(), "drawing must not dismiss it");

    let _ = std::fs::remove_dir_all(&root);
}

/// Raw input describing an ordinary display.
///
/// The default test context claims a 10000pt screen, on which nothing ever
/// looks too big -- so a window that would swallow a real monitor still
/// passes. Layout rules that depend on the screen have to be measured
/// against a screen someone might own.
fn a_real_screen() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    }
}

#[test]
fn the_popup_settles_at_a_size_instead_of_growing_every_frame() {
    // A scroll area that fills the space it is given, inside a window that
    // sizes itself to its contents, is a loop: the area claims what the
    // window offered, the window grows to fit the claim, and next frame the
    // area claims the larger space. Left alone it walks to the edge of the
    // screen a frame at a time.
    let (mut app, root) = app_in("popup-size");
    let id = app.document.create_entity("door", Vec3::ZERO);
    app.document.selection.clear();
    app.document.selection.entities.insert(id);
    app.open_property_window();

    // One context across every frame: the runaway is only visible when the
    // window's stored size carries from one frame to the next.
    let ctx = egui::Context::default();
    let window = super::properties::property_window_id();
    let mut sizes = Vec::new();
    for _ in 0..12 {
        let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
        if let Some(state) = egui::AreaState::load(&ctx, window) {
            sizes.push(state.rect().size());
        }
    }

    let first = *sizes.first().expect("the popup was laid out");
    let last = *sizes.last().expect("the popup was laid out");
    assert!(
        last.y <= first.y + 1.0,
        "the popup grew taller, {} to {}, over {} frames: {sizes:?}",
        first.y,
        last.y,
        sizes.len()
    );
    assert!(
        last.x <= first.x + 1.0,
        "the popup grew wider, {} to {}, over {} frames: {sizes:?}",
        first.x,
        last.x,
        sizes.len()
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// Drag the popup's bottom-right corner by `by` points and report the
/// window's height before and after.
fn drag_the_resize_corner(app: &mut ChiselApp, by: f32) -> (f32, f32) {
    let ctx = egui::Context::default();
    let window = super::properties::property_window_id();
    let height = |ctx: &egui::Context| {
        egui::AreaState::load(ctx, window)
            .expect("the popup was laid out")
            .rect()
            .height()
    };

    // Settle first: a window that is still finding its size would make any
    // measurement here meaningless.
    for _ in 0..4 {
        let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
    }
    let before = height(&ctx);
    let corner = egui::AreaState::load(&ctx, window).unwrap().rect().max - egui::vec2(2.0, 2.0);

    let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };

    let mut grab = a_real_screen();
    grab.events = vec![egui::Event::PointerMoved(corner), press(corner, true)];
    let _ = kerosene_toolui::run_undrawn(&ctx, grab, |ui| app.ui(ui));

    let target = corner + egui::vec2(0.0, by);
    for _ in 0..3 {
        let mut drag = a_real_screen();
        drag.events = vec![egui::Event::PointerMoved(target)];
        let _ = kerosene_toolui::run_undrawn(&ctx, drag, |ui| app.ui(ui));
    }

    let mut release = a_real_screen();
    release.events = vec![press(target, false)];
    let _ = kerosene_toolui::run_undrawn(&ctx, release, |ui| app.ui(ui));
    let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));

    (before, height(&ctx))
}

#[test]
fn the_value_fields_get_a_usable_width_rather_than_collapsing() {
    // The popup's rows were an `egui::Grid`, and a grid caps each cell at
    // the width its column measured last frame. Every widget in these rows
    // shrinks to the space it is offered, so a narrow column drew narrow
    // contents, which measured narrow, which kept the column narrow. A
    // `targetname` field asking for 190pt was drawing at 48 and staying
    // there -- and nothing about the map was wrong, so only looking at it
    // would tell you.
    let (mut app, root) = app_in("popup-widths");
    let id = app.document.create_entity("door", Vec3::ZERO);
    app.document.selection.clear();
    app.document.selection.entities.insert(id);
    app.open_property_window();

    let ctx = egui::Context::default();
    for _ in 0..4 {
        let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
    }

    let narrowest = app.property_window.as_ref().unwrap().narrowest_value;
    // A checkbox is legitimately small; anything that takes typing is not.
    assert!(
        narrowest > 20.0,
        "some value field drew at {narrowest}pt, which is nothing at all"
    );

    // And the one that has to hold a name has room for one.
    let window = app.property_window.as_mut().unwrap();
    window.edit.rows.retain(|r| r.key == "targetname");
    for _ in 0..4 {
        let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
    }
    let name_field = app.property_window.as_ref().unwrap().narrowest_value;
    assert!(
        name_field > 150.0,
        "the targetname field drew at {name_field}pt, too narrow to read a name in"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_popup_can_be_dragged_taller_and_shorter_again() {
    // A smoke test, and honestly no more than one: it catches a popup whose
    // corner does nothing, which is what a body laid out at a fixed size
    // would give. It did *not* catch the content-hugging version that
    // shipped and had to be reported by hand -- headless, that version
    // resizes to the point, and only a real window showed it pinned. The
    // growth test above is the one with teeth.
    // Enough keys to fill the window: a short entity hides the bug,
    // because a window already smaller than its handle allows can still be
    // dragged. It is the full one that gets pinned to its contents.
    let (mut app, root) = app_in("popup-resize");
    let id = app.document.create_entity("door", Vec3::ZERO);
    if let Some(e) = app.document.find_entity_mut(id) {
        for n in 0..40 {
            e.set(&format!("custom_key_{n}"), "value");
        }
    }
    app.document.selection.clear();
    app.document.selection.entities.insert(id);
    app.open_property_window();

    let (before, taller) = drag_the_resize_corner(&mut app, 120.0);
    assert!(
        taller > before + 60.0,
        "dragging down 120pt moved the bottom edge from {before} to {taller}"
    );

    let (before, shorter) = drag_the_resize_corner(&mut app, -80.0);
    assert!(
        shorter < before - 40.0,
        "dragging up 80pt moved the bottom edge from {before} to {shorter}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_class_with_more_keys_than_fit_scrolls_rather_than_covering_the_screen() {
    // The other half of the size rule: capping the scroll area is what
    // makes a long entity produce a scrollbar instead of a window taller
    // than the display it is being edited on.
    let (mut app, root) = app_in("popup-tall");
    let id = app.document.create_entity("door", Vec3::ZERO);
    if let Some(e) = app.document.find_entity_mut(id) {
        for n in 0..60 {
            e.set(&format!("custom_key_{n}"), "value");
        }
    }
    app.document.selection.clear();
    app.document.selection.entities.insert(id);
    app.open_property_window();

    let ctx = egui::Context::default();
    let window = super::properties::property_window_id();
    let mut size = egui::Vec2::ZERO;
    for _ in 0..8 {
        let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| app.ui(ui));
        if let Some(state) = egui::AreaState::load(&ctx, window) {
            size = state.rect().size();
        }
    }

    // Not merely "fits on the screen": a popup that fills the display edge
    // to edge hides the map it is describing, which is most of the reason
    // to look at an entity's properties in the first place.
    let screen = ctx.content_rect().height();
    assert!(
        size.y < screen * 0.85,
        "60 keys made a {}pt popup on a {screen}pt screen, leaving nothing behind it",
        size.y
    );

    // And it is the cap doing that rather than luck: the same entity with
    // six keys instead of sixty is not ten times shorter, because past the
    // cap the extra rows go behind a scrollbar instead of into the window.
    let (mut small, small_root) = app_in("popup-short");
    let id = small.document.create_entity("door", Vec3::ZERO);
    if let Some(e) = small.document.find_entity_mut(id) {
        for n in 0..6 {
            e.set(&format!("custom_key_{n}"), "value");
        }
    }
    small.document.selection.clear();
    small.document.selection.entities.insert(id);
    small.open_property_window();

    let ctx = egui::Context::default();
    let mut short = egui::Vec2::ZERO;
    for _ in 0..8 {
        let _ = kerosene_toolui::run_undrawn(&ctx, a_real_screen(), |ui| small.ui(ui));
        if let Some(state) = egui::AreaState::load(&ctx, window) {
            short = state.rect().size();
        }
    }
    assert!(
        size.y < short.y * 2.0,
        "ten times the keys made the popup {}pt against {}pt -- it is growing with \
             its content rather than scrolling",
        size.y,
        short.y
    );

    let _ = std::fs::remove_dir_all(&small_root);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_popup_closes_when_what_it_was_editing_is_deleted() {
    let (mut app, root) = app_in("popup-deleted");
    let id = app.document.create_entity("door", Vec3::ZERO);
    app.document.selection.clear();
    app.document.selection.entities.insert(id);
    app.open_property_window();

    app.document.delete_selection();
    app.sync_property_window();

    assert!(app.property_window.is_none(), "it edits nothing now");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn material_scanning_falls_back_when_there_is_no_content() {
    let materials = scan_materials(std::path::Path::new("/definitely/not/here"));
    assert!(!materials.is_empty());
    assert!(materials.iter().any(|m| m.starts_with("tools/")));
}

#[test]
fn material_scanning_finds_what_is_there() {
    let dir = std::env::temp_dir().join(format!("chisel-mats-{}", std::process::id()));
    let materials = dir.join("materials/dev");
    std::fs::create_dir_all(&materials).unwrap();
    std::fs::write(materials.join("grid.kmat"), "lit { }").unwrap();
    std::fs::write(materials.join("notes.txt"), "ignored").unwrap();

    let found = scan_materials(&dir);
    assert_eq!(found, vec!["dev/grid"]);
    let _ = std::fs::remove_dir_all(&dir);
}

fn app_with_shipped_content() -> ChiselApp {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content");
    ChiselApp::new(root)
}

#[test]
fn the_clip_tool_lays_a_line_and_enter_cuts_along_it() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    app.document.map.world.meshes.clear();
    let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    app.document.selection.meshes.insert(id);

    // Drag a line down the middle of the top view, x = 32.
    app.tool.set_kind(ToolKind::Clip);
    let viewport = app.viewports[1].clone();
    assert_eq!(viewport.kind, ViewportKind::Top);
    let (x0, y0) = viewport.world_to_screen(Vec3::new(32.0, -32.0, 0.0));
    let (x1, y1) = viewport.world_to_screen(Vec3::new(32.0, 96.0, 0.0));
    app.tool.press(&app.document, &viewport, x0, y0);
    app.tool.drag_to(&app.document, &viewport, x1, y1);
    assert!(
        app.tool.release(false).is_none(),
        "a clip drag is not an action yet"
    );
    let line = app.tool.clip_line.expect("the line is laid");
    assert_eq!(
        line.axis, 2,
        "the cut runs along the axis the top view looks down"
    );

    // 6 again cycles the mode; Enter cuts.
    app.tool.set_kind(ToolKind::Clip);
    assert_eq!(app.tool.clip_mode, ClipMode::Front);
    app.tool.set_kind(ToolKind::Clip);
    assert_eq!(app.tool.clip_mode, ClipMode::Back);
    app.tool.set_kind(ToolKind::Clip);
    assert_eq!(app.tool.clip_mode, ClipMode::Both);
    app.apply_clip();
    assert!(app.tool.clip_line.is_none());
    assert_eq!(app.document.map.world.meshes.len(), 2);
    let widths: Vec<f32> = app
        .document
        .map
        .world
        .meshes
        .iter()
        .map(|s| s.bounds().size().x)
        .collect();
    assert_eq!(widths, vec![32.0, 32.0]);
}

#[test]
fn the_transform_dialog_rotates_the_selection_by_numbers() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    app.document.map.world.meshes.clear();
    let id = app
        .document
        .create_block(Vec3::ZERO, Vec3::new(64.0, 32.0, 32.0));
    app.document.selection.meshes.insert(id);
    app.transform.mode = TransformMode::Rotate;
    app.transform.value = [0.0, 0.0, 90.0];
    app.transform.about_origin = true;
    app.apply_transform();
    let b = app.document.map.find_mesh(id).unwrap().bounds();
    assert!(
        (b.min - Vec3::new(-32.0, 0.0, 0.0)).length() < 1e-2,
        "{b:?}"
    );
    assert!(
        (b.max - Vec3::new(0.0, 64.0, 32.0)).length() < 1e-2,
        "{b:?}"
    );

    app.transform.mode = TransformMode::Scale;
    app.transform.value = [1.0, 1.0, 2.0];
    app.transform.about_origin = true;
    app.apply_transform();
    let z = app.document.map.find_mesh(id).unwrap().bounds().max.z;
    assert!((z - 64.0).abs() < 1e-3, "{z}");
}

#[test]
fn the_entity_report_lists_finds_and_flags_dangling_wiring() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let door = app.document.create_entity("door", Vec3::ZERO);
    let button = app
        .document
        .create_entity("button", Vec3::new(64.0, 0.0, 0.0));
    app.document
        .find_entity_mut(door)
        .unwrap()
        .set("targetname", "door1");
    app.document
        .find_entity_mut(button)
        .unwrap()
        .connect(Connection::new("OnPressed", "door1", "Open"))
        .connect(Connection::new("OnPressed", "lift_nobody_made", "Open"))
        .connect(Connection::new("OnPressed", "!activator", "Kill"));

    let rows = app.report_rows();
    assert!(rows.iter().any(|r| r.id == door && r.targetname == "door1"));
    let b = rows.iter().find(|r| r.id == button).unwrap();
    assert_eq!(b.dangling, vec!["OnPressed -> lift_nobody_made"]);

    app.report.filter = "DOOR".into();
    let rows = app.report_rows();
    assert!(rows.iter().all(|r| r.classname.contains("door")));
    app.report.filter.clear();
    app.report.problems_only = true;
    let rows = app.report_rows();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![button]);

    app.go_to_entity(door);
    assert!(app.document.selection.entities.contains(&door));
    assert_eq!(app.document.selection.len(), 1);

    // It draws.
    app.report.open = true;
    app.show_history = true;
    let ctx = Context::default();
    let _ = kerosene_toolui::run_undrawn(&ctx, egui::RawInput::default(), |ui| app.ui(ui));
}

#[test]
fn the_history_walks_the_undo_stack_by_depth() {
    let mut app = app_with_shipped_content();
    app.document = starter_document();
    let before = app.document.undo_depth();
    app.document.create_block(Vec3::ZERO, Vec3::splat(16.0));
    app.document.create_block(Vec3::ZERO, Vec3::splat(32.0));
    app.document.create_block(Vec3::ZERO, Vec3::splat(48.0));
    assert_eq!(app.document.undo_labels().len(), before + 3);
    assert_eq!(app.document.undo_to(before + 1), -2);
    assert_eq!(app.document.redo_labels().len(), 2);
    assert_eq!(app.document.undo_to(before + 3), 2);
    assert!(app.document.redo_labels().is_empty());
}

#[test]
fn the_entity_menus_come_from_the_games_definitions() {
    let app = app_with_shipped_content();
    assert!(
        !app.schema.is_empty(),
        "the shipped definitions load: {}",
        app.status
    );

    let points = app.point_classes();
    assert!(points.iter().any(|c| c == "light_spot"));
    assert!(points.iter().any(|c| c == "math_counter"));
    assert!(
        !points.iter().any(|c| c == "door"),
        "a door is not placed as a point"
    );

    let meshes = app.mesh_classes();
    assert!(meshes.iter().any(|c| c == "door"));
    assert!(meshes.iter().any(|c| c == "trigger_multiple"));
    assert!(
        !meshes.iter().any(|c| c == "light"),
        "a light is not made of meshes"
    );
    assert!(
        !meshes.iter().any(|c| c == "worldspawn"),
        "the world is not something to tie to"
    );
}

#[test]
fn the_menus_still_offer_something_without_a_content_tree() {
    let app = ChiselApp::new(std::path::PathBuf::from("/definitely/not/here"));
    // The built-in schema is always present, even with no content tree.
    assert!(
        !app.schema.is_empty(),
        "the built-in schema covers a missing tree"
    );
    assert!(
        !app.point_classes().is_empty(),
        "the entity tool must not be dead"
    );
    assert!(!app.mesh_classes().is_empty());
    assert!(
        app.status.contains("built in"),
        "and it says so: {}",
        app.status
    );
}

#[test]
fn model_scanning_finds_compiled_models() {
    let dir = std::env::temp_dir().join(format!("chisel-models-{}", std::process::id()));
    let models = dir.join("models/props");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(models.join("crate.kmdl"), "").unwrap();
    std::fs::write(models.join("crate.obj"), "").unwrap();
    assert_eq!(scan_models(&dir), vec!["props/crate"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_default_layout_is_hammers_four_panes() {
    let panes = Viewport::default_layout();
    assert_eq!(panes[0].kind, ViewportKind::Perspective);
    assert_eq!(panes[1].kind, ViewportKind::Top);
    assert_eq!(panes[2].kind, ViewportKind::Front);
    assert_eq!(panes[3].kind, ViewportKind::Right);
}

// ---- saving, naming and renaming ------------------------------------

/// An editor pointed at an empty scratch project.
fn app_in(name: &str) -> (ChiselApp, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "chisel-app-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("maps")).unwrap();
    let mut app = ChiselApp::new(root.clone());
    app.document = starter_document();
    (app, root)
}

#[test]
fn saving_a_map_that_has_no_name_asks_for_one_instead_of_failing() {
    let (mut app, root) = app_in("save-unnamed");
    app.save(None);

    let prompt = app
        .prompt
        .as_ref()
        .expect("ctrl-S on an unnamed map should ask for a name");
    assert_eq!(prompt.kind, PromptKind::SaveAs);
    assert!(
        app.document.path.is_none(),
        "nothing is written until it has a name"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_typed_name_saves_into_the_projects_maps_directory() {
    let (mut app, root) = app_in("save-named");
    app.save(None);
    app.prompt.as_mut().unwrap().name = "arena".into();
    assert!(app.confirm_prompt());

    let expected = root.join("maps/arena.kscene");
    assert_eq!(app.document.path.as_deref(), Some(expected.as_path()));
    assert!(expected.is_file(), "the map is on disk");
    assert!(
        !app.document.is_modified(),
        "and no longer counts as unsaved"
    );
    assert!(app.prompt.is_none());
    assert!(app.status.contains("maps/arena.kscene"), "{}", app.status);

    // And it is a map, not an empty file.
    let text = std::fs::read_to_string(&expected).unwrap();
    assert!(text.contains("worldspawn"), "{text}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_name_that_will_not_do_leaves_the_prompt_open_and_says_why() {
    let (mut app, root) = app_in("save-bad-name");
    app.save(None);
    app.prompt.as_mut().unwrap().name = "   ".into();

    assert!(!app.confirm_prompt(), "the prompt stays open");
    let prompt = app.prompt.as_ref().unwrap();
    assert!(prompt.error.is_some(), "and says what is wrong");
    assert!(app.document.path.is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn saving_again_writes_the_same_file_without_asking() {
    let (mut app, root) = app_in("save-again");
    app.save(Some(root.join("maps/arena.kscene")));
    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    assert!(app.document.is_modified());

    app.save(None);
    assert!(
        app.prompt.is_none(),
        "a map with a name is not asked about again"
    );
    assert!(!app.document.is_modified());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn renaming_moves_the_map_and_what_was_compiled_from_it() {
    let (mut app, root) = app_in("rename");
    app.save(Some(root.join("maps/old.kscene")));
    std::fs::write(root.join("maps/old.kscene_c"), b"compiled").unwrap();

    app.begin_prompt(PromptKind::Rename);
    assert_eq!(
        app.prompt.as_ref().unwrap().name,
        "old.kscene",
        "filled in with the current name"
    );
    app.prompt.as_mut().unwrap().name = "new".into();
    assert!(app.confirm_prompt());

    assert_eq!(
        app.document.path.as_deref(),
        Some(root.join("maps/new.kscene").as_path())
    );
    assert!(!root.join("maps/old.kscene").exists());
    assert!(
        root.join("maps/new.kscene_c").is_file(),
        "the compiled map came too"
    );
    assert!(app.status.contains("renamed"), "{}", app.status);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn renaming_over_an_existing_map_is_refused() {
    let (mut app, root) = app_in("rename-clash");
    app.save(Some(root.join("maps/old.kscene")));
    std::fs::write(root.join("maps/taken.kscene"), "someone else's work").unwrap();

    app.begin_prompt(PromptKind::Rename);
    app.prompt.as_mut().unwrap().name = "taken".into();
    assert!(!app.confirm_prompt(), "the prompt stays open");

    assert!(
        app.prompt
            .as_ref()
            .unwrap()
            .error
            .as_ref()
            .unwrap()
            .contains("already exists")
    );
    assert_eq!(
        std::fs::read_to_string(root.join("maps/taken.kscene")).unwrap(),
        "someone else's work",
        "and the map that was there is untouched"
    );
    assert!(root.join("maps/old.kscene").is_file());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn renaming_a_map_that_was_never_saved_just_saves_it() {
    let (mut app, root) = app_in("rename-unsaved");
    app.begin_prompt(PromptKind::Rename);
    app.prompt.as_mut().unwrap().name = "first".into();
    assert!(app.confirm_prompt());

    assert!(root.join("maps/first.kscene").is_file());
    assert!(!app.document.is_modified());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn renaming_carries_unsaved_changes_to_the_new_name() {
    let (mut app, root) = app_in("rename-dirty");
    app.save(Some(root.join("maps/old.kscene")));
    let before = std::fs::read_to_string(root.join("maps/old.kscene")).unwrap();
    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));

    app.begin_prompt(PromptKind::Rename);
    app.prompt.as_mut().unwrap().name = "new".into();
    assert!(app.confirm_prompt());

    let after = std::fs::read_to_string(root.join("maps/new.kscene")).unwrap();
    assert_ne!(
        after, before,
        "the file under the new name is the map as it stands"
    );
    assert!(!app.document.is_modified());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn opening_a_map_with_unsaved_changes_asks_first() {
    let (mut app, root) = app_in("discard");
    app.save(Some(root.join("maps/arena.kscene")));
    let other = root.join("maps/other.kscene");
    std::fs::copy(root.join("maps/arena.kscene"), &other).unwrap();
    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));

    app.discard_or_ask(Discarding::Open(other.clone()));
    assert_eq!(app.discarding, Some(Discarding::Open(other.clone())));
    assert_eq!(
        app.document.path.as_deref(),
        Some(root.join("maps/arena.kscene").as_path())
    );

    // Answering the question goes through with it.
    app.discarding = None;
    app.discard_now(Discarding::Open(other.clone()));
    assert_eq!(app.document.path.as_deref(), Some(other.as_path()));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_saved_map_is_replaced_without_a_question() {
    let (mut app, root) = app_in("no-question");
    app.save(Some(root.join("maps/arena.kscene")));

    app.discard_or_ask(Discarding::New);
    assert!(
        app.discarding.is_none(),
        "nothing would be lost, so nothing is asked"
    );
    assert!(app.document.path.is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn compiling_an_unnamed_map_asks_for_a_name_rather_than_inventing_one() {
    let (mut app, root) = app_in("compile-unnamed");
    app.compile_now(Quality::Fast);

    assert!(app.compile.is_none(), "nothing is compiled yet");
    assert_eq!(
        app.prompt.as_ref().map(|p| p.kind),
        Some(PromptKind::SaveAs)
    );
    assert!(
        !root.join("maps/untitled.kscene").exists(),
        "and no `untitled` is left behind"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_maps_offered_to_open_are_the_ones_in_the_project() {
    let (mut app, root) = app_in("map-list");
    app.save(Some(root.join("maps/arena.kscene")));
    app.save(Some(root.join("maps/lobby.kscene")));

    let names: Vec<String> = files::maps_in(&root)
        .iter()
        .map(|p| files::label(p, &root))
        .collect();
    assert_eq!(names, vec!["maps/arena.kscene", "maps/lobby.kscene"]);

    let _ = std::fs::remove_dir_all(&root);
}

/// Draw one frame with no window, the way the editor would.
///
/// egui does not need a renderer to produce a frame, so the whole UI can
/// be exercised in a test. It is worth doing: a panel that panics or a
/// borrow that conflicts only shows up when the code actually runs, and
/// "it compiled" has never been the same thing as "it opens".
fn draw_a_frame(app: &mut ChiselApp) -> egui::FullOutput {
    let ctx = egui::Context::default();
    kerosene_toolui::run_undrawn(&ctx, egui::RawInput::default(), |ui| app.ui(ui))
}

#[test]
fn the_editor_draws_a_frame() {
    let (mut app, root) = app_in("frame");
    let output = draw_a_frame(&mut app);
    assert!(
        !output.shapes.is_empty(),
        "a frame with nothing in it is not a frame"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_entity_ghost_draws_without_falling_over() {
    // A class with a model key, and one without, in both a 2D pane and
    // the 3D one -- the missing model (nothing was actually shipped at
    // that path) exercises the "failed to load, cache it as None and
    // move on" path the same way a typo'd model key would in real use.
    let schema = r#"
            class { "name" "prop_ghost_test" "kind" "point"
                key { "name" "model" "type" "model" "default" "props/nonexistent" } }
            class { "name" "info_ghost_test" "kind" "point" }
        "#;
    for class in ["prop_ghost_test", "info_ghost_test"] {
        for kind in [ViewportKind::Top, ViewportKind::Perspective] {
            let root = std::env::temp_dir().join(format!(
                "chisel-app-ghost-{class}-{kind:?}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("maps")).unwrap();
            let mut app = ChiselApp::with_schema(root.clone(), &[schema]);
            app.tool.set_kind(ToolKind::Entity);
            app.tool.entity_class = class.to_string();
            app.viewports[0].kind = kind;

            let output = draw_a_frame(&mut app);
            assert!(!output.shapes.is_empty(), "{class} {kind:?}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}

#[test]
fn the_gizmo_draws_without_falling_over_with_a_selection() {
    // A mesh-and-pixel regression test, not a geometry one -- the math
    // itself is `gizmo`'s own. This exists so a field renamed on one side
    // of the `ChiselApp` <-> `viewports` boundary is caught by `cargo
    // test`, not by opening the editor and watching it panic.
    for mode in [
        Some(crate::gizmo::GizmoMode::Move),
        Some(crate::gizmo::GizmoMode::Rotate),
        None,
    ] {
        let (mut app, root) = app_in("frame-gizmo");
        let id = app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
        app.document.selection.meshes.insert(id);
        app.gizmo_mode = mode;

        let output = draw_a_frame(&mut app);
        assert!(!output.shapes.is_empty(), "{mode:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn the_name_prompt_draws_and_stays_open_until_it_is_answered() {
    let (mut app, root) = app_in("frame-prompt");
    app.begin_prompt(PromptKind::SaveAs);

    draw_a_frame(&mut app);
    assert!(app.prompt.is_some(), "drawing it must not dismiss it");
    // The field takes the keyboard on the frame it opens, and only then.
    assert!(!app.prompt.as_ref().unwrap().fresh);

    draw_a_frame(&mut app);
    assert!(app.prompt.is_some());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_unsaved_changes_question_draws() {
    let (mut app, root) = app_in("frame-discard");
    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    app.discard_or_ask(Discarding::New);

    draw_a_frame(&mut app);
    assert_eq!(
        app.discarding,
        Some(Discarding::New),
        "asked, and still waiting"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_window_title_names_the_map_and_whether_it_is_saved() {
    let (mut app, root) = app_in("title");
    assert_eq!(app.window_title(), "untitled -- Chisel");

    app.save(Some(root.join("maps/arena.kscene")));
    assert_eq!(app.window_title(), "arena.kscene -- Chisel");

    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    assert_eq!(app.window_title(), "arena.kscene * -- Chisel");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_modal_takes_the_keyboard_from_the_shortcuts_behind_it() {
    let (mut app, root) = app_in("modal-keys");
    app.save(Some(root.join("maps/arena.kscene")));
    app.begin_prompt(PromptKind::SaveAs);

    // Ctrl-S with the dialog open must not save under the old name --
    // that is the name the dialog is asking you to replace.
    app.status = "nothing has happened yet".into();
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input.events.push(egui::Event::Key {
        key: Key::S,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    });
    let _ = kerosene_toolui::run_undrawn(&ctx, input, |ui| app.ui(ui));

    assert!(app.prompt.is_some(), "the dialog is still asking");
    assert_eq!(
        app.status, "nothing has happened yet",
        "the shortcut behind the modal fired"
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ---- the mesh panel -------------------------------------------------

/// The editor with one world mesh selected.
fn app_with_a_mesh(name: &str) -> (ChiselApp, PathBuf) {
    let (mut app, root) = app_in(name);
    app.document.map.world.meshes.clear();
    let id = app.document.create_block(Vec3::ZERO, Vec3::splat(128.0));
    app.document.selection.clear();
    app.document.selection.meshes.insert(id);
    (app, root)
}

#[test]
fn a_world_mesh_draws_its_panel() {
    let (mut app, root) = app_with_a_mesh("panel-world");
    let output = draw_a_frame(&mut app);
    assert!(!output.shapes.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn giving_a_mesh_a_type_draws_its_settings_in_the_same_panel() {
    // No mode change, no second page: the type is a setting on the mesh
    // and everything else follows from it.
    let (mut app, root) = app_with_a_mesh("panel-typed");
    assert!(app.document.set_mesh_class(Some("trigger_multiple")));
    draw_a_frame(&mut app);

    // The buffer the panel edits is pointed at the entity that now owns
    // the meshes, without anyone having selected it by hand.
    let (id, class) = app.document.selected_mesh_class().unwrap();
    assert_eq!(class, "trigger_multiple");
    assert_eq!(
        app.document.selection.entities.iter().copied().next(),
        Some(id)
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn every_mesh_class_draws_without_falling_over() {
    // Including the ones with no settings at all, which is the case that
    // used to look identical to a door.
    let (mut app, root) = app_with_a_mesh("panel-all");
    for class in app.mesh_classes() {
        app.document.set_mesh_class(Some(&class));
        let output = draw_a_frame(&mut app);
        assert!(!output.shapes.is_empty(), "{class}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn putting_a_mesh_back_in_the_world_draws_too() {
    let (mut app, root) = app_with_a_mesh("panel-untied");
    app.document.set_mesh_class(Some("door"));
    draw_a_frame(&mut app);
    assert!(app.document.set_mesh_class(None));
    draw_a_frame(&mut app);

    assert!(app.document.selected_mesh_class().is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_entity_that_chooses_draws_both_sides_of_the_choice() {
    let (mut app, root) = app_in("panel-branch");
    let id = app.document.create_entity("logic_branch", Vec3::ZERO);
    if let Some(e) = app.document.find_entity_mut(id) {
        e.connections
            .push(kerosene_map::Connection::new("OnTrue", "gate", "Lock"));
    }
    app.document.selection.clear();
    app.document.selection.entities.insert(id);

    let output = draw_a_frame(&mut app);
    assert!(!output.shapes.is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_game_offers_an_alternative_to_wire_at_all() {
    // Everything else in the game fires a list. Without a class that
    // chooses, a map can say "when X, do Y" and has no way to say
    // "otherwise do Z" -- and no editor can offer what does not exist.
    let app = app_with_shipped_content();
    let spec = app.schema.get("logic_branch").expect("the game defines it");
    let outputs: Vec<&str> = spec.outputs.iter().map(|o| o.name.as_str()).collect();
    assert!(
        outputs.contains(&"OnTrue") && outputs.contains(&"OnFalse"),
        "{outputs:?}"
    );
    assert_eq!(crate::wiring::opposite_of("OnTrue"), Some("OnFalse"));
}

// ---- the frame's furniture ------------------------------------------

#[test]
fn every_tool_draws_its_strip_options_and_docks() {
    let (mut app, root) = app_in("frame-tools");
    for kind in ToolKind::all() {
        app.tool.set_kind(kind);
        for tab in [OutlinerTab::Outliner, OutlinerTab::VisGroups] {
            for assets in [AssetsTab::Materials, AssetsTab::Models] {
                app.outliner_tab = tab;
                app.show_assets = true;
                app.assets_tab = assets;
                let output = draw_a_frame(&mut app);
                assert!(!output.shapes.is_empty(), "{kind:?} on {tab:?}, {assets:?}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_shortcut_sheet_agrees_with_the_tools() {
    let (_, tools) = dialogs::SHORTCUTS[0];
    for kind in ToolKind::all() {
        assert!(
            tools
                .iter()
                .any(|(key, what)| *key == kind.shortcut() && what.starts_with(kind.label())),
            "{kind:?} is {} on the sheet",
            kind.shortcut()
        );
    }
}

/// A button wired to a door, and a door; `door_name` is what the door
/// is actually called.
fn wired(app: &mut ChiselApp, door_name: &str) -> (u32, u32) {
    let button = app.document.create_entity("button", Vec3::ZERO);
    app.document
        .find_entity_mut(button)
        .unwrap()
        .connect(kerosene_map::Connection::new("OnPressed", "door", "Open"));
    let door = app.document.create_entity("door", Vec3::X * 64.0);
    app.document
        .find_entity_mut(door)
        .unwrap()
        .set("targetname", door_name);
    (button, door)
}

#[test]
fn a_wire_to_a_name_nobody_has_is_broken_until_somebody_has_it() {
    let (mut app, root) = app_in("io-status");
    let (button, _) = wired(&mut app, "gate");
    let connections = app
        .document
        .find_entity(button)
        .unwrap()
        .connections
        .clone();
    let io = app.io_data(button, &connections);
    assert!(io.statuses[0].is_broken(), "{:?}", io.statuses);
    assert!(io.targets.iter().any(|t| t == "gate"));
    assert!(
        io.targets.iter().any(|t| t == "!activator"),
        "specials are offered"
    );

    let (mut app, _) = app_in("io-status-ok");
    let (button, _) = wired(&mut app, "Door");
    let connections = app
        .document
        .find_entity(button)
        .unwrap()
        .connections
        .clone();
    let io = app.io_data(button, &connections);
    assert_eq!(
        io.statuses[0],
        crate::wiring::Status::Ok,
        "names ignore case"
    );
    assert!(
        io.inputs_for[0].iter().any(|i| i.name == "Open"),
        "the door's inputs are offered"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_entitys_outputs_and_inputs_tabs_draw() {
    let (mut app, root) = app_in("io-tabs");
    let (button, door) = wired(&mut app, "door");
    for (id, tab) in [
        (button, EntityTab::Outputs),
        (door, EntityTab::Inputs),
        (door, EntityTab::Properties),
    ] {
        app.document.selection.clear();
        app.document.selection.entities.insert(id);
        app.entity_tab = tab;
        assert!(!draw_a_frame(&mut app).shapes.is_empty(), "{tab:?}");
        assert_eq!(app.entity_tab, tab, "the tab stays where it was put");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_selected_entitys_wiring_is_drawn_both_ways() {
    let (mut app, root) = app_in("io-lines");
    let (button, door) = wired(&mut app, "door");
    let lines = |app: &ChiselApp| {
        app.entity_helpers()
            .into_iter()
            .filter(|h| matches!(h, crate::helpers::Helper::Lines { xray: true, .. }))
            .count()
    };
    app.document.selection.clear();
    assert_eq!(lines(&app), 0, "nothing selected, no wires");
    app.document.selection.entities.insert(button);
    assert_eq!(lines(&app), 1, "the button's output");
    app.document.selection.clear();
    app.document.selection.entities.insert(door);
    assert_eq!(lines(&app), 1, "the door's input");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn every_pane_layout_draws() {
    let (mut app, root) = app_in("frame-layouts");
    for layout in PaneLayout::all() {
        app.set_pane_layout(layout);
        assert_eq!(app.pane_layout(), layout);
        assert!(!draw_a_frame(&mut app).shapes.is_empty(), "{layout:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_model_picked_in_the_asset_dock_arms_the_entity_tool() {
    let (mut app, root) = app_in("frame-model-pick");
    app.tool.entity_class = "light".into();
    app.apply_browsed(
        &Browsing::Model {
            row: None,
            current: String::new(),
        },
        "props/crate",
    );
    assert_eq!(app.tool.kind, ToolKind::Entity);
    assert_eq!(app.tool.entity_class, "prop_static", "a light has no model");
    assert_eq!(app.placement_model().as_deref(), Some("props/crate"));

    // And what it places carries the model, as one undo step.
    let keys = app.tool.entity_keys.clone();
    let depth = app.document.undo_depth();
    let id = app
        .document
        .create_entity_with("prop_static", Vec3::ZERO, &keys);
    assert_eq!(app.document.undo_depth(), depth + 1);
    assert_eq!(
        app.document.find_entity(id).unwrap().get("model"),
        Some("props/crate")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_pane_can_be_maximised_and_put_back() {
    let (mut app, root) = app_in("frame-maximise");
    app.active = 2;
    app.toggle_maximised();
    assert_eq!(app.maximised, Some(2));
    let output = draw_a_frame(&mut app);
    assert!(!output.shapes.is_empty());
    app.toggle_maximised();
    assert_eq!(app.maximised, None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_materials_tab_applies_to_the_selection() {
    let (mut app, root) = app_with_a_mesh("materials-tab");
    let material = app.materials[1].clone();
    app.apply_browsed(&Browsing::Material, &material);
    assert_eq!(app.document.current_material, material);
    let faces = app.document.map.world.meshes[0].faces.iter();
    assert!(
        faces.clone().all(|s| s.material == material),
        "applied to every face"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn starting_a_compile_closes_the_settings_and_feeds_the_output_panel() {
    let (mut app, root) = app_in("compile-output");
    app.save(Some(root.join("maps/arena.kscene")));
    app.show_compile = true;
    app.compile_now(Quality::Fast);
    assert!(
        !app.show_compile,
        "the dialog is done once the compile starts"
    );
    assert!(app.compiling() || app.compile_failed().is_some());
    // Whatever the compilers made of it, the log is readable as lines.
    for _ in 0..50 {
        if let Some(job) = &mut app.compile {
            job.poll();
            if job.finished {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = app.output_lines();
    app.compile = None;
    let _ = std::fs::remove_dir_all(&root);
}

// ---- clipboard and autosave ------------------------------------------

#[test]
fn copy_then_paste_adds_a_copy_a_step_over_and_a_cut_pastes_in_place() {
    let (mut app, root) = app_with_a_mesh("clipboard");
    app.copy(&egui::Context::default());
    app.paste();
    assert_eq!(app.document.map.world.meshes.len(), 2);
    let step = app.document.grid.size;
    let moved = app.document.map.world.meshes[1].bounds().min;
    assert_eq!(moved, Vec3::new(step, step, 0.0));

    app.cut(&egui::Context::default());
    assert_eq!(app.document.map.world.meshes.len(), 1);
    app.paste();
    assert_eq!(app.document.map.world.meshes.len(), 2);
    assert_eq!(
        app.document.map.world.meshes[1].bounds().min,
        moved,
        "a cut goes back where it came from"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ctrl_c_puts_something_on_the_clipboard_and_ctrl_v_pastes_it() {
    // egui keeps a ctrl-V to itself when the clipboard has no text in it,
    // so a copy that leaves it empty can never be pasted.
    let (mut app, root) = app_with_a_mesh("clipboard-keys");
    let output = press(&mut app, egui::Event::Copy);
    let text = output
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
    let text = text.expect("a copy reaches the clipboard");
    assert!(!text.is_empty());
    press(&mut app, egui::Event::Paste(text));
    assert_eq!(app.document.map.world.meshes.len(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

/// One frame of the editor's shortcuts, with one event in it.
fn press(app: &mut ChiselApp, event: egui::Event) -> egui::FullOutput {
    let input = egui::RawInput {
        events: vec![event],
        ..Default::default()
    };
    let ctx = egui::Context::default();
    kerosene_toolui::run_undrawn(&ctx, input, |ui| app.shortcuts(ui.ctx()))
}

fn chord(modifiers: egui::Modifiers, key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn ctrl_shift_z_redoes_rather_than_undoing_again() {
    let (mut app, root) = app_with_a_mesh("redo");
    let ctrl = egui::Modifiers::COMMAND | egui::Modifiers::CTRL;
    app.document
        .create_block(Vec3::new(256.0, 0.0, 0.0), Vec3::new(320.0, 64.0, 64.0));
    assert_eq!(app.document.map.world.meshes.len(), 2);

    press(&mut app, chord(ctrl, egui::Key::Z));
    assert_eq!(app.document.map.world.meshes.len(), 1, "undone");
    press(&mut app, chord(ctrl | egui::Modifiers::SHIFT, egui::Key::Z));
    assert_eq!(app.document.map.world.meshes.len(), 2, "and redone");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn alt_enter_opens_the_properties() {
    let (mut app, root) = app_with_a_mesh("alt-enter");
    press(&mut app, chord(egui::Modifiers::ALT, egui::Key::Enter));
    assert!(app.property_window.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn no_chord_is_answered_by_a_shorter_one_read_before_it() {
    let chords = &*super::shortcuts::CHORDS;
    for (i, (modifiers, key, action)) in chords.iter().enumerate() {
        for (earlier, same_key, other) in &chords[..i] {
            assert!(
                same_key != key || !modifiers.matches_logically(*earlier),
                "{other:?} answers for {action:?}"
            );
        }
    }
}

#[test]
fn a_text_field_keeps_every_key_but_save() {
    let (mut app, root) = app_with_a_mesh("typing");
    let ctrl = egui::Modifiers::COMMAND | egui::Modifiers::CTRL;
    let ctx = egui::Context::default();
    let mut text = String::from("abc");
    let mut frame = |app: &mut ChiselApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        kerosene_toolui::run_undrawn(&ctx, input, |ui| {
            app.shortcuts(ui.ctx());
            ui.add(egui::TextEdit::singleline(&mut text))
                .request_focus();
        });
        text.clone()
    };
    frame(&mut app, vec![]);
    let select_all = chord(ctrl, egui::Key::A);
    let typed = frame(&mut app, vec![select_all, egui::Event::Text("x".into())]);
    assert_eq!(
        typed, "x",
        "ctrl-A selected the field's text, and x replaced it"
    );
    assert_eq!(app.document.map.world.meshes.len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_edited_map_is_autosaved_once_and_a_save_clears_it() {
    let (mut app, root) = app_in("autosave");
    assert!(!app.write_autosave(), "an untouched map is not written");

    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    assert!(app.write_autosave());
    let copy = root.join("maps/untitled.kscene~");
    assert!(copy.exists());
    assert!(!app.write_autosave(), "nothing changed since");

    app.save(Some(root.join("maps/a.kscene")));
    let beside = root.join("maps/a.kscene~");
    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    assert!(app.write_autosave());
    assert!(beside.exists());
    app.save(None);
    assert!(!beside.exists(), "saving is what the copy was guarding");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_newer_autosave_is_offered_and_recovering_it_marks_the_map_modified() {
    let (mut app, root) = app_in("recovery");
    let map = root.join("maps/a.kscene");
    app.save(Some(map.clone()));
    let saved_solids = app.document.map.world.meshes.len();

    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    assert!(app.write_autosave());
    // The mtime granularity of some filesystems is coarse.
    std::thread::sleep(std::time::Duration::from_millis(50));
    crate::autosave::write(&app.document.map, &root.join("maps/a.kscene~")).unwrap();

    app.open(map);
    assert!(app.recovery.is_some(), "a newer autosave is offered");
    assert_eq!(app.document.map.world.meshes.len(), saved_solids);

    let path = app.recovery.take().unwrap();
    app.recover(&path);
    assert_eq!(app.document.map.world.meshes.len(), saved_solids + 1);
    assert!(app.document.is_modified());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_bookmark_brings_a_pane_back_to_where_it_was_taken() {
    let (mut app, root) = app_in("bookmarks");
    app.active = 0;
    app.viewports[0].eye = Vec3::new(100.0, 200.0, 300.0);
    app.set_bookmark(2);
    app.viewports[0].eye = Vec3::ZERO;
    app.viewports[0].size = (640.0, 480.0);

    app.go_to_bookmark(2);
    assert_eq!(app.viewports[0].eye, Vec3::new(100.0, 200.0, 300.0));
    assert_eq!(
        app.viewports[0].size,
        (640.0, 480.0),
        "the pane keeps its size"
    );

    app.go_to_bookmark(5);
    assert!(app.status.contains("empty"), "{}", app.status);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn go_to_selects_and_frames() {
    let (mut app, root) = app_with_a_mesh("goto");
    let id = app.document.map.world.meshes[0].id;
    app.document.selection.clear();
    assert!(app.go_to(&id.to_string()));
    assert!(app.document.selection.meshes.contains(&id));
    assert!(!app.go_to("zzz"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_autosave_timer_starts_on_the_first_frame_whatever_the_clock_says() {
    let (mut app, root) = app_in("autosave-clock");
    app.document.create_block(Vec3::ZERO, Vec3::splat(64.0));
    let ctx = egui::Context::default();
    // A host whose clock is the time of day, not the time since start.
    let at = |t: f64| egui::RawInput {
        time: Some(t),
        ..Default::default()
    };
    let _ = kerosene_toolui::run_undrawn(&ctx, at(1.7e9), |ui| app.tick_autosave(ui.ctx()));
    assert!(!root.join("maps/untitled.kscene~").exists());
    let _ = kerosene_toolui::run_undrawn(&ctx, at(1.7e9 + 61.0), |ui| app.tick_autosave(ui.ctx()));
    assert!(root.join("maps/untitled.kscene~").exists());
    let _ = std::fs::remove_dir_all(&root);
}
