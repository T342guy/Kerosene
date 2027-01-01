// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Copies of a scene, side by side, and what outlasts one.

use super::load::{Placing, scoped_name};
use super::*;
use crate::registry::ClassDef;
use kerosene_kv::KeyValues;

/// A gate: a switch that opens a door and tells the score, and a crate by it.
const GATE: &str = r#"
entity { "classname" "worldspawn" }
entity
{
    "classname" "switch" "targetname" "switch" "origin" "0 8 0"
    "target" "door" "message" "door" "namekeys" "target"
    connections { "OnUse" "door,Open,,0,-1" "OnUse" "score,Add,1,0,-1" }
}
entity { "classname" "door" "targetname" "Door" "origin" "32 0 0" "model" "*1" }
entity { "classname" "lamp" "parent" "door" "origin" "32 0 40" }
entity { "classname" "crate" "origin" "0 0 16" }
entity { "classname" "sign" "targetname" "@sign" }
"#;

fn world() -> EntityWorld {
    let mut r = ClassRegistry::new();
    r.register(ClassDef::new("crate").model(crate::ModelRole::Physics));
    r.register(ClassDef::new("door").input("Open", |w, id, _| {
        w.get_mut(id).unwrap().origin.z += 50.0;
        true
    }));
    EntityWorld::new(Arc::new(r))
}

/// Put a gate in the world, called `name`, as scene `scene`.
fn gate(
    w: &mut EntityWorld,
    name: &str,
    scene: u32,
    pose: Pose,
    keys: &[(&str, &str)],
) -> EntityId {
    let root = w.spawn("instance");
    w.set_targetname(root, name);
    let e = w.get_mut(root).unwrap();
    (e.origin, e.angles, e.scene) = (pose.origin, pose.angles, SceneId(scene));
    let overrides: Vec<(String, String)> = keys
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    w.load(
        &KeyValues::parse(GATE).unwrap(),
        &Placing {
            scene: SceneId(scene),
            root: Some(root),
            prefix: name,
            overrides: &overrides,
            ..Default::default()
        },
    );
    root
}

fn named<'a>(w: &'a EntityWorld, name: &str) -> &'a Entity {
    let all = w.find_by_name(name);
    assert_eq!(all.len(), 1, "{name}");
    w.get(all[0]).unwrap()
}

#[test]
fn names_are_scoped_unless_they_say_not() {
    assert_eq!(scoped_name("", "door"), "door");
    assert_eq!(scoped_name("gate", "door"), "gate-door");
    assert_eq!(scoped_name("gate", "@score"), "@score");
    assert_eq!(scoped_name("gate", "!self"), "!self");
}

#[test]
fn two_copies_of_a_scene_have_names_and_wiring_of_their_own() {
    let mut w = world();
    gate(&mut w, "a", 1, Pose::IDENTITY, &[]);
    let away = Pose::new(Vec3::new(1000.0, 0.0, 0.0), Angles::new(0.0, 90.0, 0.0));
    gate(&mut w, "b", 2, away, &[("DOOR.speed", "250")]);

    // Each has what the scene has, less the settings of the whole level.
    assert_eq!(w.len(), 2 * 6);
    assert!(w.find_by_class("worldspawn").is_empty());
    assert!(w.find_by_name("door").is_empty());
    assert_eq!(w.find_by_name("@sign").len(), 2, "shared on purpose");

    // A key that holds a name follows it; one that holds the same word does not.
    let switch = named(&w, "b-switch");
    assert_eq!(switch.fields.text("target").unwrap(), "b-door");
    assert_eq!(switch.fields.text("message").unwrap(), "door");
    assert!(!switch.fields.contains("namekeys"));
    // So do wires, but for those that lead out.
    let targets: Vec<&str> = switch.connections.iter().map(|c| &*c.target).collect();
    assert_eq!(targets, ["b-door", "score"]);
    // And only the copy that was given a key of its own has it.
    let speed = |name| w.keyvalue(named(&w, name).id, "speed");
    assert_eq!(speed("a-door"), None);
    assert_eq!(speed("b-door"), Some(Value::Int(250)));

    let id = switch.id;
    assert!(switch.origin.distance(Vec3::new(992.0, 0.0, 0.0)) < 1e-3);
    w.fire_output(id, "OnUse", None, None);
    w.run(0.1);
    assert_eq!(named(&w, "a-door").origin.z, 0.0);
    assert_eq!(named(&w, "b-door").origin.z, 50.0);
    let lamp = w
        .ids()
        .into_iter()
        .filter(|&id| w.get(id).unwrap().classname == "lamp");
    let heights: Vec<f32> = lamp.map(|id| w.get(id).unwrap().origin.z).collect();
    assert_eq!(heights, [40.0, 90.0], "it goes up with its own door");
}

#[test]
fn a_scene_hangs_from_its_root_but_for_what_falls_over() {
    let mut w = world();
    let root = gate(&mut w, "a", 1, Pose::at(Vec3::X * 100.0), &[]);
    w.get_mut(root).unwrap().origin.y = 64.0;
    w.run(0.1);
    assert_eq!(named(&w, "a-door").origin, Vec3::new(132.0, 64.0, 0.0));
    let crate_ = w.first_of_class("crate").unwrap();
    assert_eq!(w.get(crate_).unwrap().origin, Vec3::new(100.0, 0.0, 16.0));

    // But it all goes together.
    w.remove_scene(SceneId(1));
    assert!(w.is_empty());
}

#[test]
fn what_is_kept_outlasts_the_scene_and_the_rest_cannot_be_found() {
    let mut w = world();
    gate(&mut w, "a", 1, Pose::IDENTITY, &[]);
    gate(&mut w, "b", 2, Pose::IDENTITY, &[]);
    let hat = w.spawn("hat");
    w.set_targetname(hat, "hat");
    let feather = w.spawn("feather");
    w.set_parent(feather, Some(hat));
    let player = w.spawn("player");
    w.player = Some(player);
    w.set_parent(hat, Some(player));
    w.get_mut(hat).unwrap().persistent = true;

    w.run(10.0);
    w.set_think_delay(hat, 3.0);
    w.queue_input(Target::Myself, "Shine", "", 2.0, None, Some(hat));
    let door = named(&w, "a-door").id;
    w.queue_input(Target::Myself, "Open", "", 2.0, None, Some(door));
    let gone: Vec<EntityId> = w.ids();

    w.retain(|e| e.persistent || e.scene == SceneId(2));
    assert_eq!(w.time, 0.0);
    assert!(w.find_by_name("a-door").is_empty());
    assert_eq!(w.len(), 6 + 2);
    assert_eq!(
        named(&w, "hat").parent(),
        None,
        "what it hung from has gone"
    );
    assert_eq!(w.get(feather).unwrap().parent(), Some(hat));
    assert_eq!(
        w.get(hat).unwrap().next_think,
        Some(3.0),
        "as long as before"
    );
    assert_eq!(w.pending_event_count(), 1);

    // Whatever comes next, an old handle does not mistake it for the old.
    for _ in 0..20 {
        w.spawn("thing");
    }
    for id in gone {
        let e = w.get(id);
        assert!(e.is_none_or(|e| e.classname != "thing"), "{id:?}");
    }
}

#[test]
fn a_world_emptied_is_filled_again_from_the_bottom() {
    let mut w = world();
    let order = |w: &mut EntityWorld| {
        let ids: Vec<u32> = (0..5).map(|_| w.spawn("thing").index).collect();
        ids
    };
    assert_eq!(order(&mut w), [0, 1, 2, 3, 4]);
    let second = w.ids()[1];
    w.remove(second);
    w.run(0.1);
    w.retain(|_| false);
    assert_eq!(order(&mut w), [0, 1, 2, 3, 4]);
}
