// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! A compiled level's solids as bodies in the [`PhysicsWorld`].
//!
//! Props need something to land on. What is solid in the world becomes static
//! bodies, one section at a time so a streamed level only pays for what is
//! resident, and each solid entity with geometry (a door, a pane of glass)
//! becomes a set of static bodies the caller re-places as the entity moves and
//! takes away when it goes.

use crate::rigid::{Body, PhysicsWorld};
use kerosene_math::{Angles, Quat, Vec3};
use kerosene_world::{Model, World, contents, triangle_flags};
use std::collections::BTreeMap;

impl PhysicsWorld {
    /// Add one section of a scene placed at `origin` and `angles`: everything
    /// solid that belongs to no entity and is not a player or monster clip
    /// volume. Returns the bodies, for [`PhysicsWorld::destroy_body`] when the
    /// section unloads.
    pub fn add_section(
        &mut self,
        world: &World,
        section: usize,
        origin: Vec3,
        angles: Angles,
    ) -> Vec<Body> {
        match world.models.first() {
            Some(m) => {
                let rotation = Quat::from_mat3(&angles.to_mat3());
                self.add_solids(world, m, Some(section as u32), origin, rotation)
            }
            None => Vec::new(),
        }
    }

    /// Add the bodies of one entity's model, placed at `origin` and `angles`.
    /// None of them, if nothing of it is solid to a prop: a trigger, a ladder.
    pub fn add_mover(
        &mut self,
        world: &World,
        model: usize,
        origin: Vec3,
        angles: Angles,
    ) -> Vec<Body> {
        match world.models.get(model) {
            Some(m) => {
                let rotation = Quat::from_mat3(&angles.to_mat3());
                self.add_solids(world, m, None, origin, rotation)
            }
            None => Vec::new(),
        }
    }

    fn add_solids(
        &mut self,
        world: &World,
        model: &Model,
        section: Option<u32>,
        position: Vec3,
        rotation: Quat,
    ) -> Vec<Body> {
        let solid = &world.collision;
        let here = |s: u32| section.is_none_or(|section| s == section);
        let (hulls, triangles) = solid.solids(model.tree);

        let mut bodies = Vec::new();
        for index in hulls {
            let hull = &solid.hulls[index as usize];
            if !here(hull.section) || !blocks_props(hull.contents) {
                continue;
            }
            match self.add_static_hull(&solid.hull_corners(hull), position, rotation) {
                Some(body) => bodies.push(body),
                None => log::debug!("physics: skipped degenerate solid {index}"),
            }
        }

        // Triangles go in a mesh at a time.
        let mut meshes: BTreeMap<u32, Vec<[u32; 3]>> = BTreeMap::new();
        for index in triangles {
            let t = &solid.triangles[index as usize];
            if !here(t.section.into()) || !blocks_props(t.contents) {
                continue;
            }
            let mesh = meshes.entry(t.mesh).or_default();
            mesh.push(t.points);
            if t.flags & triangle_flags::OPEN != 0 {
                // A sheet is solid from behind as well.
                let [a, b, c] = t.points;
                mesh.push([a, c, b]);
            }
        }
        for (mesh, triangles) in meshes {
            match self.add_static_mesh(&solid.points, &triangles, position, rotation) {
                Some(body) => bodies.push(body),
                None => log::debug!("physics: skipped degenerate mesh {mesh}"),
            }
        }
        bodies
    }
}

/// Whether something is solid to a prop, rather than to nothing or only to a
/// particular kind of actor.
fn blocks_props(what: u32) -> bool {
    what & contents::MASK_SOLID != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rigid::BodyMaterial;
    use kerosene_math::Aabb;

    /// A world of one model, with whatever `fill` puts in it.
    fn world(fill: impl FnOnce(&mut World) -> (Vec<u32>, Vec<u32>)) -> World {
        let mut world = World::default();
        let (hulls, triangles) = fill(&mut world);
        let tree = world.collision.build_tree(&hulls, &triangles);
        world.models.push(Model {
            tree,
            ..Default::default()
        });
        world
    }

    /// Where a small crate dropped from here comes to rest.
    fn drop_from(physics: &mut PhysicsWorld, at: Vec3) -> Vec3 {
        let crate_ = physics.add_dynamic_box_material(
            Vec3::splat(8.0),
            at,
            Quat::IDENTITY,
            BodyMaterial::default(),
        );
        for _ in 0..192 {
            physics.step(1.0 / 64.0);
        }
        let (rest, _) = physics.body_transform(crate_);
        physics.destroy_body(crate_);
        rest
    }

    #[test]
    fn a_crate_lands_on_solids_and_glass_and_falls_through_clips() {
        for (what, lands) in [
            (contents::SOLID, true),
            (contents::WINDOW, true),
            (contents::GRATE, true),
            (contents::PLAYER_CLIP, false),
            (contents::WATER, false),
        ] {
            let world = world(|w| {
                let b = Aabb::new(Vec3::new(-64.0, -64.0, -16.0), Vec3::new(64.0, 64.0, 0.0));
                (vec![w.collision.add_box(b, 0, what)], Vec::new())
            });
            let mut physics = PhysicsWorld::new();
            let bodies = physics.add_section(&world, 0, Vec3::ZERO, Angles::ZERO);
            assert_eq!(bodies.len(), usize::from(lands), "{what}");
            let z = drop_from(&mut physics, Vec3::new(0.0, 0.0, 40.0)).z;
            assert_eq!((z - 8.0).abs() < 1.0, lands, "{what}: {z}");
        }
    }

    #[test]
    fn a_crate_rests_in_a_bowl_and_on_either_side_of_a_sheet() {
        // A valley, as a sheet with no underneath.
        let world = world(|w| {
            let points = [
                Vec3::new(-64.0, -64.0, 64.0),
                Vec3::new(-64.0, 64.0, 64.0),
                Vec3::new(0.0, -64.0, 0.0),
                Vec3::new(0.0, 64.0, 0.0),
                Vec3::new(64.0, -64.0, 64.0),
                Vec3::new(64.0, 64.0, 64.0),
            ];
            let triangles = [[0, 2, 1], [1, 2, 3], [2, 4, 3], [3, 4, 5]].map(|t| (t, 0));
            let mesh = w
                .collision
                .add_mesh(&points, &triangles, contents::SOLID, 0);
            (Vec::new(), mesh.collect())
        });
        let mut physics = PhysicsWorld::new();
        assert_eq!(
            physics
                .add_section(&world, 0, Vec3::ZERO, Angles::ZERO)
                .len(),
            1
        );
        let rest = drop_from(&mut physics, Vec3::new(20.0, 0.0, 80.0));
        assert!(
            rest.x.abs() < 4.0 && rest.z > 5.0 && rest.z < 16.0,
            "{rest}"
        );

        // The same thing upside down is a ridge, and is solid from there too.
        let mut physics = PhysicsWorld::new();
        let over = Angles::new(0.0, 0.0, 180.0);
        let at = Vec3::new(0.0, 0.0, 64.0);
        assert_eq!(physics.add_mover(&world, 0, at, over).len(), 1);
        let rest = drop_from(&mut physics, Vec3::new(20.0, 0.0, 80.0));
        assert!(rest.x > 24.0, "it slides off down the outside: {rest}");
    }

    #[test]
    fn a_turned_mover_is_where_its_entity_is() {
        // A plank, a pace out from what it turns about.
        let world = world(|w| {
            let b = Aabb::new(Vec3::new(32.0, -16.0, -8.0), Vec3::new(96.0, 16.0, 0.0));
            (vec![w.collision.add_box(b, 0, contents::SOLID)], Vec::new())
        });
        let mut physics = PhysicsWorld::new();
        let hinge = Vec3::new(100.0, 200.0, 50.0);
        physics.add_mover(&world, 0, hinge, Angles::new(0.0, 90.0, 0.0));
        // Turned a quarter to the left, it reaches out along +Y.
        let on = drop_from(&mut physics, hinge + Vec3::new(0.0, 64.0, 40.0));
        assert!((on.z - 58.0).abs() < 1.0, "{on}");
        let off = drop_from(&mut physics, hinge + Vec3::new(64.0, 0.0, 40.0));
        assert!(off.z < 0.0, "{off}");
    }
}
