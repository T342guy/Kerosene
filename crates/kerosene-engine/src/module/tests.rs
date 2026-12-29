// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0

use super::*;
use crate::engine::EngineConfig;
use kerosene_entity::ClassDef;
use std::cell::RefCell;
use std::rc::Rc;

type Log = Rc<RefCell<Vec<String>>>;

/// A module that writes down which hooks reached it.
struct Probe {
    name: &'static str,
    requires: &'static [&'static str],
    log: Log,
    saves: serde_json::Value,
}

impl Probe {
    fn new(name: &'static str, log: &Log) -> Self {
        Self {
            name,
            requires: &[],
            log: Rc::clone(log),
            saves: serde_json::Value::Null,
        }
    }

    fn requires(mut self, requires: &'static [&'static str]) -> Self {
        self.requires = requires;
        self
    }

    fn note(&self, what: &str) {
        self.log.borrow_mut().push(format!("{} {what}", self.name));
    }
}

impl GameModule for Probe {
    fn name(&self) -> &'static str {
        self.name
    }
    fn version(&self) -> &'static str {
        "2.1.0"
    }
    fn requires(&self) -> &'static [&'static str] {
        self.requires
    }
    fn classes(&self, registry: &mut ClassRegistry) {
        // The class carries the name of the module that made it.
        let class: &'static str =
            Box::leak(format!("{}_thing", self.name.replace('-', "_")).into());
        registry.register(ClassDef::new(class));
        self.note("classes");
    }
    fn setup(&mut self, _: &mut Engine) {
        self.note("setup");
    }
    fn tick(&mut self, _: &mut Engine, _: &InputState, _: f32) {
        self.note("tick");
    }
    fn console_request(&mut self, _: &mut Engine, kind: &str, _: &str) -> bool {
        self.note(&format!("console {kind}"));
        kind == format!("{}.ping", self.name)
    }
    fn save(&mut self, _: &mut Engine) -> serde_json::Value {
        self.saves.clone()
    }
    fn load(&mut self, _: &mut Engine, data: &serde_json::Value) {
        self.note(&format!("load {data}"));
    }
    fn shutdown(&mut self, _: &mut Engine) {
        self.note("shutdown");
    }
}

struct App {
    log: Log,
    modules: std::cell::RefCell<Vec<Box<dyn GameModule>>>,
    saves: serde_json::Value,
}

impl App {
    fn new(log: &Log, modules: Vec<Box<dyn GameModule>>) -> Self {
        Self {
            log: Rc::clone(log),
            modules: RefCell::new(modules),
            saves: serde_json::Value::Null,
        }
    }
}

impl Game for App {
    fn game_modules(&self) -> Vec<Box<dyn GameModule>> {
        std::mem::take(&mut *self.modules.borrow_mut())
    }
    fn classes(&self, _: &mut ClassRegistry) {
        self.log.borrow_mut().push("game classes".into());
    }
    fn setup(&mut self, _: &mut Engine) {
        self.log.borrow_mut().push("game setup".into());
    }
    fn tick(&mut self, _: &mut Engine, _: &InputState, _: f32) {
        self.log.borrow_mut().push("game tick".into());
    }
    fn console_request(&mut self, _: &mut Engine, kind: &str, _: &str) -> bool {
        self.log.borrow_mut().push(format!("game console {kind}"));
        kind == "game.ping"
    }
    fn save(&mut self, _: &mut Engine) -> serde_json::Value {
        self.saves.clone()
    }
    fn load(&mut self, _: &mut Engine, data: &serde_json::Value) {
        self.log.borrow_mut().push(format!("game load {data}"));
    }
    fn shutdown(&mut self, _: &mut Engine) {
        self.log.borrow_mut().push("game shutdown".into());
    }
}

fn boxed(modules: Vec<Probe>) -> Vec<Box<dyn GameModule>> {
    modules.into_iter().map(|m| Box::new(m) as _).collect()
}

fn names(modules: &[Box<dyn GameModule>]) -> Vec<&'static str> {
    modules.iter().map(|m| m.name()).collect()
}

fn engine(app: App) -> Engine {
    Engine::with_game(&EngineConfig::default(), Box::new(app))
}

#[test]
fn modules_load_after_what_they_require_and_otherwise_as_listed() {
    let log = Log::default();
    let (ordered, errors) = resolve(boxed(vec![
        Probe::new("npc-ai", &log).requires(&["pathing", "senses"]),
        Probe::new("senses", &log),
        Probe::new("pathing", &log).requires(&["senses"]),
        Probe::new("loot", &log),
    ]));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(names(&ordered), ["senses", "pathing", "npc-ai", "loot"]);
}

#[test]
fn a_module_that_cannot_load_is_dropped_with_the_reason_and_so_is_what_needs_it() {
    let log = Log::default();
    let (ordered, errors) = resolve(boxed(vec![
        Probe::new("a", &log).requires(&["nope"]),
        Probe::new("b", &log).requires(&["a"]),
        Probe::new("c", &log),
        Probe::new("c", &log),
        Probe::new("x", &log).requires(&["y"]),
        Probe::new("y", &log).requires(&["x"]),
    ]));
    assert_eq!(names(&ordered), ["c"]);
    assert!(errors.contains(&ModuleError::Duplicate("c")));
    assert!(errors.contains(&ModuleError::Missing {
        module: "a",
        missing: "nope"
    }));
    assert!(errors.contains(&ModuleError::Missing {
        module: "b",
        missing: "a"
    }));
    assert!(errors.contains(&ModuleError::Cycle("x")));
    assert!(errors.contains(&ModuleError::Cycle("y")));
    assert!(errors[0].to_string().contains("`c` is listed twice"));
}

#[test]
fn the_engine_loads_modules_between_itself_and_the_game_and_unloads_in_reverse() {
    let log = Log::default();
    let app = App::new(
        &log,
        boxed(vec![
            Probe::new("second", &log).requires(&["first"]),
            Probe::new("first", &log),
        ]),
    );
    let mut engine = engine(app);
    assert_eq!(
        log.borrow().as_slice(),
        [
            "first classes",
            "second classes",
            "game classes",
            "first setup",
            "second setup",
            "game setup"
        ]
    );
    assert!(engine.entities.registry.is_registered("first_thing"));
    assert!(engine.entities.registry.is_registered("second_thing"));
    assert_eq!(
        engine.game_modules(),
        [
            ("first".to_string(), "2.1.0".to_string()),
            ("second".to_string(), "2.1.0".to_string())
        ]
    );

    log.borrow_mut().clear();
    engine.tick(1.0 / 64.0, &InputState::default());
    assert_eq!(
        log.borrow().as_slice(),
        ["first tick", "second tick", "game tick"]
    );

    log.borrow_mut().clear();
    engine.shutdown();
    assert_eq!(
        log.borrow().as_slice(),
        ["game shutdown", "second shutdown", "first shutdown"]
    );
}

#[test]
fn a_game_without_modules_is_not_wrapped() {
    let log = Log::default();
    let engine = engine(App::new(&log, Vec::new()));
    assert!(engine.game_modules().is_empty());
    assert_eq!(log.borrow().as_slice(), ["game classes", "game setup"]);
}

#[test]
fn a_request_goes_to_the_first_layer_that_claims_it() {
    let log = Log::default();
    let mut engine = engine(App::new(
        &log,
        boxed(vec![Probe::new("a", &log), Probe::new("b", &log)]),
    ));
    log.borrow_mut().clear();
    let claimed = engine
        .with_game_mut(|g, e| g.console_request(e, "b.ping", ""))
        .unwrap();
    assert!(claimed);
    // `a` was asked and passed, `b` took it, the game never heard.
    assert_eq!(
        log.borrow().as_slice(),
        ["a console b.ping", "b console b.ping"]
    );
    log.borrow_mut().clear();
    assert!(
        engine
            .with_game_mut(|g, e| g.console_request(e, "game.ping", ""))
            .unwrap()
    );
    assert_eq!(log.borrow().last().unwrap(), "game console game.ping");
}

#[test]
fn each_module_keeps_its_own_part_of_the_save_and_an_old_save_still_loads() {
    let log = Log::default();
    let mut probe = Probe::new("brain", &log);
    probe.saves = serde_json::json!({ "alert": 3 });
    let mut app = App::new(&log, boxed(vec![probe, Probe::new("quiet", &log)]));
    app.saves = serde_json::json!({ "gold": 9 });
    let mut engine = engine(app);

    let saved = engine.with_game_mut(|g, e| g.save(e)).unwrap();
    assert_eq!(saved["__game"]["gold"], 9);
    assert_eq!(saved["__modules"]["brain"]["alert"], 3);
    assert!(saved["__modules"].get("quiet").is_none(), "nothing to keep");

    log.borrow_mut().clear();
    engine.with_game_mut(|g, e| g.load(e, &saved));
    assert_eq!(
        log.borrow().as_slice(),
        [r#"brain load {"alert":3}"#, r#"game load {"gold":9}"#]
    );

    // A save from before the modules were added is the game's alone.
    log.borrow_mut().clear();
    let old = serde_json::json!({ "gold": 1 });
    engine.with_game_mut(|g, e| g.load(e, &old));
    assert_eq!(log.borrow().as_slice(), [r#"game load {"gold":1}"#]);
}

#[test]
fn a_modules_services_run_with_the_engines_and_stop_with_them() {
    struct Worker;
    impl kerosene_lifecycle::Module for Worker {
        fn name(&self) -> &'static str {
            "brain-worker"
        }
        fn start(&mut self, ctx: &mut kerosene_lifecycle::Ctx) -> kerror::Result<()> {
            ctx.spawn("think", |token| {
                while !token.sleep(std::time::Duration::from_millis(5)) {}
            })
        }
    }
    struct WithWorker;
    impl GameModule for WithWorker {
        fn name(&self) -> &'static str {
            "brain"
        }
        fn services(&self) -> Vec<Box<dyn kerosene_lifecycle::Module>> {
            vec![Box::new(Worker)]
        }
    }
    let log = Log::default();
    let mut engine = engine(App::new(&log, vec![Box::new(WithWorker)]));
    assert!(
        engine
            .thread_names()
            .contains(&"kerosene-brain-worker-think".to_string()),
        "{:?}",
        engine.thread_names()
    );
    engine.shutdown();
    assert!(engine.thread_names().is_empty());
}

#[test]
fn hooks_run_under_the_modules_memory_tag() {
    let log = Log::default();
    let _engine = engine(App::new(
        &log,
        boxed(vec![Probe::new("tagged-probe", &log)]),
    ));
    // Made when the module loaded, so a budget can name it straight away.
    assert!(mem::find_tag("tagged-probe").is_some());
}
