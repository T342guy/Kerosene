// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Where a rigid body is and which way it faces.
//!
//! Brush models used to carry a position and nothing else, which was enough
//! while the only movers were doors that slide. It stops being enough the
//! moment anything turns: a rotating brush, a platform on a curved track, a
//! prop that has fallen over. All three need the same thing, and all three
//! need the *renderer* and the *collision* to agree about it, which is the
//! real reason this is a type rather than two fields passed around in pairs.
//!
//! Rigid only -- rotation and translation, never scale. That is what lets
//! [`Pose::to_local`] invert the rotation by transposing it, and what lets a
//! normal be rotated by the same matrix as a position.

use crate::{Aabb, Angles, Mat3, Mat4, Vec3};

/// A rigid placement: where something is, and how it is turned about there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    /// Where the body is.
    pub origin: Vec3,
    /// How it is turned.
    pub angles: Angles,
}

impl Pose {
    /// Unmoved and unturned -- what the world model always is.
    pub const IDENTITY: Pose = Pose {
        origin: Vec3::ZERO,
        angles: Angles::ZERO,
    };

    /// A place and a turn.
    pub const fn new(origin: Vec3, angles: Angles) -> Pose {
        Pose { origin, angles }
    }

    /// A pose that only moves.
    pub const fn at(origin: Vec3) -> Pose {
        Pose {
            origin,
            angles: Angles::ZERO,
        }
    }

    /// Whether this pose turns anything.
    ///
    /// Worth asking: the overwhelming majority of brush models never rotate,
    /// and the untuned path for them is a vector add rather than a matrix
    /// multiply and a transpose.
    pub fn is_rotated(&self) -> bool {
        self.angles != Angles::ZERO
    }

    /// The rotation taking local coordinates into world ones.
    pub fn rotation(&self) -> Mat3 {
        self.angles.to_mat3()
    }

    /// The full transform, for a shader that wants one matrix.
    pub fn to_mat4(&self) -> Mat4 {
        Mat4::from_translation(self.origin) * Mat4::from_mat3(self.rotation())
    }

    /// A point in the body's own space, placed into the world.
    pub fn to_world(&self, local: Vec3) -> Vec3 {
        if self.is_rotated() {
            self.rotation() * local + self.origin
        } else {
            local + self.origin
        }
    }

    /// A point in the world, expressed in the body's own space.
    ///
    /// The inverse of [`Pose::to_world`]. Because the rotation is orthonormal
    /// its inverse is its transpose, so this costs no more than the forward
    /// direction does.
    pub fn to_local(&self, world: Vec3) -> Vec3 {
        if self.is_rotated() {
            self.rotation().transpose() * (world - self.origin)
        } else {
            world - self.origin
        }
    }

    /// A direction in the body's space, turned into a world direction.
    ///
    /// Separate from [`Pose::to_world`] because a direction is not moved by
    /// the origin, and a plane normal that had the translation applied to it
    /// would point somewhere meaningless.
    pub fn direction_to_world(&self, local: Vec3) -> Vec3 {
        if self.is_rotated() {
            self.rotation() * local
        } else {
            local
        }
    }

    /// A direction in the world, as seen from the body: the inverse of
    /// [`Pose::direction_to_world`].
    pub fn direction_to_local(&self, world: Vec3) -> Vec3 {
        if self.is_rotated() {
            self.rotation().transpose() * world
        } else {
            world
        }
    }

    /// Where something is that is at `local` in this body's own space.
    pub fn place(&self, local: Pose) -> Pose {
        let angles = match (self.is_rotated(), local.is_rotated()) {
            (false, _) => local.angles,
            (true, false) => self.angles,
            (true, true) => Angles::from_mat3(&(self.rotation() * local.rotation())),
        };
        Pose::new(self.to_world(local.origin), angles)
    }

    /// Where something at `world` is in this body's own space: the inverse of
    /// [`Pose::place`].
    pub fn locate(&self, world: Pose) -> Pose {
        let angles = match self.is_rotated() {
            false => world.angles,
            true if world.angles == self.angles => Angles::ZERO,
            true => Angles::from_mat3(&(self.rotation().transpose() * world.rotation())),
        };
        Pose::new(self.to_local(world.origin), angles)
    }

    /// The world-space box enclosing a box given in the body's space.
    ///
    /// Every corner, not the two extremes: rotating a box's min and max gives
    /// two points that are no longer the extremes of anything.
    pub fn bounds_of(&self, local: Aabb) -> Aabb {
        if local.is_empty() {
            return local;
        }
        if !self.is_rotated() {
            return Aabb::new(local.min + self.origin, local.max + self.origin);
        }
        Aabb::from_points(&local.corners().map(|corner| self.to_world(corner)))
    }
}

#[cfg(test)]
mod tests;
