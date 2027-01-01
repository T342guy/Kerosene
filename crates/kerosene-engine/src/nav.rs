// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Where an NPC may walk, and how to get there.
//!
//! Cleave works out the floors a character can stand on, each marked allow or
//! avoid, and the compiled scene carries them. The engine builds the graph over
//! them as scenes come and go, so a game asks for a path with one call and
//! nothing is worked out per request that could have been worked out before.

use crate::engine::Engine;
use kerosene_math::{Pose, Vec3};
use kerosene_walk::{NavGraph, WalkFace, Walkmap};

/// How far above or below a face a point may be and still count as on it,
/// when a game asks from a character's feet.
pub const STAND_TOLERANCE: f32 = 32.0;

/// Where can be walked, and the graph over it.
pub struct Nav {
    /// The faces.
    pub walkmap: Walkmap,
    /// Which faces touch.
    pub graph: NavGraph,
}

impl Nav {
    /// Build the graph over a walkmap.
    pub fn new(walkmap: Walkmap) -> Nav {
        let graph = NavGraph::build(&walkmap);
        Nav { walkmap, graph }
    }

    /// Waypoints from `start` to `goal` over walkable faces, both ends
    /// included; `None` when either end is off the walkable floor or no
    /// route joins them.
    pub fn find_path(&self, start: Vec3, goal: Vec3) -> Option<Vec<Vec3>> {
        self.graph
            .find_path(&self.walkmap, start, goal, STAND_TOLERANCE)
    }

    /// Whether a character could stand at `point`.
    pub fn walkable(&self, point: Vec3) -> bool {
        self.walkmap.walkable(point, STAND_TOLERANCE)
    }
}

/// A floor, where its scene has been put.
fn placed(face: &WalkFace, pose: &Pose) -> WalkFace {
    WalkFace {
        vertices: face.vertices.iter().map(|&v| pose.to_world(v)).collect(),
        normal: pose.direction_to_world(face.normal),
        rule: face.rule,
        bounds: pose.bounds_of(face.bounds),
    }
}

impl Engine {
    /// Work out where can be walked again: a scene has come or gone.
    ///
    /// A scene that hangs from something moves, and is no floor to plan a walk
    /// over; nor is one that was put down on its side.
    pub(crate) fn rebuild_nav(&mut self) {
        let mut walk = Walkmap::default();
        for scene in self.scenes.iter() {
            let root = scene.root.and_then(|id| self.entities.get(id));
            let pose = scene.pose(&self.entities);
            let level = pose.angles.pitch == 0.0 && pose.angles.roll == 0.0;
            if level && root.is_none_or(|root| root.parent().is_none()) {
                let faces = scene.world.walk.faces.iter();
                walk.faces.extend(faces.map(|face| placed(face, &pose)));
            }
        }
        self.nav = (!walk.faces.is_empty()).then(|| Nav::new(walk));
        if let Some(Nav { graph, .. }) = &self.nav {
            log::debug!(
                "walk: {} faces, {} links",
                graph.node_count(),
                graph.edge_count()
            );
        }
    }

    /// Where can be walked in the loaded scenes, if there is floor in them to
    /// walk on.
    pub fn nav(&self) -> Option<&Nav> {
        self.nav.as_ref()
    }

    /// Waypoints for a character from `start` to `goal`. See
    /// [`Nav::find_path`].
    pub fn find_path(&self, start: Vec3, goal: Vec3) -> Option<Vec<Vec3>> {
        self.nav()?.find_path(start, goal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineConfig;

    #[test]
    fn the_base_room_has_a_path_across_its_floor() {
        let mut engine = Engine::new(&EngineConfig::default());
        engine.load_scene(crate::base::FALLBACK_MAP).unwrap();
        let nav = engine.nav().expect("the room was compiled with walk data");
        assert!(nav.walkable(Vec3::new(96.0, 256.0, 0.0)));
        // Five faces -- the floor split around the plinth, and its top --
        // that meet at T-junctions, not whole edges.
        assert!(nav.graph.edge_count() > 0, "the floor's faces are linked");
        let path = engine
            .find_path(Vec3::new(96.0, 256.0, 0.0), Vec3::new(700.0, 100.0, 0.0))
            .expect("one room, one floor");
        assert_eq!(path.first(), Some(&Vec3::new(96.0, 256.0, 0.0)));
        assert_eq!(path.last(), Some(&Vec3::new(700.0, 100.0, 0.0)));
        assert_eq!(
            engine.find_path(Vec3::new(96.0, 256.0, 0.0), Vec3::new(5000.0, 0.0, 0.0)),
            None
        );
    }
}
