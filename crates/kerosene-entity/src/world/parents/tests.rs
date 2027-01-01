// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use crate::{ClassDef, ClassRegistry, EntityId, EntityWorld};
use kerosene_math::{Angles, Pose, Vec3};
use std::sync::Arc;

/// A world with a lift at 0 0 0, a lamp on it, and a moth about the lamp.
fn lift() -> (EntityWorld, [EntityId; 3]) {
    let mut w = EntityWorld::new(Arc::new(ClassRegistry::new()));
    let ids = [("lift", 0.0), ("lamp", 64.0), ("moth", 70.0)].map(|(class, x)| {
        let id = w.spawn(class);
        w.get_mut(id).unwrap().origin = Vec3::new(x, 0.0, 0.0);
        id
    });
    let [lift, lamp, moth] = ids;
    // The moth first: what is moved first has to be worked out.
    assert!(w.set_parent(moth, Some(lamp)));
    assert!(w.set_parent(lamp, Some(lift)));
    (w, ids)
}

fn at(w: &EntityWorld, id: EntityId) -> Vec3 {
    w.get(id).unwrap().origin
}

fn close(a: Vec3, b: Vec3) -> bool {
    a.distance(b) < 1e-3
}

#[test]
fn what_hangs_from_a_thing_moves_and_turns_with_it() {
    let (mut w, [lift, lamp, moth]) = lift();
    let e = w.get_mut(lift).unwrap();
    e.origin = Vec3::new(0.0, 0.0, 100.0);
    e.angles = Angles::new(0.0, 90.0, 0.0);
    w.run(0.1);
    assert!(close(at(&w, lamp), Vec3::new(0.0, 64.0, 100.0)));
    assert!(close(at(&w, moth), Vec3::new(0.0, 70.0, 100.0)));
    assert!((w.get(moth).unwrap().angles.yaw - 90.0).abs() < 1e-3);
    // And as far from it as ever, seen from there.
    assert_eq!(w.local_pose(lamp), Pose::at(Vec3::new(64.0, 0.0, 0.0)));
}

#[test]
fn a_child_can_move_itself_while_its_parent_moves() {
    let (mut w, [lift, lamp, moth]) = lift();
    for _ in 0..4 {
        w.get_mut(lift).unwrap().origin.z += 10.0;
        w.get_mut(moth).unwrap().origin.y += 1.0;
        w.run(0.1);
    }
    assert_eq!(at(&w, lamp), Vec3::new(64.0, 0.0, 40.0));
    assert_eq!(at(&w, moth), Vec3::new(70.0, 4.0, 40.0));

    // Or be put somewhere, as its parent sees it.
    w.set_local_pose(moth, Pose::at(Vec3::Z));
    assert_eq!(at(&w, moth), Vec3::new(64.0, 0.0, 41.0));
    w.run(0.1);
    assert_eq!(at(&w, moth), Vec3::new(64.0, 0.0, 41.0));
}

#[test]
fn letting_go_leaves_it_where_it_is() {
    let (mut w, [lift, lamp, moth]) = lift();
    w.set_parent(lamp, None);
    w.get_mut(lift).unwrap().origin.z = 50.0;
    w.run(0.1);
    assert_eq!(at(&w, lamp), Vec3::new(64.0, 0.0, 0.0));
    assert_eq!(w.get(moth).unwrap().parent(), Some(lamp));
}

#[test]
fn nothing_can_hang_from_itself() {
    let (mut w, [lift, lamp, moth]) = lift();
    assert!(!w.set_parent(lift, Some(moth)));
    assert!(!w.set_parent(lamp, Some(lamp)));
    assert_eq!(w.get(lift).unwrap().parent(), None);
}

#[test]
fn removing_a_thing_removes_what_hangs_from_it() {
    let (mut w, [lift, lamp, _]) = lift();
    let other = w.spawn("lift");
    w.remove(lamp);
    w.run(0.1);
    assert_eq!(w.ids(), [lift, other]);
}

#[test]
fn a_new_parent_can_take_over_from_an_old_one() {
    let (mut w, [lift, lamp, moth]) = lift();
    let next = w.spawn("lift");
    w.get_mut(next).unwrap().origin = Vec3::new(0.0, 500.0, 0.0);
    w.hand_over(lift, next);
    w.remove(lift);
    w.run(0.1);
    assert_eq!(at(&w, lamp), Vec3::new(64.0, 500.0, 0.0));
    assert_eq!(at(&w, moth), Vec3::new(70.0, 500.0, 0.0));
}

#[test]
fn a_snapshot_keeps_who_hangs_from_what() {
    let (mut w, [lift, lamp, moth]) = lift();
    w.get_mut(lift).unwrap().angles.yaw = 30.0;
    w.run(0.1);
    let text = serde_json::to_string(&w.snapshot()).unwrap();
    let mut back = EntityWorld::new(w.registry.clone());
    back.restore(&serde_json::from_str(&text).unwrap()).unwrap();
    for w in [&mut w, &mut back] {
        w.get_mut(lift).unwrap().origin.x = 5.0;
        w.run(0.1);
    }
    for id in [lift, lamp, moth] {
        assert_eq!(w.get(id).unwrap().pose(), back.get(id).unwrap().pose());
    }
}

#[test]
fn an_output_can_be_sent_to_the_parent() {
    let mut r = ClassRegistry::new();
    r.register(ClassDef::new("lift").input("Press", |w, id, _| {
        w.get_mut(id).unwrap().origin.z = 1.0;
        true
    }));
    let mut w = EntityWorld::new(Arc::new(r));
    let (lift, button) = (w.spawn("lift"), w.spawn("button"));
    w.set_parent(button, Some(lift));
    let wire = crate::Connection::new("OnPressed", "!parent", "Press");
    w.get_mut(button).unwrap().connections.push(wire);
    w.fire_output(button, "OnPressed", None, None);
    w.run(0.1);
    assert_eq!(at(&w, lift), Vec3::Z);
}
