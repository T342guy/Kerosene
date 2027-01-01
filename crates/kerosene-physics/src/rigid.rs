// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Rigid-body dynamics for Kerosene, backed by
//! [box3d-rust](https://crates.io/crates/box3d-rust).
//!
//! Kerosene's player movement is a faithful reimplementation of Source's
//! `gamemovement` in `kerosene_physics`, and it stays that way: the way a
//! Source game *feels* is that code, and swapping it for a general-purpose
//! engine would change the game.
//!
//! What a general-purpose engine is for is everything the player is *not*:
//! physics props. A crate that tumbles down stairs, a barrel that rolls when
//! shot, a door panel that breaks off and falls -- those are rigid bodies, and
//! this module provides them through Box3D, Erin Catto's 3D physics engine, via
//! its pure-Rust port.
//!
//! Box3D is unit- and orientation-agnostic: its solver tolerances, gravity and
//! density defaults are all derived from a single "length units per metre"
//! scale, and there is no fixed up-axis. [`init`] sets that scale to inches,
//! and after that every vector this module accepts or returns is a plain
//! Kerosene vector -- inches, Z-up, no conversion anywhere.

use box3d_rust as b3;
use kerosene_math::{Plane, Quat, Vec3};
use std::collections::BTreeMap;

/// Kerosene gravity, units per second squared (Source's default: about 20 m/s²,
/// a little stronger than Earth).
pub const GRAVITY: Vec3 = Vec3::new(0.0, 0.0, -800.0);

/// One metre in Kerosene units (inches). The one definition, re-exported.
pub const INCHES_PER_METRE: f32 = kerosene_math::units::KU_PER_METRE;

/// The corners a hull may have, tried in turn. Box3D allows 128 edges, and a
/// solid of triangles has nearly three to a corner, so the first is for shapes
/// with some flat sides to them and the second always fits.
const HULL_VERTICES: [i32; 2] = [64, 40];

/// Configure Box3D for Kerosene once per process.
///
/// Must run before any Box3D default definition is built, because those
/// defaults (`default_world_def`, `default_shape_def`, ...) bake the length
/// scale into their gravity, density and tolerance values. [`PhysicsWorld::new`]
/// calls this itself, so the engine normally never has to; it is exposed for
/// code that builds Box3D defaults directly.
pub fn init() {
    use std::sync::Once;
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        b3::core::set_length_units_per_meter(INCHES_PER_METRE);
    });
}

fn to_b3(v: Vec3) -> b3::Vec3 {
    b3::Vec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

fn from_b3(v: b3::Vec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

fn to_b3_quat(q: Quat) -> b3::Quat {
    b3::Quat {
        v: to_b3(Vec3::new(q.x, q.y, q.z)),
        s: q.w,
    }
}

fn from_b3_quat(q: b3::Quat) -> Quat {
    Quat::from_xyzw(q.v.x, q.v.y, q.v.z, q.s)
}

/// A rigid body in a [`PhysicsWorld`]. Copyable handle; null until created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Body(pub(crate) b3::BodyId);

/// The physical material a body is made of.
///
/// Kerosene leaves a prop's mass, friction and bounciness to the *entity's
/// object properties* rather than hardcoding them in the game. A designer
/// sets `mass`, `friction` and `elasticity` on a `prop_physics`; the engine
/// turns those into this material and hands it to Box3D. The default is a
/// wood-ish crate: denser than water, grippy, and barely bouncy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyMaterial {
    /// Density, in Box3D's unit scale (kilograms per cubic length-unit).
    /// Box3D multiplies this by the shape's volume to get the body's mass, so
    /// a `mass` keyvalue is turned into a density by dividing by the model's
    /// box volume.
    pub density: f32,
    /// Coulomb (dry) friction, usually 0..1. Mixed with the surface it rests
    /// on as the geometric mean.
    pub friction: f32,
    /// Coefficient of restitution: 0 drops dead, 1 rebounds fully.
    pub restitution: f32,
}

impl BodyMaterial {
    /// A wood crate: what a `prop_physics` is when its keys say nothing.
    pub fn wood() -> BodyMaterial {
        BodyMaterial {
            density: 600.0 / INCHES_PER_METRE.powi(3),
            friction: 0.8,
            restitution: 0.1,
        }
    }

    /// The Box3D density that gives a body of `volume` (cubic length-units) a
    /// total mass of `mass_kg` kilograms.
    pub fn density_for_mass(mass_kg: f32, volume: f32) -> f32 {
        if mass_kg <= 0.0 || volume <= 0.0 {
            return Self::wood().density;
        }
        mass_kg / volume
    }

    /// A copy of `self` with the density for a specific total mass.
    pub fn with_mass(mut self, mass_kg: f32, volume: f32) -> BodyMaterial {
        self.density = Self::density_for_mass(mass_kg, volume);
        self
    }
}

impl Default for BodyMaterial {
    fn default() -> Self {
        Self::wood()
    }
}

/// A convex solid for a body to collide as.
#[derive(Clone)]
pub struct Hull(b3::hull::HullData);

impl Hull {
    /// The smallest convex solid with all of `points` in it, or `None` when
    /// they do not enclose anything: fewer than four, or all in one plane.
    ///
    /// A finely modelled shape is simplified, since a contact takes longer to
    /// work out the more corners there are, and a barrel with a hundred rolls
    /// no better than one with forty.
    pub fn around(points: &[Vec3]) -> Option<Hull> {
        let points: Vec<b3::Vec3> = points.iter().map(|&p| to_b3(p)).collect();
        HULL_VERTICES
            .iter()
            .find_map(|&most| b3::hull::create_hull(&points, most))
            .map(Hull)
    }

    /// The space it takes up, in cubic units.
    pub fn volume(&self) -> f32 {
        self.0.volume
    }

    /// Its corners.
    pub fn corners(&self) -> Vec<Vec3> {
        let points = b3::hull::get_hull_points(&self.0);
        points.iter().map(|&p| from_b3(p)).collect()
    }

    /// The planes of its faces, outward.
    pub fn faces(&self) -> Vec<Plane> {
        let planes = b3::hull::get_hull_planes(&self.0);
        planes
            .iter()
            .map(|p| Plane::new(from_b3(p.normal), p.offset))
            .collect()
    }

    /// Its edges, as pairs of corners: what a debug view draws.
    pub fn edges(&self) -> Vec<(Vec3, Vec3)> {
        let corners = self.corners();
        let edges = b3::hull::get_hull_edges(&self.0);
        edges
            .iter()
            .enumerate()
            // Each edge is there twice, once for the face on either side.
            .filter(|(i, edge)| *i < usize::from(edge.twin))
            .map(|(_, edge)| {
                let other = edges[usize::from(edge.twin)].origin;
                (
                    corners[usize::from(edge.origin)],
                    corners[usize::from(other)],
                )
            })
            .collect()
    }
}

/// Two bodies knocking together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// The bodies, one of them dynamic.
    pub bodies: [Body; 2],
    /// Where they met.
    pub point: Vec3,
    /// How fast they were closing, in units per second.
    pub speed: f32,
}

/// A simulated rigid-body world.
///
/// Owns the Box3D simulation. Bodies are created and destroyed through it, and
/// their transforms are read back in Kerosene space after [`step`](Self::step).
pub struct PhysicsWorld {
    world: b3::world::World,
    bodies: Vec<Body>,
}

impl PhysicsWorld {
    /// Create an empty world with Kerosene gravity (Z-up, 800 units/s² down).
    pub fn new() -> PhysicsWorld {
        init();
        let mut def = b3::types::default_world_def();
        def.gravity = to_b3(GRAVITY);
        PhysicsWorld {
            world: b3::world::World::new(&def),
            bodies: Vec::new(),
        }
    }

    /// Advance the simulation by `dt` seconds.
    ///
    /// The engine ticks at a fixed 64 Hz, so `dt` is normally `1.0 / 64.0`.
    /// Box3D sub-steps internally for stability; one sub-step per tick is
    /// enough at that rate, and calling [`step`](Self::step) more often with a
    /// smaller `dt` is always safe.
    pub fn step(&mut self, dt: f32) {
        self.world.step(dt, 1);
    }

    /// What knocked together in the last step, faster than a metre a second.
    /// Resting on something, sliding and rolling are not knocks.
    pub fn hits(&self) -> Vec<Hit> {
        let events = b3::world::world_get_contact_events(&self.world);
        let body = |shape| Body(b3::shape::shape_get_body(&self.world, shape));
        events
            .hit_events
            .iter()
            .map(|hit| Hit {
                bodies: [body(hit.shape_id_a), body(hit.shape_id_b)],
                point: from_b3(hit.point),
                speed: hit.approach_speed,
            })
            .collect()
    }

    /// Add a static box (immovable level geometry).
    pub fn add_static_box(&mut self, half_extent: Vec3, position: Vec3, rotation: Quat) -> Body {
        self.add_box(
            half_extent,
            position,
            rotation,
            b3::types::BodyType::Static,
            BodyMaterial::default(),
        )
    }

    /// Add a kinematic box: something that moves under someone else's control
    /// and is never pushed back.
    ///
    /// This is what the player is to the simulation. A dynamic body would be
    /// shoved around by the props it touches and would fall under gravity; a
    /// static one could not move at all. A kinematic body goes exactly where
    /// it is put, and the solver still reads its velocity when resolving a
    /// contact -- which is what lets someone walking into a crate move it.
    pub fn add_kinematic_box(&mut self, half_extent: Vec3, position: Vec3, rotation: Quat) -> Body {
        self.add_box(
            half_extent,
            position,
            rotation,
            b3::types::BodyType::Kinematic,
            BodyMaterial::default(),
        )
    }

    /// Add a dynamic box (a physics prop) with the default wood material.
    pub fn add_dynamic_box(&mut self, half_extent: Vec3, position: Vec3, rotation: Quat) -> Body {
        self.add_dynamic_box_material(half_extent, position, rotation, BodyMaterial::default())
    }

    /// Add a dynamic box made of a specific material.
    pub fn add_dynamic_box_material(
        &mut self,
        half_extent: Vec3,
        position: Vec3,
        rotation: Quat,
        material: BodyMaterial,
    ) -> Body {
        self.add_box(
            half_extent,
            position,
            rotation,
            b3::types::BodyType::Dynamic,
            material,
        )
    }

    fn add_box(
        &mut self,
        half_extent: Vec3,
        position: Vec3,
        rotation: Quat,
        body_type: b3::types::BodyType,
        material: BodyMaterial,
    ) -> Body {
        // A half-extent is unsigned; clamp to a small positive minimum so a
        // zero-thickness "box" (a face someone selected) still has volume.
        let min = 0.5;
        let h = Vec3::new(
            half_extent.x.abs().max(min),
            half_extent.y.abs().max(min),
            half_extent.z.abs().max(min),
        );
        let hull = b3::hull::make_box_hull(h.x, h.y, h.z);
        self.add_hull_shape(&hull.base, position, rotation, body_type, material)
    }

    /// Add a static convex hull through the given points (level geometry).
    ///
    /// Returns `None` when the points do not form a valid hull (fewer than four
    /// points, or all coplanar).
    pub fn add_static_hull(
        &mut self,
        points: &[Vec3],
        position: Vec3,
        rotation: Quat,
    ) -> Option<Body> {
        let hull = Hull::around(points)?;
        Some(self.add_static_body(&hull, position, rotation))
    }

    /// Add a static mesh: level geometry that is not convex. Each triangle is
    /// counter-clockwise from the side it is solid from.
    ///
    /// `points` may hold more than the triangles use. Returns `None` when no
    /// triangle has any area.
    pub fn add_static_mesh(
        &mut self,
        points: &[[f32; 3]],
        triangles: &[[u32; 3]],
        position: Vec3,
        rotation: Quat,
    ) -> Option<Body> {
        let mut numbers: BTreeMap<u32, i32> = BTreeMap::new();
        let mut vertices = Vec::new();
        let mut indices = Vec::with_capacity(triangles.len() * 3);
        for &i in triangles.iter().flatten() {
            let next = vertices.len() as i32;
            indices.push(*numbers.entry(i).or_insert_with(|| {
                vertices.push(to_b3(Vec3::from_array(points[i as usize])));
                next
            }));
        }
        let def = b3::mesh::MeshDef {
            vertices,
            indices,
            ..Default::default()
        };
        let mesh = b3::mesh::create_mesh(&def, None)?;
        let id = self.add_body(position, rotation, b3::types::BodyType::Static);
        let mut shape_def = b3::types::default_shape_def();
        let material = BodyMaterial::default();
        shape_def.base_material.friction = material.friction;
        shape_def.base_material.restitution = material.restitution;
        let whole = to_b3(Vec3::ONE);
        b3::shape::create_mesh_shape(&mut self.world, id.0, &shape_def, &mesh, whole);
        Some(id)
    }

    /// An empty body.
    fn add_body(&mut self, position: Vec3, rotation: Quat, body_type: b3::types::BodyType) -> Body {
        let mut def = b3::types::default_body_def();
        def.type_ = body_type;
        def.position = to_b3(position);
        def.rotation = to_b3_quat(rotation);
        let body = Body(b3::body::create_body(&mut self.world, &def));
        self.bodies.push(body);
        body
    }

    /// Add a static convex solid: a model that never moves. The hull's own
    /// origin goes at `position`.
    pub fn add_static_body(&mut self, hull: &Hull, position: Vec3, rotation: Quat) -> Body {
        self.add_hull_shape(
            &hull.0,
            position,
            rotation,
            b3::types::BodyType::Static,
            BodyMaterial::default(),
        )
    }

    /// Add a dynamic convex solid (a physics prop) made of `material`. The
    /// hull's own origin goes at `position`.
    pub fn add_dynamic_hull(
        &mut self,
        hull: &Hull,
        position: Vec3,
        rotation: Quat,
        material: BodyMaterial,
    ) -> Body {
        self.add_hull_shape(
            &hull.0,
            position,
            rotation,
            b3::types::BodyType::Dynamic,
            material,
        )
    }

    fn add_hull_shape(
        &mut self,
        hull: &b3::hull::HullData,
        position: Vec3,
        rotation: Quat,
        body_type: b3::types::BodyType,
        material: BodyMaterial,
    ) -> Body {
        let body = self.add_body(position, rotation, body_type);
        let mut shape_def = b3::types::default_shape_def();
        shape_def.density = material.density;
        shape_def.base_material.friction = material.friction;
        shape_def.base_material.restitution = material.restitution;
        shape_def.enable_hit_events = body_type == b3::types::BodyType::Dynamic;
        b3::shape::create_hull_shape(&mut self.world, body.0, &shape_def, hull);
        body
    }

    /// Remove and destroy a body.
    pub fn destroy_body(&mut self, body: Body) {
        b3::body::destroy_body(&mut self.world, body.0);
        self.bodies.retain(|&b| b != body);
    }

    /// The current transform of a body, in Kerosene space.
    pub fn body_transform(&self, body: Body) -> (Vec3, Quat) {
        let t = b3::body::body_get_transform(&self.world, body.0);
        (from_b3(t.p), from_b3_quat(t.q))
    }

    /// Teleport a body (used when an entity is moved by game logic rather than
    /// the simulation).
    pub fn set_body_transform(&mut self, body: Body, position: Vec3, rotation: Quat) {
        b3::body::body_set_transform(
            &mut self.world,
            body.0,
            to_b3(position),
            to_b3_quat(rotation),
        );
    }

    /// Take a body out of the simulation, or put it back where it is.
    ///
    /// A disabled body keeps its handle and its place but touches nothing,
    /// which is what a brush switched off by entity I/O is. Anything asleep
    /// against it wakes, so a crate on a floor that vanishes falls.
    pub fn set_enabled(&mut self, body: Body, enabled: bool) {
        if enabled == b3::body::body_is_enabled(&self.world, body.0) {
            return;
        }
        if enabled {
            b3::body::body_enable(&mut self.world, body.0);
        } else {
            b3::body::body_disable(&mut self.world, body.0);
        }
    }

    /// A body's linear velocity, in Kerosene units per second.
    pub fn linear_velocity(&self, body: Body) -> Vec3 {
        from_b3(b3::body::body_get_linear_velocity(&self.world, body.0))
    }

    /// Set a body's linear velocity, in Kerosene units per second.
    pub fn set_linear_velocity(&mut self, body: Body, velocity: Vec3) {
        b3::body::body_set_linear_velocity(&mut self.world, body.0, to_b3(velocity));
    }

    /// Set a body's angular velocity (axis-and-angle), in radians per second.
    pub fn set_angular_velocity(&mut self, body: Body, velocity: Vec3) {
        b3::body::body_set_angular_velocity(&mut self.world, body.0, to_b3(velocity));
    }

    /// A body's mass in kilograms. Zero for static and kinematic bodies,
    /// which is the physically honest answer: nothing the simulation does
    /// moves them.
    pub fn mass(&self, body: Body) -> f32 {
        b3::body::body_get_mass(&self.world, body.0)
    }

    /// Wake a body, or put it to sleep.
    ///
    /// Box3D sleeps a body that has been still for a while, and a sleeping
    /// body ignores a velocity set on it unless that velocity is non-zero.
    /// That matters for anything released at rest: a carried prop let go of
    /// while standing still would otherwise hang in the air.
    pub fn set_awake(&mut self, body: Body, awake: bool) {
        b3::body::body_set_awake(&mut self.world, body.0, awake);
    }

    /// Whether a body is awake (moving or recently disturbed).
    pub fn is_awake(&self, body: Body) -> bool {
        b3::body::body_is_awake(&self.world, body.0)
    }

    /// A body's angular velocity (axis-and-angle), in radians per second.
    pub fn angular_velocity(&self, body: Body) -> Vec3 {
        from_b3(b3::body::body_get_angular_velocity(&self.world, body.0))
    }

    /// The body's rotational inertia about its centre of mass, in world space.
    ///
    /// Box3D keeps the inverse, because that is what a solver wants; this
    /// returns the forward tensor, which is what anyone converting a wanted
    /// change in spin into an angular impulse needs. Returns `None` for a body
    /// with no rotational inertia to speak of -- a static or kinematic one,
    /// whose inverse tensor is zero and cannot be inverted.
    ///
    /// The test for that has to be *relative*. A determinant is a volume, so
    /// it scales as the cube of the tensor's own entries, and those entries
    /// are `1/(mass * length^2)` -- tiny for anything real, because lengths
    /// here are inches. An ordinary 32-inch wood crate weighs 322 kg and has
    /// an inverse determinant around `6e-15`, so a fixed epsilon anywhere near
    /// that throws away every prop in the level and only lets the smallest
    /// ones through.
    pub fn world_inertia(&self, body: Body) -> Option<kerosene_math::Mat3> {
        let m = b3::body::body_get_world_inverse_rotational_inertia(&self.world, body.0);
        let inverse = kerosene_math::Mat3::from_cols(from_b3(m.cx), from_b3(m.cy), from_b3(m.cz));
        // The tensor's own scale: the largest entry it has. Zero means a body
        // that genuinely does not rotate.
        let scale = [inverse.x_axis, inverse.y_axis, inverse.z_axis]
            .iter()
            .flat_map(|c| [c.x, c.y, c.z])
            .fold(0.0f32, |m, v| m.max(v.abs()));
        if scale <= 0.0 || inverse.determinant().abs() < 1e-6 * scale * scale * scale {
            return None;
        }
        Some(inverse.inverse())
    }

    /// Apply an instantaneous angular impulse about the centre of mass.
    pub fn apply_angular_impulse(&mut self, body: Body, impulse: Vec3) {
        b3::body::body_apply_angular_impulse(&mut self.world, body.0, to_b3(impulse), true);
    }

    /// Apply an instantaneous impulse to a body's centre of mass (a shot, an
    /// explosion, a kick).
    pub fn apply_impulse(&mut self, body: Body, impulse: Vec3) {
        b3::body::body_apply_linear_impulse_to_center(
            &mut self.world,
            body.0,
            to_b3(impulse),
            true,
        );
    }

    /// Number of bodies currently in the world.
    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crate_half_extent() -> Vec3 {
        Vec3::new(8.0, 8.0, 8.0)
    }

    #[test]
    fn an_ordinary_prop_has_a_usable_inertia_tensor() {
        // A crate the size of the shipped `props/cube`, at the default wood
        // density. Nothing exotic: if this body's tensor cannot be recovered,
        // no prop in any real level can be turned.
        let mut world = PhysicsWorld::new();
        let body = world.add_dynamic_box(Vec3::splat(16.0), Vec3::ZERO, Quat::IDENTITY);
        let inertia = world.world_inertia(body);
        assert!(
            inertia.is_some(),
            "mass {} prop has no recoverable inertia tensor",
            world.mass(body)
        );

        // The other side of the same guard: a body that really does not turn.
        let fixed = world.add_kinematic_box(Vec3::splat(16.0), Vec3::ZERO, Quat::IDENTITY);
        assert!(world.world_inertia(fixed).is_none());
    }

    #[test]
    fn conversions_round_trip() {
        let q = Quat::from_axis_angle(Vec3::new(1.0, -2.0, 3.0).normalize(), 0.9);
        let back = from_b3_quat(to_b3_quat(q));
        let same = (q - back).length() < 1e-5 || (q + back).length() < 1e-5;
        assert!(same, "{q:?} -> {back:?}");

        let v = Vec3::new(12.5, -30.0, 7.25);
        assert_eq!(from_b3(to_b3(v)), v);
    }

    #[test]
    fn a_dropped_crate_comes_to_rest_on_the_floor() {
        let mut world = PhysicsWorld::new();
        // Floor: a wide, thin slab whose top face is at z = 0.
        world.add_static_box(
            Vec3::new(200.0, 200.0, 1.0),
            Vec3::new(0.0, 0.0, -1.0),
            Quat::IDENTITY,
        );

        let body = world.add_dynamic_box(
            crate_half_extent(),
            Vec3::new(0.0, 0.0, 96.0),
            Quat::IDENTITY,
        );

        let dt = 1.0 / 64.0;
        for _ in 0..64 * 8 {
            world.step(dt);
        }

        let (pos, _) = world.body_transform(body);
        // Resting: the crate centre ends one half-extent above the floor. A
        // little horizontal drift is normal Box3D settling; the point is that
        // it stopped at the floor, not that it landed perfectly on the spot.
        assert!(
            pos.z > 7.0 && pos.z < 9.0,
            "crate came to rest at z={}",
            pos.z
        );
        assert!(
            pos.x.abs() < 5.0 && pos.y.abs() < 5.0,
            "crate slid away to {pos:?}"
        );
    }

    #[test]
    fn a_body_with_nothing_under_it_falls() {
        let mut world = PhysicsWorld::new();
        let body = world.add_dynamic_box(
            crate_half_extent(),
            Vec3::new(0.0, 0.0, 1000.0),
            Quat::IDENTITY,
        );

        let dt = 1.0 / 64.0;
        for _ in 0..64 {
            world.step(dt);
        }
        let (pos, _) = world.body_transform(body);
        assert!(
            pos.z < 990.0,
            "crate should have fallen from 1000 to {}",
            pos.z
        );
    }

    #[test]
    fn gravity_pulls_straight_down_in_kerosene_z() {
        let mut world = PhysicsWorld::new();
        let body = world.add_dynamic_box(crate_half_extent(), Vec3::ZERO, Quat::IDENTITY);
        world.step(1.0 / 64.0);
        let v = world.linear_velocity(body);
        assert!(v.z < -8.0, "velocity {v:?} should point down");
        assert!(
            v.x.abs() < 0.1 && v.y.abs() < 0.1,
            "velocity {v:?} should have no sideways part"
        );
    }

    #[test]
    fn a_convex_hull_prop_can_be_created_and_simulated() {
        let mut world = PhysicsWorld::new();
        world.add_static_box(
            Vec3::new(100.0, 100.0, 1.0),
            Vec3::new(0.0, 0.0, -1.0),
            Quat::IDENTITY,
        );

        // A simple tetrahedron: four non-coplanar points.
        let points = [
            Vec3::new(0.0, 0.0, 16.0),
            Vec3::new(16.0, 0.0, 0.0),
            Vec3::new(0.0, 16.0, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
        ];
        let hull = Hull::around(&points).expect("a tetrahedron is a valid hull");
        let body = world.add_dynamic_hull(
            &hull,
            Vec3::new(0.0, 0.0, 96.0),
            Quat::IDENTITY,
            BodyMaterial::wood(),
        );

        let dt = 1.0 / 64.0;
        for _ in 0..64 * 8 {
            world.step(dt);
        }
        let (pos, _) = world.body_transform(body);
        assert!(
            pos.z < 90.0,
            "tetrahedron should have fallen, now at z={}",
            pos.z
        );
    }

    #[test]
    fn a_hull_of_any_number_of_points_is_one_the_solver_takes() {
        // A ball of a thousand vertices, which has too many corners and far
        // too many edges until it is simplified.
        let ball: Vec<Vec3> = (0..1000)
            .map(|i| {
                let z = 1.0 - (i as f32 + 0.5) / 500.0;
                let (sin, cos) = (i as f32 * 2.399_963).sin_cos();
                Vec3::new(cos, sin, 0.0) * (1.0 - z * z).sqrt() * 20.0 + Vec3::Z * z * 20.0
            })
            .collect();
        let hull = Hull::around(&ball).expect("simplified, not refused");
        let (corners, edges) = (hull.corners().len(), hull.edges().len());
        assert!(corners >= 24 && edges <= 128, "{corners}, {edges}");
        // Smaller than the ball, but still most of it.
        let share = hull.volume() / (4.0 / 3.0 * std::f32::consts::PI * 20.0f32.powi(3));
        assert!((0.75..1.0).contains(&share), "{share}");
    }

    #[test]
    fn coplanar_points_are_rejected_as_a_hull() {
        let mut world = PhysicsWorld::new();
        // Four points all in the z = 0 plane: no volume.
        let points = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
        ];
        assert!(
            world
                .add_static_hull(&points, Vec3::ZERO, Quat::IDENTITY)
                .is_none()
        );
        assert_eq!(world.body_count(), 0);
    }

    #[test]
    fn destroying_a_body_removes_it() {
        let mut world = PhysicsWorld::new();
        let body = world.add_dynamic_box(crate_half_extent(), Vec3::ZERO, Quat::IDENTITY);
        assert_eq!(world.body_count(), 1);
        world.destroy_body(body);
        assert_eq!(world.body_count(), 0);
    }

    #[test]
    fn teleporting_moves_a_body() {
        let mut world = PhysicsWorld::new();
        let body = world.add_dynamic_box(crate_half_extent(), Vec3::ZERO, Quat::IDENTITY);
        world.set_body_transform(body, Vec3::new(10.0, -20.0, 30.0), Quat::IDENTITY);
        let (pos, _) = world.body_transform(body);
        assert!(pos.abs_diff_eq(Vec3::new(10.0, -20.0, 30.0), 1e-3));
    }

    #[test]
    fn a_mass_turns_into_the_density_that_gives_that_mass() {
        // A 64 kg crate in a box of volume 4096 in³: density is mass/volume.
        let volume = 4096.0;
        let d = BodyMaterial::density_for_mass(64.0, volume);
        assert!((d - 64.0 / volume).abs() < 1e-6);

        // Zero or negative mass, or a degenerate volume, means "derive it":
        // the default wood density, never a NaN or an infinite one.
        assert_eq!(
            BodyMaterial::density_for_mass(0.0, volume),
            BodyMaterial::wood().density
        );
        assert_eq!(
            BodyMaterial::density_for_mass(-1.0, volume),
            BodyMaterial::wood().density
        );
        assert_eq!(
            BodyMaterial::density_for_mass(10.0, 0.0),
            BodyMaterial::wood().density
        );
    }

    #[test]
    fn a_heavy_prop_falls_as_fast_and_hits_as_hard_as_a_light_one() {
        // Box3D integrates acceleration, so density changes mass without
        // changing the motion under gravity alone -- the point of mass is how
        // hard it pushes, not how fast it falls.
        let mut world = PhysicsWorld::new();
        let light = world.add_dynamic_box_material(
            crate_half_extent(),
            Vec3::new(0.0, 0.0, 1000.0),
            Quat::IDENTITY,
            BodyMaterial::wood(),
        );
        let heavy = world.add_dynamic_box_material(
            crate_half_extent(),
            Vec3::new(40.0, 0.0, 1000.0),
            Quat::IDENTITY,
            BodyMaterial::wood().with_mass(1000.0, 8.0 * 8.0 * 8.0 * 8.0),
        );
        let dt = 1.0 / 64.0;
        for _ in 0..64 {
            world.step(dt);
        }
        let (lp, _) = world.body_transform(light);
        let (hp, _) = world.body_transform(heavy);
        assert!(
            (lp.z - hp.z).abs() < 1.0,
            "both fall together: light {lp:?} heavy {hp:?}"
        );
    }
}
