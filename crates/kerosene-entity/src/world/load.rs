// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Filling the world from a scene's entities, and emptying it of them.

use super::{EntityId, EntityWorld, SceneId};
use crate::ModelRole;
use crate::value::Value;
use kerosene_kv::KeyValues;
use kerosene_math::{Aabb, Angles};
use std::collections::{BinaryHeap, HashSet};

/// The key of a compiled entity that says which of its keys hold the names of
/// others in the same scene. Cleave writes it, from the game's schema, so that
/// a copy of the scene can have names of its own.
const NAME_KEYS: &str = "namekeys";

/// How one copy of a scene goes into the world.
#[derive(Clone, Copy, Debug, Default)]
pub struct Placing<'a> {
    /// What its entities are marked as belonging to.
    pub scene: SceneId,
    /// The `instance` they all hang from and are placed by; `None` for the
    /// main scene, which is where it was drawn.
    pub root: Option<EntityId>,
    /// Put before every name in it, so that two copies do not answer to each
    /// other's: see [`scoped_name`].
    pub prefix: &'a str,
    /// Keys to set on entities of it, as `("name.key", value)`.
    pub overrides: &'a [(String, String)],
    /// The scene's models' bounds, as an entity's `model` key numbers them
    /// (`*1`, `*2`...).
    pub model_bounds: &'a [Aabb],
}

/// What an entity called `name` in a prefab is called in the copy of it that
/// goes by `prefix`: `gate1-door`. A name that starts with `@` is the same
/// everywhere, and one that starts with `!` is not a name.
pub fn scoped_name(prefix: &str, name: &str) -> String {
    match prefix.is_empty() || name.starts_with(['@', '!']) {
        true => name.to_string(),
        false => format!("{prefix}-{name}"),
    }
}

impl EntityWorld {
    /// Create every entity of a compiled scene and run their spawn handlers.
    /// Returns them.
    ///
    /// One made of geometry is given its bounds as fields *before* that,
    /// because a class like `door` needs to know how far it travels, and that
    /// comes from the geometry rather than from a keyvalue.
    ///
    /// The entities and the bounds are handed in, rather than read out of a
    /// `.kscene_c` here, so that entities do not depend on the world format:
    /// the engine, which loads both, joins them.
    pub fn load(&mut self, entities: &KeyValues, how: &Placing) -> Vec<EntityId> {
        let created = self.create_entities(entities, how);
        self.place(&created, how);
        for &id in &created {
            let Some(index) = self.get(id).and_then(|e| e.scene_model) else {
                continue;
            };
            let Some(bounds) = how.model_bounds.get(index) else {
                continue;
            };
            if let Some(e) = self.get_mut(id) {
                e.fields.set("model_mins", Value::Vector(bounds.min));
                e.fields.set("model_maxs", Value::Vector(bounds.max));
            }
        }
        self.run_spawn_handlers(&created);
        created
    }

    /// [`EntityWorld::load`], for entities that are all of the scene there is.
    /// Returns how many there were.
    pub fn load_from_kv(&mut self, kv: &KeyValues) -> usize {
        self.load(kv, &Placing::default()).len()
    }

    /// Empty the world of everything `stays` does not say to keep, for
    /// another scene to be loaded into it. What hangs from something that is
    /// kept is kept with it.
    ///
    /// Time begins again. What is kept is left with as long to wait for
    /// whatever it was waiting for, and no handle to anything that went will
    /// ever find something else.
    pub fn retain(&mut self, stays: impl Fn(&super::Entity) -> bool) {
        let kept: HashSet<EntityId> = self
            .iter()
            .filter(|e| !e.pending_removal && Some(e.id) != self.player && stays(e))
            .map(|e| e.id)
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|id| self.branch(id))
            .collect();
        for e in self.slots.iter_mut().flatten() {
            e.pending_removal = !kept.contains(&e.id);
        }
        self.reclaim_removed();
        // So that the next scene's entities are numbered from the bottom up,
        // the same whatever was here before.
        self.free.sort_unstable_by(|a, b| b.cmp(a));
        for &id in &kept {
            let up = self.get(id).and_then(|e| e.parent);
            if up.is_some_and(|up| !self.exists(up)) {
                self.set_parent(id, None);
            }
        }
        let past = std::mem::take(&mut self.time);
        for e in self.slots.iter_mut().flatten() {
            e.next_think = e.next_think.map(|at| at - past);
            e.previous = None;
        }
        let queue: BinaryHeap<_> = std::mem::take(&mut self.queue)
            .into_iter()
            .filter(|event| event.caller.is_some_and(|id| kept.contains(&id)))
            .map(|mut event| {
                event.fire_at -= past;
                event
            })
            .collect();
        self.queue = queue;
        self.take_requests();
    }

    /// Take away everything that belongs to a scene, now.
    pub fn remove_scene(&mut self, scene: SceneId) {
        let its: Vec<EntityId> = self
            .iter()
            .filter(|e| e.scene == scene)
            .map(|e| e.id)
            .collect();
        for id in its {
            self.remove(id);
        }
        self.reclaim_removed();
    }

    /// Set one key on an entity the way a map sets it: `origin`, `angles`,
    /// `model` and `targetname` go where the engine reads them, and anything
    /// else becomes a field.
    pub fn apply_keyvalue(&mut self, id: EntityId, key: &str, value: &str) {
        match key.to_lowercase().as_str() {
            "classname" => {}
            "origin" => {
                if let Some(v) = Value::from_keyvalue(value).as_vec3()
                    && let Some(e) = self.get_mut(id)
                {
                    e.origin = v;
                }
            }
            "angles" => {
                if let Some(v) = Value::from_keyvalue(value).as_vec3()
                    && let Some(e) = self.get_mut(id)
                {
                    e.angles = Angles::new(v.x, v.y, v.z);
                }
            }
            "model" => {
                // `"*3"` is the scene's model 3; anything else is a
                // studio model path, which stays a plain field.
                if let Some(rest) = value.strip_prefix('*')
                    && let Ok(index) = rest.parse::<usize>()
                    && let Some(e) = self.get_mut(id)
                {
                    e.scene_model = Some(index);
                }
                if let Some(e) = self.get_mut(id) {
                    e.fields.set("model", Value::Text(value.to_string()));
                }
            }
            "targetname" => self.set_targetname(id, value),
            other => {
                if let Some((decl, field)) = self.claiming(id, other) {
                    let Some(handle) = self.get(id).map(|e| e.handle) else {
                        return;
                    };
                    if let Some(target) = (decl.reflect_mut)(&mut self.ecs, handle)
                        && let Err(e) = kerosene_reflect::set_from_text(target, field, value)
                    {
                        let classname = self.get(id).map_or("", |e| e.classname.as_str());
                        log::warn!("{classname}: keyvalue `{other}`: {e}");
                    }
                } else if let Some(e) = self.get_mut(id) {
                    e.fields.set(other, Value::from_keyvalue(value));
                }
            }
        }
    }

    /// Create one entity from keyvalues, as if it had been in the map, and
    /// run its spawn handler: what a game spawns at run time.
    ///
    /// An unregistered class still makes an entity -- the map loader does
    /// the same -- and says so, since it will do nothing.
    pub fn spawn_with(&mut self, classname: &str, keys: &[(&str, &str)]) -> EntityId {
        if !self.registry.is_registered(classname) {
            log::warn!("spawning `{classname}`, which no class is registered for");
        }
        let id = self.spawn(classname);
        for (key, value) in keys {
            if !key.eq_ignore_ascii_case("classname") {
                self.apply_keyvalue(id, key, value);
            }
        }
        if let Some(parent) = self.get(id).and_then(|e| e.fields.text("parent")) {
            let parent = self.find_by_name(&parent).first().copied();
            self.set_parent(id, parent);
        }
        self.run_spawn_handlers(&[id]);
        id
    }

    /// Create entities without spawning them, so callers can fill in anything
    /// a spawn handler will need first.
    fn create_entities(&mut self, kv: &KeyValues, how: &Placing) -> Vec<EntityId> {
        let named = |block: &KeyValues| block.get("targetname").map(str::to_lowercase);
        let names: HashSet<String> = kv.blocks("entity").filter_map(named).collect();
        let is_name = |value: &str| names.contains(&value.to_lowercase());
        let mut created = Vec::new();

        for block in kv.blocks("entity") {
            let classname = block.get("classname").unwrap_or("").to_string();
            if classname.is_empty() {
                log::warn!("skipping an entity with no classname");
                continue;
            }
            // The sky and the fog are the main scene's.
            if how.root.is_some() && classname.eq_ignore_ascii_case("worldspawn") {
                continue;
            }
            let id = self.spawn(&classname);
            if let Some(e) = self.get_mut(id) {
                e.scene = how.scene;
            }

            let holds_names = block.get(NAME_KEYS).unwrap_or_default();
            let holds_name = |key: &str| {
                let mut keys = holds_names.split_whitespace();
                ["targetname", "parent", "instance"]
                    .iter()
                    .any(|k| key.eq_ignore_ascii_case(k))
                    || keys.any(|k| key.eq_ignore_ascii_case(k))
            };
            for (key, value) in block.pairs() {
                if key.eq_ignore_ascii_case(NAME_KEYS) {
                    continue;
                }
                match holds_name(key) && is_name(value) {
                    true => self.apply_keyvalue(id, key, &scoped_name(how.prefix, value)),
                    false => self.apply_keyvalue(id, key, value),
                }
            }
            if let Some(own) = block.get("targetname") {
                for (key, value) in how.overrides {
                    if let Some((name, key)) = key.split_once('.')
                        && name.eq_ignore_ascii_case(own)
                    {
                        self.apply_keyvalue(id, key, value);
                    }
                }
            }

            if let Some(conn) = block.block("connections") {
                for (output, raw) in conn.pairs() {
                    match kerosene_kv::Connection::parse(output, raw) {
                        Ok(mut c) => {
                            if is_name(&c.target) {
                                c.target = scoped_name(how.prefix, &c.target);
                            }
                            if let Some(e) = self.get_mut(id) {
                                e.connections.push(c.into());
                            }
                        }
                        Err(err) => log::warn!("{classname}: {err}"),
                    }
                }
            }

            created.push(id);
        }

        created
    }

    /// Put new entities where their scene goes, and hang them from what they
    /// say they hang from, or else from the `instance` they came in by.
    ///
    /// A physics prop only hangs from something that it names itself: the
    /// rest are free to fall over.
    fn place(&mut self, created: &[EntityId], how: &Placing) {
        let from = how.root.and_then(|root| self.get(root)).map(|e| e.pose());
        if let Some(from) = from {
            for &id in created {
                if let Some(e) = self.get_mut(id) {
                    let pose = from.place(e.pose());
                    (e.origin, e.angles) = (pose.origin, pose.angles);
                }
            }
        }
        for &id in created {
            let Some(e) = self.get(id) else { continue };
            let free = self.registry.model_role(&e.classname) == Some(ModelRole::Physics);
            let named = |key: &str| {
                let name = e.fields.text(key)?;
                let all = self.find_by_name(&name);
                let found = all.iter().find(|up| created.contains(up)).or(all.first());
                if found.is_none() {
                    log::warn!("{}: there is no `{name}` for it to hang from", e.classname);
                }
                found.copied()
            };
            let parent = match named("parent") {
                None if free => None,
                up => up.or_else(|| named("instance")).or(how.root),
            };
            if let Some(parent) = parent
                && !self.set_parent(id, Some(parent))
            {
                log::warn!("an entity cannot hang from itself, or from what hangs from it");
            }
        }
    }

    /// Run spawn handlers, once every entity exists.
    ///
    /// Deferred so that one entity can look another up by name during its own
    /// spawn -- a door finding the button that opens it, for instance.
    fn run_spawn_handlers(&mut self, created: &[EntityId]) {
        let registry = self.registry.clone();
        for id in created {
            let Some(classname) = self.get(*id).map(|e| e.classname.clone()) else {
                continue;
            };
            if let Some(spawn) = registry.spawn_handler(&classname) {
                spawn(self, *id);
            } else if !registry.is_registered(&classname) {
                log::debug!("no class registered for '{classname}'; it will be inert");
            }
        }
    }
}
