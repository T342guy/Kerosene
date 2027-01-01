// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Loading a map into the engine, spawning the player into it, and asking
//! for the next one.

use super::*;
use crate::save::Arrival;
use crate::scenes::SceneFile;
use kerosene_entity::{Placing, SceneId};

/// How many prefabs deep a scene is filled before the game starts. Whatever is
/// further in comes as it runs.
const MAX_NESTED: usize = 16;

impl Engine {
    /// Where an entity is drawn, `alpha` of the way through the tick: blended
    /// from where it was when the tick began to where it is now.
    ///
    /// The game moves things sixty-four times a second and a display draws
    /// more often than that, so a door drawn where it is would be seen to
    /// take steps. This is [`Self::interpolated_eye`]'s treatment of the
    /// camera, for everything else.
    ///
    /// One that has gone further than anything flies in a tick was put
    /// somewhere else, and is not seen on the way there.
    pub(crate) fn drawn_pose(&self, entity: &kerosene_entity::Entity, alpha: f32) -> Pose {
        const JUMP: f32 = 128.0;
        let (before, now) = (entity.previous_pose(), entity.pose());
        if before == now || before.origin.distance(now.origin) >= JUMP {
            return now;
        }
        let alpha = alpha.clamp(0.0, 1.0);
        Pose::new(
            before.origin.lerp(now.origin, alpha),
            before.angles.slerp(now.angles, alpha),
        )
    }

    /// The loaded scenes and every entity that is made of one's geometry, as
    /// `(scene, model, pose)`: where each is drawn, `alpha` of the way through
    /// the tick. The scenes are first, each its own model 0.
    ///
    /// Collision traces against where things are at the end of the tick. Only
    /// what is drawn lags behind that, as the camera does.
    pub fn drawn_geometry(&self, alpha: f32) -> Vec<(SceneId, usize, Pose)> {
        let scenes = self.scenes.iter().map(|scene| {
            let root = scene.root.and_then(|id| self.entities.get(id));
            let pose = root.map_or(Pose::IDENTITY, |root| self.drawn_pose(root, alpha));
            (scene.id, 0, pose)
        });
        let made = self.entities.iter().filter_map(|e| {
            let model = e.scene_model.filter(|&m| m != 0)?;
            // One that is switched off is not there to see, as it is not there
            // to walk into.
            let there = !self.entities.is_disabled(e.id);
            there.then(|| (e.scene, model, self.drawn_pose(e, alpha)))
        });
        scenes.chain(made).collect()
    }

    /// What the sky is tinted: the colour of the scene's sun.
    pub fn sky_color(&self) -> Vec3 {
        self.sky_color
    }

    /// The scene's fog, or `None` for clear air.
    pub fn fog(&self) -> Option<kerosene_render::Fog> {
        self.fog
    }

    /// Load a scene by name, e.g. `kerosene_room`, in place of the one the
    /// game is in. Whatever was set to stay does: see
    /// [`set_persistent`](Engine::set_persistent).
    pub fn load_scene(&mut self, name: &str) -> anyhow::Result<()> {
        self.load_level(name, Arrival::Start)
    }

    /// Load a scene, fresh from its file or as a saved game left it.
    ///
    /// One path for both, so a restored scene is built exactly the way a
    /// fresh one is -- geometry, physics, streaming, the UI's reset -- and
    /// differs only where the save has something to say: which entities
    /// exist, where the player is, what the scripts remember.
    pub(crate) fn load_level(&mut self, name: &str, arrival: Arrival) -> anyhow::Result<()> {
        let save = match arrival {
            Arrival::Saved(save) => Some(save),
            _ => None,
        };
        let path = map_path(name);
        let mut file = SceneFile::read(&self.vfs, name).map_err(anyhow::Error::msg)?;
        let level = &file.world;

        self.console.print(format!("loading {path}"));
        for (name, count) in level.stats() {
            self.console.developer(format!("  {name}: {count}"));
        }
        let lacks = [
            (level.visibility.is_empty(), "visibility data; run Umbra"),
            (
                level.lightmaps.iter().all(|page| page.texels.is_empty()),
                "lighting; run Radiance",
            ),
            (level.acoustics.is_none(), "acoustics; run Resonance"),
        ];
        // A prefab is given all of those where it is put.
        for (_, what) in lacks.iter().filter(|l| l.0 && !level.is_prefab()) {
            self.console.warn(format!("this map has no {what} on it"));
        }

        // A save's entities are made beside the ones that are there, because
        // a save whose entities will not load must leave the scene that is
        // running untouched.
        let restored = match save {
            None => None,
            Some(save) => {
                let mut world = EntityWorld::new(self.registry.clone());
                let count = world
                    .restore(&save.world)
                    .map_err(|e| anyhow::anyhow!("the save's entities would not restore: {e}"))?;
                Some((world, count))
            }
        };

        self.demo_level_leaving();
        // The game's last look at the old scene, now that the new one is known
        // to load.
        if self.has_scene() {
            self.with_game_mut(|game, engine| game.scene_unloading(engine));
        }
        // A demo starts from nothing but the scene it is of, and a save says
        // itself what there was.
        let keep = save.is_none() && !self.recording_demo() && !self.playing_demo();
        // t3; this part appears to carefully reset and load map data.
        let motion = self.physics.prop_motion();
        self.leave_scene(keep);
        let stayed = self.entities.ids();
        let loaded = match restored {
            Some((world, count)) => {
                self.entities = world;
                format!("{count} entities restored")
            }
            None => {
                let bounds = file.world.model_bounds();
                let how = Placing {
                    model_bounds: &bounds,
                    ..Default::default()
                };
                let made = self.entities.load(&file.entities, &how);
                if let Arrival::Past(mark, was) = arrival
                    && let Some(now) = self.landmark(mark)
                {
                    self.move_by(&stayed, now - was);
                }
                format!("{} entities", made.len())
            }
        };
        self.entities.set_trace(self.console.int("developer") >= 2);
        self.console.print(loaded);

        self.hang_sky(Arc::make_mut(&mut file.world));
        self.scenes.set_main(name, file.world.clone());
        // What its `live` instances are of comes with it rather than after it.
        self.read_what_it_wants(&file);
        if let Some(save) = save {
            self.restore_scenes(save);
        }

        // Static world geometry, so rigid-body props have something to land
        // on.
        self.physics = PhysicsProps::new(); // t3; this wipes the phys entity data. But brushes were not wiped
        // Models may have been recompiled since the last map.
        self.animations = crate::animation::Animations::new();
        // Shakes and punches are timed by the game clock, which the new map
        // (or the save) sets back: left alone, a shake started late in the
        // last map would last until this one caught up with it.
        self.view = Default::default();

        // Only the world section's solids now; the streamed sections' come
        // and go with them.
        self.physics.sync_scenes(&self.scenes, &self.entities);
        self.console.developer(format!(
            "  physics: {} static bodies, {} movers",
            self.physics.static_body_count(),
            self.physics.mover_count()
        ));
        // A prop that stayed goes on as it was going.
        if keep && !motion.is_empty() {
            let vfs = self.vfs.clone();
            self.physics.adopt_props(&self.entities, &vfs);
            for (id, linear, angular, awake) in motion {
                self.physics.set_prop_motion(id, linear, angular, awake);
            }
        }

        self.sky_color = self.sky_color_from_map();
        self.fog = self.fog_from_map();
        let level = &file.world;
        if level.section_count() > 1 {
            self.console.print(format!(
                "{} streamed sections: {}",
                level.section_count() - 1,
                level
                    .sections
                    .iter()
                    .skip(1)
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        self.rebuild_nav();
        self.load_generation += 1;
        self.resources.collect();
        // Before the entities' spawn requests are taken: an `infodecal`
        // places its decal there, and clearing the old map's after would
        // take the new one with them.
        self.ui_scene_loaded();
        self.accumulator = 0.0;
        // Whatever the last scene was playing is not playing any more, less
        // what stayed: music that plays on through a doorway.
        let entities = &self.entities;
        self.entity_voices
            .retain(|&id, _| keep && entities.exists(id));
        let playing: Vec<_> = self.entity_voices.values().copied().collect();
        self.audio.stop_all_but(&playing);

        let Some(save) = save else {
            // Seeded by the map, so a fresh start of a map rolls the same way
            // each time, which a bug report can then reproduce.
            self.rng = kerosene_math::Rng::new(kerosene_math::Rng::seed_from(name));
            self.spawn_player();
            self.time = 0.0;
            self.tick_count = 0;
            // A map's script loads after every entity exists, so
            // `on_map_start` can find them. A map without one is the normal
            // case and is silent.
            self.load_scene_script(name);
            // ...and any `logic_script` that named a file of its own got its
            // request in during spawn. An `instance` got one in for a scene,
            // which may have both in it.
            for _ in 0..MAX_NESTED {
                if self.entities.pending_requests() == 0 {
                    break;
                }
                self.take_entity_requests();
            }
            self.call_script_hook(kerosene_script::hooks::MAP_START, vec![]);
            self.with_game_mut(|game, engine| game.scene_loaded(engine));
            self.demo_level_loaded(true);
            return Ok(());
        };

        self.time = save.time;
        self.tick_count = save.tick;
        self.restore_from(save);
        self.demo_level_loaded(false);
        Ok(())
    }

    /// Put the sky the map names, `worldspawn`'s `skyname`, on the faces that
    /// have `tools/skybox` to say where it shows: its own, or those of a scene
    /// that is added to it.
    pub(crate) fn hang_sky(&mut self, level: &mut World) {
        const SKY: u32 = kerosene_world::surf::SKY;
        if !level.materials.iter().any(|m| m.flags & SKY != 0) {
            return;
        }
        let world = self.in_main_scene("worldspawn");
        let name = world.and_then(|id| self.entities.keyvalue_text(id, "skyname"));
        let name = name.filter(|name| !name.is_empty());
        let name = name.as_deref().unwrap_or("dev/sky_kero");
        match kerosene_asset::Material::load(self.vfs.as_ref(), name) {
            Ok(_) => level.replace_material(&["tools/skybox", "tools/sky"], name),
            Err(e) => self
                .console
                .warn(format!("the map's sky, `{name}`, would not load: {e}")),
        }
    }

    /// Move what came from another scene to where that is in this one.
    fn move_by(&mut self, stayed: &[EntityId], by: Vec3) {
        for &id in stayed {
            if let Some(e) = self.entities.get_mut(id).filter(|e| e.parent().is_none()) {
                e.origin += by;
            }
        }
        // And what hangs from it, without having been seen on the way.
        self.entities.follow_parents();
        self.entities.begin_tick();
    }

    /// The first entity of a class that came with the scene the game is in.
    fn in_main_scene(&self, class: &str) -> Option<EntityId> {
        let mut entities = self.entities.iter();
        let found =
            entities.find(|e| e.scene == SceneId::MAIN && e.classname.eq_ignore_ascii_case(class));
        found.map(|e| e.id)
    }

    /// The sun's colour, which is also what the sky is tinted.
    ///
    /// Radiance reads the same `_light` value to bake the lighting, so a map
    /// lit by a warm sun gets a warm sky without anyone stating it twice.
    /// White when a map has no `light_environment`, since a tint of nothing
    /// is the same as no tint.
    pub(super) fn sky_color_from_map(&self) -> Vec3 {
        let Some(id) = self.in_main_scene("light_environment") else {
            return Vec3::ONE;
        };
        let Some(entity) = self.entities.get(id) else {
            return Vec3::ONE;
        };
        // "r g b brightness"; the brightness belongs to the lighting compile
        // and would blow the sky out if it were applied here as well.
        let raw = entity.fields.text("_light").unwrap_or_default();
        let numbers: Vec<f32> = raw
            .split_whitespace()
            .take(3)
            .filter_map(|n| n.parse::<f32>().ok())
            .collect();
        if numbers.len() < 3 {
            return Vec3::ONE;
        }
        Vec3::new(numbers[0], numbers[1], numbers[2]) / 255.0
    }

    /// The fog `worldspawn` asks for: `fogenable`, and the keys that say what
    /// it looks like, which have the schema's defaults when they are missing.
    pub(super) fn fog_from_map(&self) -> Option<kerosene_render::Fog> {
        let world = self.in_main_scene("worldspawn")?;
        if !self.entities.keyvalue_bool(world, "fogenable", false) {
            return None;
        }
        let color: Vec<f32> = self
            .entities
            .keyvalue_text(world, "fogcolor")
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        let color = match color[..] {
            [r, g, b, ..] => Vec3::new(r, g, b),
            _ => Vec3::new(150.0, 165.0, 180.0),
        };
        let number = |key, default| self.entities.keyvalue_f32(world, key, default);
        Some(kerosene_render::Fog::new(
            color,
            number("fogstart", 256.0),
            number("fogend", 4096.0),
            number("fogmaxdensity", 1.0),
        ))
    }

    /// Put the player at an `info_player_start`, or somewhere sane if there is
    /// none.
    pub(super) fn spawn_player(&mut self) {
        let spawn = self.in_main_scene("info_player_start");
        let spawn = spawn.and_then(|id| self.entities.get(id).map(|e| (e.origin, e.angles)));

        let (origin, angles) = match spawn {
            Some(found) => found,
            None => {
                self.console
                    .warn("no info_player_start; spawning at the world origin");
                (Vec3::ZERO, Angles::ZERO)
            }
        };

        // Dying is letting go. Without this the hold outlives its holder: the
        // next tick steers the prop from wherever it was toward a hold point
        // in front of the spawn, dragging it across the level.
        if let Some(held) = self.held_prop.take() {
            self.physics.launch_prop(held.id, Vec3::ZERO);
        }

        let player = self.entities.spawn("player");
        self.entities.player = Some(player);
        if let Some(e) = self.entities.get_mut(player) {
            e.origin = origin;
        }
        // The old body goes as the new one arrives: a respawn that left the
        // first behind, at the place of death, gave `find_by_class` and scripts
        // something to trip over. What hung from it goes on with the player.
        if let Some(old) = self.player.entity.take() {
            self.entities.hand_over(old, player);
            self.entities.remove(old);
        }

        self.player = PlayerState {
            entity: Some(player),
            // Lifted slightly so the first ground trace has somewhere to land
            // rather than starting flush with the floor.
            movement: MoveState {
                origin: origin + Vec3::Z,
                ..Default::default()
            },
            view_angles: angles.clamped_view(),
            previous_origin: origin,
            previous_view_height: MoveState::default().view_height,
            moved: MoveResult::default(),
            health: self.max_health,
            // Carried across a respawn rather than cleared: a player who died
            // with the use key held should have to let go and press again,
            // not immediately use whatever they spawn facing. The same goes
            // for a held attack button.
            use_held: self.player.use_held,
            attack_held: self.player.attack_held,
            step_distance: 0.0,
            step_index: self.player.step_index,
        };
        self.view_forced = true;
        self.with_game_mut(|game, engine| game.player_spawned(engine));
    }

    /// Put the player back at the map's start, alive and at full health:
    /// what the engine does on death unless [`Game::player_died`] took it
    /// over, for a game that did and has finished its death screen.
    ///
    /// [`Game::player_died`]: crate::Game::player_died
    pub fn respawn_player(&mut self) {
        if self.has_scene() {
            self.spawn_player();
        }
    }

    /// Move the player to `origin`, standing still, and face them along
    /// `angles` if given: `setpos`, `point_teleport`, a reloaded map. The
    /// move is not traced; somewhere solid is the caller's mistake to make.
    pub fn teleport_player(&mut self, origin: Vec3, angles: Option<Angles>) {
        self.player.movement.origin = origin;
        self.player.previous_origin = origin;
        self.player.movement.velocity = Vec3::ZERO;
        self.player.movement.on_ground = false;
        self.player.movement.parkour = Default::default();
        if let Some(e) = self.player.entity.and_then(|id| self.entities.get_mut(id)) {
            e.origin = origin;
        }
        if let Some(angles) = angles {
            self.set_view_angles(angles);
        }
    }

    /// Whether the player has health left. A game that handles
    /// [`Game::player_died`] itself leaves the
    /// player dead until it calls [`respawn_player`](Engine::respawn_player)
    /// or loads a save; meanwhile they neither move nor use anything.
    pub fn player_alive(&self) -> bool {
        self.player.health > 0.0
    }

    /// The health the player spawns with; 100 unless the game says.
    pub fn player_max_health(&self) -> f32 {
        self.max_health
    }

    /// Set the health the player spawns with. The player's current health is
    /// capped to it, and is otherwise left alone.
    pub fn set_player_max_health(&mut self, max: f32) {
        self.max_health = max.max(1.0);
        self.player.health = self.player.health.min(self.max_health);
    }

    /// Queue a change of scene for the start of the next frame.
    ///
    /// Deferred rather than immediate because a change of scene unloads everything
    /// the current tick is standing on.
    pub fn request_scene(&mut self, name: &str) {
        self.pending_scene = Some(name.to_string());
        self.pending_change = None;
    }

    pub fn has_pending_scene(&self) -> bool {
        self.pending_scene.is_some() || self.pending_change.is_some()
    }

    /// Take the requested scene without loading it, for a host that wants to
    /// handle the error itself.
    pub fn take_pending_scene(&mut self) -> Option<String> {
        self.pending_scene.take()
    }

    /// Load the scene the console asked for, if it asked for one.
    ///
    /// `frame` does this on its own; a host that drives `tick` directly --
    /// the headless runner -- calls it between ticks, or `map` typed from a
    /// script or a `+map` on the command line is set and never read.
    pub fn load_pending_scene(&mut self) {
        if let Some(map) = self.pending_scene.take()
            && let Err(e) = self.load_scene(&map)
        {
            self.load_failed(format!("{e}"));
            self.stop_demo();
        }
        if let Some(change) = self.pending_change.take() {
            self.make_change(change);
        }
        self.loading_done();
    }
}
