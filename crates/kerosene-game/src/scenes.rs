// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! `instance`: one scene placed in another.
//!
//! A prefab is a scene like any other, drawn once and used wherever it is
//! wanted. Most are baked: the compiler puts the prefab's geometry into the
//! level, lights it where it stands, and leaves this entity behind for the
//! prefab's own entities to hang from. One marked `live` is left out of the
//! level, and the engine puts the prefab there while the game runs. That one
//! can be moved, taken away and put back, and costs a little more to draw.
//!
//! Everything in a copy is named after it: what the prefab calls `door` is
//! `gate1-door` in the copy called `gate1`, so a level can wire to it. The
//! prefab itself tells the level things by firing `!parent`'s `FireUser1`,
//! which comes out of the `instance` as `OnUser1`.

use kerosene_ecs::prelude::*;
use kerosene_entity::io::InputEvent;
use kerosene_entity::{ClassDef, ClassRegistry, EntityId, EntityWorld, host_requests};

/// Which scene an `instance` is a copy of, and how it comes to be there.
///
/// The keys' labels and help are in the schema.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
pub struct Instance {
    /// The scene's name, as `map` takes it: `prefabs/gate`.
    #[reflect(@Key("scene"))]
    pub scene: String,
    /// `baked`, `streamed` or `live`. Only the compiler tells the first two
    /// apart.
    #[reflect(@Key("mode"))]
    pub mode: String,
    /// Whether the compiler has put it into the level, so that there is
    /// nothing left to do.
    #[reflect(@Key("baked"))]
    pub baked: bool,
    /// For one that is `live`: wait for a `Spawn`.
    #[reflect(@Key("startdisabled"))]
    pub waits: bool,
}

impl Default for Instance {
    fn default() -> Self {
        Instance {
            scene: String::new(),
            mode: "baked".into(),
            baked: false,
            waits: false,
        }
    }
}

/// Register `instance`.
pub fn register(registry: &mut ClassRegistry) {
    registry.register(
        ClassDef::new("instance")
            .component::<Instance>()
            .on_spawn(|world, id| {
                if world.component::<Instance>(id).is_some_and(|i| !i.waits) {
                    add(world, id);
                }
            })
            .input("Spawn", |world, id, _| {
                add(world, id);
                true
            })
            .input("Clear", clear)
            // The engine fires it, once there is something to fire it for.
            .output("OnSpawned"),
    );
}

/// Ask for the scene, unless it is part of the level already.
fn add(world: &mut EntityWorld, id: EntityId) {
    let Some(instance) = world.component::<Instance>(id) else {
        return;
    };
    let scene = instance.scene.trim().to_string();
    if !instance.baked && !scene.is_empty() {
        world.request(host_requests::ADD_SCENE, scene, id, None);
    }
}

fn clear(world: &mut EntityWorld, id: EntityId, _: &InputEvent) -> bool {
    world.request(host_requests::CLEAR_SCENE, "", id, None);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use kerosene_kv::KeyValues;

    fn asked(keys: &str, input: Option<&str>) -> Vec<String> {
        let mut world = EntityWorld::new(crate::registry());
        let text = format!(r#"entity {{ "classname" "instance" "scene" "prefabs/gate" {keys} }}"#);
        world.load_from_kv(&KeyValues::parse(&text).unwrap());
        if let Some(input) = input {
            let id = world.first_of_class("instance").unwrap();
            world.take_requests();
            world.accept_input(id, &InputEvent::new(input));
        }
        let asked = world.take_requests().into_iter();
        asked.map(|r| format!("{} {}", r.kind, r.payload)).collect()
    }

    #[test]
    fn only_what_is_not_in_the_level_is_asked_for() {
        assert_eq!(asked(r#""baked" "1""#, None), [""; 0]);
        let live = r#""mode" "live""#;
        assert_eq!(asked(live, None), ["add_scene prefabs/gate"]);
        let waits = r#""mode" "live" "startdisabled" "1""#;
        assert_eq!(asked(waits, None), [""; 0]);
        assert_eq!(asked(waits, Some("Spawn")), ["add_scene prefabs/gate"]);
        assert_eq!(asked(live, Some("Clear")), ["clear_scene "]);
    }
}
