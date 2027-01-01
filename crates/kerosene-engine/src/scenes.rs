// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The scenes that are loaded.
//!
//! There is the one the game is in, which `map` and [`Engine::load_scene`]
//! put there, and any number beside it: a prefab spawned while the game runs,
//! the next area brought in before the player gets to it. Every one of them is
//! a compiled scene like any other, with geometry, light and entities.
//!
//! One that is added is placed by an entity, its root, and is wherever that
//! is. So a scene moves when its root does, hangs from whatever its root hangs
//! from, and goes when its root goes.
//!
//! Files are read on the engine's worker threads, and a scene comes at the
//! start of the first tick after its own is there. One whose file is in memory
//! comes at once.

use crate::engine::{Engine, explain_missing_map, map_path};
use crate::streaming::Streaming;
use kerosene_entity::{Entity, EntityId, EntityWorld, Placing, SceneId, scoped_name};
use kerosene_kv::KeyValues;
use kerosene_math::{Pose, Vec3};
use kerosene_vfs::Vfs;
use kerosene_world::{Model, World};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

/// A loaded scene.
pub struct Scene {
    /// What its entities are marked with.
    pub id: SceneId,
    /// Its name, as `map` takes it.
    pub name: String,
    /// What was compiled. Shared by every copy of the scene, and with the
    /// host, which draws from it while the engine runs.
    #[doc(hidden)]
    pub world: Arc<World>,
    /// Which of its streamed sections are resident. See
    /// [`crate::streaming`].
    #[doc(hidden)]
    pub streaming: Streaming,
    /// The entity it is placed by and hangs from. `None` for the scene the
    /// game is in, which is where it was drawn.
    pub root: Option<EntityId>,
    /// Whether it stays when another scene is loaded to be the one the game
    /// is in.
    pub persistent: bool,
}

impl Scene {
    fn new(id: SceneId, name: &str, world: Arc<World>, root: Option<EntityId>) -> Scene {
        Scene {
            id,
            name: name.to_string(),
            streaming: Streaming::new(&world),
            world,
            root,
            persistent: false,
        }
    }

    /// Where it has been put.
    pub fn pose(&self, entities: &EntityWorld) -> Pose {
        let root = self.root.and_then(|id| entities.get(id));
        root.map_or(Pose::IDENTITY, Entity::pose)
    }
}

/// Every loaded scene, the one the game is in first and the rest in the order
/// they came.
#[derive(Default)]
pub struct Scenes {
    list: Vec<Scene>,
    /// The number the last one to be added was given.
    last: u32,
    /// Those that are on their way.
    coming: Vec<Coming>,
    files: SceneFiles,
}

/// A scene that has been asked for and is not here yet.
#[derive(Clone, Debug)]
struct Coming {
    id: SceneId,
    name: String,
    root: EntityId,
}

impl Scenes {
    /// The one the game is in.
    pub fn main(&self) -> Option<&Scene> {
        self.get(SceneId::MAIN)
    }

    /// The one with this number.
    pub fn get(&self, id: SceneId) -> Option<&Scene> {
        self.list.iter().find(|s| s.id == id)
    }

    pub(crate) fn get_mut(&mut self, id: SceneId) -> Option<&mut Scene> {
        self.list.iter_mut().find(|s| s.id == id)
    }

    /// Every one of them.
    pub fn iter(&self) -> impl Iterator<Item = &Scene> {
        self.list.iter()
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Scene> {
        self.list.iter_mut()
    }

    /// Those beside the one the game is in.
    pub fn added(&self) -> impl Iterator<Item = &Scene> {
        self.iter().filter(|s| s.id != SceneId::MAIN)
    }

    /// What an entity that is made of geometry is made of.
    pub(crate) fn model_of(&self, entity: &Entity) -> Option<&Model> {
        let scene = self.get(entity.scene)?;
        scene.world.models.get(entity.scene_model?)
    }

    /// The scene whose open space a point is in, the one the game is in asked
    /// first, and where in that scene the point is.
    pub(crate) fn around(&self, entities: &EntityWorld, point: Vec3) -> Option<(&Scene, Vec3)> {
        self.iter().find_map(|scene| {
            let local = scene.pose(entities).to_local(point);
            scene.world.cluster_at(local).map(|_| (scene, local))
        })
    }

    /// Have `world` be the scene the game is in.
    pub(crate) fn set_main(&mut self, name: &str, world: Arc<World>) {
        self.list.retain(|s| s.id != SceneId::MAIN);
        self.list
            .insert(0, Scene::new(SceneId::MAIN, name, world, None));
    }

    /// Forget every scene that does not stay, and every file.
    pub(crate) fn clear(&mut self, stays: impl Fn(&Scene) -> bool) {
        self.list.retain(stays);
        self.coming.clear();
        self.files = SceneFiles::default();
    }

    /// Put back a scene that a saved game had, as it was numbered there.
    pub(crate) fn restore(
        &mut self,
        id: SceneId,
        name: &str,
        root: EntityId,
        persistent: bool,
        file: &SceneFile,
    ) {
        self.last = self.last.max(id.0);
        self.list.push(Scene {
            persistent,
            ..Scene::new(id, name, file.world.clone(), Some(root))
        });
    }
}

/// Just the one, for whatever has no engine: a tool, or a test.
impl From<World> for Scenes {
    fn from(world: World) -> Scenes {
        let mut scenes = Scenes::default();
        scenes.set_main("", Arc::new(world));
        scenes
    }
}

/// What a scene's file holds, read and checked.
#[derive(Clone)]
pub(crate) struct SceneFile {
    pub world: Arc<World>,
    pub entities: Arc<KeyValues>,
}

impl SceneFile {
    /// Read one now, on whatever thread this is.
    pub fn read(vfs: &Vfs, name: &str) -> Result<SceneFile, String> {
        let path = map_path(name);
        let bytes = vfs
            .read(&path)
            .map_err(|e| explain_missing_map(vfs, name, &e))?;
        let wrong = |e: &dyn std::fmt::Display| format!("{path} would not load: {e}");
        let world = World::from_bytes(&bytes).map_err(|e| wrong(&e))?;
        let entities = world.entities_kv().map_err(|e| wrong(&e))?;
        Ok(SceneFile {
            world: Arc::new(world),
            entities: Arc::new(entities),
        })
    }

    /// The scenes its `live` instances are of, which it will want as soon as
    /// it is there.
    fn wants(&self) -> Vec<String> {
        let blocks = self.entities.blocks("entity");
        blocks
            .filter(|e| {
                let is = |key: &str, value: &str| {
                    e.get(key).is_some_and(|v| v.eq_ignore_ascii_case(value))
                };
                is("classname", "instance") && is("mode", "live")
            })
            .filter_map(|e| Some(e.get("scene")?.trim().to_string()))
            .filter(|name| !name.is_empty())
            .collect()
    }
}

type Read = Result<SceneFile, String>;

/// Scene files that have been read, and those that are being.
#[derive(Default)]
struct SceneFiles {
    ready: BTreeMap<String, Read>,
    reading: BTreeMap<String, Receiver<Read>>,
    /// Those to hold on to when nothing is made of them any more: a prefab
    /// there has been one of will likely be wanted again.
    kept: BTreeSet<String>,
}

impl Engine {
    /// The scene the game is in, if there is one.
    pub fn main_scene(&self) -> Option<&Scene> {
        self.scenes.main()
    }

    /// Every loaded scene: the one the game is in, then those that were added
    /// to it, in the order they came.
    pub fn scenes(&self) -> impl Iterator<Item = &Scene> {
        self.scenes.iter()
    }

    /// Whether a scene that was added is there yet.
    pub fn has_added(&self, id: SceneId) -> bool {
        self.scenes.get(id).is_some()
    }

    /// The scene that is placed by this entity: the `instance` in the map, or
    /// the one [`Engine::spawn_prefab`] returned.
    pub fn scene_at(&self, root: EntityId) -> Option<SceneId> {
        let mut scenes = self.scenes.iter();
        scenes.find(|s| s.root == Some(root)).map(|s| s.id)
    }

    /// Bring in another scene beside the one the game is in, with what was its
    /// origin at `pose`. Its entities go by the names they were given in the
    /// editor, so what is in one scene can be wired to what is in another.
    ///
    /// The scene is there from the next tick, or whenever its file has been
    /// read: see [`Engine::has_added`] and [`Game::scene_added`]. Its sky and
    /// its fog are not used, and nor is its `info_player_start`.
    ///
    /// [`Game::scene_added`]: crate::Game::scene_added
    pub fn add_scene(&mut self, name: &str, pose: Pose) -> anyhow::Result<SceneId> {
        let root = self.new_root(name, pose, None, "")?;
        self.bring_scene(name, root, true)
    }

    /// Put a copy of a scene into the one the game is in, hanging from
    /// `parent` if that is anything. Returns the `instance` that it in turn
    /// hangs from: moving that moves the copy, and removing it takes the copy
    /// away.
    ///
    /// The copy has names of its own. The `instance` of `prefabs/gate` is
    /// called `gate1`, and what the prefab calls `door` is `gate1-door`:
    /// [`Engine::spawn_prefab_as`] has you choose the name. To set keys of what
    /// is in it as well, spawn the `instance` yourself:
    ///
    /// ```ignore
    /// engine.spawn_entity("instance", &[
    ///     ("scene", "prefabs/gate"),
    ///     ("mode", "live"),
    ///     ("targetname", "exit"),
    ///     ("origin", "128 0 0"),
    ///     ("door.speed", "200"),
    /// ]);
    /// ```
    pub fn spawn_prefab(
        &mut self,
        name: &str,
        pose: Pose,
        parent: Option<EntityId>,
    ) -> anyhow::Result<EntityId> {
        self.spawn_prefab_as(name, "", pose, parent)
    }

    /// [`Engine::spawn_prefab`], and what the copy is to be called. It gets a
    /// name nothing else has if that is empty.
    pub fn spawn_prefab_as(
        &mut self,
        name: &str,
        called: &str,
        pose: Pose,
        parent: Option<EntityId>,
    ) -> anyhow::Result<EntityId> {
        // Before the scene is there: what is in it is named after this.
        let called = match called.trim() {
            "" => self.free_name(name),
            called => called.to_string(),
        };
        let root = self.new_root(name, pose, parent, &called)?;
        self.scenes.files.kept.insert(name.to_string());
        self.bring_scene(name, root, true)?;
        Ok(root)
    }

    /// Take away a scene that was added, and everything that came with it.
    /// `false` if there is no such scene, or it is the one the game is in.
    pub fn remove_scene(&mut self, id: SceneId) -> bool {
        if id == SceneId::MAIN {
            return false;
        }
        let mut found = false;
        let mut going = vec![id];
        while let Some(id) = going.pop() {
            found |= self.drop_scene(id);
            // And whatever hung from something in it.
            let entities = &self.entities;
            let left = self
                .scenes
                .list
                .iter()
                .filter_map(|s| Some((s.id, s.root?)));
            let coming = self.scenes.coming.iter().map(|c| (c.id, c.root));
            going.extend(
                left.chain(coming)
                    .filter(|(_, root)| !entities.exists(*root))
                    .map(|(id, _)| id),
            );
        }
        if found {
            self.scenes_changed();
        }
        found
    }

    /// Keep an entity, and what hangs from it, when another scene is loaded
    /// in place of the one the game is in. Or stop keeping it.
    ///
    /// The `instance` a scene hangs from stands for all of the scene. Anything
    /// else that is made of geometry goes when its scene does: to keep it is
    /// refused, and `false`. Put it in a prefab, and keep that.
    pub fn set_persistent(&mut self, id: EntityId, on: bool) -> bool {
        if let Some(scene) = self.scene_at(id) {
            return self.set_scene_persistent(scene, on);
        }
        let Some(e) = self.entities.get(id) else {
            return false;
        };
        let its_scene_stays = self.scenes.get(e.scene).is_some_and(|s| s.persistent);
        if on && e.scene_model.is_some() && !its_scene_stays {
            let class = e.classname.clone();
            self.console.warn(format!(
                "a `{class}` is made of its scene's geometry, and cannot stay without it"
            ));
            return false;
        }
        if let Some(e) = self.entities.get_mut(id) {
            e.persistent = on;
        }
        true
    }

    /// Keep a scene that was added when another is loaded in place of the one
    /// the game is in. Or stop keeping it. `false` if it is not there yet, or
    /// it is the one the game is in.
    pub fn set_scene_persistent(&mut self, id: SceneId, on: bool) -> bool {
        let Some(scene) = self.scenes.get_mut(id).filter(|s| s.root.is_some()) else {
            return false;
        };
        scene.persistent = on;
        let root = scene.root;
        for each in self.entities.ids() {
            if let Some(e) = self.entities.get_mut(each)
                && (e.scene == id || Some(each) == root)
            {
                e.persistent = on;
            }
        }
        true
    }

    /// Have nothing stay after all.
    pub(crate) fn keep_nothing(&mut self) {
        for scene in self.scenes.iter_mut() {
            scene.persistent = false;
        }
        for id in self.entities.ids() {
            if let Some(e) = self.entities.get_mut(id) {
                e.persistent = false;
            }
        }
    }

    /// Read a scene's file before it is wanted, so that when it is, it comes
    /// at once. Forgotten when another scene is loaded in place of the one the
    /// game is in.
    pub fn preload_scene(&mut self, name: &str) {
        self.scenes.files.kept.insert(name.to_string());
        self.read_scene(name);
    }

    // ---- bringing them in ------------------------------------------------

    /// The entity that a scene is to hang from.
    fn new_root(
        &mut self,
        name: &str,
        pose: Pose,
        parent: Option<EntityId>,
        called: &str,
    ) -> anyhow::Result<EntityId> {
        if self.scenes.main().is_none() {
            anyhow::bail!("there is no scene for `{name}` to be added to");
        }
        let path = map_path(name);
        if !self.vfs.exists(&path) {
            let why = kerosene_vfs::VfsError::NotFound(path);
            anyhow::bail!("{}", explain_missing_map(&self.vfs, name, &why));
        }
        let root = self.entities.spawn("instance");
        for (key, value) in [("scene", name), ("mode", "live")] {
            self.entities.apply_keyvalue(root, key, value);
        }
        if !called.is_empty() {
            self.entities.set_targetname(root, called);
        }
        if let Some(e) = self.entities.get_mut(root) {
            (e.origin, e.angles) = (pose.origin, pose.angles);
        }
        if let Some(parent) = parent
            && !self.entities.set_parent(root, Some(parent))
        {
            self.entities.remove(root);
            anyhow::bail!("there is nothing for `{name}` to hang from");
        }
        Ok(root)
    }

    /// A name nothing goes by, for a copy of a scene: `gate1`, `gate2`...
    fn free_name(&self, scene: &str) -> String {
        let base = scene.rsplit('/').next().unwrap_or(scene);
        (1u32..)
            .map(|n| format!("{base}{n}"))
            .find(|name| self.entities.find_by_name(name).is_empty())
            .unwrap_or_default()
    }

    /// Bring a scene to an entity, now if its file is here and when it is if
    /// not. `own` is whether the entity was made for it, and is to be part of
    /// it and go when it does.
    fn bring_scene(&mut self, name: &str, root: EntityId, own: bool) -> anyhow::Result<SceneId> {
        // One that has itself in it would have no end.
        let mut above = match own {
            true => self.entities.get(root).and_then(Entity::parent),
            false => Some(root),
        };
        while let Some(e) = above.and_then(|id| self.entities.get(id)) {
            let within = self.scenes.get(e.scene);
            if within.is_some_and(|s| s.name.eq_ignore_ascii_case(name)) {
                anyhow::bail!("`{name}` cannot be put inside itself");
            }
            above = e.parent();
        }
        self.scenes.last += 1;
        let id = SceneId(self.scenes.last);
        if own && let Some(e) = self.entities.get_mut(root) {
            e.scene = id;
        }
        self.scenes.coming.push(Coming {
            id,
            name: name.to_string(),
            root,
        });
        self.read_scene(name);
        self.place_scenes();
        Ok(id)
    }

    /// Have a scene's file read, unless it has been.
    fn read_scene(&mut self, name: &str) {
        let files = &self.scenes.files;
        if files.ready.contains_key(name) || files.reading.contains_key(name) {
            return;
        }
        let (send, receive) = channel();
        let (vfs, scene) = (self.vfs.clone(), name.to_string());
        self.spawn_job(move || {
            // Nobody is listening any more if another scene was loaded.
            _ = send.send(SceneFile::read(&vfs, &scene));
        });
        self.scenes.files.reading.insert(name.to_string(), receive);
    }

    /// Take in the files that have been read since last time, and put the
    /// scenes that were waiting for them in their places. Returns which files
    /// they were.
    ///
    /// How long a file takes is not the same twice, so a demo notes the tick
    /// each one came in, and is given them in the same ticks when it is played:
    /// `due` is those, and is waited for.
    pub(crate) fn receive_scenes(&mut self, due: Option<&[String]>) -> Vec<String> {
        if let Some(due) = due {
            for name in due {
                self.read_scene(name);
            }
        }
        let files = &mut self.scenes.files;
        let mut came = Vec::new();
        for (name, file) in &files.reading {
            let read = match due {
                Some(due) if !due.contains(name) => continue,
                Some(_) => file.recv().ok(),
                None => match file.try_recv() {
                    Ok(read) => Some(read),
                    Err(std::sync::mpsc::TryRecvError::Empty) => continue,
                    Err(_) => None,
                },
            };
            let read = read.unwrap_or_else(|| Err(format!("{name} was not read")));
            came.push((name.clone(), read));
        }
        let names: Vec<String> = came.iter().map(|(name, _)| name.clone()).collect();
        for (name, read) in came {
            self.take_file(name, read);
        }
        if !names.is_empty() {
            self.place_scenes();
        }
        names
    }

    fn take_file(&mut self, name: String, read: Read) {
        self.scenes.files.reading.remove(&name);
        let read = read.map(|mut file| {
            // Nobody else has it yet, so nothing is copied.
            self.hang_sky(Arc::make_mut(&mut file.world));
            file
        });
        self.scenes.files.ready.insert(name, read);
    }

    /// Read, and wait for, some scenes' files and those of every scene that
    /// is sure to be wanted with them.
    pub(crate) fn read_scenes_now(&mut self, names: impl IntoIterator<Item = String>) {
        let mut wanted: Vec<String> = names.into_iter().collect();
        while !wanted.is_empty() {
            // All at once, on as many threads as there are, and then the next
            // lot, which the files themselves ask for.
            for name in &wanted {
                self.read_scene(name);
                self.scenes.files.kept.insert(name.clone());
            }
            let mut next = Vec::new();
            for name in std::mem::take(&mut wanted) {
                if let Some(file) = self.scenes.files.reading.remove(&name) {
                    let read = file.recv().unwrap_or(Err(format!("{name} was not read")));
                    self.take_file(name.clone(), read);
                }
                if let Some(Ok(file)) = self.scenes.files.ready.get(&name) {
                    next.extend(file.wants());
                }
            }
            let ready = &self.scenes.files.ready;
            next.retain(|name| !ready.contains_key(name));
            wanted = next;
        }
    }

    /// The files of the scenes that a scene's `live` instances are of.
    pub(crate) fn read_what_it_wants(&mut self, file: &SceneFile) {
        self.read_scenes_now(file.wants());
    }

    /// A file that has been read, if it has and there was nothing wrong with
    /// it.
    pub(crate) fn scene_file(&self, name: &str) -> Option<&SceneFile> {
        self.scenes.files.ready.get(name)?.as_ref().ok()
    }

    /// Put every scene that was waiting for a file that is here in its place.
    fn place_scenes(&mut self) {
        let mut placed = Vec::new();
        for coming in std::mem::take(&mut self.scenes.coming) {
            if !self.entities.exists(coming.root) {
                continue;
            }
            match self.scenes.files.ready.get(&coming.name) {
                Some(Ok(file)) => {
                    let file = file.clone();
                    placed.push((coming.id, coming.root));
                    self.place_scene(coming, &file);
                }
                Some(Err(why)) => {
                    self.console.error(format!("add_scene: {why}"));
                    let its_own = self.entities.get(coming.root).map(|e| e.scene);
                    if its_own == Some(coming.id) {
                        self.entities.remove(coming.root);
                    }
                }
                None => self.scenes.coming.push(coming),
            }
        }
        if placed.is_empty() {
            return;
        }
        self.scenes_changed();
        for (id, root) in placed {
            self.entities.fire_output(root, "OnSpawned", None, None);
            self.with_game_mut(|game, engine| game.scene_added(engine, id));
        }
    }

    fn place_scene(&mut self, coming: Coming, file: &SceneFile) {
        let Coming { id, name, root } = coming;
        let Some(instance) = self.entities.get(root) else {
            return;
        };
        let prefix = instance.targetname().unwrap_or_default().to_string();
        // `door.speed` is the `speed` of what the scene calls `door`.
        let overrides: Vec<(String, String)> = self
            .entities
            .keyvalues(root)
            .into_iter()
            .filter(|(key, _)| key.contains('.'))
            .map(|(key, value)| (key, value.to_string()))
            .collect();
        let persistent = instance.persistent;
        let made = self.entities.load(
            &file.entities,
            &Placing {
                scene: id,
                root: Some(root),
                prefix: &prefix,
                overrides: &overrides,
                model_bounds: &file.world.model_bounds(),
            },
        );
        for &id in &made {
            if let Some(e) = self.entities.get_mut(id) {
                e.persistent = persistent;
            }
        }
        self.console
            .developer(format!("added {name}: {} entities", made.len()));
        self.scenes.list.push(Scene {
            persistent,
            ..Scene::new(id, &name, file.world.clone(), Some(root))
        });
    }

    // ---- taking them away ------------------------------------------------

    /// Take one scene away, or stop waiting for it. Whether there was one.
    fn drop_scene(&mut self, id: SceneId) -> bool {
        let waiting = self.scenes.coming.len();
        self.scenes.coming.retain(|c| c.id != id);
        let was_coming = self.scenes.coming.len() != waiting;
        // Nobody is left to tell a loop to stop.
        let its = self.entities.iter().filter(|e| e.scene == id);
        let silenced: Vec<EntityId> = its
            .map(|e| e.id)
            .filter(|id| self.entity_voices.contains_key(id))
            .collect();
        for entity in silenced {
            self.stop_entity_sound(entity);
        }
        self.entities.remove_scene(id);

        let Some(at) = self.scenes.list.iter().position(|s| s.id == id) else {
            return was_coming;
        };
        let scene = self.scenes.list.remove(at);
        self.ui.decals.forget_scene(id);
        let used = self.scenes.added().any(|s| s.name == scene.name);
        let files = &mut self.scenes.files;
        if !used && !files.kept.contains(&scene.name) {
            files.ready.remove(&scene.name);
        }
        self.console.developer(format!("removed {}", scene.name));
        true
    }

    /// Take away the scene that hangs from an `instance`, and leave the
    /// `instance`.
    fn clear_instance(&mut self, root: EntityId) {
        let here = self.scenes.list.iter().filter(|s| s.root == Some(root));
        let coming = self.scenes.coming.iter().filter(|c| c.root == root);
        let all: Vec<SceneId> = here.map(|s| s.id).chain(coming.map(|c| c.id)).collect();
        for id in all {
            self.remove_scene(id);
        }
    }

    /// Take away every scene whose root has been removed.
    pub(crate) fn reap_scenes(&mut self) {
        let entities = &self.entities;
        let gone = self.scenes.list.iter().find(|s| {
            let root = s.root;
            root.is_some_and(|root| !entities.exists(root))
        });
        if let Some(id) = gone.map(|s| s.id) {
            self.remove_scene(id);
            self.reap_scenes();
        }
    }

    /// Have the rest of the engine notice that scenes have come or gone.
    fn scenes_changed(&mut self) {
        self.physics.sync_scenes(&self.scenes, &self.entities);
        self.rebuild_nav();
    }

    /// An `instance` that is `live` asked for its scene, or asked for it to
    /// go. `false` for any other request.
    pub(crate) fn scene_entity_request(
        &mut self,
        kind: &str,
        payload: &str,
        caller: EntityId,
    ) -> bool {
        use kerosene_entity::host_requests::{ADD_SCENE, CLEAR_SCENE};
        match kind {
            ADD_SCENE if self.entities.exists(caller) => {
                // One at a time: `Spawn` again is to start afresh.
                self.clear_instance(caller);
                let e = self.entities.get(caller);
                if e.is_some_and(|e| e.targetname().is_none_or(str::is_empty)) {
                    let name = self.free_name(payload);
                    self.entities.set_targetname(caller, &name);
                }
                self.scenes.files.kept.insert(payload.to_string());
                if let Err(e) = self.bring_scene(payload, caller, false) {
                    self.console.error(format!("instance: {e}"));
                }
            }
            CLEAR_SCENE => self.clear_instance(caller),
            ADD_SCENE => {}
            _ => return false,
        }
        true
    }

    // ---- between scenes --------------------------------------------------

    /// Empty the engine of everything that does not stay for the next scene:
    /// see [`Engine::set_persistent`].
    pub(crate) fn leave_scene(&mut self, keep: bool) {
        let scenes = &self.scenes;
        let stays = |id: SceneId| keep && scenes.get(id).is_some_and(|s| s.persistent);
        let kept: BTreeSet<SceneId> = scenes.iter().map(|s| s.id).filter(|&s| stays(s)).collect();
        self.entities
            .retain(|e| keep && (e.persistent || kept.contains(&e.scene)));
        for id in self.entities.ids() {
            let Some(e) = self.entities.get_mut(id) else {
                continue;
            };
            if kept.contains(&e.scene) {
                continue;
            }
            e.scene = SceneId::MAIN;
            // It hangs from something that stays, and has nothing to be made
            // of any more.
            if e.scene_model.is_some() {
                self.entities.remove(id);
            }
        }
        let entities = &self.entities;
        self.scenes.clear(|s| {
            let root = s.root;
            kept.contains(&s.id) && root.is_some_and(|root| entities.exists(root))
        });
    }

    /// The name that what is called `name` in the scene at `root` goes by.
    pub fn name_in(&self, root: EntityId, name: &str) -> String {
        let prefix = self.entities.get(root).and_then(|e| e.targetname());
        scoped_name(prefix.unwrap_or_default(), name)
    }

    // ---- from the console and from scripts ---------------------------------

    /// Handle one of this module's console requests. `false` if it is not
    /// one.
    pub(crate) fn scene_console_request(&mut self, kind: &str, payload: &str) -> bool {
        let words: Vec<&str> = payload.split_whitespace().collect();
        match kind {
            requests::ADD | requests::PREFAB => {
                let Some((&name, place)) = words.split_first() else {
                    self.console
                        .warn(format!("usage: {kind} {}", requests::WHERE));
                    return true;
                };
                let pose = match self.pose_from(place) {
                    Some(pose) => pose,
                    None => {
                        self.console
                            .warn(format!("usage: {kind} {}", requests::WHERE));
                        return true;
                    }
                };
                let done = match kind {
                    requests::ADD => self.add_scene(name, pose).map(|id| format!("scene {id}")),
                    _ => self.spawn_prefab(name, pose, None).map(|root| {
                        let e = self.entities.get(root);
                        e.and_then(Entity::targetname).unwrap_or_default().into()
                    }),
                };
                match done {
                    Ok(what) => self.console.print(format!("added {name} as {what}")),
                    Err(e) => self.console.error(format!("{kind}: {e}")),
                }
            }
            requests::REMOVE => match words.first() {
                Some(name) if self.remove_scenes_called(name) > 0 => {}
                Some(name) => {
                    self.console
                        .warn(format!("no scene that was added is called `{name}`"));
                }
                None => self
                    .console
                    .warn("usage: scene_remove <name, or its number>"),
            },
            requests::LIST => {
                let list: Vec<String> = self.scenes.iter().map(|s| self.describe(s)).collect();
                match list.is_empty() {
                    true => self.console.print("no scene is loaded"),
                    false => list.into_iter().for_each(|line| self.console.print(line)),
                }
                for c in &self.scenes.coming {
                    self.console
                        .print(format!("  {:>3}  {:<28} on its way", c.id, c.name));
                }
            }
            _ => return false,
        }
        true
    }

    fn describe(&self, scene: &Scene) -> String {
        let its = self.entities.iter().filter(|e| e.scene == scene.id);
        let at = scene.pose(&self.entities).origin;
        let root = scene.root.and_then(|id| self.entities.get(id));
        let name = root.and_then(Entity::targetname).unwrap_or_default();
        format!(
            "  {:>3}  {:<28} {:<16} at {:.0} {:.0} {:.0}, {} entities{}",
            scene.id,
            scene.name,
            name,
            at.x,
            at.y,
            at.z,
            its.count(),
            if scene.persistent { ", stays" } else { "" }
        )
    }

    /// `[x y z [yaw]]`, or in front of the player.
    fn pose_from(&self, words: &[&str]) -> Option<Pose> {
        let numbers: Vec<f32> = words.iter().filter_map(|w| w.parse().ok()).collect();
        if numbers.len() != words.len() {
            return None;
        }
        let yaw = |yaw| kerosene_math::Angles::new(0.0, yaw, 0.0);
        match numbers[..] {
            [] => {
                let facing = yaw(self.player.view_angles.yaw);
                let ahead = self.player.movement.origin + facing.forward() * 192.0;
                Some(Pose::new(ahead, facing))
            }
            [x, y, z] => Some(Pose::at(Vec3::new(x, y, z))),
            [x, y, z, turn] => Some(Pose::new(Vec3::new(x, y, z), yaw(turn))),
            _ => None,
        }
    }

    /// Take away every added scene that answers to `name`: its own, the one
    /// its root goes by, or its number. Returns how many.
    pub fn remove_scenes_called(&mut self, name: &str) -> usize {
        let matches = |id: SceneId, scene: &str, root: Option<EntityId>| {
            let root = root.and_then(|r| self.entities.get(r));
            let called = root.and_then(Entity::targetname);
            scene.eq_ignore_ascii_case(name)
                || called.is_some_and(|c| c.eq_ignore_ascii_case(name))
                || id.to_string() == name
        };
        let here = self.scenes.added().map(|s| (s.id, &s.name, s.root));
        let coming = self.scenes.coming.iter();
        let all: Vec<SceneId> = here
            .chain(coming.map(|c| (c.id, &c.name, Some(c.root))))
            .filter(|(id, scene, root)| matches(*id, scene, *root))
            .map(|(id, ..)| id)
            .collect();
        all.into_iter().filter(|&id| self.remove_scene(id)).count()
    }

    /// What the scenes that are still on their way were asked for as: their
    /// number, their name and their root.
    pub(crate) fn scenes_coming(&self) -> impl Iterator<Item = (SceneId, &str, EntityId)> {
        let coming = self.scenes.coming.iter();
        coming.map(|c| (c.id, c.name.as_str(), c.root))
    }

    /// Ask again for a scene that was on its way when the game was saved.
    pub(crate) fn resume_scene(&mut self, id: SceneId, name: &str, root: EntityId) {
        self.scenes.last = self.scenes.last.max(id.0);
        self.scenes.coming.push(Coming {
            id,
            name: name.to_string(),
            root,
        });
        self.read_scene(name);
        self.place_scenes();
    }

    /// Read a scene that was added again, and put it back where it was: its
    /// file has been rebuilt.
    pub(crate) fn rebuild_scene(&mut self, name: &str) {
        self.scenes.files.ready.remove(name);
        self.scenes.files.reading.remove(name);
        // Waited for, so that nobody falls through where it was.
        self.read_scenes_now([name.to_string()]);
        if let Some(Err(why)) = self.scenes.files.ready.get(name) {
            self.console.error(format!("reloading {name}: {why}"));
            return;
        }
        let copies: Vec<(SceneId, EntityId)> = self
            .scenes
            .added()
            .filter(|s| s.name == name)
            .filter_map(|s| Some((s.id, s.root?)))
            .collect();
        for (id, root) in copies {
            let Some(e) = self.entities.get_mut(root) else {
                continue;
            };
            // Its root may be part of it, and is to outlive it.
            let own = e.scene == id;
            e.scene = if own { SceneId::MAIN } else { e.scene };
            self.remove_scene(id);
            if let Err(e) = self.bring_scene(name, root, own) {
                self.console.error(format!("{name}: {e}"));
            }
        }
    }
}

/// Console requests this module answers.
pub mod requests {
    /// `scene_add`.
    pub const ADD: &str = "scene_add";
    /// `prefab`.
    pub const PREFAB: &str = "prefab";
    /// `scene_remove`.
    pub const REMOVE: &str = "scene_remove";
    /// `scenes`.
    pub const LIST: &str = "scenes";
    /// What the first two take.
    pub(super) const WHERE: &str = "<scene> [x y z [yaw]]";
}

pub(crate) fn register(console: &mut kerosene_console::Console) {
    use kerosene_console::ConVarFlags;
    for (name, flags, help) in [
        (
            requests::ADD,
            ConVarFlags::CHEAT,
            "Bring in another scene beside this one: scene_add <scene> [x y z [yaw]]. \
             In front of the player if it is not said where.",
        ),
        (
            requests::PREFAB,
            ConVarFlags::CHEAT,
            "Put down a copy of a scene, with names of its own: prefab <scene> [x y z [yaw]]",
        ),
        (
            requests::REMOVE,
            ConVarFlags::CHEAT,
            "Take away a scene that was added: scene_remove <its name, its copy's, or its number>",
        ),
        (
            requests::LIST,
            ConVarFlags::NONE,
            "List the scenes that are loaded, and where.",
        ),
    ] {
        console.register_command(name, flags, help, move |con, args| {
            con.request(name, args.rest.clone())
        });
    }
}
