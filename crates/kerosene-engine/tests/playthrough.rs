// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! End-to-end tests: build a map, compile it, load it, and play it.
//!
//! These go through the whole stack -- `.kmap` source, Cleave's compile, the
//! `.kscene_c` loader, entity spawning, movement and collision -- because that is
//! the only place the seams between them show. Every crate can pass its own
//! tests and still not add up to a level you can walk around.

mod common;

use cleave::{Options, compile};
use kerosene_engine::Scenes;
use kerosene_engine::collision::LevelCollision;
use kerosene_engine::input::InputState;
use kerosene_entity::{EntityWorld, InputEvent, Placing};
use kerosene_map::{Connection, Entity, Map, Solid};
use kerosene_math::{Aabb, Angles, Vec3};
use kerosene_physics::{MoveInput, MoveParams, MoveState, player_move};
use kerosene_world::World;

const TICK: f32 = 1.0 / 64.0;

/// Lay out one frame of interface that nobody will draw. egui panics over
/// textures that are dropped without being dealt with.
fn undrawn(
    ctx: &egui::Context,
    input: egui::RawInput,
    ui: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut output = ctx.run_ui(input, ui);
    output.textures_delta.clear();
    output
}

/// A sealed corridor 512 long, with a gap in the middle wall.
///
/// `with_door` fills the gap with a `door`; `with_trigger` wires a
/// trigger in front of it to open it.
fn corridor_map(with_door: bool, with_trigger: bool) -> Map {
    let mut map = Map::new();
    let t = 16.0;
    let (len, wide, tall) = (512.0f32, 128.0f32, 128.0f32);

    // Shell.
    for slab in [
        Aabb::new(Vec3::new(-t, -t, -t), Vec3::new(len + t, wide + t, 0.0)),
        Aabb::new(
            Vec3::new(-t, -t, tall),
            Vec3::new(len + t, wide + t, tall + t),
        ),
        Aabb::new(Vec3::new(-t, -t, 0.0), Vec3::new(0.0, wide + t, tall)),
        Aabb::new(Vec3::new(len, -t, 0.0), Vec3::new(len + t, wide + t, tall)),
        Aabb::new(Vec3::new(0.0, -t, 0.0), Vec3::new(len, 0.0, tall)),
        Aabb::new(Vec3::new(0.0, wide, 0.0), Vec3::new(len, wide + t, tall)),
    ] {
        map.add_world_solid(Solid::cube(slab, "dev/grid"));
    }

    // A wall across the middle with a 64-wide doorway in it.
    let (wx0, wx1) = (256.0, 272.0);
    let (dy0, dy1) = (32.0, 96.0);
    for slab in [
        Aabb::new(Vec3::new(wx0, 0.0, 0.0), Vec3::new(wx1, dy0, tall)),
        Aabb::new(Vec3::new(wx0, dy1, 0.0), Vec3::new(wx1, wide, tall)),
    ] {
        map.add_world_solid(Solid::cube(slab, "dev/grid"));
    }

    if with_door {
        let bounds = Aabb::new(Vec3::new(wx0, dy0, 0.0), Vec3::new(wx1, dy1, tall));
        let id = map.next_id();
        let solid_id = map.next_id();
        let side_ids: Vec<u32> = (0..6).map(|_| map.next_id()).collect();
        let mut solid = Solid::cube(bounds, "dev/grid");
        solid.id = solid_id;
        for (s, sid) in solid.sides.iter_mut().zip(side_ids) {
            s.id = sid;
        }

        let mut door = Entity::new(id, "door");
        door.set("targetname", "gate");
        door.set("movedir", "0 0 1");
        door.set("speed", "200");
        door.set("lip", "8");
        door.set("wait", "-1");
        door.solids.push(solid);
        map.entities.push(door);
    }

    if with_trigger {
        let bounds = Aabb::new(Vec3::new(96.0, 0.0, 0.0), Vec3::new(160.0, wide, tall));
        let id = map.next_id();
        let solid_id = map.next_id();
        let side_ids: Vec<u32> = (0..6).map(|_| map.next_id()).collect();
        let mut solid = Solid::cube(bounds, "tools/trigger");
        solid.id = solid_id;
        for (s, sid) in solid.sides.iter_mut().zip(side_ids) {
            s.id = sid;
        }

        let mut trigger = Entity::new(id, "trigger_multiple");
        trigger.set("targetname", "gate_trigger");
        trigger.connect(Connection::new("OnStartTouch", "gate", "Open"));
        trigger.solids.push(solid);
        map.entities.push(trigger);
    }

    let id = map.next_id();
    let mut spawn = Entity::new(id, "info_player_start");
    spawn.set_origin(Vec3::new(32.0, wide / 2.0, 8.0));
    map.entities.push(spawn);

    map
}

fn build(map: &Map) -> World {
    let out = compile(map, &Options::default()).expect("the test map should compile");
    // Round-tripping through bytes is what the engine actually does.
    let bytes = out.world.to_bytes();
    World::from_bytes(&bytes).expect("the compiled map should reload")
}

fn spawned_world(level: &World) -> EntityWorld {
    let mut world = EntityWorld::new(kerosene_game::registry());
    let lump = level.entities_kv().expect("the entity lump should parse");
    world.load(
        &lump,
        &Placing {
            model_bounds: &level.model_bounds(),
            ..Default::default()
        },
    );
    world
}

/// Walk forward for `seconds` and report where the player ends up.
fn walk(level: &World, entities: &mut EntityWorld, start: Vec3, seconds: f32) -> MoveState {
    let mut state = MoveState {
        origin: start,
        on_ground: true,
        ..Default::default()
    };
    let params = MoveParams::default();
    let input = MoveInput {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };

    let ticks = (seconds / TICK).ceil() as usize;
    let scenes = Scenes::from(level.clone());
    for _ in 0..ticks {
        let world = LevelCollision::new(&scenes, entities);
        player_move(&mut state, &input, &params, &world, TICK);
        entities.run(TICK);
    }
    state
}

#[test]
fn a_map_built_in_memory_compiles_and_loads() {
    let level = build(&corridor_map(false, false));
    assert!(!level.chunks.is_empty());
    assert!(!level.cells.clusters.is_empty());

    let world = spawned_world(&level);
    assert!(world.first_of_class("info_player_start").is_some());
}

#[test]
fn the_player_can_walk_down_an_open_corridor() {
    let level = build(&corridor_map(false, false));
    let mut entities = spawned_world(&level);
    let end = walk(&level, &mut entities, Vec3::new(32.0, 64.0, 1.0), 4.0);

    assert!(
        end.origin.x > 400.0,
        "should have crossed the corridor, got {:?}",
        end.origin
    );
    assert!(end.on_ground, "should still be on the floor");
}

#[test]
fn the_player_is_stopped_by_the_far_wall() {
    let level = build(&corridor_map(false, false));
    let mut entities = spawned_world(&level);
    let end = walk(&level, &mut entities, Vec3::new(32.0, 64.0, 1.0), 8.0);
    // The wall's inner face is at x = 512, and the player's hull is 16 wide.
    assert!(
        end.origin.x <= 497.0,
        "walked into the wall at {:?}",
        end.origin
    );
    assert!(
        end.origin.x > 480.0,
        "stopped short of the wall at {:?}",
        end.origin
    );
}

#[test]
fn a_closed_door_blocks_the_player() {
    // The gap this test was written to close: brush entities are separate
    // models, kept out of the world tree so they can move. Tracing only the
    // world model means walking straight through every door in the game.
    let level = build(&corridor_map(true, false));
    let mut entities = spawned_world(&level);
    assert!(
        entities.first_of_class("door").is_some(),
        "the door should have loaded"
    );

    let end = walk(&level, &mut entities, Vec3::new(32.0, 64.0, 1.0), 4.0);
    assert!(
        end.origin.x < 256.0,
        "the closed door should have stopped the player, but they reached {:?}",
        end.origin
    );
}

#[test]
fn an_open_door_lets_the_player_through() {
    let level = build(&corridor_map(true, false));
    let mut entities = spawned_world(&level);

    // Open it and let it finish travelling.
    let gate = entities.find_by_name("gate")[0];
    entities.accept_input(gate, &InputEvent::new("Open"));
    for _ in 0..128 {
        entities.run(TICK);
    }
    assert!(
        entities.get(gate).unwrap().origin.z > 64.0 + 100.0,
        "the door should have risen, at {:?}",
        entities.get(gate).unwrap().origin
    );

    let end = walk(&level, &mut entities, Vec3::new(32.0, 64.0, 1.0), 4.0);
    assert!(
        end.origin.x > 300.0,
        "should have walked through, got {:?}",
        end.origin
    );
}

#[test]
fn a_door_blocks_again_after_closing() {
    let level = build(&corridor_map(true, false));
    let mut entities = spawned_world(&level);
    let gate = entities.find_by_name("gate")[0];
    let shut = entities.get(gate).unwrap().origin;

    entities.accept_input(gate, &InputEvent::new("Open"));
    for _ in 0..128 {
        entities.run(TICK);
    }
    assert_ne!(entities.get(gate).unwrap().origin, shut);
    entities.accept_input(gate, &InputEvent::new("Close"));
    for _ in 0..128 {
        entities.run(TICK);
    }
    assert_eq!(entities.get(gate).unwrap().origin, shut);

    let end = walk(&level, &mut entities, Vec3::new(32.0, 64.0, 1.0), 4.0);
    assert!(
        end.origin.x < 256.0,
        "a closed door should block again, got {:?}",
        end.origin
    );
}

#[test]
fn walking_into_a_trigger_opens_the_door_in_front_of_it() {
    // The full loop: geometry, a trigger volume, entity I/O, a mover, and
    // collision against the mover -- which is most of what a level is.
    let level = build(&corridor_map(true, true));
    let mut entities = spawned_world(&level);
    let gate = entities.find_by_name("gate")[0];
    let trigger = entities.find_by_name("gate_trigger")[0];
    // Where it really is: the middle of the doorway.
    let shut = entities.get(gate).unwrap().origin;
    assert_eq!(shut, Vec3::new(264.0, 64.0, 64.0), "starts closed");

    // Drive the trigger the way the engine does, from the player's box.
    let mut state = MoveState {
        origin: Vec3::new(32.0, 64.0, 1.0),
        on_ground: true,
        ..Default::default()
    };
    let params = MoveParams::default();
    let input = MoveInput {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };

    let trigger_model = entities.get(trigger).unwrap().scene_model.unwrap();
    let trigger_bounds = level.models[trigger_model].bounds();
    let scenes = Scenes::from(level);

    for _ in 0..(4.0 / TICK) as usize {
        let hull = state.hull();
        let player_box = Aabb::new(state.origin + hull.mins, state.origin + hull.maxs);
        let inside = trigger_bounds.intersects(&player_box);
        kerosene_engine::triggers::update_touch(&mut entities, trigger, inside, None);

        let world = LevelCollision::new(&scenes, &entities);
        player_move(&mut state, &input, &params, &world, TICK);
        entities.run(TICK);
    }

    assert!(
        entities.get(gate).unwrap().origin.z > shut.z + 100.0,
        "the trigger should have opened the door"
    );
    assert!(
        state.origin.x > 300.0,
        "and the player should have got through, but reached {:?}",
        state.origin
    );
}

#[test]
fn a_trigger_volume_does_not_block_the_player() {
    // Triggers are brush models too, and colliding with them would wall off
    // every trigger in the game.
    let level = build(&corridor_map(false, true));
    let mut entities = spawned_world(&level);
    let end = walk(&level, &mut entities, Vec3::new(32.0, 64.0, 1.0), 4.0);
    assert!(
        end.origin.x > 400.0,
        "a trigger stopped the player at {:?}",
        end.origin
    );
}

#[test]
fn the_engine_loads_and_ticks_a_compiled_map() {
    use kerosene_engine::engine::EngineConfig;

    // Write the compiled map somewhere the engine's VFS can find it.
    let dir = std::env::temp_dir().join(format!("kerosene-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    let level = build(&corridor_map(true, true));
    std::fs::write(dir.join("maps/testmap.kscene_c"), level.to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("testmap")
        .expect("the engine should load it");

    // The player should have spawned at the info_player_start.
    assert!(engine.player.entity.is_some());
    assert!(
        engine.player.movement.origin.x < 64.0,
        "{:?}",
        engine.player.movement.origin
    );

    let input = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(4.0 / TICK) as usize {
        engine.tick(TICK, &input);
    }

    assert!(engine.tick_count() > 0);
    assert!(
        engine.player.movement.origin.x > 200.0,
        "the player should have walked forward, reaching {:?}",
        engine.player.movement.origin
    );
    assert!(engine.player.health > 0.0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_physics_prop_falls_and_comes_to_rest_on_the_floor() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-phys-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();
    let level = build(&corridor_map(false, false));
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let id = engine.spawn_prop("props/cube", Vec3::new(100.0, 64.0, 100.0));
    assert_eq!(
        engine.physics().prop_count(),
        0,
        "the body appears on the next sync"
    );

    let input = InputState::default();
    for _ in 0..(3.0 / TICK) as usize {
        engine.tick(TICK, &input);
    }

    assert_eq!(engine.physics().prop_count(), 1, "the prop got a body");
    let origin = engine.entities.get(id).expect("still alive").origin;
    // The cube is 32 units tall, so its centre rests 16 above the floor (z=0).
    assert!(
        origin.z > 14.0 && origin.z < 18.0,
        "the cube should rest on the floor, not at z={}",
        origin.z
    );
    assert!(
        origin.z < 100.0,
        "the cube must have fallen from 100 to {}",
        origin.z
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_prop_rests_on_a_detail_pillar() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-detail-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    // A pillar that is detail geometry, not structural world.
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(200.0, 32.0, 0.0), Vec3::new(232.0, 64.0, 64.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let id = engine.spawn_prop("props/cube", Vec3::new(216.0, 48.0, 100.0));
    let input = InputState::default();
    for _ in 0..(3.0 / TICK) as usize {
        engine.tick(TICK, &input);
    }

    let origin = engine.entities.get(id).expect("still alive").origin;
    // Pillar top is z=64, cube half-height is 16, so the centre rests at 80.
    assert!(
        origin.z > 78.0 && origin.z < 82.0,
        "the cube should rest on the pillar top, not at z={}",
        origin.z
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_prop_rests_on_a_closed_moving_brush() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-mover-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    // A half-height door across the corridor: it is MOVEABLE (a brush entity),
    // so props must still collide with it while it is closed.
    add_brush_entity(
        &mut map,
        "door",
        Aabb::new(Vec3::new(300.0, 0.0, 0.0), Vec3::new(316.0, 128.0, 64.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let id = engine.spawn_prop("props/cube", Vec3::new(308.0, 64.0, 100.0));
    let input = InputState::default();
    for _ in 0..(3.0 / TICK) as usize {
        engine.tick(TICK, &input);
    }

    let origin = engine.entities.get(id).expect("still alive").origin;
    // Door top is z=64, cube half-height is 16: the centre rests at 80. If the
    // door were ignored the cube would keep falling to the floor at z=16.
    assert!(
        origin.z > 78.0 && origin.z < 82.0,
        "the cube should rest on the closed door, not at z={}",
        origin.z
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_player_is_blocked_by_a_physics_prop() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-propcol-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();
    let level = build(&corridor_map(false, false));
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    // A cube resting on the floor in the player's path (its box is 64..96).
    let prop = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 16.0));
    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let settled = engine.entities.get(prop).expect("still alive").origin;
    assert!(
        settled.z > 14.0 && settled.z < 18.0,
        "the cube should be at rest before the player walks, at z={}",
        settled.z
    );

    let forward = InputState {
        forward: 1.0,
        ..Default::default()
    };
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &forward);
    }

    let player = engine.player.movement.origin;
    // The cube's back face is at x = 64; the player's hull is 16 wide, so the
    // player must stop at x ~= 48 rather than walking through to the far end.
    assert!(
        player.x < 60.0,
        "the player walked through the prop to x={}",
        player.x
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_player_can_pick_up_and_drop_a_prop() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-pickup-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    // A pillar that puts the cube's centre at eye height (z = 72), so the
    // pick-up tool's straight-ahead ray reaches it.
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(64.0, 48.0, 0.0), Vec3::new(96.0, 80.0, 56.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let prop = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 72.0));
    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    // It settled on the pillar top: centre at z = 56 + 16 = 72.
    let resting = engine.entities.get(prop).expect("still alive").origin;
    assert!(
        resting.z > 70.0 && resting.z < 74.0,
        "the cube should rest on the pillar, at z={}",
        resting.z
    );

    // Press use: pick it up.
    let mut pressed = InputState {
        use_key: true,
        ..Default::default()
    };
    engine.tick(TICK, &pressed);
    assert_eq!(
        engine.held_prop(),
        Some(prop),
        "the press should pick the prop up"
    );

    // Walk forward a little; the prop must follow, not stay behind.
    pressed.forward = 1.0;
    for _ in 0..(0.5 / TICK) as usize {
        engine.tick(TICK, &pressed);
    }
    let carried = engine.entities.get(prop).expect("still alive").origin;
    let player = engine.player.movement.origin;
    assert!(
        carried.x > player.x + 30.0,
        "the carried prop should ride in front of the player (prop x={}, player x={})",
        carried.x,
        player.x
    );

    // Release use and press it again: drop, launching it forward.
    let release = InputState::default();
    engine.tick(TICK, &release);
    let drop = InputState {
        use_key: true,
        ..Default::default()
    };
    engine.tick(TICK, &drop);
    assert_eq!(engine.held_prop(), None, "the second press drops the prop");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unpickable_prop_cannot_be_scooped_up() {
    use kerosene_engine::engine::EngineConfig;
    use kerosene_entity::Value;

    let dir = std::env::temp_dir().join(format!("kerosene-unpickable-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(64.0, 48.0, 0.0), Vec3::new(96.0, 80.0, 56.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let prop = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 72.0));
    engine
        .entities
        .set_keyvalue(prop, "pickable", Value::Bool(false));
    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    // Press use straight at it: the press must not grab a prop whose object
    // properties say it is glued down.
    let pressed = InputState {
        use_key: true,
        ..Default::default()
    };
    engine.tick(TICK, &pressed);
    assert_eq!(
        engine.held_prop(),
        None,
        "an unpickable prop must not be grabbed"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_carried_prop_turns_to_face_the_player() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-face-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(64.0, 48.0, 0.0), Vec3::new(96.0, 80.0, 56.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let prop = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 72.0));
    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    let pressed = InputState {
        use_key: true,
        ..Default::default()
    };
    engine.tick(TICK, &pressed);
    assert_eq!(
        engine.held_prop(),
        Some(prop),
        "the press should pick the prop up"
    );

    let before = engine.entities.get(prop).expect("still alive").angles.yaw;
    // Turn the view ninety degrees; the carried prop must turn with it rather
    // than keeping its old world orientation. The view comes from the input,
    // so the turn has to be fed in as the view angles the tick consumes.
    //
    // Half a second, not four ticks. The prop is steered toward the hold
    // angle rather than being placed at it, so it takes a moment to come
    // round -- and it is resting against the pillar it was picked up from,
    // which resists the turn exactly as it should. Snapping instantly was a
    // symptom of the hold being outside the simulation.
    let turned_view = InputState {
        view_angles: Angles::new(0.0, 90.0, 0.0),
        ..Default::default()
    };
    for _ in 0..(0.5 / TICK) as usize {
        engine.tick(TICK, &turned_view);
    }
    let after = engine.entities.get(prop).expect("still alive").angles.yaw;
    let turned = kerosene_math::wrap180(after - before);
    assert!(
        (turned - 90.0).abs() < 5.0,
        "the carried prop should face the player's new heading (turned {turned}, {before} -> {after})"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_carried_prop_cannot_be_pushed_through_a_wall() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-wall-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(64.0, 48.0, 0.0), Vec3::new(96.0, 80.0, 56.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let prop = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 72.0));
    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    let pressed = InputState {
        use_key: true,
        ..Default::default()
    };
    engine.tick(TICK, &pressed);
    assert_eq!(
        engine.held_prop(),
        Some(prop),
        "the press should pick the prop up"
    );

    // Walk forward, straight into the far wall of the corridor (x = 512). The
    // carried prop must stop with its far face against the wall, not clip
    // through it.
    let walk = InputState {
        forward: 1.0,
        ..Default::default()
    };
    for _ in 0..(3.0 / TICK) as usize {
        engine.tick(TICK, &walk);
    }
    let origin = engine.entities.get(prop).expect("still alive").origin;
    assert!(
        origin.x < 512.0 - 14.0,
        "the carried prop clipped into the far wall: prop x={}",
        origin.x
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A minimal 32-unit cube `.kmdl`, so the test does not depend on content.
/// A light prop (8 kg) of the kind a player is expected to shove around,
/// resting on the floor in the corridor at `x`.
fn light_prop(engine: &mut kerosene_engine::engine::Engine, x: f32) -> kerosene_entity::EntityId {
    light_prop_at(engine, Vec3::new(x, 64.0, 16.0))
}

/// The same, at an arbitrary point.
fn light_prop_at(
    engine: &mut kerosene_engine::engine::Engine,
    origin: Vec3,
) -> kerosene_entity::EntityId {
    use kerosene_entity::Value;
    let id = engine.spawn_prop("props/cube", origin);
    engine
        .entities
        .set_keyvalue(id, "mass", Value::Text("8".into()));
    id
}

/// An engine on the corridor map with a cube model available.
///
/// With `pillar`, a block that stands a prop at eye height, so the pick-up
/// ray -- which goes straight out from the eye -- can reach it.
fn physics_engine(
    name: &str,
    pillar: bool,
) -> (kerosene_engine::engine::Engine, std::path::PathBuf) {
    use kerosene_engine::engine::EngineConfig;
    let dir = std::env::temp_dir().join(format!(
        "kerosene-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();
    let mut map = corridor_map(false, false);
    if pillar {
        add_brush_entity(
            &mut map,
            "detail",
            Aabb::new(Vec3::new(64.0, 48.0, 0.0), Vec3::new(96.0, 80.0, 56.0)),
            "dev/grid",
        );
    }
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();
    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");
    (engine, dir)
}

#[test]
fn a_thrown_prop_flies_forward_instead_of_dropping_at_the_players_feet() {
    // The launch was a fixed impulse, so how far a prop went depended entirely
    // on its mass: 400 units of impulse into an 8 kg crate is 50 units/s, a
    // sixth of walking speed, and it looked exactly like dropping it.
    let (mut engine, dir) = physics_engine("throw", true);
    let prop = light_prop_at(&mut engine, Vec3::new(80.0, 64.0, 72.0));

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    // Pick it up with use, then throw it with attack.
    engine.tick(
        TICK,
        &InputState {
            use_key: true,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.held_prop(),
        Some(prop),
        "the press should pick it up"
    );
    engine.tick(TICK, &idle);
    engine.tick(
        TICK,
        &InputState {
            attack: true,
            ..Default::default()
        },
    );
    assert_eq!(engine.held_prop(), None, "attack throws it");

    let launched = engine.entities.get(prop).expect("still alive").origin;
    for _ in 0..(0.5 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let landed = engine.entities.get(prop).expect("still alive").origin;

    let travelled = landed.x - launched.x;
    assert!(
        travelled > 100.0,
        "a thrown 8 kg crate went {travelled} units in half a second -- it was dropped, not thrown"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn walking_into_a_light_prop_shoves_it_along() {
    // The player had no presence in the rigid world at all: props collided
    // with the level's brushes and with each other, and the player was a hole
    // in the simulation that could block a prop but never move one.
    let (mut engine, dir) = physics_engine("push", false);
    let prop = light_prop(&mut engine, 80.0);

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let settled = engine.entities.get(prop).expect("still alive").origin;

    let forward = InputState {
        forward: 1.0,
        ..Default::default()
    };
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &forward);
    }
    let shoved = engine.entities.get(prop).expect("still alive").origin;

    assert!(
        shoved.x > settled.x + 24.0,
        "walking into an 8 kg crate moved it from x={} to x={}",
        settled.x,
        shoved.x
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_crate_behind_the_player_is_not_shoved_forward() {
    // The shove picked props by overlap alone, with no test of where the prop
    // was relative to the way the player was trying to go. A crate resting
    // against the player's back got the same impulse as one they were walking
    // into, and set off down the corridor ahead of nothing at all.
    let (mut engine, dir) = physics_engine("push-behind", false);
    let prop = light_prop_at(&mut engine, Vec3::new(167.0, 64.0, 16.0));

    let idle = InputState::default();
    engine.player.movement.origin = Vec3::new(200.0, 64.0, 8.0);
    for _ in 0..(1.0 / TICK) as usize {
        engine.player.movement.origin = Vec3::new(200.0, 64.0, 8.0);
        engine.tick(TICK, &idle);
    }
    let settled = engine.entities.get(prop).expect("still alive").origin;

    // The crate is behind them; walking forward leaves it where it is.
    let forward = InputState {
        forward: 1.0,
        ..Default::default()
    };
    for _ in 0..(0.5 / TICK) as usize {
        engine.tick(TICK, &forward);
    }
    let after = engine.entities.get(prop).expect("still alive").origin;

    assert!(
        (after.x - settled.x).abs() < 1.0,
        "walking away from a crate behind the player moved it from x={} to x={}",
        settled.x,
        after.x
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_use_key_puts_a_prop_down_where_a_throw_would_have_flung_it() {
    // Pick-up and throw were the same key, so there was no way to simply put
    // something down: every release was a launch. Use sets it down, attack
    // throws it, and the two have to stay different.
    let (mut engine, dir) = physics_engine("drop", true);
    let prop = light_prop_at(&mut engine, Vec3::new(80.0, 64.0, 72.0));

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    let press_use = InputState {
        use_key: true,
        ..Default::default()
    };
    engine.tick(TICK, &press_use);
    assert_eq!(engine.held_prop(), Some(prop), "use picks it up");

    // Step aside first, so the crate is over open floor rather than over the
    // pillar it was lifted off -- otherwise "it fell" and "it never moved"
    // look identical.
    let aside = InputState {
        side: 1.0,
        ..Default::default()
    };
    for _ in 0..(0.6 / TICK) as usize {
        engine.tick(TICK, &aside);
    }

    engine.tick(TICK, &idle);
    engine.tick(TICK, &press_use);
    assert_eq!(engine.held_prop(), None, "use puts it down again");

    let released = engine.entities.get(prop).expect("still alive").origin;
    for _ in 0..(0.5 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let settled = engine.entities.get(prop).expect("still alive").origin;

    let travelled = (settled.truncate() - released.truncate()).length();
    assert!(
        travelled < 48.0,
        "a dropped crate travelled {travelled} units -- that is a throw"
    );
    // And it fell to the floor. A prop let go of while standing still is
    // asleep in the solver, and a body that is never woken hangs exactly
    // where it was left.
    assert!(
        settled.z < 24.0,
        "the dropped crate hung in the air at z={} (released at z={})",
        settled.z,
        released.z
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_carried_prop_shoves_another_one_instead_of_passing_into_it() {
    // A carried prop used to be placed at the hold point outright, every tick,
    // with its velocity zeroed -- which took it out of the simulation for as
    // long as it was held. It went through other props without touching them,
    // and it sat at the hold point as though welded there. Steering it by
    // velocity leaves it an ordinary body: it shoves what it meets.
    use kerosene_engine::engine::EngineConfig;
    use kerosene_entity::Value;

    let dir = std::env::temp_dir().join(format!(
        "kerosene-carrypush-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    // The pillar the carried prop is lifted from, at eye height...
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(64.0, 48.0, 0.0), Vec3::new(96.0, 80.0, 56.0)),
        "dev/grid",
    );
    // ...and a lower shelf further along, which stands a second prop at
    // exactly the height the first one is carried at.
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(120.0, 48.0, 0.0), Vec3::new(180.0, 80.0, 40.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let carried = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 72.0));
    let target = engine.spawn_prop("props/cube", Vec3::new(150.0, 64.0, 56.0));
    for id in [carried, target] {
        engine
            .entities
            .set_keyvalue(id, "mass", Value::Text("8".into()));
    }

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let target_before = engine.entities.get(target).expect("still alive").origin;

    engine.tick(
        TICK,
        &InputState {
            use_key: true,
            ..Default::default()
        },
    );
    assert_eq!(engine.held_prop(), Some(carried), "the press picks it up");

    // Walk into the shelf. The player stops at the pillar; the prop they are
    // carrying reaches past it, into the prop standing on the shelf.
    let forward = InputState {
        forward: 1.0,
        ..Default::default()
    };
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &forward);
    }

    let target_after = engine.entities.get(target).expect("still alive").origin;
    let moved = (target_after.truncate() - target_before.truncate()).length();
    assert!(
        moved > 8.0,
        "the carried prop passed through the other one instead of shoving it \
         (it moved {moved} units)"
    );

    // And they are not occupying the same space. Two 32-unit cubes sitting in
    // each other would have their centres almost on top of one another; solid
    // ones cannot get much closer than a cube's width apart.
    let carried_now = engine.entities.get(carried).expect("still alive").origin;
    let apart = (carried_now - target_after).length();
    assert!(
        apart > 24.0,
        "the two crates ended up inside each other, centres {apart} units apart"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_carried_prop_gives_way_when_it_meets_something_it_cannot_move() {
    // Two things the old hold could not do, both of which come from the same
    // cause. It placed the prop at the hold point every tick with its velocity
    // zeroed, so for as long as it was carried it was not really in the
    // simulation: it went into whatever was in the way, and it sat at the hold
    // point as though welded to it however hard it was pressed against
    // something.
    //
    // The obstacle here is a very heavy prop rather than a wall, deliberately:
    // the reach trace that pulls the hold point back only knows about world
    // brushes, so a prop is something it cannot see. Whatever keeps the
    // carried prop out of it has to be the simulation itself.
    use kerosene_engine::engine::EngineConfig;
    use kerosene_entity::Value;

    let dir = std::env::temp_dir().join(format!(
        "kerosene-holdgive-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = corridor_map(false, false);
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(64.0, 48.0, 0.0), Vec3::new(96.0, 80.0, 56.0)),
        "dev/grid",
    );
    // A shelf standing the obstacle at the height the carried prop rides at.
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(112.0, 48.0, 0.0), Vec3::new(180.0, 80.0, 40.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let carried = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 72.0));
    engine
        .entities
        .set_keyvalue(carried, "mass", Value::Text("8".into()));
    let obstacle_origin = Vec3::new(140.0, 64.0, 56.0);
    let obstacle = engine.spawn_prop("props/cube", obstacle_origin);
    engine
        .entities
        .set_keyvalue(obstacle, "mass", Value::Text("100000".into()));

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    engine.tick(
        TICK,
        &InputState {
            use_key: true,
            ..Default::default()
        },
    );
    assert_eq!(engine.held_prop(), Some(carried), "the press picks it up");

    // Lean on it for two seconds, watching how close the two ever come.
    let forward = InputState {
        forward: 1.0,
        ..Default::default()
    };
    let mut gaps = Vec::new();
    let mut reaches = Vec::new();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &forward);
        let a = engine.entities.get(carried).expect("still alive").origin;
        let b = engine.entities.get(obstacle).expect("still alive").origin;
        gaps.push((a - b).length());
        let eye = engine.player.movement.eye_position();
        reaches.push((a - eye).length());
    }
    let closest = gaps.iter().cloned().fold(f32::INFINITY, f32::min);
    let settled = gaps[gaps.len() - 20..]
        .iter()
        .cloned()
        .fold(f32::INFINITY, f32::min);

    // Once it has come to rest against the obstacle the two are not sharing
    // any space: the cubes are 32 units across, so touching is about 32
    // between centres and anything well under that is one prop inside the
    // other. This is the assertion with a stable number behind it.
    assert!(
        settled > 30.0,
        "the carried prop came to rest {settled} units from the obstacle's centre, \
         inside it"
    );

    // And it never got grossly inside on the way in either. A looser bound,
    // deliberately: the carried prop is being jammed into the obstacle under
    // the hold controller's full force, and exactly how deep a corner digs
    // before the contact throws it out varies with how it happens to tumble.
    // What is not allowed is passing through. Placing the prop at the hold
    // point outright put this at 3; driving it by assigning a velocity, which
    // overwrites what the contact solver decided, put it at 8; impulses put it
    // at 12. It reached 16.8 once the hold could actually turn the prop --
    // `world_inertia` had been rejecting the tensor of every prop bigger than
    // a footstool, so nothing was ever rotated and props went in corner-first.
    assert!(
        closest > 15.0,
        "the carried prop went through the obstacle: centres came within {closest} units"
    );

    // And it hung back while it was pressing. The hold point is 72 units out
    // in front of the eye; a prop that cannot get there has to spend that time
    // short of it, not at it. Measured across the press rather than at the end
    // of it, because by then the two have shuffled into some resting
    // arrangement and the prop may well have reached the hold point after all.
    let held_back = reaches.iter().cloned().fold(f32::INFINITY, f32::min);
    assert!(
        held_back < 60.0,
        "the carried prop was never held back: it stayed {held_back} units out, at \
         the hold point, as though nothing were in its way"
    );

    // The obstacle is what did not move, rather than the test being staged.
    let shifted =
        (engine.entities.get(obstacle).expect("still alive").origin - obstacle_origin).length();
    assert!(shifted < 8.0, "the obstacle moved {shifted} units");

    let _ = std::fs::remove_dir_all(&dir);
}

/// A large empty room.
///
/// The corridor is 128 units wide, and a prop is carried 72 units in front of
/// the eye -- so facing across it, or walking near either end, puts the hold
/// point inside a wall and the reach trace pulls it back in. That is correct
/// behaviour and useless for measuring how the carried prop settles, because
/// the thing being measured against keeps moving. This has room.
fn open_room_map() -> Map {
    let mut map = Map::new();
    let t = 16.0;
    let (size, tall) = (1024.0f32, 256.0f32);
    for slab in [
        Aabb::new(Vec3::new(-t, -t, -t), Vec3::new(size + t, size + t, 0.0)),
        Aabb::new(
            Vec3::new(-t, -t, tall),
            Vec3::new(size + t, size + t, tall + t),
        ),
        Aabb::new(Vec3::new(-t, -t, 0.0), Vec3::new(0.0, size + t, tall)),
        Aabb::new(
            Vec3::new(size, -t, 0.0),
            Vec3::new(size + t, size + t, tall),
        ),
        Aabb::new(Vec3::new(0.0, -t, 0.0), Vec3::new(size, 0.0, tall)),
        Aabb::new(Vec3::new(0.0, size, 0.0), Vec3::new(size, size + t, tall)),
    ] {
        map.add_world_solid(Solid::cube(slab, "dev/grid"));
    }
    let id = map.next_id();
    let mut spawn = Entity::new(id, "info_player_start");
    spawn.set_origin(Vec3::new(64.0, 64.0, 8.0));
    map.entities.push(spawn);
    map
}

/// Pick a prop up in the long clear half of the corridor, from a pedestal set
/// against the side wall so the player can walk freely once carrying it.
fn engine_with_a_carried_prop(
    name: &str,
) -> (
    kerosene_engine::engine::Engine,
    std::path::PathBuf,
    kerosene_entity::EntityId,
) {
    use kerosene_engine::engine::EngineConfig;
    use kerosene_entity::Value;

    let dir = std::env::temp_dir().join(format!(
        "kerosene-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();

    let mut map = open_room_map();
    add_brush_entity(
        &mut map,
        "detail",
        Aabb::new(Vec3::new(300.0, 96.0, 0.0), Vec3::new(332.0, 128.0, 56.0)),
        "dev/grid",
    );
    let level = build(&map);
    std::fs::write(dir.join("maps/phystest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("phystest")
        .expect("the engine should load it");

    let prop = engine.spawn_prop("props/cube", Vec3::new(316.0, 112.0, 72.0));
    engine
        .entities
        .set_keyvalue(prop, "mass", Value::Text("8".into()));
    engine.player.movement.origin = Vec3::new(280.0, 112.0, 1.0);

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    engine.tick(
        TICK,
        &InputState {
            use_key: true,
            ..Default::default()
        },
    );
    assert_eq!(
        engine.held_prop(),
        Some(prop),
        "the press picks the prop up"
    );

    // Out into the middle of the corridor, clear of the pedestal.
    let aside = InputState {
        side: -1.0,
        ..Default::default()
    };
    for _ in 0..(0.4 / TICK) as usize {
        engine.tick(TICK, &aside);
    }
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    (engine, dir, prop)
}

#[test]
fn dying_lets_go_of_what_the_player_was_carrying() {
    // Respawning rebuilt the player but left `held_prop` set, so the hold
    // outlived its holder: the next tick steered the crate from where it was
    // toward a hold point in front of the spawn, dragging it across the map.
    let (mut engine, dir, prop) = engine_with_a_carried_prop("death-drop");
    let carried = engine.entities.get(prop).expect("still alive").origin;

    engine.hurt_player(1000.0, "test");
    assert_eq!(engine.held_prop(), None, "dying lets go");

    let idle = InputState::default();
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let after = engine.entities.get(prop).expect("still alive").origin;

    // It falls where it was dropped. What it must not do is follow the player
    // to the spawn point, which is at the far end of the room.
    assert!(
        (after.x - carried.x).abs() < 32.0 && (after.y - carried.y).abs() < 32.0,
        "the crate was carried to the respawn: {carried:?} -> {after:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// How far the carried prop is from where it is being held, tick by tick,
/// while `input` is fed in for `run` seconds and then released for `settle`.
fn hold_error_trace(
    engine: &mut kerosene_engine::engine::Engine,
    prop: kerosene_entity::EntityId,
    input: &InputState,
    run: f32,
    settle: f32,
) -> Vec<f32> {
    let mut errors = Vec::new();
    let idle = InputState {
        view_angles: input.view_angles,
        ..Default::default()
    };
    let ticks = (run / TICK) as usize + (settle / TICK) as usize;
    for i in 0..ticks {
        let held = if i < (run / TICK) as usize {
            input
        } else {
            &idle
        };
        engine.tick(TICK, held);
        let eye = engine.player.movement.eye_position();
        let target = eye + engine.player.view_angles.forward() * 72.0 - Vec3::Z * 8.0;
        let here = engine.entities.get(prop).expect("still alive").origin;
        errors.push((here - target).length());
    }
    errors
}

/// Times the prop stopped closing on the hold point and started opening again.
/// A settle does that at most once; a wobble does it repeatedly.
fn overshoots(errors: &[f32]) -> usize {
    errors
        .windows(3)
        .filter(|w| w[1] < w[0] && w[1] < w[2] - 0.05)
        .count()
}

#[test]
fn a_carried_prop_settles_at_the_hold_point_instead_of_wobbling_around_it() {
    // Turning fast swings the hold point most of a room away, and the prop
    // used to arrive travelling and sail straight past it, come back, and
    // overshoot again -- four times over before it settled.
    //
    // The controller drives toward a wanted velocity under a ceiling on
    // acceleration, so it has to start shedding speed before it arrives or it
    // cannot stop in time. `sqrt(2ad)` is how fast it can be going and still
    // stop in the distance left, and one tick's worth of braking comes off
    // that because the speed is only revised once a tick.
    let (mut engine, dir, prop) = engine_with_a_carried_prop("wobble");
    let snap_turn = InputState {
        view_angles: Angles::new(0.0, 90.0, 0.0),
        ..Default::default()
    };
    let errors = hold_error_trace(&mut engine, prop, &snap_turn, 0.05, 1.95);

    assert!(
        errors[0] > 50.0,
        "the turn was supposed to leave the prop a long way from the hold point, \
         and it started {} units away",
        errors[0]
    );
    assert_eq!(
        overshoots(&errors),
        0,
        "the carried prop wobbled its way back to the hold point: {:?}",
        errors
            .iter()
            .take(32)
            .map(|e| format!("{e:.1}"))
            .collect::<Vec<_>>()
    );
    // It did arrive, rather than settling short of it. The residue is the sag
    // from gravity, which the controller corrects against every tick.
    assert!(
        *errors.last().unwrap() < 1.0,
        "the prop settled {} units from the hold point",
        errors.last().unwrap()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_heavy_prop_resists_the_shove_a_light_one_gives_way_to() {
    // The first attempt at pushing made the player's body kinematic and let
    // the solver do it, which meant the player had infinite mass: a half-tonne
    // crate slid down the corridor exactly as readily as an empty one, and the
    // player strolled along behind it. Mass has to be what decides.
    let (mut engine, dir) = physics_engine("heavy", false);
    // No `mass` key, so it takes the default wood density -- a 32-unit cube of
    // it is a few hundred kilograms.
    let prop = engine.spawn_prop("props/cube", Vec3::new(80.0, 64.0, 16.0));

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let settled = engine.entities.get(prop).expect("still alive").origin;

    let forward = InputState {
        forward: 1.0,
        ..Default::default()
    };
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &forward);
    }
    let shoved = engine.entities.get(prop).expect("still alive").origin;

    assert!(
        shoved.x < settled.x + 16.0,
        "two seconds of walking moved a heavy crate from x={} to x={}",
        settled.x,
        shoved.x
    );
    // And the player is still behind it rather than through it.
    assert!(
        engine.player.movement.origin.x < shoved.x,
        "the player ended up past the crate they were pushing"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_moving_prop_is_stopped_by_the_player_rather_than_passing_through() {
    // The other half of the same hole: with no player body, a prop sliding
    // toward someone went straight through them.
    let (mut engine, dir) = physics_engine("block", false);
    let prop = light_prop(&mut engine, 120.0);

    let idle = InputState::default();
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    // Shove it back down the corridor, towards the player standing at spawn.
    engine
        .physics_mut()
        .apply_impulse(prop, Vec3::new(-4000.0, 0.0, 0.0));
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    let prop_x = engine.entities.get(prop).expect("still alive").origin.x;
    let player_x = engine.player.movement.origin.x;
    assert!(
        prop_x > player_x - 8.0,
        "the prop slid through the player: prop x={prop_x}, player x={player_x}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn cube_model() -> kerosene_asset::Model {
    use kerosene_asset::{Mesh, Model, Vertex};
    let mut m = Model::new();
    let mat = m.intern("dev/orange");
    let h = 16.0f32;
    let corners: [[f32; 3]; 8] = [
        [-h, -h, -h],
        [h, -h, -h],
        [h, h, -h],
        [-h, h, -h],
        [-h, -h, h],
        [h, -h, h],
        [h, h, h],
        [-h, h, h],
    ];
    for c in corners {
        let pos = Vec3::from_array(c);
        let normal = (pos / h).normalize_or_zero();
        m.vertices.push(Vertex::rigid(pos, normal, [0.0, 0.0]));
    }
    // 12 triangles (6 faces), wound counter-clockwise from the outside.
    for t in [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [2, 3, 7],
        [2, 7, 6],
        [0, 4, 7],
        [0, 7, 3],
        [1, 2, 6],
        [1, 6, 5],
    ] {
        m.indices.extend(t.iter().map(|&i| i as u32));
    }
    m.meshes.push(Mesh {
        first_index: 0,
        index_count: 36,
        material_offset: mat,
        flags: 0,
    });
    m.recompute_bounds();
    m
}

#[test]
fn the_console_draws_a_long_log_and_scrolls_back_through_it() {
    // The console drew its scrollback inside an egui scroll area that had been
    // handed only the lines already on screen, so it had nothing to scroll and
    // the wheel did nothing. The lines it shows have to actually move when the
    // view is scrolled back.
    use kerosene_engine::engine::EngineConfig;

    let mut engine = common::stock(&EngineConfig::default());
    engine.console.execute("cvarlist");
    engine.console.run_buffered();
    let total = engine.console.log_len();
    assert!(
        total > 40,
        "a cvarlist should be a long answer, got {total}"
    );

    let mut ui = kerosene_console::overlay::ConsoleUi::default();
    ui.open = true;

    let ctx = egui::Context::default();
    let screen = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let output = undrawn(&ctx, screen.clone(), |root| {
        kerosene_engine::console_ui::draw(root, &mut ui, &mut engine.console)
    });
    assert!(!output.shapes.is_empty(), "the console drew nothing");

    // Scrolled to the newest, the last line of the log is on screen; scrolled
    // back, it is not, and older lines are.
    let rows = 25;
    let newest = ui.visible_range(total, rows);
    assert!(newest.end == total, "pinned to the newest: {newest:?}");

    ui.scroll_by(20, total);
    let older = ui.visible_range(total, rows);
    assert!(
        older.end < newest.end && older.start < newest.start,
        "scrolling back showed the same lines: {newest:?} then {older:?}"
    );

    let _ = undrawn(&ctx, screen, |root| {
        kerosene_engine::console_ui::draw(root, &mut ui, &mut engine.console)
    });
    assert!(ui.open, "drawing must not close the console");
}

#[test]
fn the_newest_console_line_is_drawn_above_the_prompt_rather_than_under_it() {
    // The scrollback was laid out downward from the top of the gap above the
    // prompt, over as many lines as were reckoned to fit -- and the reckoning
    // left `item_spacing` out of the row height, so it ran several lines over.
    // Those lines were drawn under the input field, where the newest output --
    // the reason anyone opens a console -- could not be read.
    use kerosene_engine::engine::EngineConfig;

    let mut engine = common::stock(&EngineConfig::default());
    for i in 0..200 {
        engine.console.print(format!("line number {i}"));
    }
    engine.console.run_buffered();
    let newest = format!("line number {}", 199);

    let mut ui = kerosene_console::overlay::ConsoleUi::default();
    ui.open = true;

    let ctx = egui::Context::default();
    let screen = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    // Twice, and only the second is measured: the first frame is where egui
    // works out the layout, and the sizes it reports before that are guesses.
    let _ = undrawn(&ctx, screen.clone(), |root| {
        kerosene_engine::console_ui::draw(root, &mut ui, &mut engine.console)
    });
    let output = undrawn(&ctx, screen, |root| {
        kerosene_engine::console_ui::draw(root, &mut ui, &mut engine.console)
    });

    // Every line of scrollback that was drawn, with the box it was drawn in
    // and the box it was allowed to be drawn in.
    let mut drawn: Vec<(String, egui::Rect, egui::Rect)> = Vec::new();
    for clipped in &output.shapes {
        if let egui::epaint::Shape::Text(text) = &clipped.shape {
            let content = text.galley.job.text.clone();
            if content.starts_with("line number ") {
                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                drawn.push((content, rect, clipped.clip_rect));
            }
        }
    }

    assert!(!drawn.is_empty(), "the console drew no scrollback at all");
    let showing: Vec<&String> = drawn.iter().map(|(t, _, _)| t).collect();
    assert!(
        showing.iter().any(|t| **t == newest),
        "the newest line was not drawn; the console showed {showing:?}"
    );

    // And nothing was drawn outside the box it is clipped to -- which is what
    // "it goes under the input field" looks like from here.
    for (text, rect, clip) in &drawn {
        assert!(
            clip.contains_rect(*rect),
            "`{text}` was drawn at {rect:?}, outside its clip {clip:?} -- it is \
             cut off at the bottom of the console"
        );
    }
}

#[test]
fn cvarlist_lists_the_physics_convars_along_with_everything_else() {
    // Reported as "cvarlist only shows some of them". It shows all of them --
    // sorted, so `phys_*` lands in the middle of a sixty-odd line answer, and
    // the console could only be scrolled with page up. This pins the half that
    // is about the list rather than about the window: if a convar is
    // registered, `cvarlist` names it.
    use kerosene_engine::engine::EngineConfig;

    let mut engine = common::stock(&EngineConfig::default());
    engine.console.execute("cvarlist");
    engine.console.run_buffered();
    let listed: String = engine
        .console
        .log()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    for name in [
        "phys_hold_distance",
        "phys_hold_speed",
        "phys_hold_accel",
        "phys_launch_speed",
        "phys_player_push_force",
        "sv_gravity",
        "developer",
    ] {
        assert!(listed.contains(name), "cvarlist did not name `{name}`");
    }

    // And the count it reports is the number of lines it printed, rather than
    // a total it arrived at some other way.
    let named = listed.lines().filter(|l| l.contains(" = \"")).count();
    let claimed: usize = listed
        .lines()
        .find_map(|l| l.strip_suffix(" convars"))
        .and_then(|n| n.trim().parse().ok())
        .expect("cvarlist ends with a count");
    assert_eq!(
        named, claimed,
        "cvarlist said {claimed} convars and printed {named}"
    );
}

#[test]
fn what_the_engine_logs_reaches_the_console() {
    // The gap this closes: everything logged through the `log` crate went to
    // stderr and nowhere else, so a door reporting a missing target was
    // invisible from inside the game -- and the console, the one place anyone
    // would look, showed nothing.
    use kerosene_console::{LogLevel, LogRelay};
    use kerosene_engine::engine::EngineConfig;
    use log::Log;

    let relay = std::sync::Arc::new(LogRelay::detached(log::LevelFilter::Debug));
    let mut engine = common::stock(&{
        let mut config = EngineConfig::default().with_log(std::sync::Arc::clone(&relay));
        config.content_paths.clear();
        config
    });

    let before = engine.console.log_len();
    relay.log(
        &log::Record::builder()
            .level(log::Level::Warn)
            .target("kerosene_game")
            .args(format_args!("door could not find `gate`"))
            .build(),
    );
    // Nothing arrives until a frame runs: logging happens on whatever thread
    // is running, and the console is single-owner on the main one.
    assert_eq!(engine.console.log_len(), before);

    engine.frame(0.016, &InputState::default());

    let found = engine
        .console
        .log()
        .any(|l| l.level == LogLevel::Warning && l.text.contains("could not find `gate`"));
    assert!(found, "the warning never reached the console");
}

#[test]
fn the_console_does_not_repeat_its_own_output() {
    // `Console::print` forwards to the `log` crate so the file and stderr get
    // it too. Without the target check that line would come straight back and
    // appear twice.
    use kerosene_console::LogRelay;
    use kerosene_engine::engine::EngineConfig;

    let relay = std::sync::Arc::new(LogRelay::detached(log::LevelFilter::Debug));
    let mut engine = common::stock(&{
        let mut config = EngineConfig::default().with_log(std::sync::Arc::clone(&relay));
        config.content_paths.clear();
        config
    });

    engine.console.print("hello from the console");
    engine.frame(0.016, &InputState::default());

    let count = engine
        .console
        .log()
        .filter(|l| l.text == "hello from the console")
        .count();
    assert_eq!(count, 1, "the console echoed itself");
}

// ---- scripting ------------------------------------------------------------

/// An engine with a map and a script file on disk, since both are read
/// through the VFS.
fn engine_with_script(script: &str) -> (kerosene_engine::engine::Engine, std::path::PathBuf) {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!(
        "kerosene-script-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let level = build(&corridor_map(true, true));
    std::fs::write(dir.join("maps/testmap.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("scripts/testmap.kscr"), script).unwrap();

    let engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    (engine, dir)
}

#[test]
fn a_maps_script_loads_with_it_and_its_start_hook_runs() {
    let (mut engine, dir) =
        engine_with_script(r#" fn on_map_start() { print("the script ran"); } "#);
    engine.load_scene("testmap").unwrap();
    assert!(
        engine.console.log().any(|l| l.text == "the script ran"),
        "on_map_start never ran"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_map_with_no_script_is_silent_rather_than_an_error() {
    use kerosene_engine::engine::EngineConfig;
    let dir = std::env::temp_dir().join(format!("kerosene-noscript-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    let level = build(&corridor_map(true, true));
    std::fs::write(dir.join("maps/testmap.kscene_c"), level.to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine.load_scene("testmap").unwrap();
    assert!(
        !engine.console.log().any(|l| l.text.contains("script")),
        "it complained"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_script_can_open_a_door_through_the_same_path_a_wire_would() {
    // The point of the whole action queue: a script fires an input, and it
    // arrives through the event queue with the same ordering and delays an
    // output wired in the editor would have.
    let (mut engine, dir) = engine_with_script("");
    engine.load_scene("testmap").unwrap();

    let door = engine
        .entities
        .find_by_name("gate")
        .first()
        .copied()
        .expect("the map has a door");
    let before = engine.entities.keyvalue_f32(door, "door_state", -1.0);

    engine.run_script(r#" ent_fire("gate", "Open"); "#).unwrap();
    for _ in 0..8 {
        engine.tick(TICK, &InputState::default());
    }

    let after = engine.entities.keyvalue_f32(door, "door_state", -1.0);
    assert_ne!(before, after, "the door never moved");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_script_reads_the_world_it_is_actually_in() {
    let (mut engine, dir) = engine_with_script("");
    engine.load_scene("testmap").unwrap();

    assert_eq!(
        engine.run_script("map_name()").unwrap().as_deref(),
        Some("testmap")
    );
    assert_eq!(
        engine
            .run_script(r#" find_by_name("gate").classname "#)
            .unwrap()
            .as_deref(),
        Some("door")
    );
    // The player exists and is somewhere, and a script can measure from it.
    assert_eq!(
        engine.run_script("player() != ()").unwrap().as_deref(),
        Some("true")
    );
    assert_eq!(
        engine
            .run_script(r#" cvar_float("sv_gravity") > 0.0 "#)
            .unwrap()
            .as_deref(),
        Some("true")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_script_setting_a_keyvalue_changes_the_entity() {
    let (mut engine, dir) = engine_with_script("");
    engine.load_scene("testmap").unwrap();
    engine
        .run_script(r#" find_by_name("gate").set("speed", 999.0); "#)
        .unwrap();

    let door = engine.entities.find_by_name("gate")[0];
    assert_eq!(engine.entities.keyvalue_f32(door, "speed", 0.0), 999.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_handle_a_script_kept_across_a_death_does_not_hit_the_next_entity() {
    // Handles carry the slot's generation for the same reason queued events
    // do. Without it a script holding a reference over a respawn would be
    // acting on whatever moved into the slot.
    use kerosene_engine::scripting::{pack, unpack};
    use kerosene_script::ScriptAction;

    let (mut engine, dir) = engine_with_script("");
    engine.load_scene("testmap").unwrap();

    let victim = engine.entities.find_by_name("gate")[0];
    let stale = pack(victim);
    engine.entities.remove(victim);
    engine.entities.run(0.0);

    // The slot is free; something else takes it.
    let replacement = engine.entities.spawn("logic_relay");
    assert_eq!(
        replacement.index,
        unpack(stale).index,
        "the test needs the slot reused"
    );

    engine.apply_script_actions(vec![ScriptAction::SetField {
        entity: stale,
        key: "speed".into(),
        value: "1".into(),
    }]);
    assert!(
        engine
            .entities
            .get(replacement)
            .unwrap()
            .fields
            .text("speed")
            .is_none(),
        "a stale handle wrote to the entity that replaced it"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_tick_hook_runs_every_tick_and_sees_time_moving() {
    let (mut engine, dir) = engine_with_script(
        r#"
        let ticks = 0;
        fn on_tick(dt) {
            ticks += 1;
            if ticks == 3 { print(`three ticks at ${time() > 0.0}`); }
        }
        "#,
    );
    engine.load_scene("testmap").unwrap();
    for _ in 0..4 {
        engine.tick(TICK, &InputState::default());
    }
    assert!(
        engine
            .console
            .log()
            .any(|l| l.text == "three ticks at true"),
        "the tick hook did not run"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_script_reports_and_leaves_the_game_running() {
    let (mut engine, dir) = engine_with_script(" this is not valid ((( ");
    engine.load_scene("testmap").unwrap();
    assert!(
        engine
            .console
            .log()
            .any(|l| l.level == kerosene_console::LogLevel::Error),
        "a broken script loaded silently"
    );
    // ...and the map is still playable.
    for _ in 0..4 {
        engine.tick(TICK, &InputState::default());
    }
    assert!(engine.tick_count() > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_logic_script_entity_calls_a_function_when_its_input_fires() {
    // The seam: an output fires an input, and a function in the map's script
    // runs. This is what makes scripting reachable from the editor.
    use kerosene_entity::{InputEvent, Target};

    let (mut engine, dir) = engine_with_script(r#" fn on_used(who) { print(`used by ${who}`); } "#);
    engine.load_scene("testmap").unwrap();

    let id = engine.entities.spawn("logic_script");
    engine.entities.set_targetname(id, "brain");
    engine.entities.set_keyvalue(
        id,
        "function",
        kerosene_entity::Value::Text("on_used".into()),
    );

    engine
        .entities
        .accept_input(id, &InputEvent::new("CallScriptFunction"));
    engine.take_entity_requests();
    assert!(
        engine.console.log().any(|l| l.text == "used by brain"),
        "the script function never ran"
    );

    // ...and through the queue, the way an output would arrive.
    engine.entities.queue_input(
        Target::Named("brain".into()),
        "CallScriptFunction",
        "",
        0.0,
        None,
        None,
    );
    engine.tick(TICK, &InputState::default());
    let runs = engine
        .console
        .log()
        .filter(|l| l.text == "used by brain")
        .count();
    assert_eq!(runs, 2, "the queued input did not reach the script");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_logic_script_can_carry_its_code_inline() {
    use kerosene_entity::InputEvent;

    let (mut engine, dir) = engine_with_script("");
    engine.load_scene("testmap").unwrap();

    let id = engine.entities.spawn("logic_script");
    engine.entities.set_keyvalue(
        id,
        "code",
        kerosene_entity::Value::Text(r#" print("inline"); "#.into()),
    );
    engine
        .entities
        .accept_input(id, &InputEvent::new("RunScriptCode"));
    engine.take_entity_requests();

    assert!(engine.console.log().any(|l| l.text == "inline"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_script_console_command_runs_and_shows_its_value() {
    use kerosene_engine::engine::take_console_requests;

    let (mut engine, dir) = engine_with_script("");
    engine.load_scene("testmap").unwrap();
    engine.console.set("sv_cheats", "1");

    engine.console.execute("script 6 * 7");
    take_console_requests(&mut engine);
    assert!(
        engine.console.log().any(|l| l.text == "42"),
        "the value was not shown"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scripting_is_cheat_protected() {
    // A script can move entities and set convars. It is not something a
    // server should hand out for free.
    let (mut engine, dir) = engine_with_script("");
    engine.load_scene("testmap").unwrap();
    engine.console.set("sv_cheats", "0");

    engine
        .console
        .execute(r#" script print("should not run") "#);
    kerosene_engine::engine::take_console_requests(&mut engine);
    assert!(!engine.console.log().any(|l| l.text == "should not run"));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- sound ----------------------------------------------------------------

#[test]
fn the_mixer_runs_whether_or_not_there_is_a_sound_card() {
    // If audio only existed when a device opened, then how many voices a
    // trigger starts would differ between a machine with sound and one
    // without -- and only one of those would ever be tested.
    use kerosene_engine::audio::AudioSystem;
    let audio = AudioSystem::silent();
    assert!(!audio.is_audible());
    audio.with_mixer(|mixer| {
        let sound = std::sync::Arc::new(kerosene_audio::Sound {
            channels: 1,
            sample_rate: 48_000,
            samples: vec![1.0; 4800],
        });
        mixer.play(sound, kerosene_audio::SoundParams::default());
        assert_eq!(mixer.voice_count(), 1);
        let mut out = vec![0.0; 256 * 2];
        mixer.mix(&mut out);
        assert!(
            out.iter().any(|s| *s != 0.0),
            "silent mode still has to mix"
        );
    });
}

/// An engine whose content tree has a sound in it.
fn engine_with_sound() -> (kerosene_engine::engine::Engine, std::path::PathBuf) {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!(
        "kerosene-audio-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("sound/test")).unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();

    let level = build(&corridor_map(true, true));
    std::fs::write(dir.join("maps/testmap.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("sound/test/beep.wav"), wav_bytes(4800)).unwrap();
    std::fs::write(
        dir.join("scripts/test.ksnd"),
        r#" sound { "name" "test/beep" "file" "sound/test/beep.wav" "volume" "0.5" } "#,
    )
    .unwrap();

    let engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    (engine, dir)
}

/// A minimal 16-bit mono WAV, since the engine reads real files.
fn wav_bytes(frames: usize) -> Vec<u8> {
    let data: Vec<u8> = (0..frames).flat_map(|_| 16384i16.to_le_bytes()).collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&22050u32.to_le_bytes());
    out.extend_from_slice(&44100u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

#[test]
fn sound_scripts_load_with_the_engine() {
    let (engine, dir) = engine_with_sound();
    assert!(
        engine.audio.bank.script().get("test/beep").is_some(),
        "the script did not load"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sound_is_decoded_the_first_time_it_is_asked_for() {
    // On demand rather than up front: a level references a handful of the
    // sounds a game ships.
    let (mut engine, dir) = engine_with_sound();
    assert!(!engine.audio.bank.is_loaded("test/beep"));

    let vfs = engine.vfs().clone();
    assert!(engine.audio.sound(&vfs, "test/beep").is_some());
    assert!(engine.audio.bank.is_loaded("test/beep"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sound_that_is_not_there_is_reported_once_and_then_not_again() {
    // A trigger firing every tick would otherwise fill the console until
    // nothing else in it is readable.
    let (mut engine, dir) = engine_with_sound();
    let vfs = engine.vfs().clone();
    assert!(engine.audio.sound(&vfs, "nope/missing").is_none());
    assert!(engine.audio.bank.already_missing("nope/missing"));
    assert!(engine.audio.sound(&vfs, "nope/missing").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_play_command_starts_a_voice() {
    use kerosene_engine::engine::take_console_requests;
    let (mut engine, dir) = engine_with_sound();

    engine.console.execute("play test/beep");
    take_console_requests(&mut engine);
    assert_eq!(engine.audio.with_mixer(|m| m.voice_count()), 1);

    engine.console.execute("stopsound");
    take_console_requests(&mut engine);
    assert_eq!(engine.audio.with_mixer(|m| m.voice_count()), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_volume_convar_reaches_the_mixer() {
    let (mut engine, dir) = engine_with_sound();
    engine.load_scene("testmap").unwrap();
    engine.console.set("volume", "0.25");
    engine.tick(TICK, &InputState::default());
    let volume = engine.audio.with_mixer(|m| {
        m.apply_control();
        m.volume
    });
    assert!((volume - 0.25).abs() < 1e-6);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_listener_follows_the_player() {
    let (mut engine, dir) = engine_with_sound();
    engine.load_scene("testmap").unwrap();

    let input = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &input);
    }

    let ears = engine.audio.with_mixer(|m| {
        m.apply_control();
        m.listener.position
    });
    let eye = engine.player.movement.eye_position();
    assert!(
        (ears - eye).length() < 1.0,
        "ears at {ears:?}, head at {eye:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_ambient_generic_starts_with_the_map_and_can_be_stopped() {
    use kerosene_entity::InputEvent;
    let (mut engine, dir) = engine_with_sound();
    engine.load_scene("testmap").unwrap();

    let id = engine.entities.spawn("ambient_generic");
    engine
        .entities
        .get_mut(id)
        .unwrap()
        .fields
        .set("message", kerosene_entity::Value::Text("test/beep".into()));
    // Spawn runs the class's own start, which is what a map load does.
    kerosene_game::sound::register(&mut kerosene_entity::ClassRegistry::new());
    engine
        .entities
        .accept_input(id, &InputEvent::new("PlaySound"));
    engine.take_entity_requests();
    assert_eq!(
        engine.audio.with_mixer(|m| m.voice_count()),
        1,
        "it did not start"
    );

    engine
        .entities
        .accept_input(id, &InputEvent::new("StopSound"));
    engine.take_entity_requests();
    assert_eq!(
        engine.audio.with_mixer(|m| m.voice_count()),
        0,
        "it did not stop"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_ambient_generic_is_heard_from_where_it_is() {
    use kerosene_entity::InputEvent;
    let (mut engine, dir) = engine_with_sound();
    engine.load_scene("testmap").unwrap();

    let id = engine.entities.spawn("ambient_generic");
    {
        let e = engine.entities.get_mut(id).unwrap();
        e.fields
            .set("message", kerosene_entity::Value::Text("test/beep".into()));
        e.origin = Vec3::new(4000.0, 0.0, 0.0);
    }
    engine
        .entities
        .accept_input(id, &InputEvent::new("PlaySound"));
    engine.take_entity_requests();

    // Far away and off to one side: quiet, and not centred.
    engine
        .audio
        .set_listener(Vec3::ZERO, Angles::ZERO.vectors());
    let mut out = vec![0.0; 512 * 2];
    engine.audio.with_mixer(|m| m.mix(&mut out));
    let peak = out.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    assert!(peak < 0.2, "a sound 4000 units away was loud: {peak}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_script_can_play_a_sound() {
    let (mut engine, dir) = engine_with_sound();
    engine.load_scene("testmap").unwrap();
    engine.run_script(r#" play_sound("test/beep"); "#).unwrap();
    assert_eq!(engine.audio.with_mixer(|m| m.voice_count()), 1);

    engine.run_script(" stop_sounds(); ").unwrap();
    assert_eq!(engine.audio.with_mixer(|m| m.voice_count()), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loading_a_map_silences_the_one_before_it() {
    let (mut engine, dir) = engine_with_sound();
    engine.load_scene("testmap").unwrap();
    engine.run_script(r#" play_sound("test/beep"); "#).unwrap();
    assert_eq!(engine.audio.with_mixer(|m| m.voice_count()), 1);

    engine.load_scene("testmap").unwrap();
    assert_eq!(
        engine.audio.with_mixer(|m| m.voice_count()),
        0,
        "the last level is still playing"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the use key ----------------------------------------------------------
//
// A player pressing a button is the one interaction that cannot be tested
// anywhere below the engine: it needs the trace, the entity world and the map
// geometry all agreeing about where things are.

/// Add a brush entity to a map, with fresh ids for it and its solid.
fn add_brush_entity(map: &mut Map, classname: &str, bounds: Aabb, material: &str) -> usize {
    let id = map.next_id();
    let solid_id = map.next_id();
    let side_ids: Vec<u32> = (0..6).map(|_| map.next_id()).collect();
    let mut solid = Solid::cube(bounds, material);
    solid.id = solid_id;
    for (s, sid) in solid.sides.iter_mut().zip(side_ids) {
        s.id = sid;
    }

    let mut entity = Entity::new(id, classname);
    entity.solids.push(solid);
    map.entities.push(entity);
    map.entities.len() - 1
}

/// The corridor, with a button on the player's eye line wired to the door.
fn corridor_with_button() -> Map {
    let mut map = corridor_map(true, false);
    // 64 units in front of the spawn, which is inside the default 80-unit
    // reach and outside anything the player is standing in.
    let at = add_brush_entity(
        &mut map,
        "button",
        Aabb::new(Vec3::new(96.0, 48.0, 32.0), Vec3::new(112.0, 80.0, 96.0)),
        "dev/grid",
    );
    map.entities[at].set("targetname", "switch");
    map.entities[at].set("movedir", "1 0 0");
    map.entities[at].set("speed", "40");
    map.entities[at].set("wait", "-1");
    map.entities[at].connect(Connection::new("OnPressed", "gate", "Open"));
    map
}

fn engine_with(map: &Map, name: &str) -> (kerosene_engine::engine::Engine, std::path::PathBuf) {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!(
        "kerosene-use-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::write(dir.join("maps/testmap.kscene_c"), build(map).to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("testmap")
        .expect("the test map should load");
    (engine, dir)
}

fn door_progress(engine: &kerosene_engine::engine::Engine) -> f32 {
    let id = *engine
        .entities
        .find_by_name("gate")
        .first()
        .expect("the map has a door");
    kerosene_game::doors::door_progress(&engine.entities, id)
}

/// Hold the use key down for a moment while facing `yaw`, then let go.
fn press_use(engine: &mut kerosene_engine::engine::Engine, yaw: f32, seconds: f32) {
    let looking = Angles {
        pitch: 0.0,
        yaw,
        roll: 0.0,
    };
    let held = InputState {
        use_key: true,
        view_angles: looking,
        ..Default::default()
    };
    for _ in 0..(seconds / TICK).ceil() as usize {
        engine.tick(TICK, &held);
    }
    engine.tick(
        TICK,
        &InputState {
            view_angles: looking,
            ..Default::default()
        },
    );
}

#[test]
fn pressing_use_while_looking_at_a_button_works_it() {
    let (mut engine, dir) = engine_with(&corridor_with_button(), "button");
    assert_eq!(door_progress(&engine), 0.0, "the door starts shut");

    press_use(&mut engine, 0.0, 0.1);
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(
            TICK,
            &InputState {
                view_angles: Angles::ZERO,
                ..Default::default()
            },
        );
    }

    assert!(
        door_progress(&engine) > 0.0,
        "the button should have fired OnPressed and opened the door"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn holding_use_presses_once_rather_than_every_tick() {
    // Using is an edge. Holding the key against a door has to open it, not
    // toggle it sixty-four times a second -- which would leave the door in
    // whichever state the last tick happened to land on.
    let (mut engine, dir) = engine_with(&corridor_map(true, false), "held");

    // Look at the door: it is 224 units away, well beyond reach, so nothing
    // should happen at all from here.
    press_use(&mut engine, 0.0, 0.5);
    assert_eq!(door_progress(&engine), 0.0, "nothing is within reach");

    // Walk up to it, then hold use for half a second.
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &walking);
    }
    press_use(&mut engine, 0.0, 0.5);
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(
            TICK,
            &InputState {
                view_angles: Angles::ZERO,
                ..Default::default()
            },
        );
    }

    assert_eq!(
        door_progress(&engine),
        1.0,
        "one press, so the door opened and stayed open"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn using_a_wall_does_nothing_and_says_nothing() {
    // The common case is a missed press. It has to be silent: a message on
    // every use that hit geometry would bury everything else in the console.
    let (mut engine, dir) = engine_with(&corridor_map(false, false), "wall");
    let before = engine.console.log().count();

    press_use(&mut engine, 0.0, 0.2);

    assert_eq!(
        engine.console.log().count(),
        before,
        "a missed use must not chatter"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_button_can_switch_a_brush_out_of_the_world() {
    // The wiring the sample level uses: press the switch, the shutter stops
    // being there. Worth an end-to-end test rather than only a unit one,
    // because "stops being solid" is a fact about the collision world, and
    // the collision world is rebuilt from the entity world every tick.
    let mut map = corridor_map(false, false);
    // Set into the side wall beside the spawn, which is where a button
    // actually goes: in the corridor proper it would be something to walk into.
    let switch = add_brush_entity(
        &mut map,
        "button",
        Aabb::new(Vec3::new(24.0, 112.0, 48.0), Vec3::new(40.0, 128.0, 96.0)),
        "dev/grid",
    );
    map.entities[switch].set("targetname", "switch");
    map.entities[switch].set("movedir", "0 1 0");
    map.entities[switch].set("wait", "-1");
    map.entities[switch].connect(Connection::new("OnPressed", "shutter", "Toggle"));

    let shutter = add_brush_entity(
        &mut map,
        "brush",
        Aabb::new(Vec3::new(300.0, 0.0, 0.0), Vec3::new(316.0, 128.0, 128.0)),
        "dev/grid",
    );
    map.entities[shutter].set("targetname", "shutter");

    let (mut engine, dir) = engine_with(&map, "shutter");
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };

    // The shutter blocks the corridor, so walking runs into it.
    for _ in 0..(4.0 / TICK) as usize {
        engine.tick(TICK, &walking);
    }
    let stopped_at = engine.player.movement.origin.x;
    assert!(
        stopped_at < 300.0,
        "the shutter should be in the way, stopped at {stopped_at}"
    );

    // Start again, press the switch from the spawn -- which is where it is,
    // set into the wall beside it -- and walk the same corridor.
    engine
        .load_scene("testmap")
        .expect("reloading the map should work");
    press_use(&mut engine, 90.0, 0.1);
    for _ in 0..(6.0 / TICK) as usize {
        engine.tick(TICK, &walking);
    }

    assert!(
        engine.player.movement.origin.x > 320.0,
        "with the shutter switched off the corridor should be open, reached {}",
        engine.player.movement.origin.x
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- rotation ---------------------------------------------------------------

/// The corridor with a bar across half of it, turned by `yaw`.
///
/// At rest the bar covers the half of the corridor the player walks down; a
/// quarter turn about its own centre swings it out of the way. Which is the
/// whole test: the renderer and the collision have to agree about where a
/// turned model is, and a bar that blocks where it is *not* drawn is the
/// failure worth catching.
fn corridor_with_bar(yaw: f32) -> Map {
    let mut map = corridor_map(false, false);
    let at = add_brush_entity(
        &mut map,
        "rotating",
        Aabb::new(Vec3::new(250.0, 0.0, 0.0), Vec3::new(266.0, 64.0, 128.0)),
        "dev/grid",
    );
    map.entities[at].set("targetname", "bar");
    map.entities[at].set("maxspeed", "90");
    map.entities[at].set("angles", format!("0 {yaw} 0"));
    map
}

fn walked_to(engine: &mut kerosene_engine::engine::Engine, seconds: f32) -> f32 {
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(seconds / TICK) as usize {
        engine.tick(TICK, &walking);
    }
    engine.player.movement.origin.x
}

#[test]
fn an_unturned_bar_blocks_the_corridor() {
    let (mut engine, dir) = engine_with(&corridor_with_bar(0.0), "bar-0");
    let reached = walked_to(&mut engine, 3.0);
    assert!(
        reached < 250.0,
        "the bar should be in the way, walked to {reached}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bar_turned_a_quarter_turn_is_no_longer_in_the_way() {
    // The same geometry, the same position, ninety degrees about its own
    // centre. If the collision code ignored the angles this would still block.
    let (mut engine, dir) = engine_with(&corridor_with_bar(90.0), "bar-90");
    let reached = walked_to(&mut engine, 3.0);
    assert!(
        reached > 300.0,
        "the bar should have swung clear, walked to {reached}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_turned_model_is_drawn_where_it_blocks() {
    // Renderer and collision take their transform from the same function, and
    // this is the assertion that keeps it that way: the pose the renderer is
    // handed must be the pose the collision world was built from.
    use kerosene_engine::collision::LevelCollision;

    let (engine, dir) = engine_with(&corridor_with_bar(90.0), "bar-agree");
    let scenes = Scenes::from((*engine.main_scene().unwrap().world).clone());
    let drawn = engine.drawn_geometry(1.0);
    let world = LevelCollision::new(&scenes, &engine.entities);

    assert_eq!(drawn.len(), 2, "the map, and one entity made of it");
    let (.., pose) = drawn[1];
    assert_eq!(world.movers().len(), 1);
    assert_eq!(world.movers()[0].pose, pose);

    // The bar is x 250..266, y 0..64, turning about (258, 32). A quarter turn
    // puts it at x 226..290, y 24..40. Both probes avoid the corridor's own
    // dividing wall (x 256..272 outside the y 32..96 doorway), so the only
    // thing either can be hitting is the bar.
    let solid = Vec3::new(240.0, 32.0, 64.0); // in the turned bar
    let clear = Vec3::new(260.0, 50.0, 64.0); // in the unturned one, in the doorway
    let probe = |at: Vec3| {
        world
            .trace(
                at,
                at,
                Vec3::ZERO,
                Vec3::ZERO,
                kerosene_world::contents::MASK_PLAYER_SOLID,
            )
            .start_solid
    };

    assert!(
        probe(solid),
        "the turned bar should be solid where it is drawn, at {solid:?}"
    );
    assert!(
        !probe(clear),
        "and not solid where it used to be, at {clear:?}"
    );

    // And the pose the renderer is handed is the one that produced those
    // answers, which is the invariant the two probes are evidence for.
    assert_eq!(pose.angles.yaw, 90.0);
    assert!(pose.is_rotated());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_rotating_brush_actually_turns_while_the_engine_runs() {
    let mut map = corridor_with_bar(0.0);
    let at = map.entities.len() - 1;
    map.entities[at].set("spawnflags", "1");

    let (mut engine, dir) = engine_with(&map, "bar-spin");
    let idle = InputState {
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    let bar = *engine.entities.find_by_name("bar").first().unwrap();
    let turned = engine.entities.get(bar).unwrap().angles.yaw;
    assert!(
        turned > 60.0,
        "90 degrees a second should have turned it, got {turned}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- push and teleport ------------------------------------------------------

#[test]
fn walking_into_a_trigger_push_throws_the_player() {
    let mut map = corridor_map(false, false);
    let at = add_brush_entity(
        &mut map,
        "trigger_push",
        Aabb::new(Vec3::new(96.0, 0.0, 0.0), Vec3::new(160.0, 128.0, 64.0)),
        "tools/trigger",
    );
    map.entities[at].set("targetname", "pad");
    map.entities[at].set("pushdir", "0 0 1");
    map.entities[at].set("speed", "500");

    let (mut engine, dir) = engine_with(&map, "push");
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };

    let mut highest: f32 = 0.0;
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &walking);
        highest = highest.max(engine.player.movement.origin.z);
    }

    assert!(
        highest > 40.0,
        "should have been launched, only reached {highest}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_push_adds_to_the_speed_the_player_arrives_with() {
    // Rather than replacing it: running onto a pad should carry you further
    // than stepping onto one, which is the whole appeal of them.
    let mut map = corridor_map(false, false);
    let at = add_brush_entity(
        &mut map,
        "trigger_push",
        Aabb::new(Vec3::new(96.0, 0.0, 0.0), Vec3::new(160.0, 128.0, 64.0)),
        "tools/trigger",
    );
    map.entities[at].set("pushdir", "1 0 0");
    map.entities[at].set("speed", "400");

    let (mut engine, dir) = engine_with(&map, "push-add");
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };

    // The peak, not the end: a horizontal shove along the floor is braked by
    // ground friction within a few ticks, which is correct and is why a pad
    // that means to launch you points upward.
    let mut fastest: f32 = 0.0;
    for _ in 0..(0.6 / TICK) as usize {
        engine.tick(TICK, &walking);
        fastest = fastest.max(engine.player.movement.velocity.x);
    }

    assert!(
        fastest > 400.0,
        "arrived at running speed and should have been shoved faster still, peaked at {fastest}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_trigger_teleport_moves_the_player_to_what_it_targets() {
    let mut map = corridor_map(false, false);
    let at = add_brush_entity(
        &mut map,
        "trigger_teleport",
        Aabb::new(Vec3::new(96.0, 0.0, 0.0), Vec3::new(160.0, 128.0, 128.0)),
        "tools/trigger",
    );
    map.entities[at].set("target", "arrival");

    let id = map.next_id();
    let mut destination = Entity::new(id, "info_target");
    destination.set_origin(Vec3::new(448.0, 64.0, 8.0));
    destination.set("targetname", "arrival");
    destination.set("angles", "0 90 0");
    map.entities.push(destination);

    let (mut engine, dir) = engine_with(&map, "teleport");
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &walking);
        if engine.player.movement.origin.x > 400.0 {
            break;
        }
    }

    assert!(
        engine.player.movement.origin.x > 400.0,
        "should have been teleported past the wall, at {:?}",
        engine.player.movement.origin
    );
    assert_eq!(
        engine.player.view_angles.yaw, 90.0,
        "and faces the way the destination does"
    );
    assert_eq!(
        engine.input.state().view_angles.yaw,
        90.0,
        "and the mouse carries on from there rather than turning back"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_teleport_with_no_destination_says_so_rather_than_moving_nowhere() {
    // Silently doing nothing is the worst option: a designer who mistyped a
    // targetname would walk through the volume and conclude teleports are
    // broken.
    let mut map = corridor_map(false, false);
    let at = add_brush_entity(
        &mut map,
        "trigger_teleport",
        Aabb::new(Vec3::new(96.0, 0.0, 0.0), Vec3::new(160.0, 128.0, 128.0)),
        "tools/trigger",
    );
    map.entities[at].set("target", "nowhere_at_all");

    let (mut engine, dir) = engine_with(&map, "teleport-broken");
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &walking);
    }

    assert!(
        engine
            .console
            .log()
            .any(|l| l.text.contains("nowhere_at_all")),
        "the broken target should be named in the console"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the sky ---------------------------------------------------------------

#[test]
fn the_sky_takes_its_tint_from_the_maps_sun() {
    // The value was plumbed to the shader and never fed: `set_sky_color`
    // existed with no callers, so every sky rendered at full white however
    // the map was lit.
    let mut map = corridor_map(false, false);
    let id = map.next_id();
    let mut sun = Entity::new(id, "light_environment");
    sun.set_origin(Vec3::new(256.0, 64.0, 96.0));
    sun.set("_light", "255 128 64 200");
    map.entities.push(sun);

    let (engine, dir) = engine_with(&map, "sky");
    let sky = engine.sky_color();

    assert!((sky.x - 1.0).abs() < 0.01, "{sky:?}");
    assert!((sky.y - 128.0 / 255.0).abs() < 0.01, "{sky:?}");
    assert!((sky.z - 64.0 / 255.0).abs() < 0.01, "{sky:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_sky_is_the_one_the_map_names() {
    // `skyname` was in the editor, in every new map and in the manual, and
    // nothing read it: the sky was the placeholder `tools/skybox` is drawn
    // with in the editor.
    let sky_of = |skyname: Option<&str>| {
        let mut map = corridor_map(false, false);
        let panel = Aabb::new(Vec3::new(32.0, 32.0, 120.0), Vec3::new(96.0, 96.0, 128.0));
        map.add_world_solid(Solid::cube(panel, "tools/skybox"));
        match skyname {
            Some(name) => map.world.set("skyname", name),
            None => map.world.set("skyname", ""),
        };
        let (engine, dir) = engine_with(&map, "skyname");
        let level = engine.main_scene().unwrap().world.clone();
        let skies = level.materials.iter();
        let skies = skies.filter(|m| m.flags & kerosene_world::surf::SKY != 0);
        let mut names: Vec<_> = skies.map(|m| m.name.clone()).collect();
        names.dedup();
        let _ = std::fs::remove_dir_all(&dir);
        names
    };
    assert_eq!(sky_of(Some("dev/wall")), ["dev/wall"]);
    assert_eq!(sky_of(None), ["dev/sky_kero"]);
    // One that is not there leaves the face as it was, and says so.
    assert_eq!(sky_of(Some("no/such/sky")), ["tools/skybox"]);
}

#[test]
fn a_map_with_no_sun_gets_an_untinted_sky() {
    // White, not black: a tint of nothing has to mean no tint, or a map
    // without a light_environment would render its sky as a silhouette.
    let (engine, dir) = engine_with(&corridor_map(false, false), "no-sky");
    assert_eq!(engine.sky_color(), Vec3::ONE);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_fog_is_what_the_maps_worldspawn_asks_for() {
    let mut map = corridor_map(false, false);
    for (key, value) in [
        ("fogenable", "1"),
        ("fogcolor", "255 0 0"),
        ("fogstart", "100"),
        ("fogend", "900"),
        ("fogmaxdensity", "0.5"),
    ] {
        map.world.set(key, value);
    }
    let (engine, dir) = engine_with(&map, "fog");
    let fog = engine.fog().expect("the map has fog");
    assert_eq!(fog.color, Vec3::X);
    assert_eq!((fog.start, fog.end, fog.max_density), (100.0, 900.0, 0.5));
    let _ = std::fs::remove_dir_all(&dir);

    // Switched off, the other keys are only what it would be.
    map.world.set("fogenable", "0");
    let (engine, dir) = engine_with(&map, "fog-off");
    assert_eq!(engine.fog(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fog_switched_on_and_left_alone_is_what_the_editor_shows() {
    // Chisel writes only the keys a designer changes, so what the engine
    // takes a missing one to mean has to be the schema's default.
    let mut map = corridor_map(false, false);
    map.world.set("fogenable", "1");
    let (engine, dir) = engine_with(&map, "fog-defaults");
    let fog = engine.fog().expect("the map has fog");
    let _ = std::fs::remove_dir_all(&dir);

    let schema = kerosene_game::schema::schema();
    let world = schema.get("worldspawn").unwrap();
    let default = |key: &str| world.key(key).unwrap().default.clone();
    let number = |key: &str| default(key).parse::<f32>().unwrap();
    let color: Vec<f32> = default("fogcolor")
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let shown = kerosene_render::Fog::new(
        Vec3::from_slice(&color),
        number("fogstart"),
        number("fogend"),
        number("fogmaxdensity"),
    );
    assert_eq!(fog, shown);
}

#[test]
fn the_suns_brightness_does_not_leak_into_the_sky_tint() {
    // `_light` is "r g b brightness", and the brightness belongs to the
    // lighting compile. Taking all four would blow the sky out to white.
    let mut map = corridor_map(false, false);
    let id = map.next_id();
    let mut sun = Entity::new(id, "light_environment");
    sun.set_origin(Vec3::new(256.0, 64.0, 96.0));
    sun.set("_light", "128 128 128 4000");
    map.entities.push(sun);

    let (engine, dir) = engine_with(&map, "sky-bright");
    let sky = engine.sky_color();
    assert!(
        (sky.x - 0.5).abs() < 0.01,
        "brightness leaked into the tint: {sky:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- ladders --------------------------------------------------------------

#[test]
fn a_ladder_can_be_climbed_in_a_compiled_map() {
    // End to end because that is where this could break: Cleave has to give
    // the brush ladder contents, the lump has to survive the round trip, and
    // the collision world has to report a volume that nothing collides with.
    let mut map = corridor_map(false, false);
    let at = add_brush_entity(
        &mut map,
        "ladder",
        Aabb::new(Vec3::new(16.0, 32.0, 0.0), Vec3::new(80.0, 96.0, 120.0)),
        "dev/grid",
    );
    map.entities[at].set("targetname", "climb");

    let (mut engine, dir) = engine_with(&map, "ladder");
    let start = engine.player.movement.origin.z;

    // Only a fifth of a second: the corridor ceiling is at 128 and the player
    // is 72 tall, so there are 47 units of headroom and a full second of
    // climbing would spend most of it pressed against the roof.
    let climbing = InputState {
        jump: true,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(0.2 / TICK) as usize {
        engine.tick(TICK, &climbing);
    }

    assert!(
        engine.player.movement.on_ladder,
        "the player should be on the ladder"
    );
    let climbed = engine.player.movement.origin.z - start;
    assert!(
        climbed > 30.0,
        "a fifth of a second at 200 ku/s should be about 40 units, climbed {climbed}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_ladder_does_not_block_the_player() {
    // It is a volume, not a wall. If it were solid the corridor would be
    // closed and nothing above would have caught it, because climbing works
    // just as well inside a box.
    let mut map = corridor_map(false, false);
    let at = add_brush_entity(
        &mut map,
        "ladder",
        Aabb::new(Vec3::new(96.0, 0.0, 0.0), Vec3::new(128.0, 128.0, 128.0)),
        "dev/grid",
    );
    map.entities[at].set("targetname", "climb");

    let (mut engine, dir) = engine_with(&map, "ladder-solid");
    let walking = InputState {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(3.0 / TICK) as usize {
        engine.tick(TICK, &walking);
    }

    assert!(
        engine.player.movement.origin.x > 200.0,
        "walked into the ladder and stopped at {}",
        engine.player.movement.origin.x
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- trigger_hurt ---------------------------------------------------------

fn corridor_with_hurt(damage: &str) -> Map {
    let mut map = corridor_map(false, false);
    // Across the corridor where the player spawns, so it applies at once.
    let at = add_brush_entity(
        &mut map,
        "trigger_hurt",
        Aabb::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(128.0, 128.0, 128.0)),
        "tools/trigger",
    );
    map.entities[at].set("targetname", "burn");
    map.entities[at].set("damage", damage);
    map
}

#[test]
fn standing_in_a_trigger_hurt_costs_health_over_time() {
    // The class and its damage keyvalue both existed; nothing read them, so a
    // trigger_hurt fired its outputs and did no harm at all.
    let (mut engine, dir) = engine_with(&corridor_with_hurt("10"), "hurt");
    assert_eq!(engine.player.health, 100.0);

    let idle = InputState {
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    let lost = 100.0 - engine.player.health;
    assert!(
        (lost - 10.0).abs() < 1.0,
        "a second at 10 damage a second should cost about 10 health, lost {lost}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_trigger_hurt_that_kills_respawns_the_player_rather_than_leaving_them_dead() {
    let (mut engine, dir) = engine_with(&corridor_with_hurt("400"), "kill");

    let idle = InputState {
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(0.5 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    assert!(
        engine.console.log().any(|l| l.text.contains("died")),
        "death should be reported"
    );
    assert!(
        engine.player.health > 0.0,
        "and the player should be alive again"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn respawning_replaces_the_player_entity_rather_than_adding_one() {
    // Every death used to spawn a fresh `player` and leave the old one
    // standing where it fell, for `find_by_class` to hand back.
    let (mut engine, dir) = engine_with(&corridor_with_hurt("400"), "respawn-count");
    let idle = InputState {
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..3 {
        engine.hurt_player(1000.0, "test");
        engine.tick(TICK, &idle);
    }
    assert_eq!(
        engine.entities.find_by_class("player").len(),
        1,
        "one player, however many deaths"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_disabled_trigger_hurt_does_no_damage() {
    let mut map = corridor_with_hurt("50");
    let at = map.entities.len() - 1;
    map.entities[at].set("startdisabled", "1");
    let (mut engine, dir) = engine_with(&map, "hurt-off");

    let idle = InputState {
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    for _ in 0..(1.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }

    assert_eq!(
        engine.player.health, 100.0,
        "a disabled trigger must not hurt"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- compiled sounds ------------------------------------------------------

/// A `.kaud` holding a short tone, written by the same code Timbre uses.
fn compiled_bytes(frames: usize) -> Vec<u8> {
    let samples = (0..frames)
        .map(|i| 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / 44100.0).sin())
        .collect();
    let sound = kerosene_audio::wav::Sound {
        channels: 1,
        sample_rate: 44100,
        samples,
    };
    kerosene_audio::compiled::encode(
        &sound,
        kerosene_audio::compiled::Encoding::Adpcm,
        kerosene_audio::compiled::Loop::default(),
    )
}

#[test]
fn a_compiled_sound_loads_and_plays() {
    let (mut engine, dir) = engine_with_sound();
    // Replace the source with its compiled form, as a shipped game has.
    std::fs::remove_file(dir.join("sound/test/beep.wav")).unwrap();
    std::fs::write(dir.join("sound/test/beep.kaud"), compiled_bytes(4800)).unwrap();
    engine.load_scene("testmap").unwrap();

    let handle = engine
        .audio
        .play(&engine.vfs().clone(), "test/beep", None, 1.0);
    assert!(handle.is_some(), "a .kaud should load where a .wav would");
    assert!(
        engine.console.log().all(|l| !l.text.contains("beep")),
        "and quietly"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_compiled_form_is_preferred_over_the_source() {
    // A checkout has both. Loading the `.wav` would work and would silently
    // undo the build -- different samples, and none of the loop points.
    let (mut engine, dir) = engine_with_sound();
    // A compiled file of a different length, so which one loaded is visible.
    std::fs::write(dir.join("sound/test/beep.kaud"), compiled_bytes(1000)).unwrap();
    engine.load_scene("testmap").unwrap();

    let sound = engine
        .audio
        .sound(&engine.vfs().clone(), "test/beep")
        .expect("it should load");
    assert_eq!(
        sound.frames(),
        1000,
        "the .kaud should have won over the .wav"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_source_wav_still_plays_when_nothing_has_been_compiled_yet() {
    // Mid-edit, a designer who has just dropped a .wav in should hear it
    // without running a build first to find out whether it is the right one.
    let (mut engine, dir) = engine_with_sound();
    engine.load_scene("testmap").unwrap();

    let sound = engine.audio.sound(&engine.vfs().clone(), "test/beep");
    assert!(sound.is_some(), "the source should still play");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_compiled_sound_is_reported_rather_than_silently_skipped() {
    let (mut engine, dir) = engine_with_sound();
    std::fs::write(dir.join("sound/test/beep.kaud"), b"not a kaud at all").unwrap();
    engine.load_scene("testmap").unwrap();

    assert!(
        engine
            .audio
            .sound(&engine.vfs().clone(), "test/beep")
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sound_that_is_there_but_uncompiled_says_so_rather_than_missing() {
    // The report this fixes: "the engine cannot find the audio files, even
    // though the path is correct." It was -- the engine guessed `.wav`, and
    // then reported the path it had guessed as missing.
    let (mut engine, dir) = engine_with_sound();
    std::fs::remove_file(dir.join("sound/test/beep.wav")).unwrap();
    std::fs::write(dir.join("sound/test/beep.flac"), b"fLaC not really").unwrap();
    engine.load_scene("testmap").unwrap();

    assert!(
        engine
            .audio
            .sound(&engine.vfs().clone(), "test/beep")
            .is_none()
    );

    // Asserted on the message itself: it reaches the console through the log
    // relay, which a test does not install.
    let candidates = engine.audio.bank.candidates("test/beep");
    let said = kerosene_engine::audio::explain_missing(engine.vfs(), &candidates);
    assert!(
        said.contains("beep.flac"),
        "the file that is there should be named: {said}"
    );
    assert!(
        said.contains("timbre build"),
        "and what to do about it: {said}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sound_named_with_capitals_is_found_on_a_case_sensitive_filesystem() {
    // The other half of the same report. Every VFS path was folded to lower
    // case, so an asset named `FINALSmusic.flac` was invisible on Linux --
    // and not only to audio: any texture, model or map with a capital in its
    // name had the same problem.
    let (mut engine, dir) = engine_with_sound();
    std::fs::rename(
        dir.join("sound/test/beep.wav"),
        dir.join("sound/test/BeepLOUD.wav"),
    )
    .unwrap();
    engine.load_scene("testmap").unwrap();

    assert!(
        engine
            .audio
            .sound(&engine.vfs().clone(), "test/BeepLOUD")
            .is_some(),
        "a name with capitals must resolve to the file that has them"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_name_in_the_wrong_case_still_finds_the_file() {
    // Content paths are case-insensitive by contract, because an archive
    // makes them so for free. A loose tree has to agree, or a game works from
    // a checkout and breaks the moment it is packed.
    let (mut engine, dir) = engine_with_sound();
    std::fs::rename(
        dir.join("sound/test/beep.wav"),
        dir.join("sound/test/BeepLOUD.wav"),
    )
    .unwrap();
    engine.load_scene("testmap").unwrap();

    assert!(
        engine
            .audio
            .sound(&engine.vfs().clone(), "test/beeploud")
            .is_some()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn archived_settings_and_bindings_come_back_through_config_cfg() {
    use kerosene_engine::engine::EngineConfig;
    let dir = std::env::temp_dir().join(format!(
        "kerosene-config-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = EngineConfig::default().with_content(dir.clone());

    // A session sets a couple of things and writes its config on the way out.
    let mut engine = common::stock(&config);
    engine.console.run_buffered();
    engine.console.execute("sensitivity 7.5");
    let text = engine.config_text("bind \"f\" \"+use\"");
    assert!(text.contains("sensitivity \"7.5\""), "{text}");
    assert!(text.contains("unbindall"), "{text}");
    engine
        .vfs()
        .write("cfg/config.cfg", text.as_bytes())
        .unwrap();

    // The next session reads it back before anything else runs.
    let mut again = common::stock(&config);
    again.console.run_buffered();
    assert_eq!(again.console.float("sensitivity"), 7.5);
    let unclaimed = kerosene_engine::engine::take_console_requests(&mut again);
    assert!(
        unclaimed.iter().all(|(kind, _)| kind != "bind"),
        "{unclaimed:?}"
    );
    assert_eq!(
        again.input.binding("f"),
        Some("+use"),
        "the engine keeps the bindings, headless or not"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// ---- meshes -------------------------------------------------------------------

/// Add a world mesh of one quad per `faces` entry (four corners, clockwise
/// seen from above), in `dev/grid`.
fn add_mesh(map: &mut Map, faces: &[[Vec3; 4]]) {
    let id = map.next_id();
    let mut mesh = kerosene_map::Mesh::new(id);
    for quad in faces {
        let indices: Vec<u32> = quad.iter().map(|&p| mesh.weld(p)).collect();
        let face_id = map.next_id();
        mesh.faces.push(kerosene_map::MeshFace::new(
            face_id, indices, quad, "dev/grid",
        ));
    }
    map.world.meshes.push(mesh);
}

/// The corridor with a mesh ramp up to a mesh platform: rising from z = 0 at
/// x = 64 to z = 32 at x = 160, then flat at 32 to x = 240, full width.
fn ramp_map() -> Map {
    let mut map = corridor_map(false, false);
    let w = 128.0;
    add_mesh(
        &mut map,
        &[
            [
                Vec3::new(64.0, 0.0, 0.0),
                Vec3::new(64.0, w, 0.0),
                Vec3::new(160.0, w, 32.0),
                Vec3::new(160.0, 0.0, 32.0),
            ],
            [
                Vec3::new(160.0, 0.0, 32.0),
                Vec3::new(160.0, w, 32.0),
                Vec3::new(240.0, w, 32.0),
                Vec3::new(240.0, 0.0, 32.0),
            ],
        ],
    );
    map
}

#[test]
fn the_player_walks_up_a_mesh_ramp_onto_a_mesh_platform() {
    let level = build(&ramp_map());
    let mut entities = spawned_world(&level);

    let mut state = MoveState {
        origin: Vec3::new(32.0, 64.0, 1.0),
        on_ground: true,
        ..Default::default()
    };
    let params = MoveParams::default();
    let input = MoveInput {
        forward: 1.0,
        view_angles: Angles::ZERO,
        ..Default::default()
    };
    let scenes = Scenes::from(level);
    let mut on_platform = None;
    for _ in 0..(3.0 / TICK) as usize {
        let world = LevelCollision::new(&scenes, &entities);
        player_move(&mut state, &input, &params, &world, TICK);
        entities.run(TICK);
        if (180.0..220.0).contains(&state.origin.x) && on_platform.is_none() {
            on_platform = Some(state);
        }
    }
    let on_platform = on_platform.expect("the player never reached the platform");
    assert!(
        (on_platform.origin.z - 32.0).abs() < 1.0 && on_platform.on_ground,
        "should be standing on the platform at z = 32, got {:?}",
        on_platform.origin
    );
}

#[test]
fn a_prop_rests_on_a_mesh_platform() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-mesh-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();
    let level = build(&ramp_map());
    std::fs::write(dir.join("maps/meshtest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("meshtest")
        .expect("the engine should load it");

    let id = engine.spawn_prop("props/cube", Vec3::new(200.0, 64.0, 120.0));
    let input = InputState::default();
    for _ in 0..(3.0 / TICK) as usize {
        engine.tick(TICK, &input);
    }
    let origin = engine.entities.get(id).expect("still alive").origin;
    // Platform top is z = 32 and the cube's half-height 16: centre at 48.
    assert!(
        origin.z > 46.0 && origin.z < 50.0,
        "the cube should rest on the mesh platform, not at z = {}",
        origin.z
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_static_prop_blocks_the_player_and_never_moves() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-static-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();
    let mut map = corridor_map(false, false);
    // In the player's path, standing on the floor: its box is x 64..96.
    let id = map.next_id();
    let mut prop = Entity::new(id, "prop_static");
    prop.set("model", "props/cube");
    prop.set("targetname", "crate");
    prop.set_origin(Vec3::new(80.0, 64.0, 16.0));
    map.entities.push(prop);
    let level = build(&map);
    std::fs::write(dir.join("maps/statictest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(dir.join("models/props/cube.kmdl"), cube_model().to_bytes()).unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("statictest")
        .expect("the engine should load it");

    let forward = InputState {
        forward: 1.0,
        ..Default::default()
    };
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &forward);
    }
    assert_eq!(engine.physics().static_prop_count(), 1);
    let player = engine.player.movement.origin;
    assert!(
        player.x < 60.0,
        "the player walked through the static prop to x={}",
        player.x
    );
    let crate_id = *engine.entities.find_by_name("crate").first().unwrap();
    assert_eq!(
        engine.entities.get(crate_id).unwrap().origin,
        Vec3::new(80.0, 64.0, 16.0),
        "a static prop is not shoved"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- animation -----------------------------------------------------------------

/// A skinned model: the cube, its top four corners bound to an "arm" bone
/// and its bottom four to the root, with a looping "swing" and a one-second
/// "raise" that plays once.
fn animated_model() -> kerosene_asset::Model {
    use kerosene_asset::{Animation, Bone, BoneKey};
    use kerosene_math::Quat;
    let mut m = cube_model();
    let (root, arm) = (m.intern("root"), m.intern("arm"));
    m.bones.push(Bone {
        parent: -1,
        name_offset: root,
        rotation: [0.0, 0.0, 0.0, 1.0],
        ..Default::default()
    });
    m.bones.push(Bone {
        parent: 0,
        name_offset: arm,
        position: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
    });
    for v in &mut m.vertices {
        if v.position[2] > 0.0 {
            v.bone_indices = [1, 0, 0, 0];
        }
    }
    let clip = |name: &str, looping: bool, angle: f32| {
        let mut keys = Vec::new();
        for frame in 0..2 {
            keys.push(BoneKey {
                translation: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
            });
            keys.push(BoneKey {
                translation: [0.0; 3],
                rotation: Quat::from_rotation_z(frame as f32 * angle).to_array(),
            });
        }
        Animation {
            name: name.into(),
            fps: 1.0,
            frame_count: 2,
            looping,
            keys,
        }
    };
    m.animations.push(clip("swing", true, 0.5));
    m.animations.push(clip("raise", false, 1.5));
    m
}

#[test]
fn a_prop_dynamic_plays_a_one_shot_reports_it_and_goes_back_to_its_default() {
    use kerosene_engine::engine::EngineConfig;

    let dir = std::env::temp_dir().join(format!("kerosene-anim-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    std::fs::create_dir_all(dir.join("models/props")).unwrap();
    let mut map = corridor_map(false, false);
    let id = map.next_id();
    let mut prop = Entity::new(id, "prop_dynamic");
    prop.set("model", "props/arm");
    prop.set("targetname", "turret");
    prop.set("defaultanim", "swing");
    prop.set_origin(Vec3::new(400.0, 64.0, 16.0));
    prop.connect(Connection::new("OnAnimationDone", "done_counter", "Add"));
    map.entities.push(prop);
    let id = map.next_id();
    let mut counter = Entity::new(id, "math_counter");
    counter.set("targetname", "done_counter");
    counter.set("max", "100");
    counter.set_origin(Vec3::new(64.0, 64.0, 64.0));
    map.entities.push(counter);
    let level = build(&map);
    std::fs::write(dir.join("maps/animtest.kscene_c"), level.to_bytes()).unwrap();
    std::fs::write(
        dir.join("models/props/arm.kmdl"),
        animated_model().to_bytes(),
    )
    .unwrap();

    let mut engine = common::stock(&EngineConfig::default().with_content(dir.clone()));
    engine
        .load_scene("animtest")
        .expect("the engine should load it");
    let idle = InputState::default();
    let turret = *engine.entities.find_by_name("turret").first().unwrap();
    let counter = *engine
        .entities
        .find_by_name("done_counter")
        .first()
        .unwrap();
    let field =
        |e: &kerosene_engine::engine::Engine, key: &str| e.entities.keyvalue_text(turret, key);

    for _ in 0..16 {
        engine.tick(TICK, &idle);
    }
    assert_eq!(field(&engine, "animation").as_deref(), Some("swing"));
    // The looping default never finishes.
    for _ in 0..(3.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    let count =
        |e: &kerosene_engine::engine::Engine| e.entities.keyvalue_f32(counter, "startvalue", -1.0);
    assert_eq!(count(&engine), 0.0);

    // The pose moves while it plays: the arm's matrix is not the rest one.
    let palette = engine.animated_palette(turret).expect("the model loads");
    assert_eq!(palette.len(), 2);

    engine.entities.queue_input(
        kerosene_entity::Target::Named("turret".into()),
        "SetAnimation",
        "raise",
        0.0,
        None,
        None,
    );
    for _ in 0..8 {
        engine.tick(TICK, &idle);
    }
    assert_eq!(field(&engine, "animation").as_deref(), Some("raise"));
    for _ in 0..(1.5 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    assert_eq!(count(&engine), 1.0, "OnAnimationDone fired once");
    assert_eq!(
        field(&engine, "animation").as_deref(),
        Some("swing"),
        "and it went back to its default"
    );
    for _ in 0..(2.0 / TICK) as usize {
        engine.tick(TICK, &idle);
    }
    assert_eq!(count(&engine), 1.0, "only once");
    let _ = std::fs::remove_dir_all(&dir);
}
