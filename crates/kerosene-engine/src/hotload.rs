// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Reloading a scene when it is rebuilt: `map_autoreload`.
//!
//! What `kerosene-tools play --watch` turns on, so a map saved in the editor
//! is rebuilt by Kiln and walked into without restarting the game. The
//! engine looks at the files of the loaded scenes once a second. When the one
//! the game is in changes it loads again, and the player is put back where
//! they stood; when a scene that was added does, its copies are made again
//! where they are.
//!
//! Kiln writes a map's build stamp (`.kbuild`) after the last compiler is
//! done with it, so where there is one that is what is watched: the `.kscene_c`
//! itself is rewritten by each compiler in turn, and watching it would load
//! the map unlit, then lit.

use crate::engine::Engine;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::SystemTime;

/// How often the file is looked at, in seconds of real time.
const INTERVAL: f32 = 1.0;

/// The files being watched, and when each was last written.
#[derive(Default, Debug)]
pub(crate) struct MapWatch {
    files: BTreeMap<String, (Option<PathBuf>, Option<SystemTime>)>,
    since: f32,
}

fn written(file: &std::path::Path) -> Option<SystemTime> {
    file.metadata().and_then(|m| m.modified()).ok()
}

impl Engine {
    /// Once a frame: reload what has been rebuilt since it was loaded, if
    /// `map_autoreload` is on.
    pub(crate) fn watch_map(&mut self, real_dt: f32) {
        if self.console.int("map_autoreload") == 0 {
            return;
        }
        let Some(main) = self.scene_name().map(str::to_string) else {
            return;
        };
        let (watch, scenes, vfs) = (&mut self.map_watch, &self.scenes, &self.vfs);
        watch
            .files
            .retain(|name, _| scenes.iter().any(|s| s.name == *name));
        for scene in scenes.iter() {
            if watch.files.contains_key(&scene.name) {
                continue;
            }
            // Loaded since the last look: start watching it, as it is.
            let path = |ext| vfs.disk_path(&format!("maps/{}.{ext}", scene.name));
            let file = path(kerosene_vfs::ext::BUILD_STAMP)
                .or_else(|| path(kerosene_vfs::ext::SCENE_COMPILED));
            let when = file.as_deref().and_then(written);
            watch.files.insert(scene.name.clone(), (file, when));
        }
        watch.since += real_dt;
        if watch.since < INTERVAL {
            return;
        }
        watch.since = 0.0;
        let mut rebuilt = Vec::new();
        for (name, (file, when)) in &mut watch.files {
            let now = file.as_deref().and_then(written);
            if now.is_some() && now != *when {
                *when = now;
                rebuilt.push(name.clone());
            }
        }

        for name in &rebuilt {
            self.console
                .print(format!("{name} was rebuilt; reloading it"));
        }
        if !rebuilt.contains(&main) {
            rebuilt.iter().for_each(|name| self.rebuild_scene(name));
            return;
        }
        let origin = self.player.movement.origin;
        let angles = self.player.view_angles;
        match self.load_scene(&main) {
            Ok(()) => self.teleport_player(origin, Some(angles)),
            Err(e) => self.console.error(format!("reloading {main}: {e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::{Engine, EngineConfig};
    use kerosene_math::{Angles, Vec3};

    #[test]
    fn a_rebuilt_map_is_reloaded_with_the_player_where_they_stood() {
        let dir = std::env::temp_dir().join(format!("kerosene-hotload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("maps")).unwrap();
        // The base content's room, as a loose file that can be rewritten.
        let name = crate::base::FALLBACK_MAP;
        let bytes = Engine::new(&EngineConfig::default())
            .vfs()
            .read(&format!("maps/{name}.kscene_c"))
            .unwrap();
        let loose = dir.join(format!("maps/{name}.kscene_c"));
        std::fs::write(&loose, &bytes).unwrap();

        let config = EngineConfig {
            content_paths: vec![dir.clone()],
            ..EngineConfig::default()
        };
        let mut engine = Engine::new(&config);
        engine.console.set("map_autoreload", "1");
        engine.load_scene(name).unwrap();
        engine.frame(0.0, &Default::default());
        let spot = engine.player.movement.origin + Vec3::new(16.0, 0.0, 0.0);
        engine.teleport_player(spot, Some(Angles::new(0.0, 45.0, 0.0)));
        let generation = engine.load_generation();

        // Nothing changed: nothing happens.
        engine.frame(1.5, &Default::default());
        assert_eq!(engine.load_generation(), generation);

        // Rebuilt: it loads again, and the player is still there.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&loose)
            .unwrap()
            .set_modified(later)
            .unwrap();
        engine.frame(1.5, &Default::default());
        assert_ne!(engine.load_generation(), generation);
        // Where they stood, give or take the ticks that ran after it: they
        // may have settled onto the floor, but not been sent to the start.
        let at = engine.player.movement.origin;
        assert_eq!((at.x, at.y), (spot.x, spot.y));
        assert_eq!(engine.player.view_angles.yaw, 45.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
