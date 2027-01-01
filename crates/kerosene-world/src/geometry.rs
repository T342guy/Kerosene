// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! What is drawn, laid out the way a GPU takes it.
//!
//! The compiler does the work once: triangles, smooth normals, texture
//! coordinates and the packed lightmap are all in the file, so loading is a
//! copy. Triangles are grouped into [`Chunk`]s, each one material in one
//! place, which are what gets culled: small enough that a chunk out of sight
//! is common, big enough that asking is cheap.

use crate::cubemaps::decode_rgb9e5;
use bytemuck::{Pod, Zeroable};
use kerosene_math::{Aabb, Angles, Pose, Vec2, Vec3};

/// One vertex of world geometry.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    /// Shared across a smooth edge, and so not always the triangle's own.
    pub normal: [f32; 3],
    /// Material coordinates, normalised.
    pub uv: [f32; 2],
    /// Where on its lightmap page, normalised.
    pub lightmap_uv: [f32; 2],
    /// The direction `u` increases in, with the bitangent's sign in `w`: the
    /// basis a normal map's directions are given in.
    pub tangent: [f32; 4],
    /// The cubemap probe this surface reflects, or [`NO_PROBE`].
    ///
    /// Per vertex rather than per draw, because the world is drawn a whole
    /// material at a time: a per-draw probe would split every batch at every
    /// probe boundary.
    pub probe: u32,
}

/// A surface with no probe to reflect. It falls back to reflecting an even
/// glow the brightness of its own lightmap.
pub const NO_PROBE: u32 = u32::MAX;

/// A chunk that takes no lightmap.
pub const NO_PAGE: u32 = u32::MAX;

/// Triangles of one material, in one place, drawn or not drawn together.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Chunk {
    pub mins: [f32; 3],
    /// Into [`World::materials`](crate::World::materials).
    pub material: u32,
    pub maxs: [f32; 3],
    /// The lightmap page it is lit by, or [`NO_PAGE`].
    pub page: u32,
    pub first_index: u32,
    pub index_count: u32,
    /// The streamed section it is in.
    pub section: u32,
    pub model: u32,
    /// Into [`World::chunk_cells`](crate::World::chunk_cells): the cells of
    /// open space it faces. None means nobody knows, and it is always drawn.
    pub first_cell: u32,
    pub cell_count: u32,
}

impl Chunk {
    pub fn bounds(&self) -> Aabb {
        Aabb::new(Vec3::from_array(self.mins), Vec3::from_array(self.maxs))
    }
}

/// A piece of surface laid flat in the lightmap.
///
/// Every triangle of it is there at its true shape and size, so light lands
/// evenly however the surface bends. Texel `(i, j)` of the chart is the light
/// at the point whose lightmap coordinate is that texel's centre.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Chart {
    pub page: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub first_index: u32,
    pub index_count: u32,
    pub section: u32,
    pub model: u32,
    pub material: u32,
}

/// One lightmap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightPage {
    pub width: u32,
    pub height: u32,
    /// The section whose charts are on it.
    pub section: u32,
    /// Linear light as RGB9E5, row by row; 1.0 is a surface lit to full.
    /// Empty until Radiance runs.
    pub texels: Vec<u32>,
}

impl LightPage {
    /// The light at a place on the page, in texels from its corner: that of
    /// whichever texel it is in. Black where there is none.
    pub fn at(&self, place: Vec2) -> Vec3 {
        let x = (place.x as u32).min(self.width.saturating_sub(1));
        let y = (place.y as u32).min(self.height.saturating_sub(1));
        let texel = self.texels.get((x + y * self.width) as usize);
        texel.map_or(Vec3::ZERO, |&t| decode_rgb9e5(t))
    }
}

/// Something that moves as one: the world itself, a door, a platform. Its
/// geometry and its solids are in its own space, about its own origin.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Model {
    pub mins: [f32; 3],
    /// The root of its collision tree, or [`NO_TREE`](crate::NO_TREE).
    pub tree: u32,
    pub maxs: [f32; 3],
    pub first_chunk: u32,
    /// Where its origin was when it was compiled, and so where it was lit.
    pub origin: [f32; 3],
    pub chunk_count: u32,
    /// And how it was turned: pitch, yaw and roll.
    pub angles: [f32; 3],
    pub _pad: u32,
}

impl Model {
    /// Around everything of it, drawn or solid, in its own space.
    pub fn bounds(&self) -> Aabb {
        Aabb::new(Vec3::from_array(self.mins), Vec3::from_array(self.maxs))
    }

    /// Where it was when it was compiled.
    pub fn pose(&self) -> Pose {
        let [pitch, yaw, roll] = self.angles;
        Pose::new(Vec3::from_array(self.origin), Angles::new(pitch, yaw, roll))
    }
}

/// A part of the world that is loaded and unloaded around the player. The
/// first is always loaded.
///
/// Solids and entities are always there whole. What a section lets the engine
/// drop is the geometry, the lightmaps and the rigid bodies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub name: String,
    pub bounds: Aabb,
    /// Its run of [`World::vertices`](crate::World::vertices). Its indices
    /// count from the first of them.
    pub first_vertex: u32,
    pub vertex_count: u32,
    /// Its run of [`World::indices`](crate::World::indices).
    pub first_index: u32,
    pub index_count: u32,
}

/// The name of the section everything unassigned is in.
pub const WORLD_SECTION: &str = "world";

/// What the compiler knows of a material.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    /// The size of its texture in texels.
    pub size: (u32, u32),
    /// Its average colour, which is the colour light bounces off it with.
    pub reflectivity: [f32; 3],
    /// [`crate::surf`].
    pub flags: u32,
}
