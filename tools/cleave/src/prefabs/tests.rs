// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
use super::*;
use crate::{Options, compile};
use kerosene_kv::KeyValues;
use kerosene_map::Mesh;
use kerosene_world::contents::SOLID;

/// A frame, a door in it with a lamp on that, a lever that opens the door and
/// keeps the score, and a crate. Nothing of it is square about the middle.
fn gate() -> Map {
    let mut map = Map::parse(
        r#"
world { "classname" "worldspawn" "prefab" "1" "skyname" "not/this" }
entity { "classname" "door" "targetname" "Door" "speed" "100" "movedir" "1 0 0" }
entity { "classname" "light" "parent" "door" "origin" "32 0 200" }
entity { "classname" "light_spot" "origin" "0 0 200" "pitch" "-90" }
entity { "classname" "trigger_teleport" "targetname" "lever" "origin" "0 8 0"
         "target" "door" "message" "door"
         connections { "OnTrigger" "door,Open,,0,-1" "OnTrigger" "score,Add,1,0,-1"
                       "OnTrigger" "!parent,FireUser1,,0,-1" } }
entity { "classname" "prop_physics" "origin" "100 0 16" "model" "props/crate" }
"#,
    )
    .unwrap();
    map.add_world_mesh(block([0.0, 0.0, 0.0], [16.0, 32.0, 128.0]));
    map.entities[0]
        .meshes
        .push(block([16.0, 8.0, 0.0], [48.0, 16.0, 128.0]));
    map
}

fn block(min: [f32; 3], max: [f32; 3]) -> Mesh {
    Mesh::cube(Aabb::new(min.into(), max.into()), "dev/wall")
}

fn instance(map: &mut Map, scene: &str, keys: &[(&str, &str)]) {
    let e = map.add_entity(INSTANCE);
    e.set("scene", scene).set("origin", "0 0 0");
    for (k, v) in keys {
        e.set(k, *v);
    }
}

fn schema() -> Schema {
    crate::classes::load(Path::new("/nonexistent")).schema
}

fn baked(map: &Map) -> Expanded {
    let load = |name: &str| match name {
        "prefabs/gate" => Ok(gate()),
        "prefabs/yard" => {
            let mut yard = Map::new();
            let keys = [("targetname", "in"), ("origin", "0 100 0")];
            instance(&mut yard, "prefabs/gate", &keys);
            instance(&mut yard, "prefabs/gate", &[("mode", "live")]);
            Ok(yard)
        }
        "prefabs/mirror" => {
            let mut map = Map::new();
            instance(&mut map, "Prefabs/Mirror", &[]);
            Ok(map)
        }
        _ => Err("no such file".to_string()),
    };
    expand(map, &schema(), load).unwrap()
}

fn named<'a>(map: &'a Map, name: &'a str) -> &'a Entity {
    let all: Vec<_> = map.by_targetname(name).collect();
    assert_eq!(all.len(), 1, "{name}");
    all[0]
}

#[test]
fn two_copies_have_shapes_names_and_wires_of_their_own() {
    let mut map = Map::new();
    instance(&mut map, "prefabs/gate", &[("targetname", "a")]);
    let b = [
        ("targetname", "b"),
        ("origin", "1000 0 0"),
        ("angles", "0 90 0"),
        ("DOOR.speed", "250"),
    ];
    instance(&mut map, "prefabs/gate", &b);
    let out = baked(&map);
    assert_eq!(out.scenes, ["prefabs/gate"]);
    assert_eq!(out.map.world.get("skyname"), Some("dev/sky_kero"));

    // The frame twice, the second turned to run along y, its corner at 1000.
    let frames: Vec<Aabb> = out.map.world.meshes.iter().map(Mesh::bounds).collect();
    let turned = Aabb::new(Vec3::new(968.0, 0.0, 0.0), Vec3::new(1000.0, 16.0, 128.0));
    assert_eq!(
        frames,
        [Aabb::new(Vec3::ZERO, Vec3::new(16.0, 32.0, 128.0)), turned]
    );

    // A door keeps its shape, and says which way it has been turned.
    let door = named(&out.map, "b-Door");
    assert_eq!(door.origin(), Vec3::new(988.0, 32.0, 64.0));
    assert_eq!(door.angles().yaw, 90.0);
    let size = door.meshes[0].bounds().size();
    assert_eq!(size, Vec3::new(32.0, 8.0, 128.0));
    assert_eq!(door.get("speed"), Some("250"));
    assert_eq!(named(&out.map, "a-Door").get("speed"), Some("100"));
    assert_eq!(door.get("instance"), Some("b"));

    // Keys that hold names follow them; words that happen to match do not.
    let lever = named(&out.map, "b-lever");
    assert_eq!(lever.get("target"), Some("b-door"));
    assert_eq!(lever.get("message"), Some("door"));
    let wires: Vec<&str> = lever.connections.iter().map(|c| &*c.target).collect();
    assert_eq!(wires, ["b-door", "score", "!parent"]);
    let lamp = |parent: &str| {
        out.map
            .entities
            .iter()
            .any(|e| e.get("parent") == Some(parent))
    };
    assert!(lamp("a-door") && lamp("b-door"));

    // Everything has an id of its own, and can be traced back.
    assert!(Map::parse(&out.map.to_text()).is_ok());
    let (scene, _) = &out.from[&out.map.world.meshes[1].id];
    assert_eq!(scene, "prefabs/gate");
}

#[test]
fn a_prefab_can_hold_others() {
    let mut map = Map::new();
    instance(&mut map, "prefabs/yard", &[("origin", "0 0 50")]);
    let out = baked(&map);
    assert_eq!(out.scenes, ["prefabs/gate", "prefabs/yard"]);
    // It was given no name, and was given one.
    let inner = named(&out.map, "yard1-in");
    assert_eq!(inner.get("instance"), Some("yard1"));
    assert_eq!(inner.origin(), Vec3::new(0.0, 100.0, 50.0));
    assert_eq!(named(&out.map, "yard1-in-Door").origin().z, 114.0);
    let bounds = out.map.world.meshes[0].bounds();
    assert_eq!(bounds.min, Vec3::new(0.0, 100.0, 50.0));
    // One that is live waits for the game to make it.
    let live = out.map.by_classname(INSTANCE).filter(|e| !e.has("baked"));
    assert_eq!(live.count(), 1);
}

#[test]
fn what_cannot_be_placed_says_why() {
    let mut map = Map::new();
    instance(&mut map, "prefabs/nothing", &[]);
    let missing = expand(&map, &schema(), |_| Err("no such file".into()));
    assert_eq!(
        missing.unwrap_err().to_string(),
        "the instance of prefabs/nothing cannot be placed: no such file"
    );
    let mut map = Map::new();
    instance(&mut map, "prefabs/mirror", &[]);
    let mirror = expand(&map, &schema(), |_| Ok(map.clone()));
    assert_eq!(mirror.unwrap_err(), Error::Loop("prefabs/mirror".into()));
}

#[test]
fn a_light_tips_over_with_the_prefab_it_is_in() {
    let mut map = Map::new();
    instance(&mut map, "prefabs/gate", &[("angles", "0 0 90")]);
    let out = baked(&map);
    let spot = out.map.by_classname("light_spot").next().unwrap();
    assert!(!spot.has("pitch"));
    // It looked straight down. Rolled onto its side, it looks sideways.
    let to = spot.angles().forward();
    assert!(to.z.abs() < 1e-3 && to.y.abs() > 0.999, "{to}");
}

#[test]
fn a_baked_prefab_is_part_of_the_level_and_a_streamed_one_a_section() {
    let mut map = Map::new();
    map.add_world_mesh(block([-500.0, -500.0, -16.0], [500.0, 500.0, 0.0]));
    let turned = ("angles", "0 45 0");
    instance(&mut map, "prefabs/gate", &[("targetname", "a"), turned]);
    let far = [("origin", "300 0 0"), ("mode", "streamed")];
    instance(&mut map, "prefabs/gate", &far);
    let out = baked(&map);
    let options = Options {
        classes: schema(),
        ..Default::default()
    };
    let w = compile(&out.map, &options).unwrap().world;
    let names: Vec<&str> = w.sections.iter().map(|s| &*s.name).collect();
    assert_eq!(names, ["world", "gate1"]);
    assert_eq!(w.sections[1].bounds.min, Vec3::new(300.0, 0.0, 0.0));

    // The frame is solid where it was turned to, and convex still.
    let p = |x: f32, y: f32| {
        Pose::new(Vec3::ZERO, Angles::new(0.0, 45.0, 0.0)).to_world(Vec3::new(x, y, 60.0))
    };
    assert!(w.contents_at(p(8.0, 30.0)) & SOLID != 0);
    assert!(w.contents_at(p(8.0, 34.0)) & SOLID == 0);
    assert!(w.collision.triangles.is_empty());

    // The door is square to itself and turned as a whole, and knows it.
    let model = &w.models[1];
    assert_eq!(model.bounds().size(), Vec3::new(32.0, 8.0, 128.0));
    assert_eq!(model.pose().angles.yaw, 45.0);
    let middle = p(32.0, 12.0);
    assert!(
        model
            .pose()
            .origin
            .distance(Vec3::new(middle.x, middle.y, 64.0))
            < 0.01
    );

    // And a scene says which keys hold names, for when it is copied in turn.
    let entities: KeyValues = w.entities_kv().unwrap();
    let keys: Vec<&str> = entities
        .blocks("entity")
        .filter_map(|e| e.get("namekeys"))
        .collect();
    assert_eq!(keys, ["target", "target"]);
}

#[test]
fn a_level_is_made_from_its_own_file_and_its_prefabs() {
    let dir = std::env::temp_dir().join(format!("cleave-sources-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    let write = |name: &str, map: &Map| {
        let path = dir.join(name);
        std::fs::write(&path, map.to_text()).unwrap();
        path
    };
    let mut yard = Map::new();
    instance(&mut yard, "prefabs/gate", &[]);
    let mut level = Map::new();
    instance(&mut level, "Prefabs\\Yard", &[]);
    instance(&mut level, "prefabs/later", &[("mode", "live")]);
    let found = [
        write("level.kscene", &level),
        write("prefabs/yard.kscene", &yard),
        write("prefabs/gate.kscene", &gate()),
    ];
    assert_eq!(sources(&found[0], &dir), found);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_prefab_is_not_warned_about_for_standing_on_the_floor() {
    let mut map = Map::new();
    map.add_world_mesh(block([-512.0, -512.0, -16.0], [512.0, 512.0, 0.0]));
    instance(&mut map, "prefabs/gate", &[("mode", "live")]);
    let warned = |map: &Map| -> Vec<String> {
        let out = compile(map, &Options::default()).unwrap();
        let said = out.warnings.into_iter().map(|w| w.message);
        said.filter(|m| m.contains("inside something")).collect()
    };
    assert_eq!(warned(&map), [""; 0]);
    // Somebody who would start with their feet in it is.
    map.add_entity("info_player_start").set("origin", "0 0 0");
    assert_eq!(warned(&map), ["an entity at 0 0 0 is inside something"]);
}
