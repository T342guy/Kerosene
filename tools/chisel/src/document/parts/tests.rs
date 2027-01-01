// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;
use kerosene_map::Push;

/// A cube, and a picked face of it: the one that looks up.
fn top_of_a_cube() -> (Document, u32) {
    let mut doc = Document::new();
    let id = doc.create_block(Vec3::ZERO, Vec3::splat(64.0));
    pick_top(&mut doc, id);
    (doc, id)
}

fn pick_top(doc: &mut Document, id: u32) {
    let mesh = doc.find_mesh(id).unwrap();
    let top = (0..mesh.faces.len()).find(|&f| mesh.face_normal(f).z > 0.99);
    let face = mesh.faces[top.unwrap()].id;
    doc.selection.add_part(Part::Face(id, face));
}

#[test]
fn an_edit_is_one_undo_step_and_leaves_its_result_picked() {
    let (mut doc, id) = top_of_a_cube();
    let depth = doc.undo_depth();
    let done = doc.edit_parts("extrude", |m, p| m.extrude(&p.faces, Push::Out(32.0)));
    assert_eq!(done, Ok(()));
    assert_eq!(doc.undo_depth(), depth + 1);
    assert!(doc.problems().is_empty(), "{:?}", doc.problems());

    let (mesh, picked) = doc.picked().pop().expect("something is picked");
    assert_eq!(mesh.id, id, "it is the same mesh");
    assert_eq!(picked.faces.len(), 1);
    assert_eq!(mesh.face_centre(picked.faces[0]).z, 96.0);

    doc.undo();
    assert_eq!(doc.find_mesh(id).unwrap().faces.len(), 6);
    assert_eq!(doc.selection.faces.len(), 1, "as it was picked before");
}

#[test]
fn if_one_mesh_refuses_none_of_them_change() {
    let (mut doc, small) = top_of_a_cube();
    let big = doc.create_block(Vec3::splat(128.0), Vec3::splat(512.0));
    pick_top(&mut doc, small);
    pick_top(&mut doc, big);
    assert_eq!(doc.picked().len(), 2);
    let depth = doc.undo_depth();

    // Deep enough to go through the small one and not the big one.
    assert_eq!(
        doc.move_parts(Vec3::new(0.0, 0.0, -128.0)),
        Err(EditError::Flat)
    );
    assert_eq!(doc.undo_depth(), depth, "nothing to undo");
    assert_eq!(doc.find_mesh(big).unwrap().bounds().max.z, 512.0);

    assert_eq!(doc.move_parts(Vec3::new(0.0, 0.0, 32.0)), Ok(()));
    assert_eq!(doc.undo_depth(), depth + 1, "and one step for the two");
    assert_eq!(doc.find_mesh(small).unwrap().bounds().max.z, 96.0);
    assert_eq!(doc.find_mesh(big).unwrap().bounds().max.z, 544.0);
}

#[test]
fn nothing_picked_is_nothing_to_edit() {
    let mut doc = Document::new();
    doc.create_block(Vec3::ZERO, Vec3::splat(64.0));
    assert_eq!(doc.move_parts(Vec3::X), Err(EditError::Nothing));
}

#[test]
fn changing_mode_keeps_hold_of_the_same_place() {
    let (mut doc, _) = top_of_a_cube();
    let face = doc.selection.faces.clone();
    doc.convert_parts(SelectMode::Edge);
    assert!(doc.selection.faces.is_empty());
    assert_eq!(doc.selection.edges.len(), 4);
    doc.convert_parts(SelectMode::Vertex);
    assert_eq!(doc.selection.vertices.len(), 4);
    doc.convert_parts(SelectMode::Face);
    assert_eq!(doc.selection.faces, face, "and back again");
    doc.convert_parts(SelectMode::Object);
    assert!(!doc.selection.has_parts());
    assert_eq!(doc.selection.meshes.len(), 1, "the mesh is still selected");
}

#[test]
fn two_edges_across_a_cube_do_not_become_the_faces_between() {
    let (mut doc, id) = top_of_a_cube();
    doc.convert_parts(SelectMode::Edge);
    let one = *doc.selection.edges.iter().next().unwrap();
    doc.selection.clear_parts();
    doc.selection.add_part(Part::Edge(id, one.1));
    doc.convert_parts(SelectMode::Face);
    assert!(!doc.selection.has_parts(), "no face is all picked");
}

#[test]
fn corners_dropped_on_others_become_one_with_them() {
    let (mut doc, id) = top_of_a_cube();
    doc.selection.clear_parts();
    let mesh = doc.find_mesh(id).unwrap();
    let at = |p: Vec3| mesh.vertices.iter().position(|v| *v == p).unwrap() as u32;
    let (a, b) = (at(Vec3::new(64.0, 0.0, 64.0)), at(Vec3::splat(64.0)));
    doc.selection.add_part(Part::Vertex(id, a));
    doc.selection.add_part(Part::Vertex(id, b));
    // A wedge: the top edge folded down onto the bottom one.
    assert_eq!(doc.move_parts(Vec3::new(0.0, 0.0, -64.0)), Ok(()));
    let mesh = doc.find_mesh(id).unwrap();
    assert_eq!(mesh.vertices.len(), 6);
    assert_eq!(mesh.faces.len(), 5);
    assert!(mesh.is_closed());
    let (mesh, picked) = doc.picked().pop().unwrap();
    assert_eq!(picked.vertices.len(), 2);
    for v in picked.vertices {
        let p = mesh.vertices[v as usize];
        assert_eq!((p.x, p.z), (64.0, 0.0), "what they became is picked");
    }
}

#[test]
fn deleting_every_face_deletes_the_mesh() {
    let (mut doc, id) = top_of_a_cube();
    let faces = doc.find_mesh(id).unwrap().faces.clone();
    for face in faces {
        doc.selection.add_part(Part::Face(id, face.id));
    }
    assert_eq!(doc.delete_parts(), Ok(()));
    assert!(doc.map.world.meshes.is_empty());
    assert!(doc.selection.is_empty());
    doc.undo();
    assert_eq!(doc.map.world.meshes.len(), 1);
}

#[test]
fn a_face_turns_about_a_point() {
    let (mut doc, id) = top_of_a_cube();
    let pivot = doc.parts_centre().unwrap();
    assert_eq!(pivot, Vec3::new(32.0, 32.0, 64.0));
    let turn = Quat::from_rotation_z(45f32.to_radians());
    assert_eq!(doc.rotate_parts(pivot, turn), Ok(()));
    let mesh = doc.find_mesh(id).unwrap();
    assert_eq!(mesh.vertices.iter().filter(|v| v.z == 0.0).count(), 4);
    assert!(mesh.is_closed(), "twisted, and still whole");
    assert!(mesh.bounds().max.x > 76.0);
}
