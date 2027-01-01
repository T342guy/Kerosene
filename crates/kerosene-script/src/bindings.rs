// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What a script can call.
//!
//! The whole API, in one file, on purpose. A scripting surface that is spread
//! across the codebase is one nobody can audit, and the question "what can a
//! map's script actually do" has to have an answer you can read in one
//! sitting.
//!
//! Reads come from the snapshot; writes become [`ScriptAction`]s. Nothing
//! here touches the engine.

use crate::{EntityView, MAX_ACTIONS, ScriptAction, ScriptLevel, Shared};
use kerosene_math::Vec3;
use rhai::{Dynamic, Engine};
use std::cell::RefCell;
use std::rc::Rc;

/// A script's view of one entity.
///
/// Carries the id so actions can name it, and a copy of the fields so reads
/// do not have to go back through the shared state.
#[derive(Clone, Debug)]
pub struct Ent {
    view: EntityView,
    shared: Rc<RefCell<Shared>>,
}

impl Ent {
    fn queue(&mut self, action: ScriptAction) {
        push(&self.shared, action);
    }
}

fn push(shared: &Rc<RefCell<Shared>>, action: ScriptAction) {
    let mut shared = shared.borrow_mut();
    if shared.actions.len() >= MAX_ACTIONS {
        return;
    }
    shared.actions.push(action);
}

pub fn register(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    register_ui(engine, shared);
    register_vector(engine);
    register_output(engine, shared);
    register_console(engine, shared);
    register_entities(engine, shared);
    register_sound(engine, shared);
    register_world(engine, shared);
    register_scenes(engine, shared);
    register_platform(engine, shared);
}

/// The `platform` object, and its `steam` alias: see
/// [`crate::platform`] for what it has.
fn register_platform(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    let view = Rc::clone(shared);
    let sink = Rc::clone(shared);
    crate::platform::register(
        engine,
        move || view.borrow().view.platform.clone(),
        move |action| push(&sink, ScriptAction::Platform(action)),
    );
}

// ---- vectors --------------------------------------------------------------

fn register_vector(engine: &mut Engine) {
    engine
        .register_type_with_name::<Vec3>("Vector")
        .register_fn("Vector", |x: f64, y: f64, z: f64| {
            Vec3::new(x as f32, y as f32, z as f32)
        })
        .register_fn("Vector", || Vec3::ZERO)
        .register_get_set(
            "x",
            |v: &mut Vec3| v.x as f64,
            |v: &mut Vec3, n: f64| v.x = n as f32,
        )
        .register_get_set(
            "y",
            |v: &mut Vec3| v.y as f64,
            |v: &mut Vec3, n: f64| v.y = n as f32,
        )
        .register_get_set(
            "z",
            |v: &mut Vec3| v.z as f64,
            |v: &mut Vec3, n: f64| v.z = n as f32,
        )
        .register_fn("+", |a: Vec3, b: Vec3| a + b)
        .register_fn("-", |a: Vec3, b: Vec3| a - b)
        .register_fn("*", |a: Vec3, s: f64| a * s as f32)
        .register_fn("*", |s: f64, a: Vec3| a * s as f32)
        .register_fn("length", |v: Vec3| v.length() as f64)
        .register_fn("distance", |a: Vec3, b: Vec3| (a - b).length() as f64)
        .register_fn("dot", |a: Vec3, b: Vec3| a.dot(b) as f64)
        .register_fn("normalize", |v: Vec3| v.normalize_or_zero())
        .register_fn("to_string", |v: Vec3| {
            format!(
                "{} {} {}",
                kerosene_math::format_float(v.x),
                kerosene_math::format_float(v.y),
                kerosene_math::format_float(v.z)
            )
        })
        .register_fn("==", |a: Vec3, b: Vec3| a == b);
}

// ---- printing -------------------------------------------------------------

fn register_output(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    // rhai's own `print` and `debug` are routed to the console too, so a
    // script written the obvious way says something visible.
    let sink = Rc::clone(shared);
    engine.on_print(move |text| {
        push(
            &sink,
            ScriptAction::Log(ScriptLevel::Print, text.to_string()),
        )
    });

    let sink = Rc::clone(shared);
    engine.on_debug(move |text, source, pos| {
        let where_ = source
            .map(|s| format!("{s}:{pos}"))
            .unwrap_or_else(|| pos.to_string());
        push(
            &sink,
            ScriptAction::Log(ScriptLevel::Print, format!("[{where_}] {text}")),
        );
    });

    let sink = Rc::clone(shared);
    engine.register_fn("warn", move |text: &str| {
        push(
            &sink,
            ScriptAction::Log(ScriptLevel::Warn, text.to_string()),
        )
    });

    let sink = Rc::clone(shared);
    engine.register_fn("error", move |text: &str| {
        push(
            &sink,
            ScriptAction::Log(ScriptLevel::Error, text.to_string()),
        )
    });
}

// ---- console --------------------------------------------------------------

fn register_console(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    let sink = Rc::clone(shared);
    engine.register_fn("command", move |text: &str| {
        push(&sink, ScriptAction::Command(text.to_string()))
    });

    let source = Rc::clone(shared);
    engine.register_fn("cvar", move |name: &str| -> String {
        source
            .borrow()
            .view
            .cvars
            .get(name)
            .cloned()
            .unwrap_or_default()
    });

    let source = Rc::clone(shared);
    engine.register_fn("cvar_float", move |name: &str| -> f64 {
        source
            .borrow()
            .view
            .cvars
            .get(name)
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    });

    // Setting a convar is a console command, not a second path into the
    // convar table: one way in means one place that enforces cheat flags.
    let sink = Rc::clone(shared);
    engine.register_fn("set_cvar", move |name: &str, value: &str| {
        push(&sink, ScriptAction::Command(format!("{name} \"{value}\"")))
    });
}

// ---- entities -------------------------------------------------------------

fn register_entities(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    engine
        .register_type_with_name::<Ent>("Entity")
        .register_get("id", |e: &mut Ent| e.view.id as i64)
        .register_get("classname", |e: &mut Ent| e.view.classname.clone())
        .register_get("targetname", |e: &mut Ent| e.view.targetname.clone())
        .register_get("origin", |e: &mut Ent| e.view.origin)
        .register_fn("get", |e: &mut Ent, key: &str| {
            e.view.field(key).unwrap_or_default().to_string()
        })
        .register_fn("get_float", |e: &mut Ent, key: &str| {
            e.view
                .field(key)
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0)
        })
        .register_fn("has", |e: &mut Ent, key: &str| e.view.field(key).is_some())
        .register_fn("to_string", |e: &mut Ent| {
            if e.view.targetname.is_empty() {
                format!("{} #{}", e.view.classname, e.view.id)
            } else {
                format!("{} `{}`", e.view.classname, e.view.targetname)
            }
        })
        .register_fn("set", |e: &mut Ent, key: &str, value: &str| {
            let action = ScriptAction::SetField {
                entity: e.view.id,
                key: key.to_string(),
                value: value.to_string(),
            };
            e.queue(action);
        })
        .register_fn("set", |e: &mut Ent, key: &str, value: f64| {
            let action = ScriptAction::SetField {
                entity: e.view.id,
                key: key.to_string(),
                value: kerosene_math::format_float(value as f32),
            };
            e.queue(action);
        })
        .register_fn("set_origin", |e: &mut Ent, origin: Vec3| {
            let action = ScriptAction::SetOrigin {
                entity: e.view.id,
                origin,
            };
            e.queue(action);
        })
        .register_fn("set_persistent", |e: &mut Ent, on: bool| {
            let entity = e.view.id;
            e.queue(ScriptAction::SetPersistent { entity, on });
        })
        .register_fn("kill", |e: &mut Ent| {
            let action = ScriptAction::Kill { entity: e.view.id };
            e.queue(action);
        })
        .register_fn("fire", |e: &mut Ent, input: &str| {
            let action = ScriptAction::FireInput {
                target: entity_target(&e.view),
                input: input.to_string(),
                parameter: String::new(),
                delay: 0.0,
            };
            e.queue(action);
        });

    let source = Rc::clone(shared);
    let sink = Rc::clone(shared);
    engine.register_fn("find_by_name", move |name: &str| -> Dynamic {
        let found = source.borrow().view.by_name(name).next().cloned();
        match found {
            Some(view) => Dynamic::from(Ent {
                view,
                shared: Rc::clone(&sink),
            }),
            None => Dynamic::UNIT,
        }
    });

    let source = Rc::clone(shared);
    let sink = Rc::clone(shared);
    engine.register_fn("find_all_by_name", move |name: &str| -> rhai::Array {
        source
            .borrow()
            .view
            .by_name(name)
            .cloned()
            .map(|view| {
                Dynamic::from(Ent {
                    view,
                    shared: Rc::clone(&sink),
                })
            })
            .collect()
    });

    let source = Rc::clone(shared);
    let sink = Rc::clone(shared);
    engine.register_fn("find_by_class", move |class: &str| -> rhai::Array {
        source
            .borrow()
            .view
            .by_class(class)
            .cloned()
            .map(|view| {
                Dynamic::from(Ent {
                    view,
                    shared: Rc::clone(&sink),
                })
            })
            .collect()
    });

    let source = Rc::clone(shared);
    let sink = Rc::clone(shared);
    engine.register_fn("player", move || -> Dynamic {
        let found = source.borrow().view.player.clone();
        match found {
            Some(view) => Dynamic::from(Ent {
                view,
                shared: Rc::clone(&sink),
            }),
            None => Dynamic::UNIT,
        }
    });

    // The workhorse. Every arity, because the common call is the short one and
    // making people write `ent_fire(t, i, "", 0.0)` is how an API gets a
    // reputation.
    let sink = Rc::clone(shared);
    engine.register_fn("ent_fire", move |target: &str, input: &str| {
        push(
            &sink,
            ScriptAction::FireInput {
                target: target.to_string(),
                input: input.to_string(),
                parameter: String::new(),
                delay: 0.0,
            },
        )
    });

    let sink = Rc::clone(shared);
    engine.register_fn(
        "ent_fire",
        move |target: &str, input: &str, parameter: &str| {
            push(
                &sink,
                ScriptAction::FireInput {
                    target: target.to_string(),
                    input: input.to_string(),
                    parameter: parameter.to_string(),
                    delay: 0.0,
                },
            )
        },
    );

    let sink = Rc::clone(shared);
    engine.register_fn(
        "ent_fire",
        move |target: &str, input: &str, parameter: &str, delay: f64| {
            push(
                &sink,
                ScriptAction::FireInput {
                    target: target.to_string(),
                    input: input.to_string(),
                    parameter: parameter.to_string(),
                    delay: delay.max(0.0) as f32,
                },
            )
        },
    );
}

/// How an action names an entity that may not have a `targetname`.
///
/// Anonymous entities get `!id:N`, which the engine resolves back to the
/// handle. Without it, `find_by_class("light")[0].fire("Kill")` would silently
/// address every unnamed entity in the map, or none.
fn entity_target(view: &EntityView) -> String {
    if view.targetname.is_empty() {
        format!("!id:{}", view.id)
    } else {
        view.targetname.clone()
    }
}

/// The prefix an anonymous entity target carries.
pub const ID_TARGET_PREFIX: &str = "!id:";

/// Read back an `!id:N` target.
pub fn parse_id_target(target: &str) -> Option<u64> {
    target.strip_prefix(ID_TARGET_PREFIX)?.parse().ok()
}

// ---- sound ----------------------------------------------------------------

/// The game UI: values its layouts bind to, events they listen for, and its
/// layers. Anything is accepted as a value and published as its text, so
/// `ui_set("objective.count", 3)` and `ui_set("objective.text", "Find it")`
/// both do what they look like.
fn register_ui(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    let sink = Rc::clone(shared);
    engine.register_fn("ui_set", move |key: &str, value: rhai::Dynamic| {
        push(
            &sink,
            ScriptAction::UiSet {
                key: key.to_string(),
                value: value.to_string(),
            },
        )
    });
    let sink = Rc::clone(shared);
    engine.register_fn("ui_event", move |name: &str| {
        push(
            &sink,
            ScriptAction::UiEvent {
                name: name.to_string(),
                data: String::new(),
            },
        )
    });
    let sink = Rc::clone(shared);
    engine.register_fn("ui_event", move |name: &str, data: rhai::Dynamic| {
        push(
            &sink,
            ScriptAction::UiEvent {
                name: name.to_string(),
                data: data.to_string(),
            },
        )
    });
    let sink = Rc::clone(shared);
    engine.register_fn("ui_show", move |layer: &str, path: &str| {
        push(
            &sink,
            ScriptAction::UiLayer {
                layer: layer.to_string(),
                path: path.to_string(),
            },
        )
    });
    let sink = Rc::clone(shared);
    engine.register_fn("ui_hide", move |layer: &str| {
        push(
            &sink,
            ScriptAction::UiLayer {
                layer: layer.to_string(),
                path: String::new(),
            },
        )
    });
    let sink = Rc::clone(shared);
    engine.register_fn(
        "place_decal",
        move |material: &str, origin: Vec3, normal: Vec3, size: rhai::FLOAT| {
            push(
                &sink,
                ScriptAction::PlaceDecal {
                    material: material.to_string(),
                    origin,
                    normal,
                    size: size as f32,
                },
            )
        },
    );
}

fn register_sound(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    let sink = Rc::clone(shared);
    engine.register_fn("play_sound", move |name: &str| {
        push(
            &sink,
            ScriptAction::PlaySound {
                name: name.to_string(),
                position: None,
                volume: 1.0,
            },
        )
    });

    let sink = Rc::clone(shared);
    engine.register_fn("play_sound", move |name: &str, position: Vec3| {
        push(
            &sink,
            ScriptAction::PlaySound {
                name: name.to_string(),
                position: Some(position),
                volume: 1.0,
            },
        )
    });

    let sink = Rc::clone(shared);
    engine.register_fn(
        "play_sound",
        move |name: &str, position: Vec3, volume: f64| {
            push(
                &sink,
                ScriptAction::PlaySound {
                    name: name.to_string(),
                    position: Some(position),
                    volume: volume.max(0.0) as f32,
                },
            )
        },
    );

    let sink = Rc::clone(shared);
    engine.register_fn("stop_sounds", move || {
        push(&sink, ScriptAction::StopAllSounds)
    });
}

// ---- the world ------------------------------------------------------------

fn register_world(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    let source = Rc::clone(shared);
    engine.register_fn("time", move || source.borrow().view.time as f64);

    let source = Rc::clone(shared);
    engine.register_fn("tick", move || source.borrow().view.tick as i64);

    let source = Rc::clone(shared);
    engine.register_fn("map_name", move || source.borrow().view.map.clone());

    let source = Rc::clone(shared);
    engine.register_fn("entity_count", move || {
        source.borrow().view.entities.len() as i64
    });

    register_random(engine, shared);
}

// ---- scenes ---------------------------------------------------------------

fn register_scenes(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    // `load_scene(scene)`: in place of this one, like the `map` command.
    let sink = Rc::clone(shared);
    engine.register_fn("load_scene", move |scene: &str| {
        push(&sink, ScriptAction::LoadScene(scene.to_string()))
    });

    // `add_scene(scene, origin [, yaw])`: beside this one.
    let sink = Rc::clone(shared);
    let add = move |scene: &str, origin: Vec3, yaw: f64| {
        let (scene, yaw) = (scene.to_string(), yaw as f32);
        push(&sink, ScriptAction::AddScene { scene, origin, yaw })
    };
    let straight = add.clone();
    engine.register_fn("add_scene", add);
    engine.register_fn("add_scene", move |scene: &str, origin: Vec3| {
        straight(scene, origin, 0.0)
    });

    // `spawn_prefab(scene, name, origin [, yaw])`: a copy, called `name`. What
    // the scene calls `door` goes by `name-door`.
    let sink = Rc::clone(shared);
    let spawn = move |scene: &str, name: &str, origin: Vec3, yaw: f64| {
        let action = ScriptAction::SpawnPrefab {
            scene: scene.to_string(),
            name: name.to_string(),
            origin,
            yaw: yaw as f32,
        };
        push(&sink, action)
    };
    let straight = spawn.clone();
    engine.register_fn("spawn_prefab", spawn);
    engine.register_fn(
        "spawn_prefab",
        move |scene: &str, name: &str, origin: Vec3| straight(scene, name, origin, 0.0),
    );

    // `remove_scene(name)`: the scene's own name, or what a copy is called.
    let sink = Rc::clone(shared);
    engine.register_fn("remove_scene", move |name: &str| {
        push(&sink, ScriptAction::RemoveScene(name.to_string()))
    });
}

// ---- chance ---------------------------------------------------------------

/// Roll with the scripts' generator, seeded from the map's name the first
/// time a map asks, so a map's script rolls the same way every time it is
/// played from the start.
fn roll<T>(shared: &Rc<RefCell<Shared>>, f: impl FnOnce(&mut kerosene_math::Rng) -> T) -> T {
    let mut shared = shared.borrow_mut();
    let map = shared.view.map.clone();
    let fresh = shared.rng.as_ref().is_none_or(|(seeded, _)| *seeded != map);
    if fresh {
        let seed = kerosene_math::Rng::seed_from(&map) ^ 0x5c21_97a1;
        shared.rng = Some((map, kerosene_math::Rng::new(seed)));
    }
    let (_, rng) = shared.rng.as_mut().expect("seeded above");
    f(rng)
}

fn register_random(engine: &mut Engine, shared: &Rc<RefCell<Shared>>) {
    // `rand()`: a number from 0 up to (not including) 1.
    let source = Rc::clone(shared);
    engine.register_fn("rand", move || roll(&source, |r| r.next_f32() as f64));

    // `rand_range(lo, hi)`: a number from `lo` up to `hi`.
    let source = Rc::clone(shared);
    engine.register_fn("rand_range", move |lo: f64, hi: f64| {
        roll(&source, |r| r.range(lo as f32, hi as f32) as f64)
    });

    // `rand_int(lo, hi)`: a whole number from `lo` to `hi`, both included.
    let source = Rc::clone(shared);
    engine.register_fn("rand_int", move |lo: i64, hi: i64| {
        roll(&source, |r| r.range_int(lo, hi))
    });

    // `pick(array)`: one of its items, or `()` when it is empty.
    let source = Rc::clone(shared);
    engine.register_fn("pick", move |items: rhai::Array| -> Dynamic {
        roll(&source, |r| {
            r.pick(&items).cloned().unwrap_or(Dynamic::UNIT)
        })
    });
}
