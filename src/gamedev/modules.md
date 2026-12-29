# Game modules

A **game module** is code more than one game wants, packaged as a crate: a
universal NPC brain, an inventory, a dialogue system. A game adds the crate
to its `Cargo.toml` and lists the module; the engine loads it between itself
and the game's own code.

```text
engine  ->  modules (each after what it requires)  ->  game
```

## Using one

```toml
[dependencies]
kerosene = "1.0.0-a4"
npc-brain = "0.3"
```

```rust
impl Game for MyGame {
    fn game_modules(&self) -> Vec<Box<dyn GameModule>> {
        vec![Box::new(npc_brain::NpcBrain::default())]
    }
}
```

`modules` at the console lists what loaded. For the editor, add the module's
schema to your tools binary: `.schema(&[MYGAME, npc_brain::SCHEMA])`.

## What loading means

- **Classes** are registered modules first, then the game, so the game can
  replace a module's class of the same name.
- `setup`, `map_loaded`, `pre_tick`, `tick` and `frame` reach the modules in
  loading order and then the game: the game sees what its modules did this
  tick and may overrule it.
- A request (`entity_request`, `console_request`) goes to the first layer
  that returns `true`.
- `shutdown` and `map_unloading` go the other way: the game, then the modules,
  last-loaded first.
- A module's `save` and `load` use a part of the save of its own, under its
  name. Nothing to keep means nothing written.
- A module that `requires` another loads after it. A missing requirement, a
  duplicate name or a cycle leaves that module out and logs why; the game
  starts without it.

## Writing one

A module crate depends on `kerosene` and exports a type that implements
`GameModule`. Only `name` is required.

```rust
use kerosene::prelude::*;

#[derive(Default)]
pub struct NpcBrain;

pub const SCHEMA: &str = include_str!("npc_brain.kdef");

impl GameModule for NpcBrain {
    fn name(&self) -> &'static str { "npc-brain" }
    fn version(&self) -> &'static str { env!("CARGO_PKG_VERSION") }
    fn requires(&self) -> &'static [&'static str] { &["senses"] }

    fn classes(&self, registry: &mut ClassRegistry) {
        registry.register(ClassDef::new("npc_brain_agent"));
    }

    fn tick(&mut self, engine: &mut Engine, _: &InputState, dt: f32) {
        // think...
    }
}
```

Rules that keep modules from colliding:

- Prefix classes, convars, commands and request kinds with the module's name
  (`npc_brain_agent`, `npc-brain.alert`).
- Run background work through `GameModule::services`, never `std::thread`;
  see [Threads and memory](../docs/threads.md).
- Everything a module allocates inside its hooks is counted under its name, so
  `mem` shows what it costs and `mem warn 256 npc-brain` budgets it.

Modules talk to the engine, not to each other directly. One that needs
another's data reads it from the entity world or the engine's UI state; a
`requires` entry only guarantees the other loaded first.
