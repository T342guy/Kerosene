// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What a volume is made of, and how a surface behaves.

/// What a volume is made of. Traces test against a *mask* of these.
///
/// The values follow Source's, and the reason they are flags rather than an
/// enum is that one brush can be several things at once: water that also
/// blocks bullets, a grate that blocks players but not sight.
pub mod contents {
    pub const EMPTY: u32 = 0;
    /// Blocks everything. The default for a world brush.
    pub const SOLID: u32 = 1 << 0;
    /// Transparent but solid, like glass.
    pub const WINDOW: u32 = 1 << 1;
    /// Blocks movement and bullets but not sight, like a grate.
    pub const GRATE: u32 = 1 << 3;
    pub const SLIME: u32 = 1 << 4;
    pub const WATER: u32 = 1 << 5;
    /// Blocks light during the lighting compile even if not solid.
    pub const OPAQUE: u32 = 1 << 7;
    /// Belongs to a moving brush entity rather than the world.
    pub const MOVEABLE: u32 = 1 << 14;
    /// Blocks players only -- invisible walls.
    pub const PLAYER_CLIP: u32 = 1 << 16;
    /// Blocks AI only.
    pub const MONSTER_CLIP: u32 = 1 << 17;
    /// A trigger volume: not solid, but traces can find it.
    pub const TRIGGER: u32 = 1 << 18;
    /// A ladder volume: not solid, but a player standing in it climbs.
    pub const LADDER: u32 = 1 << 19;
    /// Detail geometry, which does not split the world tree. See
    /// the docs of Cleave for why that matters.
    pub const DETAIL: u32 = 1 << 27;
    /// Any transparency at all; makes the renderer sort it late.
    pub const TRANSLUCENT: u32 = 1 << 28;

    /// Everything a walking player collides with.
    pub const MASK_PLAYER_SOLID: u32 = SOLID | MOVEABLE | PLAYER_CLIP | WINDOW | GRATE;
    /// Everything a bullet stops on.
    pub const MASK_SHOT: u32 = SOLID | MOVEABLE | WINDOW | GRATE;
    /// Everything that blocks line of sight.
    pub const MASK_OPAQUE: u32 = SOLID | MOVEABLE | OPAQUE;
    /// Everything solid to a thing with no clip brushes of its own -- the
    /// same set as `MASK_SHOT`, kept as its own name for traces that mean
    /// "the world" rather than "a bullet".
    pub const MASK_SOLID: u32 = SOLID | MOVEABLE | WINDOW | GRATE;
    /// Water and slime.
    pub const MASK_WATER: u32 = WATER | SLIME;
    /// Everything that changes how a player moves without blocking them.
    ///
    /// Not solid, so it never appears in a movement trace -- these are found
    /// by asking what is at a point, which is why they need a mask of their
    /// own rather than riding along with [`MASK_PLAYER_SOLID`].
    pub const MASK_VOLUMES: u32 = WATER | SLIME | LADDER;
}

/// How a surface behaves for rendering and compiling.
pub mod surf {
    /// Emits light during the lighting compile.
    pub const LIGHT: u32 = 1 << 0;
    /// Draws the skybox and lets light through from the sun.
    pub const SKY: u32 = 1 << 2;
    /// Scrolling/warping surface, like water.
    pub const WARP: u32 = 1 << 3;
    pub const TRANS: u32 = 1 << 4;
    /// Never renders. Faces marked this are dropped before the face lump.
    pub const NODRAW: u32 = 1 << 7;
    /// A hint surface: forces a BSP split along its plane, then vanishes.
    pub const HINT: u32 = 1 << 8;
    /// Removed entirely at compile time -- the other faces of a hint brush.
    pub const SKIP: u32 = 1 << 9;
    /// Takes no lightmap.
    pub const NOLIGHT: u32 = 1 << 10;
    /// A trigger surface.
    pub const TRIGGER: u32 = 1 << 6;
}
