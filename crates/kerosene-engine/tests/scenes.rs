// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Scenes in scenes: prefabs, things that hang from other things, and what
//! saving, demos, level changes and hot reload make of more than one.

mod common;

use cleave::{Options, compile, prefabs};
use kerosene_engine::engine::{Engine, EngineConfig, report_unhandled, take_console_requests};
use kerosene_engine::input::InputState;
use kerosene_entity::{EntityId, SceneId, Target};
use kerosene_map::{Connection, Entity, Map, Solid};
use kerosene_math::{Aabb, Angles, Pose, Vec3};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TICK: f32 = 1.0 / 64.0;

/// How high the middle of the gate's door is, shut and open.
const SHUT: f32 = 48.0;
const OPEN: f32 = SHUT + 96.0;

fn brush<'a>(
    map: &'a mut Map,
    class: &str,
    name: &str,
    from: [f32; 3],
    to: [f32; 3],
) -> &'a mut Entity {
    let mut solid = Solid::cube(Aabb::new(from.into(), to.into()), "dev/grid");
    solid.id = map.next_id();
    for side in &mut solid.sides {
        side.id = map.next_id();
    }
    let e = point(map, class, name, Vec3::ZERO);
    e.solids.push(solid);
    e
}

fn point<'a>(map: &'a mut Map, class: &str, name: &str, at: Vec3) -> &'a mut Entity {
    let mut e = Entity::new(map.next_id(), class);
    if !name.is_empty() {
        e.set("targetname", name);
    }
    if at != Vec3::ZERO {
        e.set_origin(at);
    }
    map.entities.push(e);
    map.entities.last_mut().unwrap()
}

fn wire(e: &mut Entity, output: &str, target: &str, input: &str) {
    e.connect(Connection::new(output, target, input));
}

fn slab(map: &mut Map, from: [f32; 3], to: [f32; 3]) {
    map.add_world_solid(Solid::cube(Aabb::new(from.into(), to.into()), "dev/grid"));
}

/// A closed hall, 1024 x 512 x 256, and a landmark at `landmark`.
fn hall(landmark: Vec3) -> Map {
    let mut map = Map::new();
    let (x, y, z, t) = (1024.0, 512.0, 256.0, 16.0);
    slab(&mut map, [-t, -t, -t], [x + t, y + t, 0.0]);
    slab(&mut map, [-t, -t, z], [x + t, y + t, z + t]);
    slab(&mut map, [-t, -t, 0.0], [0.0, y + t, z]);
    slab(&mut map, [x, -t, 0.0], [x + t, y + t, z]);
    slab(&mut map, [0.0, -t, 0.0], [x, 0.0, z]);
    slab(&mut map, [0.0, y, 0.0], [x, y + t, z]);
    point(
        &mut map,
        "info_player_start",
        "",
        Vec3::new(64.0, 256.0, 8.0),
    );
    point(&mut map, "info_landmark", "seam", landmark);
    map
}

/// Two posts with a door between them that goes up when somebody walks at it,
/// and tells whatever it is part of.
fn gate() -> Map {
    let mut map = Map::new();
    map.world.set("prefab", "1");
    slab(&mut map, [0.0, -48.0, 0.0], [16.0, -32.0, 112.0]);
    slab(&mut map, [0.0, 32.0, 0.0], [16.0, 48.0, 112.0]);
    brush(
        &mut map,
        "door",
        "door",
        [0.0, -32.0, 0.0],
        [16.0, 32.0, 96.0],
    )
    .set("wait", "-1")
    .set("lip", "0");
    let open = point(&mut map, "logic_relay", "open", Vec3::new(8.0, 0.0, 100.0));
    wire(open, "OnTrigger", "door", "Open");
    wire(open, "OnTrigger", "!parent", "FireUser1");
    let pad = brush(
        &mut map,
        "trigger_multiple",
        "pad",
        [-48.0, -32.0, 0.0],
        [0.0, 32.0, 64.0],
    );
    wire(pad, "OnStartTouch", "open", "Trigger");
    map
}

fn instance<'a>(map: &'a mut Map, name: &str, at: Vec3, mode: &str) -> &'a mut Entity {
    let e = point(map, "instance", name, at);
    e.set("scene", "prefabs/gate").set("mode", mode);
    e
}

/// Two gates across the hall, the second the other way round and quicker.
fn two_gates(mode: &str) -> Map {
    let mut map = hall(Vec3::new(512.0, 256.0, 0.0));
    let a = instance(&mut map, "a", Vec3::new(256.0, 256.0, 0.0), mode);
    wire(a, "OnUser1", "opened", "Add");
    let b = instance(&mut map, "b", Vec3::new(768.0, 256.0, 0.0), mode);
    b.set("angles", "0 180 0").set("door.speed", "400");
    point(&mut map, "math_counter", "opened", Vec3::ONE);
    map
}

/// A folder of content with the gate in it.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kerosene-scenes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps/prefabs")).unwrap();
    write(&dir, "prefabs/gate", &gate());
    dir
}

fn write(dir: &Path, name: &str, map: &Map) {
    let schema = kerosene_game::schema::schema();
    let load = |scene: &str| match scene {
        "prefabs/gate" => Ok(gate()),
        other => Err(format!("no {other}")),
    };
    let whole = prefabs::expand(map, &schema, load).expect("its prefabs are there");
    let out = compile(&whole.map, &Options::default()).expect("the scene compiles");
    let to = dir.join(format!("maps/{name}.kscene_c"));
    std::fs::write(to, out.world.to_bytes()).unwrap();
}

fn start(dir: &Path, map: &str) -> Engine {
    let mut engine = common::stock(&EngineConfig::default().with_content(dir.to_path_buf()));
    engine.load_scene(map).expect("the hall loads");
    engine
}

/// The hall with these in it, being played.
fn play(name: &str, map: &Map) -> (Engine, PathBuf) {
    let dir = folder(name);
    write(&dir, "hall", map);
    (start(&dir, "hall"), dir)
}

fn console(engine: &mut Engine) {
    engine.console.run_buffered();
    let unclaimed = take_console_requests(engine);
    report_unhandled(engine, unclaimed);
    engine.load_pending_scene();
}

fn run_with(engine: &mut Engine, ticks: usize, input: &InputState) {
    for _ in 0..ticks {
        engine.tick(TICK, input);
        console(engine);
    }
}

fn run(engine: &mut Engine, ticks: usize) {
    run_with(engine, ticks, &InputState::default());
}

/// Until the scenes that were asked for are all there.
fn settle(engine: &mut Engine, scenes: usize) {
    for _ in 0..2000 {
        if engine.scenes().count() == scenes {
            return;
        }
        run(engine, 1);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let here: Vec<_> = engine.scenes().map(|s| s.name.clone()).collect();
    panic!(
        "waited for {scenes} scenes, and there are {here:?}: {:?}",
        errors(engine)
    );
}

fn errors(engine: &Engine) -> Vec<String> {
    let log = engine.console.log();
    let wrong = log.filter(|l| l.level == kerosene_console::LogLevel::Error);
    wrong.map(|l| l.text.clone()).collect()
}

fn named(engine: &Engine, name: &str) -> EntityId {
    match engine.entities.find_by_name(name)[..] {
        [one] => one,
        ref all => panic!("{} things are called {name}", all.len()),
    }
}

fn at(engine: &Engine, name: &str) -> Vec3 {
    engine.entities.get(named(engine, name)).unwrap().origin
}

fn fire(engine: &mut Engine, target: &str, input: &str) {
    let target = Target::Named(target.into());
    engine
        .entities
        .queue_input(target, input, "", 0.0, None, None);
}

fn counted(engine: &Engine, name: &str) -> f32 {
    let id = named(engine, name);
    engine.entities.keyvalue_f32(id, "startvalue", -1.0)
}

/// Whether anything is in the way of somebody at a point.
fn blocked(engine: &Engine, at: Vec3) -> bool {
    let (mins, maxs) = (Vec3::new(-8.0, -8.0, 0.0), Vec3::new(8.0, 8.0, 64.0));
    let mask = kerosene_world::contents::MASK_PLAYER_SOLID;
    engine.trace(at, at, mins, maxs, mask).is_some()
}

#[test]
fn a_prefab_placed_twice_keeps_its_names_and_its_wiring_apart() {
    // The same whether the compiler put them in the level or the engine did.
    for mode in ["baked", "live"] {
        let (mut engine, dir) = play(mode, &two_gates(mode));
        run(&mut engine, 2);
        let scenes = if mode == "live" { 3 } else { 1 };
        assert_eq!(engine.scenes().count(), scenes, "{mode}");
        assert!(engine.entities.find_by_name("door").is_empty(), "{mode}");
        let (a, b) = (at(&engine, "a-door"), at(&engine, "b-door"));
        let (in_a, in_b) = (Vec3::new(264.0, 256.0, 8.0), Vec3::new(760.0, 256.0, 8.0));
        assert!(blocked(&engine, in_a) && blocked(&engine, in_b), "{mode}");

        fire(&mut engine, "a-open", "Trigger");
        run(&mut engine, 16);
        // 100 units a second, for a quarter of one, less the ticks the relay
        // takes.
        let risen = at(&engine, "a-door").z - a.z;
        assert!((15.0..25.0).contains(&risen), "{mode}: {risen}");
        assert_eq!(at(&engine, "b-door"), b, "{mode}: the other stays shut");
        assert_eq!(counted(&engine, "opened"), 1.0, "{mode}: a said so");

        fire(&mut engine, "b-open", "Trigger");
        run(&mut engine, 16);
        let risen = at(&engine, "b-door").z - b.z;
        assert!(risen > 60.0, "{mode}: 400 units a second: {risen}");
        assert_eq!(counted(&engine, "opened"), 1.0, "{mode}: nobody asked b");
        assert!(!blocked(&engine, in_b), "{mode}");
        assert_eq!(errors(&engine), [""; 0], "{mode}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_gate_opens_for_whoever_walks_at_it_however_it_is_turned() {
    for mode in ["baked", "live"] {
        let mut map = hall(Vec3::ZERO);
        // On the slant, and the player walks straight at it.
        let yaw = 30.0f32;
        let gate = instance(&mut map, "g", Vec3::new(400.0, 256.0, 0.0), mode);
        gate.set("angles", "0 30 0");
        let (mut engine, dir) = play(&format!("turned-{mode}"), &map);
        run(&mut engine, 2);

        // Beside the pad, but inside the box that is around it and square to
        // the hall.
        let pose = Pose::new(Vec3::new(400.0, 256.0, 1.0), Angles::new(0.0, yaw, 0.0));
        engine.teleport_player(pose.to_world(Vec3::new(-52.0, 60.0, 0.0)), None);
        run(&mut engine, 8);
        assert_eq!(
            at(&engine, "g-door").z,
            SHUT,
            "{mode}: nobody is on the pad"
        );

        engine.teleport_player(pose.to_world(Vec3::new(-150.0, 0.0, 0.0)), None);
        let walk = InputState {
            forward: 1.0,
            view_angles: Angles::new(0.0, yaw, 0.0),
            ..Default::default()
        };
        run_with(&mut engine, 160, &walk);
        let through = pose.to_local(engine.player.movement.origin);
        assert!(through.x > 60.0, "{mode}: {through}");
        assert!(through.y.abs() < 8.0, "{mode}: {through}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn what_hangs_from_something_goes_where_it_goes() {
    let mut map = hall(Vec3::ZERO);
    // A lift, and on it a gate and a lamp.
    brush(
        &mut map,
        "door",
        "lift",
        [384.0, 192.0, 0.0],
        [512.0, 320.0, 16.0],
    )
    .set("wait", "-1")
    .set("lip", "-48")
    .set("speed", "64");
    point(
        &mut map,
        "logic_relay",
        "lamp",
        Vec3::new(400.0, 200.0, 40.0),
    )
    .set("parent", "lift");
    let (mut engine, dir) = play("lift", &map);
    let lift = named(&engine, "lift");
    let (low, lamp) = (at(&engine, "lift").z, at(&engine, "lamp"));
    let pose = Pose::at(Vec3::new(448.0, 256.0, 16.0));
    let root = engine
        .spawn_prefab_as("prefabs/gate", "up", pose, Some(lift))
        .unwrap();
    settle(&mut engine, 2);
    assert_eq!(engine.scene_at(root), Some(SceneId(1)));
    assert!(blocked(&engine, Vec3::new(456.0, 256.0, 20.0)));

    fire(&mut engine, "lift", "Open");
    run(&mut engine, 120);
    let risen = at(&engine, "lift").z - low;
    assert_eq!(risen, 64.0);
    let up = Vec3::Z * risen;
    assert_eq!(at(&engine, "lamp"), lamp + up);
    assert_eq!(
        engine.entities.get(root).unwrap().pose(),
        Pose::at(pose.origin + up)
    );
    // The gate blocks where it is, and not where it was.
    assert!(blocked(&engine, Vec3::new(456.0, 256.0, 84.0)));
    assert!(!blocked(
        &engine,
        Vec3::new(456.0, 300.0, 120.0) + Vec3::Y * 20.0
    ));
    let drawn = engine.drawn_geometry(1.0);
    let gate = drawn
        .iter()
        .find(|(scene, model, _)| (scene.0, *model) == (1, 0));
    assert_eq!(gate.unwrap().2.origin, pose.origin + up);

    // And its door still opens, on the way from there.
    fire(&mut engine, "up-open", "Trigger");
    run(&mut engine, 80);
    assert_eq!(at(&engine, "up-door").z, 16.0 + risen + OPEN);

    // Let go, it stays where it is when the lift goes down.
    fire(&mut engine, "lamp", "ClearParent");
    fire(&mut engine, "lift", "Close");
    run(&mut engine, 120);
    assert_eq!(at(&engine, "lift").z, low);
    assert_eq!(at(&engine, "lamp"), lamp + up);
    assert_eq!(at(&engine, "up-door").z, 16.0 + OPEN);

    // With the lift goes everything that is on it.
    engine.entities.remove(lift);
    run(&mut engine, 2);
    assert_eq!(engine.scenes().count(), 1);
    assert!(engine.entities.find_by_name("up-door").is_empty());
    assert!(!blocked(&engine, Vec3::new(456.0, 256.0, 20.0)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_is_added_and_taken_away_leaves_nothing_behind() {
    let (mut engine, dir) = play("leaks", &hall(Vec3::ZERO));
    run(&mut engine, 4);
    let now = |engine: &Engine| {
        (
            engine.scenes().count(),
            engine.entities.len(),
            engine.physics().body_count(),
            engine.physics().static_body_count(),
            engine.drawn_geometry(1.0).len(),
            engine.nav().is_some(),
        )
    };
    let before = now(&engine);
    for round in 0..20 {
        let turned = Pose::new(Vec3::new(500.0, 256.0, 0.0), Angles::new(0.0, 45.0, 0.0));
        let id = engine.add_scene("prefabs/gate", turned).unwrap();
        settle(&mut engine, 2);
        let file = Arc::downgrade(&engine.scenes().nth(1).unwrap().world);
        let a = engine.spawn_prefab("prefabs/gate", Pose::at(Vec3::new(700.0, 128.0, 0.0)), None);
        let b = engine.spawn_prefab("prefabs/gate", Pose::at(Vec3::new(700.0, 384.0, 0.0)), None);
        let (a, b) = (a.unwrap(), b.unwrap());
        // Its file is in memory, so they are there at once, and share it.
        assert_eq!(engine.scenes().count(), 4, "{:?}", errors(&engine));
        let scenes: Vec<_> = engine.scenes().skip(1).map(|s| &s.world).collect();
        assert!(Arc::ptr_eq(scenes[0], scenes[1]) && Arc::ptr_eq(scenes[1], scenes[2]));
        run(&mut engine, 2);
        assert!(blocked(&engine, Vec3::new(708.0, 128.0, 8.0)));
        assert!(now(&engine).1 > before.1 && now(&engine).2 > before.2);

        // By its number, by its instance, and by taking the instance away.
        assert!(engine.remove_scene(id));
        assert!(!engine.remove_scene(id), "once is enough");
        assert!(engine.remove_scene(engine.scene_at(a).unwrap()));
        engine.entities.remove(b);
        run(&mut engine, 2);
        assert_eq!(now(&engine), before, "round {round}");
        assert!(!blocked(&engine, Vec3::new(708.0, 128.0, 8.0)));
        drop(file);
    }
    // A scene that is not a prefab is not held on to.
    let id = engine
        .add_scene("hall", Pose::at(Vec3::new(4096.0, 0.0, 0.0)))
        .unwrap();
    settle(&mut engine, 2);
    let world = Arc::downgrade(&engine.scenes().nth(1).unwrap().world);
    assert!(world.upgrade().is_some());
    engine.remove_scene(id);
    assert!(world.upgrade().is_none(), "its file is still in memory");
    // Nor is what is in one that is taken away before it is there.
    let id = engine.add_scene("hall", Pose::IDENTITY).unwrap();
    assert!(engine.remove_scene(id));
    std::thread::sleep(std::time::Duration::from_millis(50));
    run(&mut engine, 4);
    assert_eq!(now(&engine), before);
    assert!(!engine.remove_scene(SceneId::MAIN));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn two_halls_side_by_side_are_one_place() {
    // A hall with no end wall, and the same again turned round to face it.
    let mut open = Map::new();
    slab(&mut open, [0.0, 0.0, -16.0], [512.0, 256.0, 0.0]);
    slab(&mut open, [0.0, -16.0, 0.0], [512.0, 0.0, 128.0]);
    slab(&mut open, [0.0, 256.0, 0.0], [512.0, 272.0, 128.0]);
    point(
        &mut open,
        "info_player_start",
        "",
        Vec3::new(64.0, 128.0, 8.0),
    );
    let dir = folder("halves");
    write(&dir, "open", &open);
    let mut engine = start(&dir, "open");
    let far = Pose::new(Vec3::new(1024.0, 256.0, 0.0), Angles::new(0.0, 180.0, 0.0));
    engine.add_scene("open", far).unwrap();
    settle(&mut engine, 2);

    let walk = InputState {
        forward: 1.0,
        ..Default::default()
    };
    run_with(&mut engine, 150, &walk);
    let p = engine.player.movement.origin;
    assert!(p.x > 700.0 && p.z.abs() < 0.5, "over the join: {p}");

    let hit = engine.trace_ray(
        Vec3::new(700.0, 128.0, 64.0),
        Vec3::new(700.0, 128.0, -64.0),
    );
    let hit = hit.expect("its floor");
    assert_eq!(hit.scene, SceneId(1));
    assert!(hit.pos.z.abs() < 0.1 && hit.normal.z > 0.99);

    // Somebody finding their own way finds it across the join.
    let (from, to) = (Vec3::new(100.0, 60.0, 0.0), Vec3::new(900.0, 200.0, 0.0));
    let path = engine.find_path(from, to).expect("there is a way");
    assert!(path.last().unwrap().distance(to) < 48.0, "{path:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_scene_cannot_be_put_inside_itself_and_a_missing_one_is_refused() {
    let mut map = hall(Vec3::ZERO);
    let own = instance(&mut map, "own", Vec3::new(300.0, 256.0, 0.0), "live");
    own.set("scene", "hall");
    let (mut engine, dir) = play("loop", &map);
    run(&mut engine, 4);
    assert_eq!(engine.scenes().count(), 1);
    let said = errors(&engine).join("\n");
    assert!(said.contains("cannot be put inside itself"), "{said}");

    let count = engine.entities.len();
    let e = engine.add_scene("prefabs/gat", Pose::IDENTITY).unwrap_err();
    assert!(e.to_string().contains("prefabs/gat"), "{e}");
    let root = named(&engine, "own");
    engine.entities.remove(root);
    let on_nothing = engine.spawn_prefab("prefabs/gate", Pose::IDENTITY, Some(root));
    assert!(on_nothing.is_err());
    run(&mut engine, 1);
    assert_eq!(
        engine.entities.len(),
        count - 1,
        "nothing was left of either"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_live_prefab_is_taken_away_and_put_back_by_the_map() {
    let mut map = hall(Vec3::ZERO);
    let g = instance(&mut map, "g", Vec3::new(300.0, 256.0, 0.0), "live");
    g.set("startdisabled", "1");
    wire(g, "OnSpawned", "times", "Add");
    point(&mut map, "math_counter", "times", Vec3::ONE);
    let (mut engine, dir) = play("spawner", &map);
    run(&mut engine, 4);
    assert_eq!(engine.scenes().count(), 1, "it waits");
    fire(&mut engine, "g", "Spawn");
    settle(&mut engine, 2);
    fire(&mut engine, "g-open", "Trigger");
    run(&mut engine, 80);
    assert_eq!(at(&engine, "g-door").z, OPEN);
    // Again is to start afresh: the door is shut.
    fire(&mut engine, "g", "Spawn");
    run(&mut engine, 2);
    assert_eq!(engine.scenes().count(), 2);
    assert_eq!(at(&engine, "g-door").z, SHUT);
    assert_eq!(counted(&engine, "times"), 2.0);
    fire(&mut engine, "g", "Clear");
    run(&mut engine, 2);
    assert_eq!(engine.scenes().count(), 1);
    assert!(engine.entities.find_by_name("g-door").is_empty());
    named(&engine, "g");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_game_with_several_scenes_is_saved_and_comes_back() {
    let (mut engine, dir) = play("save", &two_gates("live"));
    run(&mut engine, 2);
    let pose = Pose::new(Vec3::new(512.0, 128.0, 0.0), Angles::new(0.0, 90.0, 0.0));
    let root = engine
        .spawn_prefab_as("prefabs/gate", "c", pose, None)
        .unwrap();
    engine.set_persistent(root, true);
    // Mid-way through opening, and one of the others taken away.
    fire(&mut engine, "c-open", "Trigger");
    run(&mut engine, 20);
    let b = engine.scene_at(named(&engine, "b")).unwrap();
    engine.remove_scene(b);
    run(&mut engine, 1);
    engine.save_game("slot").unwrap();
    let scenes = |engine: &Engine| -> Vec<(SceneId, String, bool, Pose)> {
        let all = engine.scenes();
        all.map(|s| (s.id, s.name.clone(), s.persistent, s.pose(&engine.entities)))
            .collect()
    };
    let saved = scenes(&engine);
    assert_eq!(saved.len(), 3);
    let height = at(&engine, "c-door").z;
    assert!(height > SHUT + 10.0 && height < OPEN, "{height}");
    run(&mut engine, 100);
    let (ended, fingerprint) = (engine.entities.snapshot(), engine.state_fingerprint());

    // In the game it was saved from, and in one that has just been started.
    let mut fresh = start(&dir, "hall");
    for engine in [&mut engine, &mut fresh] {
        run(engine, 30);
        engine.load_game("slot").unwrap();
        assert_eq!(scenes(engine), saved);
        assert_eq!(at(engine, "c-door").z, height);
        assert!(blocked(engine, pose.to_world(Vec3::new(8.0, 40.0, 8.0))));
        run(engine, 100);
        assert_eq!(engine.entities.snapshot(), ended);
        assert_eq!(engine.state_fingerprint(), fingerprint);
        assert_eq!(at(engine, "c-door").z, OPEN);
        assert_eq!(errors(engine), [""; 0]);
        // The next to be added is not given the number of one that is there.
        let next = engine.add_scene("prefabs/gate", Pose::IDENTITY).unwrap();
        assert!(saved.iter().all(|(id, ..)| *id != next));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_scene_that_was_on_its_way_when_the_game_was_saved_still_comes() {
    let (mut engine, dir) = play("save-early", &hall(Vec3::ZERO));
    run(&mut engine, 2);
    let pose = Pose::at(Vec3::new(512.0, 256.0, 0.0));
    engine
        .spawn_prefab_as("prefabs/gate", "late", pose, None)
        .unwrap();
    assert_eq!(engine.scenes().count(), 1, "its file has not been read");
    engine.save_game("early").unwrap();
    let mut fresh = start(&dir, "hall");
    fresh.load_game("early").unwrap();
    settle(&mut fresh, 2);
    named(&fresh, "late-door");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_demo_has_its_scenes_come_when_they_came() {
    let (mut engine, dir) = play("demo", &two_gates("live"));
    engine.record_demo("run", Some("hall")).unwrap();
    let somebody = |engine: &mut Engine, tick: usize| {
        for (when, line) in [
            (10, "sv_cheats 1"),
            (20, "prefab prefabs/gate 512 256 0 20"),
            (30, "scene_add hall 2048 0 0"),
            (150, "scene_remove gate1"),
            (160, "prefab prefabs/gate"),
        ] {
            if tick == when {
                engine.console.execute_user(line);
            }
        }
        InputState {
            forward: 1.0,
            view_angles: Angles::new(0.0, (tick as f32 * 0.07).sin() * 50.0, 0.0),
            jump: tick % 50 == 0,
            ..Default::default()
        }
    };
    let mut done = 0;
    while done < 300 {
        let input = somebody(&mut engine, done);
        done += engine.frame(TICK, &input);
        // So that the file comes some ticks after it was asked for.
        if (25..60).contains(&done) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    let end = (engine.state_fingerprint(), engine.scenes().count());
    // The hall and its two gates, the same again beside it, and one more.
    assert_eq!(end.1, 7, "{:?}", errors(&engine));
    engine.stop_demo();

    // As fast as it will go, so the file is not there when it has to be.
    let mut fresh = start(&dir, "hall");
    for engine in [&mut engine, &mut fresh] {
        engine.play_demo("run").unwrap();
        while engine.playing_demo() {
            engine.frame(0.1, &InputState::default());
        }
        let result = engine.demo_result().unwrap();
        assert!(result.same(), "{result:?}");
        assert_eq!((engine.state_fingerprint(), engine.scenes().count()), end);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_is_to_stay_comes_along_to_the_next_level() {
    let here = Vec3::new(512.0, 256.0, 0.0);
    let there = Vec3::new(300.0, 200.0, 0.0);
    let dir = folder("stay");
    let mut map = two_gates("live");
    brush(
        &mut map,
        "door",
        "hatch",
        [0.0, 0.0, 0.0],
        [16.0, 64.0, 64.0],
    );
    write(&dir, "hall", &map);
    write(&dir, "next", &hall(there));
    let mut engine = start(&dir, "hall");
    run(&mut engine, 2);
    let moved = there - here;

    // A gate on the player's side, a lamp that hangs from it, and a counter.
    let a = named(&engine, "a");
    assert!(engine.set_persistent(a, true));
    let lamp = engine.spawn_entity(
        "logic_relay",
        &[("targetname", "lamp"), ("origin", "256 256 90")],
    );
    assert!(engine.entities.set_parent(lamp, Some(a)));
    let counter = named(&engine, "opened");
    engine
        .entities
        .queue_input(Target::Named("opened".into()), "Add", "5", 0.0, None, None);
    assert!(engine.set_persistent(counter, true));
    fire(&mut engine, "a-open", "Trigger");
    run(&mut engine, 80);
    let (door, lit) = (at(&engine, "a-door"), at(&engine, "lamp"));
    // What is made of the level goes with the level.
    let hatch = named(&engine, "hatch");
    assert!(!engine.set_persistent(hatch, true));

    let player = engine.player.movement.origin;
    engine.change_level("next", Some("seam"));
    run(&mut engine, 1);
    assert_eq!(engine.scene_name(), Some("next"), "{:?}", errors(&engine));
    assert!(engine.player.movement.origin.distance(player + moved) < 1.0);
    let names: Vec<_> = engine.scenes().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["next", "prefabs/gate"]);
    assert_eq!(named(&engine, "a"), a, "the same one");
    assert_eq!(at(&engine, "a-door"), door + moved, "still open");
    assert_eq!(
        at(&engine, "lamp"),
        lit + moved,
        "what hangs from it stays too"
    );
    assert_eq!(counted(&engine, "opened"), 6.0);
    assert!(engine.entities.find_by_name("b-door").is_empty());
    assert!(blocked(&engine, Vec3::new(264.0, 296.0, 8.0) + moved));

    // It can be taken to another yet, and then left behind.
    engine.change_level("hall", Some("seam"));
    run(&mut engine, 1);
    assert_eq!(
        engine.entities.find_by_name("a-door").len(),
        2,
        "that hall has its own"
    );
    assert!(engine.set_persistent(a, false));
    engine.change_level("next", Some("seam"));
    run(&mut engine, 1);
    assert_eq!(engine.scenes().count(), 1);
    assert!(engine.entities.find_by_name("a-door").is_empty());
    // Nothing stays for a new game.
    named(&engine, "opened");
    engine.new_game();
    console(&mut engine);
    assert_eq!(engine.scene_name(), Some("kerosene_room"));
    assert!(engine.entities.find_by_name("opened").is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_rebuilt_prefab_is_put_back_where_it_was() {
    let (mut engine, dir) = play("rebuilt", &two_gates("live"));
    engine.console.execute("map_autoreload 1");
    let pose = Pose::at(Vec3::new(512.0, 128.0, 0.0));
    engine
        .spawn_prefab_as("prefabs/gate", "c", pose, None)
        .unwrap();
    engine.frame(1.5, &InputState::default());
    let c = named(&engine, "c");
    let high = Vec3::new(520.0, 128.0, 120.0);
    assert!(!blocked(&engine, high));

    // Somebody puts a lintel on it.
    let mut taller = gate();
    slab(&mut taller, [0.0, -48.0, 112.0], [16.0, 48.0, 192.0]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    write(&dir, "prefabs/gate", &taller);
    engine.frame(1.5, &InputState::default());
    assert_eq!(engine.scene_name(), Some("hall"));
    assert_eq!(engine.scenes().count(), 4);
    assert!(blocked(&engine, high), "{:?}", errors(&engine));
    assert!(
        blocked(&engine, Vec3::new(264.0, 256.0, 120.0)),
        "all of them"
    );
    assert_eq!(named(&engine, "c"), c);
    named(&engine, "c-door");

    // A bad one leaves what is there.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.join("maps/prefabs/gate.kscene_c"), b"half a file").unwrap();
    engine.frame(1.5, &InputState::default());
    assert!(blocked(&engine, high));
    assert!(!errors(&engine).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_script_brings_scenes_in_and_takes_them_away() {
    let (mut engine, dir) = play("script", &hall(Vec3::new(1.0, 1.0, 1.0)));
    run(&mut engine, 2);
    let script = r#"spawn_prefab("prefabs/gate", "exit", Vector(512.0, 256.0, 0.0), 90.0);"#;
    engine.run_script(script).unwrap();
    settle(&mut engine, 2);
    named(&engine, "exit-door");
    // The file is in memory now, so that this one comes at once.
    engine
        .run_script(r#"spawn_prefab("prefabs/gate", "second", Vector(700.0, 256.0, 0.0));"#)
        .unwrap();
    named(&engine, "second-door");
    let turned = engine.entities.get(named(&engine, "exit")).unwrap().angles;
    assert_eq!(turned.yaw, 90.0);

    engine.run_script(r#"remove_scene("exit");"#).unwrap();
    assert!(engine.entities.find_by_name("exit-door").is_empty());
    named(&engine, "second-door");
    engine
        .run_script(
            r#"add_scene("hall", Vector(4096.0, 0.0, 0.0)); find_by_name("second").set_persistent(true);"#,
        )
        .unwrap();
    settle(&mut engine, 3);
    engine.run_script(r#"load_scene("hall");"#).unwrap();
    console(&mut engine);
    let names: Vec<_> = engine.scenes().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["hall", "prefabs/gate"],
        "the second one was to stay"
    );
    assert_eq!(errors(&engine), [""; 0]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_console_lists_the_scenes_and_where_they_are() {
    let (mut engine, dir) = play("list", &two_gates("live"));
    run(&mut engine, 2);
    engine.console.execute_user("scenes");
    console(&mut engine);
    let said: Vec<String> = engine.console.log().map(|l| l.text.clone()).collect();
    let b = said
        .iter()
        .find(|l| l.contains("prefabs/gate") && l.contains(" b "));
    assert!(b.is_some_and(|l| l.contains("768 256 0")), "{said:#?}");
    // It is a cheat to bring one in.
    engine.console.execute_user("prefab prefabs/gate");
    run(&mut engine, 4);
    assert_eq!(engine.scenes().count(), 3);
    let _ = std::fs::remove_dir_all(dir);
}
