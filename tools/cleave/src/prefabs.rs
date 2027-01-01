// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Scenes placed in scenes, baked into the one being compiled.
//!
//! An `instance` stands for a copy of another scene. Unless it is marked
//! `live`, its copy is put in here, before anything else is done: the shapes
//! join the level's own, so they hide each other, cast shadows on each other
//! and cost nothing extra to draw, and the entities join the level's, hanging
//! from the `instance`.
//!
//! Every copy has names of its own, by the rule the engine has for those it
//! makes while the game runs: see [`kerosene_entity::scoped_name`]. What the
//! game's classes call the keys that hold names is read from their schema.

use kerosene_entity::schema::{KeyKind, Schema};
use kerosene_entity::scoped_name;
use kerosene_map::{EditorData, Entity, Map, Mesh};
use kerosene_math::{Aabb, Angles, Pose, Vec3};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The class that stands for another scene.
pub const INSTANCE: &str = "instance";

/// A level with its prefabs in it.
#[derive(Clone, Debug)]
pub struct Expanded {
    pub map: Map,
    /// The scenes that went into it, each once.
    pub scenes: Vec<String>,
    /// Which shape of which scene a shape is, for the ones that are not the
    /// level's own.
    pub from: HashMap<u32, (String, u32)>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum Error {
    #[error("the instance of {scene} cannot be placed: {why}")]
    Missing { scene: String, why: String },
    #[error("{0} is placed inside itself")]
    Loop(String),
}

/// The scene an entity is a copy of, if the compiler is to put one in.
pub fn baked_scene(e: &Entity) -> Option<String> {
    let live = e.get("mode").is_some_and(|m| is(m, "live"));
    let baked = e.get("baked").is_some_and(|b| b.trim() == "1");
    (is(e.classname(), INSTANCE) && !live && !baked)
        .then(|| scene_name(e.get("scene")?))
        .flatten()
}

/// A scene's name as everything agrees on it, or `None` for a blank.
pub fn scene_name(text: &str) -> Option<String> {
    let name = text.trim().replace('\\', "/").to_lowercase();
    let name = name.trim_matches('/');
    (!name.is_empty()).then(|| name.to_string())
}

/// The keys of an entity that hold the names of others, by its class.
pub fn name_keys<'a>(schema: &Schema, e: &'a Entity) -> Vec<&'a str> {
    let class = schema.get(e.classname());
    e.properties
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| {
            let kind = class.and_then(|c| c.key(k)).map(|k| k.kind);
            kind == Some(KeyKind::TargetDestination) && !is(k, "parent")
        })
        .collect()
}

/// Put a copy of every scene placed in `map` into it, and of every scene
/// placed in those. `load` finds one by name.
pub fn expand(
    map: &Map,
    schema: &Schema,
    load: impl FnMut(&str) -> Result<Map, String>,
) -> Result<Expanded, Error> {
    let mut baker = Baker {
        schema,
        load,
        done: HashMap::new(),
        scenes: Vec::new(),
        open: Vec::new(),
    };
    let (map, from) = baker.bake(map.clone())?;
    Ok(Expanded {
        map,
        scenes: baker.scenes,
        from,
    })
}

/// The files a level is compiled from: its own, and that of every scene baked
/// into it. `maps` is where scenes are. One that cannot be read is named all
/// the same: to be missing is to be out of date.
pub fn sources(map: &Path, maps: &Path) -> Vec<PathBuf> {
    let mut found = vec![map.to_path_buf()];
    let mut at = 0;
    while at < found.len() {
        let text = std::fs::read_to_string(&found[at]).unwrap_or_default();
        at += 1;
        // Most levels have none, and need not be read through.
        if !text.contains(INSTANCE) {
            continue;
        }
        let entities = Map::parse(&text).map(|m| m.entities).unwrap_or_default();
        for scene in entities.iter().filter_map(baked_scene) {
            let path = maps.join(format!("{scene}.{}", kerosene_vfs::ext::MAP));
            if !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

type From = HashMap<u32, (String, u32)>;

struct Baker<'a, F> {
    schema: &'a Schema,
    load: F,
    /// Scenes as they are once their own prefabs are in them.
    done: HashMap<String, (Map, From)>,
    scenes: Vec<String>,
    /// What is being placed in what, outermost first.
    open: Vec<String>,
}

impl<F: FnMut(&str) -> Result<Map, String>> Baker<'_, F> {
    fn bake(&mut self, mut map: Map) -> Result<(Map, From), Error> {
        let mut from = From::new();
        for i in 0..map.entities.len() {
            let Some(scene) = baked_scene(&map.entities[i]) else {
                continue;
            };
            self.ready(&scene)?;
            let (prefab, its) = &self.done[&scene];
            put(&mut map, i, &scene, (prefab, its), self.schema, &mut from);
        }
        Ok((map, from))
    }

    /// See that a scene is in `done`.
    fn ready(&mut self, scene: &str) -> Result<(), Error> {
        if self.open.iter().any(|s| s == scene) {
            return Err(Error::Loop(scene.to_string()));
        }
        if self.done.contains_key(scene) {
            return Ok(());
        }
        let map = (self.load)(scene).map_err(|why| Error::Missing {
            scene: scene.to_string(),
            why,
        })?;
        self.open.push(scene.to_string());
        let done = self.bake(map)?;
        self.open.pop();
        self.done.insert(scene.to_string(), done);
        self.scenes.push(scene.to_string());
        Ok(())
    }
}

/// Put one copy of a scene where entity `at` of a map is.
fn put(
    map: &mut Map,
    at: usize,
    scene: &str,
    (prefab, its): (&Map, &From),
    schema: &Schema,
    from: &mut From,
) {
    let name = match map.entities[at].targetname().map(str::trim) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => unused_name(map, scene),
    };
    let root = &mut map.entities[at];
    root.set("targetname", name.clone()).set("baked", "1");
    let root = root.clone();
    let pose = Pose::new(root.origin(), root.angles());
    let streamed = root.get("mode").is_some_and(|m| is(m, "streamed"));

    let named = |e: &Entity| e.targetname().map(str::to_lowercase);
    let names: HashSet<String> = prefab.entities.iter().filter_map(named).collect();
    let rename = |value: &str| match names.contains(&value.to_lowercase()) {
        true => scoped_name(&name, value),
        false => value.to_string(),
    };

    // One shape, with an id of this map's and a note of whose it was.
    let mut adopt = |map: &mut Map, mut mesh: Mesh| {
        let old = std::mem::replace(&mut mesh.id, map.next_id());
        let whose = its.get(&old).cloned();
        from.insert(mesh.id, whose.unwrap_or_else(|| (scene.to_string(), old)));
        for face in &mut mesh.faces {
            face.id = map.next_id();
        }
        mesh.editor = EditorData::default();
        mesh
    };
    let level = prefab.entities.iter().filter(|e| is_world(e));
    for mut mesh in std::iter::once(&prefab.world).chain(level).flat_map(shapes) {
        mesh.place(&pose);
        let section = mesh.get("section").map(|own| scoped_name(&name, own));
        if let Some(section) = section.or_else(|| streamed.then(|| name.clone())) {
            mesh.set("section", section);
        }
        let mesh = adopt(map, mesh);
        map.world.meshes.push(mesh);
    }

    for e in prefab.entities.iter().filter(|e| !is_world(e)) {
        let meshes = shapes(e).collect::<Vec<_>>();
        let mut e = Entity {
            id: map.next_id(),
            solids: Vec::new(),
            meshes: Vec::new(),
            editor: EditorData::default(),
            ..e.clone()
        };
        let own_name = e.targetname().map(str::to_string);
        for key in ["targetname", "parent", "instance"]
            .into_iter()
            .map(str::to_string)
            .chain(name_keys(schema, &e).into_iter().map(str::to_string))
            .collect::<Vec<_>>()
        {
            if let Some(value) = e.get(&key).map(rename) {
                e.set(&key, value);
            }
        }
        for c in &mut e.connections {
            c.target = rename(&c.target);
        }
        // What the level says about this copy, as `door.speed`.
        for (key, value) in &root.properties {
            if let (Some(own), Some((whose, key))) = (&own_name, key.split_once('.'))
                && is(whose, own)
            {
                e.set(key, value.clone());
            }
        }
        stand(&mut e, &pose, meshes, |mesh| adopt(map, mesh));
        // The engine hangs it from there, if it is not one to fall over.
        if !e.has("parent") && !e.has("instance") {
            e.set("instance", name.clone());
        }
        map.entities.push(e);
    }
}

/// Put an entity of a prefab where it goes in the level.
///
/// Its shapes stay square to the prefab, and its angles say how the prefab is
/// turned: they are its own, and turn with it when it moves.
fn stand(e: &mut Entity, pose: &Pose, meshes: Vec<Mesh>, mut adopt: impl FnMut(Mesh) -> Mesh) {
    let bounds = meshes.iter().fold(Aabb::EMPTY, |b, m| b.union(&m.bounds()));
    let from = match e.get_vec3("origin") {
        Some(origin) => origin,
        None if bounds.is_empty() => return,
        None => bounds.center(),
    };
    let mut local = Pose::new(from, e.angles());
    // A light's own `pitch`, which is up and not down, is about the level.
    // Tipping the prefab over has to tip the light too, so it goes into the
    // angles.
    let pitch = e.get("pitch").and_then(|p| p.trim().parse::<f32>().ok());
    if let Some(pitch) = pitch
        && e.classname().to_lowercase().starts_with("light")
        && (pitch != 0.0 || !is(e.classname(), "light_dynamic"))
    {
        local.angles.pitch = -pitch;
        e.remove("pitch");
    }
    let to = pose.place(local);
    e.set_origin(tidy(to.origin));
    if to.angles != Angles::ZERO || e.has("angles") {
        e.set_angles(to.angles);
    }
    let by = tidy(to.origin) - from;
    for mut mesh in meshes {
        mesh.translate(by);
        e.meshes.push(adopt(mesh));
    }
}

/// An entity's shapes, all as meshes.
fn shapes(e: &Entity) -> impl Iterator<Item = Mesh> + '_ {
    let solids = e.solids.iter().map(|s| {
        let mut mesh = Mesh::from_solid(s, || 0);
        mesh.id = s.id;
        mesh
    });
    solids.chain(e.meshes.iter().cloned())
}

/// A name for an instance that was given none: its scene's, and a number.
fn unused_name(map: &Map, scene: &str) -> String {
    let base = scene.rsplit('/').next().unwrap_or(scene);
    let taken = |name: &str| map.entities.iter().any(|e| e.targetname() == Some(name));
    (1..)
        .map(|n| format!("{base}{n}"))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// Whether an entity's shapes are simply part of the level.
pub(crate) fn is_world(e: &Entity) -> bool {
    is(e.classname(), "detail")
}

fn is(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b)
}

/// A place, without the crumbs that turning it by a right angle leaves.
fn tidy(p: Vec3) -> Vec3 {
    kerosene_map::mesh::tidy(p)
}

#[cfg(test)]
mod tests;
