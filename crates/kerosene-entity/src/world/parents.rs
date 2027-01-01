// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Entities that hang from others: a lamp on a lift, a handle on a door.
//!
//! Where an entity is, [`Entity::origin`](super::Entity::origin) and its
//! angles, is always where it is in the world, so a class need not know
//! whether it has a parent. Once a tick, whatever hangs from something that
//! moved is moved with it.
//!
//! A class may still move a thing that has a parent, by setting its origin
//! like any other's: that is taken to be a move from where the parent had it,
//! and the parent's own move comes on top. A class that remembers a *place*,
//! as a door does the one it closes to, has to remember it as seen from the
//! parent: [`EntityWorld::local_pose`] and [`EntityWorld::set_local_pose`],
//! which are the world's own for an entity that has none.

use super::{EntityId, EntityWorld};
use kerosene_math::Pose;

/// How a parent holds an entity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hold {
    /// Where the entity is, seen from its parent.
    pub local: Pose,
    /// Where the parent was when it last put the entity somewhere.
    from: Pose,
    /// And where it put it: an entity that is not there has moved itself.
    placed: Pose,
}

impl EntityWorld {
    /// Hang `id` from `parent`, or let go of it with `None`. It stays where
    /// it is. `false` if that would hang something from itself, or either is
    /// not there or about to go.
    pub fn set_parent(&mut self, id: EntityId, parent: Option<EntityId>) -> bool {
        let mut above = parent;
        while let Some(up) = above {
            let Some(e) = self.get(up) else { return false };
            if up == id || e.pending_removal {
                return false;
            }
            above = e.parent;
        }
        let from = parent.and_then(|p| self.get(p)).map(|p| p.pose());
        let Some(e) = self.get_mut(id) else {
            return false;
        };
        e.parent = parent;
        if let Some(from) = from {
            e.hold = Hold {
                local: from.locate(e.pose()),
                from,
                placed: e.pose(),
            };
        }
        self.family = None;
        true
    }

    /// Hang an entity as it was hanging when a game was saved: it, and its
    /// parent, are where they were then.
    pub(crate) fn hang(&mut self, id: EntityId, parent: EntityId, local: Pose) {
        if self.set_parent(id, Some(parent))
            && let Some(e) = self.get_mut(id)
        {
            e.hold.local = local;
        }
    }

    /// Where an entity is, seen from its parent; or in the world, if it has
    /// none.
    pub fn local_pose(&self, id: EntityId) -> Pose {
        match self.get(id) {
            Some(e) if e.parent.is_none() => e.pose(),
            Some(e) if e.pose() == e.hold.placed => e.hold.local,
            Some(e) => e.hold.from.locate(e.pose()),
            None => Pose::IDENTITY,
        }
    }

    /// Put an entity somewhere, as seen from its parent.
    pub fn set_local_pose(&mut self, id: EntityId, local: Pose) {
        let parent = self.get(id).and_then(|e| e.parent);
        let from = parent.and_then(|p| self.get(p)).map(|p| p.pose());
        let Some(e) = self.get_mut(id) else { return };
        let placed = from.map_or(local, |from| from.place(local));
        (e.origin, e.angles) = (placed.origin, placed.angles);
        if let Some(from) = from {
            e.hold = Hold {
                local,
                from,
                placed,
            };
        }
    }

    /// A direction a map gave, which for an entity with a parent is from the
    /// parent's point of view, as one in the world.
    pub fn direction_of(
        &self,
        id: EntityId,
        direction: kerosene_math::Vec3,
    ) -> kerosene_math::Vec3 {
        let parent = self.get(id).and_then(|e| self.get(e.parent?));
        parent.map_or(direction, |p| p.pose().direction_to_world(direction))
    }

    /// What hangs from an entity itself, in the order they came.
    pub fn children(&self, id: EntityId) -> Vec<EntityId> {
        let hangs = self.iter().filter(|e| e.parent == Some(id));
        hangs.map(|e| e.id).collect()
    }

    /// An entity and everything that hangs from it, and from that.
    pub(super) fn branch(&self, id: EntityId) -> Vec<EntityId> {
        let mut all = vec![id];
        // Nearly everything asked about has nothing hanging from it.
        if self.iter().all(|e| e.parent.is_none()) {
            return all;
        }
        let mut at = 0;
        while at < all.len() {
            all.extend(self.children(all[at]));
            at += 1;
        }
        all
    }

    /// Hang whatever hangs from `old` from `new` instead, as far from it as
    /// it was: what a player carries goes with them when they start again.
    pub fn hand_over(&mut self, old: EntityId, new: EntityId) {
        for child in self.children(old) {
            let local = self.local_pose(child);
            self.set_parent(child, Some(new));
            self.set_local_pose(child, local);
        }
    }

    /// Move everything that hangs from something that moved, or that moved
    /// itself. [`EntityWorld::run`] does it; whoever moves a parent after that
    /// has to as well.
    pub fn follow_parents(&mut self) {
        let family = match self.family.take() {
            Some(family) => family,
            None => self.in_order(),
        };
        for &id in &family {
            let parent = self.get(id).and_then(|e| e.parent);
            let Some(from) = parent.and_then(|p| self.get(p)).map(|p| p.pose()) else {
                continue;
            };
            let Some(e) = self.get_mut(id) else { continue };
            let here = e.pose();
            if here != e.hold.placed {
                e.hold.local = e.hold.from.locate(here);
                e.hold.placed = here;
            }
            if from != e.hold.from {
                let placed = from.place(e.hold.local);
                (e.origin, e.angles) = (placed.origin, placed.angles);
                e.hold.placed = placed;
                e.hold.from = from;
            }
        }
        self.family = Some(family);
    }

    /// Everything with a parent, each after its own parent.
    fn in_order(&self) -> Vec<EntityId> {
        let depth = |mut id: EntityId| {
            let mut depth = 0;
            while let Some(up) = self.get(id).and_then(|e| e.parent) {
                (id, depth) = (up, depth + 1);
            }
            depth
        };
        let mut family: Vec<(usize, EntityId)> = self
            .iter()
            .filter(|e| e.parent.is_some())
            .map(|e| (depth(e.id), e.id))
            .collect();
        family.sort_by_key(|(depth, id)| (*depth, id.index));
        family.into_iter().map(|(_, id)| id).collect()
    }
}

#[cfg(test)]
mod tests;
