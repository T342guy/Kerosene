// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Rigid-body props, driven by [`kerosene_physics::rigid`].
//!
//! Player movement stays in [`kerosene_physics`] -- that is Source's
//! `gamemovement`, and it is the feel of the game. Everything the player is
//! *not* lives here: physics props, the bodies that tumble, roll and settle.
//! Box3D (through `PhysicsWorld`) simulates them in native Kerosene units,
//! so there is no coordinate conversion anywhere in this file.
//!
//! What is solid in a scene becomes static bodies so props have something to
//! land on. Each `prop_physics` entity gets one dynamic body, the convex
//! hull of its model, and every tick the body's pose is written back to the
//! entity so the renderer draws the prop exactly where the simulation put it.
//! To the player's own movement, and to a bullet, it is that same hull.

use crate::scenes::{Scene, Scenes};
use kerosene_entity::{Entity, EntityId, EntityWorld, ModelRole, SceneId};
use kerosene_math::{Aabb, Angles, Pose, Quat, Vec3};
use kerosene_physics::rigid::{Body, BodyMaterial, Hull, PhysicsWorld};
use kerosene_vfs::Vfs;
use kerosene_world::Sweep;
use std::collections::BTreeMap;
use std::sync::Arc;

mod solid;
pub(crate) use solid::Solid;

/// What a model is to the simulation.
struct Shape {
    /// The middle of the model's bounds, in model space. Bodies are centred on
    /// it, so a model built off-centre still sits where it draws.
    center: Vec3,
    /// Half its bounds.
    half_extent: Vec3,
    /// Its convex hull, about `center`. `None` for a model that is a box, or
    /// too flat to be anything else.
    hull: Option<Hull>,
    /// The material most of it is made of.
    material: String,
}

impl Shape {
    /// The shape of a `.kmdl`, by the name an entity refers to it.
    fn load(vfs: &Vfs, name: &str) -> Option<Shape> {
        let bytes = vfs.read(&kerosene_asset::model_path(name)).ok()?;
        Some(Shape::of(&kerosene_asset::Model::from_bytes(&bytes).ok()?))
    }

    fn of(model: &kerosene_asset::Model) -> Shape {
        let center = model.bounds.center();
        let half_extent = (model.bounds.size() * 0.5).max(Vec3::splat(0.5));
        let hull = Hull::around(
            &model
                .vertices
                .iter()
                .map(|v| Vec3::from_array(v.position) - center)
                .collect::<Vec<_>>(),
        )
        // A crate's hull is a box, and the solver is quicker with one it
        // knows to be.
        .filter(|hull| {
            let solid = half_extent.element_product() * 8.0;
            (hull.volume() - solid).abs() > solid * 0.001
        });
        let largest = (0..model.meshes.len()).max_by_key(|&i| {
            // The first of equals, which is not what `max_by_key` gives.
            (model.meshes[i].index_count, std::cmp::Reverse(i))
        });
        Shape {
            center,
            half_extent,
            hull,
            material: largest.map_or_else(String::new, |i| model.mesh_material(i).to_string()),
        }
    }

    /// Where its body goes, for an entity at this pose.
    fn at(&self, pose: Pose) -> (Vec3, Quat) {
        let rotation = Quat::from_mat3(&pose.rotation());
        (pose.origin + rotation * self.center, rotation)
    }

    /// Its corners, for a body at this pose.
    fn corners(&self, position: Vec3, rotation: Quat) -> Vec<Vec3> {
        match &self.hull {
            Some(hull) => hull
                .corners()
                .iter()
                .map(|&corner| position + rotation * corner)
                .collect(),
            None => box_corners(self.half_extent, position, rotation).to_vec(),
        }
    }

    /// Its edges, as pairs of corners, for a body at this pose.
    fn edges(&self, position: Vec3, rotation: Quat) -> Vec<(Vec3, Vec3)> {
        match &self.hull {
            Some(hull) => hull
                .edges()
                .iter()
                .map(|(a, b)| (position + rotation * *a, position + rotation * *b))
                .collect(),
            None => {
                let corners = box_corners(self.half_extent, position, rotation);
                Aabb::EDGES.map(|(a, b)| (corners[a], corners[b])).to_vec()
            }
        }
    }

    /// The space it takes up, in cubic units.
    fn volume(&self) -> f32 {
        match &self.hull {
            Some(hull) => hull.volume(),
            None => self.half_extent.element_product() * 8.0,
        }
    }
}

/// A dynamic body, and the shape of the model it is for.
struct PropBody {
    body: Body,
    shape: Arc<Shape>,
}

/// A prop knocking against something in the last step.
#[derive(Clone, Debug, PartialEq)]
pub struct Impact {
    /// The prop.
    pub id: EntityId,
    /// The material it is mostly made of.
    pub material: String,
    /// Where it was hit.
    pub point: Vec3,
    /// How fast it and what it met were closing, in units per second.
    pub speed: f32,
}

/// One solid entity made of geometry (a door, a pane of glass, a fan) as a set
/// of static bodies that follow it. None of them, if nothing of it is solid to
/// a prop.
struct Mover {
    bodies: Vec<Body>,
    /// Where the bodies were last put, so one standing still is left alone.
    placed: Pose,
}

/// A prop that does not move of itself: a static one, an animated one, or a
/// physics prop that hangs from something.
struct Still {
    body: Body,
    shape: Arc<Shape>,
    placed: Pose,
    /// And the same again for the player to walk into.
    solid: Solid,
}

/// What is solid in a scene, less the entities in it.
struct SceneBodies {
    placed: Pose,
    /// The bodies of each section, for those that are resident.
    sections: Vec<Option<Vec<Body>>>,
    /// The revision of the scene's [`Streaming`](crate::streaming::Streaming)
    /// that they go by.
    revision: Option<u64>,
}

/// The rigid-body simulation and the entities it drives.
///
/// Everything here is kept in order. The solver works through bodies in the
/// order they were made, so bodies made, dropped or pushed in a hash map's
/// order -- another one every run -- would settle another way every run, and
/// a [demo](crate::demo) could not be played back.
pub struct PhysicsProps {
    pub rigid: PhysicsWorld,
    props: BTreeMap<EntityId, PropBody>,
    still: BTreeMap<EntityId, Still>,
    /// Entities made of geometry.
    movers: BTreeMap<EntityId, Mover>,
    scenes: BTreeMap<SceneId, SceneBodies>,
    /// The player, as the simulation sees them.
    player: Option<PlayerBody>,
    /// Each model's shape, by name, or `None` for one that would not load: a
    /// prop with a missing `.kmdl` is warned about once and not every tick.
    shapes: BTreeMap<String, Option<Arc<Shape>>>,
}

/// The player's presence in the rigid world.
///
/// Without one the player was a hole in the simulation: props fell through
/// them, and no amount of walking into a crate moved it, because nothing the
/// player did ever reached the solver. It is kinematic rather than dynamic --
/// the player's own movement code is the authority on where they are, and a
/// dynamic body would be shoved around by the very props it is meant to shove.
struct PlayerBody {
    body: Body,
    /// Half-extents the body was built with. Ducking changes the hull, and a
    /// body cannot be resized, so a change means building a new one.
    half_extent: Vec3,
}

impl PhysicsProps {
    pub fn new() -> PhysicsProps {
        PhysicsProps {
            rigid: PhysicsWorld::new(),
            props: BTreeMap::new(),
            still: BTreeMap::new(),
            movers: BTreeMap::new(),
            scenes: BTreeMap::new(),
            player: None,
            shapes: BTreeMap::new(),
        }
    }

    /// Bring the bodies of everything made of geometry in step with the scenes
    /// that are loaded, what of them is resident, and where they and their
    /// entities are.
    ///
    /// Every solid entity made of geometry (a door, a `breakable`, a game's own
    /// class) has static bodies of its own, kept at its pose and gone when it
    /// is: a closed door blocks a thrown prop and an open one lets it through,
    /// and so does a window once it is broken. Triggers, water, ladders and
    /// the player and monster clip volumes are solid only to specific actors
    /// and have none.
    pub fn sync_scenes(&mut self, scenes: &Scenes, entities: &EntityWorld) {
        let rigid = &mut self.rigid;
        self.scenes.retain(|&id, bodies| {
            let stays = scenes.get(id).is_some();
            if !stays {
                for body in bodies.sections.drain(..).flatten().flatten() {
                    rigid.destroy_body(body);
                }
            }
            stays
        });
        for scene in scenes.iter() {
            self.sync_scene(scene, scene.pose(entities));
        }

        let rigid = &mut self.rigid;
        // A broken window, a killed door: it stops blocking props the moment it
        // stops being drawn and stops blocking the player.
        self.movers.retain(|&id, mover| {
            let exists = entities.exists(id);
            if !exists {
                for &body in &mover.bodies {
                    rigid.destroy_body(body);
                }
            }
            exists
        });
        for entity in entities.iter() {
            // Model 0 is a scene itself.
            let Some(model) = entity.scene_model.filter(|&m| m != 0) else {
                continue;
            };
            let pose = entity.pose();
            let mover = match self.movers.entry(entity.id) {
                std::collections::btree_map::Entry::Occupied(here) => here.into_mut(),
                std::collections::btree_map::Entry::Vacant(new) => {
                    let Some(scene) = scenes.get(entity.scene) else {
                        continue;
                    };
                    let bodies = rigid.add_mover(&scene.world, model, pose.origin, pose.angles);
                    new.insert(Mover {
                        bodies,
                        placed: pose,
                    })
                }
            };
            // One that is switched off is not there, the same as for the
            // player.
            let enabled = !entities.is_disabled(entity.id);
            for &body in &mover.bodies {
                rigid.set_enabled(body, enabled);
            }
            if pose != mover.placed {
                mover.placed = pose;
                move_bodies(rigid, &mover.bodies, pose);
            }
        }
    }

    /// Bring one scene's own bodies in step: some for a section the moment it
    /// is wanted, since a prop may be about to land on it, and none once it is
    /// unloaded.
    fn sync_scene(&mut self, scene: &Scene, pose: Pose) {
        let rigid = &mut self.rigid;
        let here = self.scenes.entry(scene.id).or_insert_with(|| SceneBodies {
            placed: pose,
            sections: Vec::new(),
            revision: None,
        });
        if here.placed != pose {
            here.placed = pose;
            for bodies in here.sections.iter().flatten() {
                move_bodies(rigid, bodies, pose);
            }
        }
        let revision = Some(scene.streaming.revision());
        if here.revision == revision {
            return;
        }
        here.revision = revision;
        here.sections.resize(scene.world.section_count(), None);
        for (section, bodies) in here.sections.iter_mut().enumerate() {
            let wanted = scene.streaming.is_resident(section);
            if wanted && bodies.is_none() {
                *bodies = Some(rigid.add_section(&scene.world, section, pose.origin, pose.angles));
            } else if !wanted {
                for body in bodies.take().unwrap_or_default() {
                    rigid.destroy_body(body);
                }
            }
        }
    }

    /// Where every prop that is still moving is: the points that hold a
    /// streamed section loaded.
    pub fn awake_prop_positions(&self) -> Vec<Vec3> {
        self.props
            .values()
            .filter(|p| self.rigid.is_awake(p.body))
            .map(|p| self.rigid.body_transform(p.body).0)
            .collect()
    }

    /// Create bodies for props that just appeared, drop bodies whose entity is
    /// gone, and write the simulation's pose back to every prop's entity.
    ///
    /// Called once per tick, after entity I/O has run (so a spawner's new
    /// props exist) and before anything draws.
    pub fn sync_and_step(
        &mut self,
        dt: f32,
        entities: &mut EntityWorld,
        scenes: &Scenes,
        vfs: &Vfs,
    ) {
        // Drop bodies for entities that no longer exist, or that have since
        // been hung from something or let go.
        let rigid = &mut self.rigid;
        self.props.retain(|&id, prop| {
            let stays = entities.get(id).is_some_and(|e| is_loose(entities, e));
            if !stays {
                rigid.destroy_body(prop.body);
            }
            stays
        });
        self.still.retain(|&id, still| {
            let stays = entities.get(id).is_some_and(|e| is_still(entities, e));
            if !stays {
                rigid.destroy_body(still.body);
            }
            stays
        });

        self.place_still_props(entities, vfs);
        self.adopt_props(entities, vfs);
        self.sync_scenes(scenes, entities);

        // Advance, then push every body's pose back into its entity.
        self.rigid.step(dt);
        for (&id, prop) in &self.props {
            let (position, rotation) = self.rigid.body_transform(prop.body);
            let origin = position - rotation * prop.shape.center;
            let angles = Angles::from_quat(rotation);
            if let Some(e) = entities.get_mut(id) {
                e.origin = origin;
                e.angles = angles;
            }
        }
    }

    /// A body for each prop that does not move of itself, where the model is.
    /// Solid to the player, to thrown props and to anything else in the
    /// simulation, the way Source's static props are, without being part of
    /// the compiled world. One that hangs from something is moved when that
    /// is.
    fn place_still_props(&mut self, entities: &EntityWorld, vfs: &Vfs) {
        for entity in entities.iter().filter(|e| is_still(entities, e)) {
            let pose = entity.pose();
            if let Some(still) = self.still.get_mut(&entity.id) {
                if still.placed != pose {
                    still.placed = pose;
                    let (position, rotation) = still.shape.at(pose);
                    self.rigid
                        .set_body_transform(still.body, position, rotation);
                    still.solid = Solid::new(still.shape.clone(), position, rotation);
                }
                continue;
            }
            let Some(name) = entity.fields.text("model") else {
                continue;
            };
            let Some(shape) = self.shape(vfs, &entity.classname, &name) else {
                continue;
            };
            let (position, rotation) = shape.at(pose);
            let body = match &shape.hull {
                Some(hull) => self.rigid.add_static_body(hull, position, rotation),
                None => self
                    .rigid
                    .add_static_box(shape.half_extent, position, rotation),
            };
            let still = Still {
                body,
                placed: pose,
                solid: Solid::new(shape.clone(), position, rotation),
                shape,
            };
            self.still.insert(entity.id, still);
        }
    }

    /// Give every physics prop without a body one, shaped from its model,
    /// where its entity stands.
    ///
    /// `sync_and_step` does this each tick; a restored game does it once
    /// straight away, so velocities can be put back on the bodies before
    /// anything steps.
    pub fn adopt_props(&mut self, entities: &EntityWorld, vfs: &Vfs) {
        let new: Vec<(EntityId, String, String, Pose)> = entities
            .iter()
            .filter(|e| is_loose(entities, e))
            .filter(|e| !self.props.contains_key(&e.id))
            .filter_map(|e| {
                let name = e.fields.text("model")?.into_owned();
                (!matches!(self.shapes.get(&name), Some(None))).then(|| {
                    let class = e.classname.to_string();
                    (e.id, class, name, e.pose())
                })
            })
            .collect();

        for (id, class, name, pose) in new {
            let Some(shape) = self.shape(vfs, &class, &name) else {
                continue;
            };
            // The body's mass, friction and bounciness come from the entity's
            // object properties (`mass`, `friction`, `elasticity`) so a
            // designer can make a heavy crate or a slippery one without
            // touching code.
            let material = prop_material(entities, id, shape.volume());
            // The body sits at the model's visual centre, so an off-centre
            // model still rests where it draws.
            let (position, rotation) = shape.at(pose);
            let body = match &shape.hull {
                Some(hull) => self
                    .rigid
                    .add_dynamic_hull(hull, position, rotation, material),
                None => self.rigid.add_dynamic_box_material(
                    shape.half_extent,
                    position,
                    rotation,
                    material,
                ),
            };
            self.props.insert(id, PropBody { body, shape });
        }
    }

    /// The shape of a model, read the first time it is asked for. `None` if it
    /// will not load, which is said once, as `class`'s trouble.
    fn shape(&mut self, vfs: &Vfs, class: &str, name: &str) -> Option<Arc<Shape>> {
        if let Some(known) = self.shapes.get(name) {
            return known.clone();
        }
        let shape = Shape::load(vfs, name).map(Arc::new);
        if shape.is_none() {
            log::warn!("physics: {class}: model {name} would not load; no body");
        }
        self.shapes.insert(name.to_string(), shape.clone());
        shape
    }

    /// The props that knocked against something in the last step, hardest
    /// first. Both, when two props knocked together.
    pub fn impacts(&self) -> Vec<Impact> {
        let hits = self.rigid.hits();
        if hits.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<Impact> = self
            .props
            .iter()
            .filter_map(|(&id, prop)| {
                // However many corners it came down on, it is one knock.
                let hit = hits
                    .iter()
                    .filter(|hit| hit.bodies.contains(&prop.body))
                    .max_by(|a, b| a.speed.total_cmp(&b.speed))?;
                Some(Impact {
                    id,
                    material: prop.shape.material.clone(),
                    point: hit.point,
                    speed: hit.speed,
                })
            })
            .collect();
        out.sort_by(|a, b| b.speed.total_cmp(&a.speed));
        out
    }

    /// Every prop's motion: `(entity, linear, angular, awake)`. What a saved
    /// game needs beyond the poses its entities already hold.
    pub fn prop_motion(&self) -> Vec<(EntityId, Vec3, Vec3, bool)> {
        self.props
            .iter()
            .map(|(&id, p)| {
                (
                    id,
                    self.rigid.linear_velocity(p.body),
                    self.rigid.angular_velocity(p.body),
                    self.rigid.is_awake(p.body),
                )
            })
            .collect()
    }

    /// Put a prop's motion back. `false` if it has no body.
    pub fn set_prop_motion(
        &mut self,
        id: EntityId,
        linear: Vec3,
        angular: Vec3,
        awake: bool,
    ) -> bool {
        let Some(prop) = self.props.get(&id) else {
            return false;
        };
        self.rigid.set_linear_velocity(prop.body, linear);
        self.rigid.set_angular_velocity(prop.body, angular);
        self.rigid.set_awake(prop.body, awake);
        true
    }

    /// Number of dynamic prop bodies currently simulated.
    pub fn prop_count(&self) -> usize {
        self.props.len()
    }

    /// Number of static bodies the scenes' own solids are.
    pub fn static_body_count(&self) -> usize {
        let sections = self.scenes.values().flat_map(|s| &s.sections);
        sections.flatten().map(Vec::len).sum()
    }

    /// Number of entities made of geometry (doors, windows) with bodies.
    pub fn mover_count(&self) -> usize {
        let solid = self.movers.values().filter(|m| !m.bodies.is_empty());
        solid.count()
    }

    /// Total bodies in the simulation (static world plus movers plus props).
    pub fn body_count(&self) -> usize {
        self.rigid.body_count()
    }

    /// Apply an instantaneous impulse to one prop's centre of mass, in world
    /// space -- a shot, a kick, an explosion.
    pub fn apply_impulse(&mut self, id: EntityId, impulse: Vec3) -> bool {
        match self.props.get(&id) {
            Some(prop) => {
                self.rigid.apply_impulse(prop.body, impulse);
                true
            }
            None => false,
        }
    }

    /// Wake one prop with a small upward nudge, so a `Wake` input is visibly
    /// a reaction rather than nothing.
    pub fn wake(&mut self, id: EntityId) -> bool {
        let Some(prop) = self.props.get(&id) else {
            return false;
        };
        self.rigid
            .apply_impulse(prop.body, Vec3::new(0.0, 0.0, 120.0));
        true
    }

    /// Stop one prop dead, as `Sleep` asks.
    pub fn sleep(&mut self, id: EntityId) -> bool {
        let Some(prop) = self.props.get(&id) else {
            return false;
        };
        self.rigid.set_linear_velocity(prop.body, Vec3::ZERO);
        self.rigid.set_angular_velocity(prop.body, Vec3::ZERO);
        true
    }

    /// The body handle for an entity, if it is a physics prop.
    pub fn body_of(&self, id: EntityId) -> Option<Body> {
        self.props.get(&id).map(|p| p.body)
    }

    /// The props that move, as things to walk into, where they are now.
    pub(crate) fn solids(&self) -> Vec<Solid> {
        self.props
            .values()
            .map(|prop| prop_solid(&self.rigid, prop))
            .collect()
    }

    /// And those that do not.
    pub(crate) fn static_solids(&self) -> impl Iterator<Item = &Solid> {
        self.still.values().map(|still| &still.solid)
    }

    /// World-space boxes of the moving props, with whose each is: what a
    /// trigger that notices physics objects tests against.
    pub fn prop_boxes(&self) -> Vec<(EntityId, Aabb)> {
        self.props
            .iter()
            .map(|(&id, prop)| (id, prop_aabb(&self.rigid, prop)))
            .collect()
    }

    /// Number of props with bodies that do not move of themselves.
    pub fn static_prop_count(&self) -> usize {
        self.still.len()
    }

    /// The nearest prop whose box a ray from `start` along `dir` hits within
    /// `range`, plus its rotation at that moment.
    ///
    /// Used by the pick-up tool: aim at a prop and press use. A prop whose
    /// `pickable` object property is off is skipped, so a crate a designer
    /// glued down cannot be scooped up.
    pub fn pick_prop(
        &self,
        start: Vec3,
        dir: Vec3,
        range: f32,
        entities: &EntityWorld,
    ) -> Option<(EntityId, Quat)> {
        let end = start + dir * range;
        let mut best: Option<(f32, EntityId)> = None;
        for (&id, prop) in &self.props {
            // A prop marked unpickable is not a candidate, whatever is behind
            // it stays reachable because the ray simply continues past it.
            if !entities.keyvalue_bool(id, "pickable", true) {
                continue;
            }
            let aabb = prop_aabb(&self.rigid, prop);
            if let Some((t, _)) =
                kerosene_physics::sweep_point_vs_box(start, end, aabb.min, aabb.max)
            {
                let distance = t * range;
                if best.is_none_or(|(bd, _)| distance < bd) {
                    best = Some((distance, id));
                }
            }
        }
        best.map(|(_, id)| (id, self.rigid.body_transform(self.props[&id].body).1))
    }

    /// The nearest prop body -- physics, static or animated -- a box swept
    /// from `start` to `end` hits: its entity, the fraction of the way, and
    /// the face's normal. One that starts inside a prop does not meet it.
    pub fn trace_bodies(
        &self,
        start: Vec3,
        end: Vec3,
        mins: Vec3,
        maxs: Vec3,
    ) -> Option<(f32, EntityId, Vec3)> {
        let sweep = Sweep {
            start,
            end,
            mins,
            maxs,
            mask: u32::MAX,
        };
        let props = self
            .props
            .iter()
            .map(|(&id, prop)| (id, prop_solid(&self.rigid, prop).trace(&sweep)));
        let still = self
            .still
            .iter()
            .map(|(&id, still)| (id, still.solid.trace(&sweep)));
        let mut best: Option<(f32, EntityId, Vec3)> = None;
        for (id, trace) in props.chain(still) {
            if let Some(trace) = trace
                && let Some(plane) = trace.plane
                && trace.fraction < best.map_or(1.0, |(nearest, ..)| nearest)
            {
                best = Some((trace.fraction, id, plane.normal));
            }
        }
        best
    }

    /// The collision box half-extents of one prop, for placing it without
    /// pushing it through a wall.
    pub fn prop_half_extent(&self, id: EntityId) -> Option<Vec3> {
        self.props.get(&id).map(|p| p.shape.half_extent)
    }

    /// Steer a carried prop towards where the player is holding it.
    ///
    /// A velocity, not a teleport. The prop used to be placed at the hold
    /// point outright, with its velocity zeroed, every tick -- which took it
    /// out of the simulation entirely for as long as it was carried. Nothing
    /// could stop it, so it passed through other props and through anything
    /// the world trace did not catch, and it sat at the hold point as though
    /// welded there: pressing a carried box into a crate moved neither.
    ///
    /// Driving it by velocity leaves it an ordinary dynamic body, so the
    /// solver resolves its contacts like any other: it shoves what it can
    /// move, and what it cannot move stops it, leaving it lagging behind the
    /// hold point until the way is clear. That lag *is* the behaviour -- a
    /// carried object yielding when it meets something solid.
    ///
    /// `max_speed`, `max_accel` and `max_spin` cap how hard it is driven, so a
    /// prop that cannot reach its target leans on the obstacle rather than
    /// detonating against it.
    pub fn steer_prop(
        &mut self,
        id: EntityId,
        position: Vec3,
        rotation: Quat,
        dt: f32,
        limits: HoldLimits,
    ) {
        let HoldLimits {
            max_speed,
            max_accel,
            max_spin,
            max_angular_accel,
        } = limits;
        let Some(prop) = self.props.get(&id) else {
            return;
        };
        if dt <= 0.0 {
            return;
        }
        let (current_position, current_rotation) = self.rigid.body_transform(prop.body);

        // How fast to be going, given how far there is left to go.
        //
        // Three ceilings, and the third is the one that stops it wobbling. A
        // prop that runs at full speed until it reaches the hold point cannot
        // shed that speed in time and sails straight past, then has to come
        // back, and overshoots again on the way -- which is what a fast turn
        // used to make a carried prop do. `sqrt(2ad)` is the fastest it can be
        // going and still stop in the distance remaining, so it starts braking
        // early enough to arrive rather than to arrive and continue.
        let to_target = position - current_position;
        let distance = to_target.length();
        let mut velocity = Vec3::ZERO;
        if distance > 1e-4 {
            // `sqrt(2ad)` is the continuous answer, and it overshoots here:
            // the speed is only revised once a tick, so the prop spends a
            // whole tick going faster than the curve says it should by the
            // end of it. Subtracting one tick's worth of braking is the
            // discrete form, and it lands.
            let step = max_accel * dt;
            let braking = (step * step + 2.0 * max_accel * distance).sqrt() - step;
            let speed = (distance / dt).min(max_speed).min(braking);
            velocity = to_target / distance * speed;
        }

        // Asked for as an impulse with a ceiling on it, not set outright.
        //
        // This is the whole difference between a hold that collides and one
        // that does not. Assigning the velocity every tick overwrites whatever
        // the contact solver decided last step, so a prop driven at a wall
        // simply burrows into it -- measured at 8 units of centre separation
        // between two 32-unit cubes, which is most of the way through. An
        // impulse is one more force among the contacts, so the solver can
        // refuse it, and the prop stops at the surface and hangs back from the
        // hold point until the way is clear.
        //
        // A ceiling on acceleration rather than on force means a heavy prop is
        // carried as responsively as a light one, which is what a carrying
        // tool is for; the prop's mass still decides every collision it has on
        // the way.
        let mass = self.rigid.mass(prop.body);
        let mut change = velocity - self.rigid.linear_velocity(prop.body);
        let wanted = change.length();
        let ceiling = max_accel * dt;
        if wanted > ceiling {
            change *= ceiling / wanted;
        }

        // The same for the turn: the rotation taking the body where it is to
        // where it should be, as a spin to apply over one tick. Negated when
        // it points the long way round, so a prop turns the short way.
        // The turn, worked out the same way and for the same reason.
        //
        // This was assigned outright until it was caught screwing a carried
        // prop into whatever it was pressed against: a forced spin overrides
        // what the contact solver decided, so a prop wedged against something
        // slowly rotated its way inside over a dozen ticks before being
        // ejected. Asked for as an angular impulse it is one more force among
        // the contacts, and a corner that cannot turn simply does not.
        let mut delta = rotation * current_rotation.inverse();
        if delta.w < 0.0 {
            delta = -delta;
        }
        let (axis, angle) = delta.to_axis_angle();
        let mut spin = Vec3::ZERO;
        if angle > 1e-5 {
            let step = max_angular_accel * dt;
            let braking = (step * step + 2.0 * max_angular_accel * angle).sqrt() - step;
            spin = axis * (angle / dt).min(max_spin).min(braking);
        }

        // A prop that has settled is asleep, and a sleeping body would ignore
        // being steered.
        let mut twist = spin - self.rigid.angular_velocity(prop.body);
        let asked = twist.length();
        let spin_ceiling = max_angular_accel * dt;
        if asked > spin_ceiling {
            twist *= spin_ceiling / asked;
        }

        self.rigid.set_awake(prop.body, true);
        self.rigid.apply_impulse(prop.body, change * mass);
        // An angular impulse is the body's inertia times the change in spin.
        // A prop with no inertia to speak of is not one that turns.
        if let Some(inertia) = self.rigid.world_inertia(prop.body) {
            self.rigid.apply_angular_impulse(prop.body, inertia * twist);
        }
    }

    /// Put the player into the simulation where they now stand, moving at
    /// `push_velocity`.
    ///
    /// Called every tick, after the player's own movement has run and before
    /// the world is stepped, so props meet the player where the player
    /// actually is.
    ///
    /// `push_velocity` is what the player is *trying* to do, not only what
    /// they managed. The two differ exactly when it matters: props are solid
    /// to the player's hull trace, so walking into a crate stops the player
    /// dead and leaves them with no velocity at all. Handing the solver that
    /// zero would mean leaning on a crate could never move it. Handing it the
    /// attempted velocity shoves the crate at walking pace, and the player
    /// follows it as it goes.
    pub fn sync_player(&mut self, origin: Vec3, mins: Vec3, maxs: Vec3, push_velocity: Vec3) {
        let half_extent = ((maxs - mins) * 0.5).max(Vec3::splat(0.5));
        let center = origin + (mins + maxs) * 0.5;

        // Ducking changes the hull, and a body's shape is fixed once built.
        let rebuild = match &self.player {
            Some(p) => (p.half_extent - half_extent).length() > 0.01,
            None => true,
        };
        if rebuild {
            if let Some(old) = self.player.take() {
                self.rigid.destroy_body(old.body);
            }
            let body = self
                .rigid
                .add_kinematic_box(half_extent, center, Quat::IDENTITY);
            self.player = Some(PlayerBody { body, half_extent });
        }

        let Some(player) = &self.player else { return };
        self.rigid
            .set_body_transform(player.body, center, Quat::IDENTITY);
        self.rigid.set_linear_velocity(player.body, push_velocity);
    }

    /// Shove the props the player is leaning on.
    ///
    /// Being solid is not the same as being able to push. The player's body is
    /// kinematic, which means the solver treats it as infinitely massive: it
    /// would shove a half-tonne crate down a corridor exactly as fast as an
    /// empty carton, which is worse than not pushing at all. So the pushing is
    /// done here instead, as a force a person can exert -- light things move
    /// readily, heavy things barely budge, and the difference is the prop's
    /// own `mass` keyvalue rather than a rule about which props are pushable.
    ///
    /// Capped at `max_speed` because you cannot push something faster than you
    /// can walk: past that the player would be shoved along by their own crate.
    ///
    /// Returns how many props were touched, for the benefit of tests.
    pub fn push_props(
        &mut self,
        player: Aabb,
        direction: Vec3,
        force: f32,
        max_speed: f32,
        dt: f32,
    ) -> usize {
        if direction.length_squared() < 1e-6 || force <= 0.0 {
            return 0;
        }
        // A little slack, because a prop the player is walking into is stopped
        // just short of them by their own hull trace and never quite overlaps.
        let reach = Aabb::new(player.min - Vec3::splat(2.0), player.max + Vec3::splat(2.0));

        // Only props the player is heading *into*. Overlap alone is not
        // enough: a shove is what the player's shoulder does to what is in
        // front of it, not something every prop within arm's reach receives.
        let centre = (player.min + player.max) * 0.5;
        let bodies: Vec<Body> = self
            .props
            .values()
            .filter(|prop| {
                let box_ = prop_aabb(&self.rigid, prop);
                reach.intersects(&box_)
                    && ((box_.min + box_.max) * 0.5 - centre).dot(direction) > 0.0
            })
            .map(|prop| prop.body)
            .collect();

        for body in &bodies {
            let mass = self.rigid.mass(*body);
            if mass <= 0.0 {
                continue;
            }
            let along = self.rigid.linear_velocity(*body).dot(direction);
            let room = (max_speed - along).max(0.0);
            let gain = (force * dt / mass).min(room);
            if gain > 0.0 {
                self.rigid.apply_impulse(*body, direction * gain * mass);
            }
        }
        bodies.len()
    }

    /// Release a prop at a given world velocity -- a throw, or a plain drop
    /// with whatever the player was already carrying it at.
    ///
    /// A velocity rather than an impulse, because a throw is a throw: the
    /// launch used to be a fixed impulse, which divides by mass, so the same
    /// press sent a light crate across the room and barely nudged a heavy one.
    /// What a player means by "throw this" is a speed.
    pub fn launch_prop(&mut self, id: EntityId, velocity: Vec3) -> bool {
        let Some(prop) = self.props.get(&id) else {
            return false;
        };
        // Explicitly, before the velocity: a carried prop has been held
        // perfectly still and is asleep, and setting a velocity only wakes a
        // body when that velocity is non-zero -- so a prop dropped while
        // standing still would hang in the air.
        self.rigid.set_awake(prop.body, true);
        self.rigid.set_linear_velocity(prop.body, velocity);
        self.rigid.set_angular_velocity(prop.body, Vec3::ZERO);
        true
    }

    /// The outline of every prop's shape, for the in-game physics debug view.
    pub fn debug_lines(&self) -> Vec<DebugLine> {
        let mut lines = Vec::with_capacity(self.props.len() * 12);
        for prop in self.props.values() {
            let (position, rotation) = self.rigid.body_transform(prop.body);
            let edges = prop.shape.edges(position, rotation);
            lines.extend(edges.into_iter().map(|(a, b)| DebugLine {
                a,
                b,
                color: [0.2, 1.0, 0.3],
            }));
        }
        lines
    }
}

impl Default for PhysicsProps {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a class is the stock physics prop (a dynamic rigid body), by
/// name. The engine itself asks the registry,
/// [`ClassRegistry::model_role`](kerosene_entity::ClassRegistry::model_role),
/// so a game's own classes with [`ModelRole::Physics`] count as well.
pub fn is_physics_prop(classname: &str) -> bool {
    ModelRole::of_stock_class(classname) == Some(ModelRole::Physics)
}

/// Whether a class is the stock static prop -- a model that is drawn and
/// collided with and never moves -- by name. See [`is_physics_prop`].
pub fn is_static_prop(classname: &str) -> bool {
    ModelRole::of_stock_class(classname) == Some(ModelRole::Static)
}

/// How hard a carried prop may be driven toward the hold point.
///
/// Ceilings, not targets: what the prop collides with on the way is still free
/// to refuse it, which is the point of steering it rather than placing it.
#[derive(Clone, Copy, Debug)]
pub struct HoldLimits {
    /// Fastest it will be moved, in units per second.
    pub max_speed: f32,
    /// Hardest it will be accelerated, in units per second squared. This is
    /// what a contact has to overcome to hold the prop back.
    pub max_accel: f32,
    /// Fastest it will be turned, in radians per second.
    pub max_spin: f32,
    /// Hardest it will be turned, in radians per second squared. What the prop
    /// is wedged against has to overcome this to stop it turning.
    pub max_angular_accel: f32,
}

/// The box around a prop, where it is.
fn prop_aabb(rigid: &PhysicsWorld, prop: &PropBody) -> Aabb {
    let (position, rotation) = rigid.body_transform(prop.body);
    Aabb::from_points(&prop.shape.corners(position, rotation))
}

fn prop_solid(rigid: &PhysicsWorld, prop: &PropBody) -> Solid {
    let (position, rotation) = rigid.body_transform(prop.body);
    Solid::new(prop.shape.clone(), position, rotation)
}

/// The world-space corners of a turned box, in [`Aabb::corners`]'s order.
fn box_corners(half_extent: Vec3, position: Vec3, rotation: Quat) -> [Vec3; 8] {
    Aabb::new(-half_extent, half_extent)
        .corners()
        .map(|corner| position + rotation * corner)
}

/// Whether a prop is the simulation's to move. One that hangs from something
/// is not: it goes where that goes.
fn is_loose(entities: &EntityWorld, e: &Entity) -> bool {
    let role = entities.registry.model_role(&e.classname);
    role == Some(ModelRole::Physics) && e.parent().is_none()
}

/// Whether a prop is solid, and does not move of itself.
fn is_still(entities: &EntityWorld, e: &Entity) -> bool {
    match entities.registry.model_role(&e.classname) {
        // An animated prop blocks the same way.
        Some(ModelRole::Static | ModelRole::Animated) => true,
        Some(ModelRole::Physics) => e.parent().is_some(),
        _ => false,
    }
}

fn move_bodies(rigid: &mut PhysicsWorld, bodies: &[Body], pose: Pose) {
    let rotation = Quat::from_mat3(&pose.rotation());
    for &body in bodies {
        rigid.set_body_transform(body, pose.origin, rotation);
    }
}

/// Read the physical material a prop's object properties describe.
///
/// `mass` is kilograms; the `volume` of the prop's shape turns it into a
/// density for Box3D. `friction` and `elasticity` are the usual 0..1 physical
/// coefficients. Any key left unset falls back to a wood crate.
fn prop_material(entities: &EntityWorld, id: EntityId, volume: f32) -> BodyMaterial {
    // Through `keyvalue`, so a game that gives its props a component with
    // these keys is read the same as one that leaves them loose.
    let key = |name: &str, default: f32| {
        entities
            .keyvalue(id, name)
            .and_then(|v| v.as_f32())
            .unwrap_or(default)
    };
    let mass_kg = key("mass", -1.0);
    // Clamped, because these come from a designer typing into Chisel's object
    // properties and the solver has no defence of its own. A restitution above
    // 1 is a body that leaves every collision with more energy than it
    // arrived with: it accelerates until the numbers stop meaning anything.
    let friction = key("friction", 0.8).max(0.0);
    let restitution = key("elasticity", 0.1).clamp(0.0, 1.0);
    let mut material = BodyMaterial {
        density: BodyMaterial::wood().density,
        friction,
        restitution,
    };
    if mass_kg > 0.0 {
        material.density = BodyMaterial::density_for_mass(mass_kg, volume);
    }
    material
}

/// A wireframe segment for the debug overlay.
#[derive(Clone, Copy, Debug)]
pub struct DebugLine {
    pub a: Vec3,
    pub b: Vec3,
    pub color: [f32; 3],
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16-unit cube about its own middle.
    pub(super) fn cube_shape() -> Arc<Shape> {
        Arc::new(Shape {
            center: Vec3::ZERO,
            half_extent: Vec3::splat(8.0),
            hull: None,
            material: String::new(),
        })
    }

    /// A model whose vertices are `points`, drawn as nothing in particular.
    fn model_of(points: &[Vec3]) -> kerosene_asset::Model {
        let mut model = kerosene_asset::Model::new();
        model.vertices = points
            .iter()
            .map(|&p| kerosene_asset::Vertex::rigid(p, Vec3::Z, [0.0; 2]))
            .collect();
        model.recompute_bounds();
        model
    }

    /// A barrel lying along X, 48 long and 32 across, off to one side of its
    /// own origin.
    pub(super) fn barrel() -> kerosene_asset::Model {
        let rim = |x: f32| {
            (0..24).map(move |i| {
                let (sin, cos) = (i as f32 / 24.0 * std::f32::consts::TAU).sin_cos();
                Vec3::new(x, 100.0 + cos * 16.0, sin * 16.0)
            })
        };
        model_of(&rim(-24.0).chain(rim(24.0)).collect::<Vec<_>>())
    }

    #[test]
    fn a_model_collides_as_its_hull_and_a_box_as_a_box() {
        let shape = Shape::of(&barrel());
        assert_eq!(shape.center, Vec3::new(0.0, 100.0, 0.0));
        let hull = shape.hull.as_ref().expect("a barrel is not a box");
        assert_eq!((hull.corners().len(), hull.edges().len()), (48, 72));
        // A little under pi/4 of the box it fits in.
        let share = shape.volume() / (48.0 * 32.0 * 32.0);
        assert!((0.75..0.786).contains(&share), "{share}");

        let corners = Aabb::new(Vec3::ZERO, Vec3::new(10.0, 20.0, 30.0)).corners();
        let crate_ = Shape::of(&model_of(&corners));
        assert!(crate_.hull.is_none());
        assert_eq!(crate_.volume(), 6000.0);
        // A flat sheet has no hull, and is the thin box it always was.
        let sheet = Shape::of(&model_of(&corners[..4]));
        assert!(sheet.hull.is_none());
    }

    /// A floor, and a `prop_physics` with this model above it.
    fn dropped(
        model: &kerosene_asset::Model,
        keys: &[(&str, &str)],
    ) -> (PhysicsProps, EntityWorld, EntityId) {
        let registry = Arc::new(kerosene_entity::ClassRegistry::new());
        let mut entities = EntityWorld::new(registry);
        let mut all = vec![("model", "test"), ("origin", "0 0 60")];
        all.extend_from_slice(keys);
        let id = entities.spawn_with("prop_physics", &all);
        let mut physics = PhysicsProps::new();
        physics
            .shapes
            .insert("test".into(), Some(Arc::new(Shape::of(model))));
        physics.rigid.add_static_box(
            Vec3::new(4000.0, 4000.0, 8.0),
            Vec3::new(0.0, 0.0, -8.0),
            Quat::IDENTITY,
        );
        (physics, entities, id)
    }

    #[test]
    fn a_barrel_rolls_where_a_crate_would_stand() {
        let mut pushed = [barrel(), cube_model()].map(|model| {
            let (mut physics, mut entities, id) = dropped(&model, &[]);
            let vfs = Vfs::new();
            let mut step = |physics: &mut PhysicsProps, ticks| {
                for _ in 0..ticks {
                    physics.sync_and_step(1.0 / 64.0, &mut entities, &Scenes::default(), &vfs);
                }
                entities.get(id).unwrap().origin
            };
            let landed = step(&mut physics, 64);
            let mass = physics.rigid.mass(physics.body_of(id).unwrap());
            physics.apply_impulse(id, Vec3::new(0.0, mass * 120.0, 0.0));
            step(&mut physics, 128).y - landed.y
        });
        pushed[1] = pushed[1].abs();
        assert!(pushed[1] < 40.0, "the crate slid to a stop: {pushed:?}");
        // The barrel's origin is not its middle, so it swings about as it
        // rolls; its box would not have gone half as far.
        assert!(pushed[0].abs() > 100.0, "the barrel rolled: {pushed:?}");
    }

    fn cube_model() -> kerosene_asset::Model {
        model_of(&Aabb::new(Vec3::splat(-16.0), Vec3::splat(16.0)).corners())
    }

    #[test]
    fn a_props_mass_is_what_its_keys_say_whatever_its_shape() {
        for model in [barrel(), cube_model()] {
            let (mut physics, entities, id) = dropped(&model, &[("mass", "70")]);
            physics.adopt_props(&entities, &Vfs::new());
            let mass = physics.rigid.mass(physics.body_of(id).unwrap());
            assert!((mass - 70.0).abs() < 0.1, "{mass}");
        }
    }

    #[test]
    fn a_landing_is_one_impact_and_lying_there_is_none() {
        let (mut physics, mut entities, id) = dropped(&cube_model(), &[]);
        let mut knocks = Vec::new();
        for _ in 0..192 {
            physics.sync_and_step(1.0 / 64.0, &mut entities, &Scenes::default(), &Vfs::new());
            knocks.extend(physics.impacts());
        }
        // 44 units down: sqrt(2 * 800 * 44) is 265. It comes down flat, on
        // four corners, and hardly bounces.
        let first = &knocks[0];
        assert_eq!(first.id, id);
        assert!((230.0..290.0).contains(&first.speed), "{first:?}");
        assert!(first.point.z.abs() < 4.0, "{first:?}");
        assert!(knocks.len() <= 2, "{knocks:?}");
    }

    #[test]
    fn physics_props_are_recognised_by_class() {
        assert!(is_physics_prop("prop_physics"));
        assert!(is_physics_prop("PROP_PHYSICS"));
        assert!(!is_physics_prop("prop_static"));
        assert!(!is_physics_prop("prop_dynamic_spawner"));
    }

    #[test]
    fn object_properties_become_the_body_material() {
        // A designer writes `mass`, `friction` and `elasticity`; the engine
        // turns them into the rigid body's material.
        let mut entities =
            EntityWorld::new(std::sync::Arc::new(kerosene_entity::ClassRegistry::new()));
        let e = entities.spawn_with("prop_physics", &[]);
        let volume = 16.0f32.powi(3);

        // Unset keys fall back to wood.
        let wood = prop_material(&entities, e, volume);
        assert_eq!(wood.friction, 0.8);
        assert_eq!(wood.restitution, 0.1);

        entities.set_keyvalue(e, "friction", kerosene_entity::Value::Float(0.2));
        entities.set_keyvalue(e, "elasticity", kerosene_entity::Value::Float(0.9));
        let slippery = prop_material(&entities, e, volume);
        assert_eq!(slippery.friction, 0.2);
        assert_eq!(slippery.restitution, 0.9);

        // Values the solver cannot survive are clamped rather than obeyed. A
        // restitution over 1 gains energy on every bounce, and a prop given
        // one shakes itself apart.
        entities.set_keyvalue(e, "friction", kerosene_entity::Value::Float(-3.0));
        entities.set_keyvalue(e, "elasticity", kerosene_entity::Value::Float(2.0));
        let absurd = prop_material(&entities, e, volume);
        assert_eq!(absurd.friction, 0.0);
        assert_eq!(absurd.restitution, 1.0);

        // A set mass turns into the density that makes that total mass.
        entities.set_keyvalue(e, "mass", kerosene_entity::Value::Float(64.0));
        let heavy = prop_material(&entities, e, volume);
        assert!((heavy.density - 64.0 / volume).abs() < 1e-6);

        // Zero or negative mass means "derive it", not "weightless".
        entities.set_keyvalue(e, "mass", kerosene_entity::Value::Float(0.0));
        let derived = prop_material(&entities, e, volume);
        assert_eq!(derived.density, BodyMaterial::wood().density);
    }

    #[test]
    fn a_game_class_with_a_physics_model_gets_a_body() {
        // Not only `prop_physics`: a game's own class that says it has a
        // physics model is simulated the same way.
        let mut registry = kerosene_entity::ClassRegistry::new();
        registry.register(kerosene_entity::ClassDef::new("item_crate").model(ModelRole::Physics));
        registry.register(kerosene_entity::ClassDef::new("item_sign"));
        let mut entities = EntityWorld::new(std::sync::Arc::new(registry));
        let mut vfs = Vfs::new();
        crate::base::mount(&mut vfs);

        let mut spawn = |class: &str| {
            let id = entities.spawn(class);
            let e = entities.get_mut(id).unwrap();
            e.fields
                .set("model", kerosene_entity::Value::Text("props/cube".into()));
            e.origin = Vec3::new(0.0, 0.0, 64.0);
            id
        };
        let crate_id = spawn("item_crate");
        let sign_id = spawn("item_sign");

        let mut physics = PhysicsProps::new();
        physics.adopt_props(&entities, &vfs);
        assert!(physics.props.contains_key(&crate_id), "the crate is a body");
        assert!(
            !physics.props.contains_key(&sign_id),
            "a class with no role is not"
        );
    }
}
