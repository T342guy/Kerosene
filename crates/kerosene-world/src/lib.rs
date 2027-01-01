// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! `.kscene_c`: a compiled scene, which is what the engine runs.
//!
//! A scene is drawn up out of meshes, and this is what the compilers make of
//! it. One file answers everything a level is asked:
//!
//! * *What does it look like?* Triangles ready for the GPU, in chunks that
//!   can be culled, with their light baked ([`geometry`]).
//! * *Did I hit anything?* Convex solids and triangles in a tree of boxes
//!   ([`collide`]).
//! * *Where am I?* Open space, divided into cells ([`cells`]).
//! * *How is something standing here lit?* The light in open space
//!   ([`lightgrid`]).
//! * *What can I see and hear from here?* A bit for each pair of cells
//!   ([`vis`]).
//! * *What does it sound like here?* Rooms, each of cells that sound alike
//!   ([`acoustics`]).
//! * *Where can something walk?* The floors ([`World::walk`]).
//! * *What is in it?* The entities, as text.
//!
//! Each compiler fills in its own part and leaves the rest as it was: Cleave
//! the shapes, Umbra what can be seen, Resonance the sound, Radiance the
//! light. A scene is playable after the first of them, and better after each.

pub mod acoustics;
pub mod cells;
pub mod collide;
pub mod cubemaps;
pub mod flags;
mod format;
pub mod geometry;
pub mod lightgrid;
pub mod vis;

/// What version of the format this reads and writes. A scene compiled by an
/// engine with another has to be compiled again.
pub const FORMAT: u32 = 3;

pub use acoustics::{AcousticPath, AcousticRoom, Acoustics, NO_ROOM, room_flags};
pub use cells::{Cells, Cluster, Link};
pub use collide::{Collision, NO_TREE, Sweep, Trace, Triangle, Turned, triangle_flags};
pub use cubemaps::{Cubemaps, Probe, decode_rgb9e5, encode_rgb9e5};
pub use flags::{contents, surf};
pub use format::WorldError;
pub use geometry::{
    Chart, Chunk, LightPage, Material, Model, NO_PAGE, NO_PROBE, Section, Vertex, WORLD_SECTION,
};
pub use lightgrid::{LightGrid, LightPoint};
pub use vis::{VisBuilder, VisData, VisKind};

use kerosene_kv::KeyValues;
use kerosene_math::{Aabb, Vec3};

/// A compiled scene.
#[derive(Clone, Debug, Default)]
pub struct World {
    /// KeyValues text, one block per entity. An entity with geometry of its
    /// own names its model as `*n`.
    pub entities: String,
    pub materials: Vec<Material>,
    pub sections: Vec<Section>,
    pub vertices: Vec<Vertex>,
    /// Counted from the first vertex of the section they are in.
    pub indices: Vec<u32>,
    /// Each model's together, and within one sorted by material, so that
    /// neighbours in sight of each other draw as one.
    pub chunks: Vec<Chunk>,
    /// The clusters each chunk faces.
    pub chunk_cells: Vec<u16>,
    /// The world, then each entity that has geometry.
    pub models: Vec<Model>,
    pub charts: Vec<Chart>,
    pub lightmaps: Vec<LightPage>,
    pub collision: Collision,
    pub cells: Cells,
    /// What can be seen and heard from where; empty until Umbra runs.
    pub visibility: Vec<u8>,
    /// `None` until Resonance runs.
    pub acoustics: Option<Acoustics>,
    /// Reflection probes; `None` until Radiance finds an `env_cubemap`.
    pub cubemaps: Option<Cubemaps>,
    /// The light in open space; `None` until Radiance runs.
    pub lightgrid: Option<LightGrid>,
    pub walk: kerosene_walk::Walkmap,
}

impl World {
    /// Parse the entities.
    pub fn entities_kv(&self) -> Result<KeyValues, kerosene_kv::ParseError> {
        KeyValues::parse(&self.entities)
    }

    /// Every model's bounds in its own space, in the order an entity's
    /// `model` key (`*1`, `*2`...) indexes them. Model 0 is the world.
    pub fn model_bounds(&self) -> Vec<Aabb> {
        self.models.iter().map(Model::bounds).collect()
    }

    /// Whether this was made to be put down in other scenes, and not to be
    /// played in: `prefab` is set on its `worldspawn`. Nothing is known of
    /// what can be seen from where in it, and it has no light of its own.
    pub fn is_prefab(&self) -> bool {
        self.charts.is_empty() && self.cells.clusters.is_empty()
    }

    pub fn bounds(&self) -> Aabb {
        self.models.first().map_or(Aabb::EMPTY, Model::bounds)
    }

    /// The name of a material a trace or a chunk gave the index of.
    pub fn material_name(&self, index: u32) -> &str {
        self.materials
            .get(index as usize)
            .map_or("", |m| m.name.as_str())
    }

    /// The index of a material, adding it if it is new. What one is made of
    /// is filled in by whoever adds it.
    pub fn intern_material(&mut self, name: &str) -> u32 {
        if let Some(i) = self.materials.iter().position(|m| m.name == name) {
            return i as u32;
        }
        self.materials.push(Material {
            name: name.to_string(),
            size: (1, 1),
            reflectivity: [0.5; 3],
            flags: 0,
        });
        self.materials.len() as u32 - 1
    }

    /// Have everything wearing one of these materials wear another.
    pub fn replace_material(&mut self, from: &[&str], to: &str) {
        for m in &mut self.materials {
            if from.iter().any(|f| m.name.eq_ignore_ascii_case(f)) {
                m.name = to.to_string();
            }
        }
    }

    /// The chunks of a model, and where the first of them is.
    pub fn model_chunks(&self, model: usize) -> (usize, &[Chunk]) {
        let Some(m) = self.models.get(model) else {
            return (0, &[]);
        };
        let first = m.first_chunk as usize;
        let chunks = self.chunks.get(first..first + m.chunk_count as usize);
        (first, chunks.unwrap_or_default())
    }

    /// The clusters a chunk faces.
    pub fn cells_of(&self, chunk: &Chunk) -> &[u16] {
        let first = chunk.first_cell as usize;
        self.chunk_cells
            .get(first..first + chunk.cell_count as usize)
            .unwrap_or_default()
    }

    /// What can be seen from a cluster, a bit for each. `None` where that is
    /// not known, which means everything.
    pub fn visible_from(&self, cluster: Option<u16>) -> Option<Vec<u8>> {
        self.row(cluster, VisKind::Pvs)
    }

    /// As [`World::visible_from`], for sound: everywhere that can be seen
    /// from somewhere that can be seen from here.
    pub fn audible_from(&self, cluster: Option<u16>) -> Option<Vec<u8>> {
        self.row(cluster, VisKind::Pas)
    }

    fn row(&self, cluster: Option<u16>, kind: VisKind) -> Option<Vec<u8>> {
        let vis = VisData::new(&self.visibility)?;
        Some(vis.decompress(cluster? as usize, kind))
    }

    /// Whether one cluster can see, or with [`VisKind::Pas`] hear, another.
    pub fn reaches(&self, from: Option<u16>, to: Option<u16>, kind: VisKind) -> bool {
        match (VisData::new(&self.visibility), from, to) {
            (Some(vis), Some(a), Some(b)) => vis.is_visible(a as usize, b as usize, kind),
            _ => true,
        }
    }

    /// The acoustic room around a point, if the scene has acoustics and the
    /// point is somewhere sound was measured.
    pub fn room_at(&self, point: Vec3) -> Option<(u16, &AcousticRoom)> {
        self.acoustics
            .as_ref()?
            .room_of_cluster(self.cluster_at(point)? as usize)
    }

    /// How many sections there are: at least the world.
    pub fn section_count(&self) -> usize {
        self.sections.len().max(1)
    }

    /// For each section, a bit per cluster: those that anything of it faces.
    /// This is what streaming holds against what can be seen to decide which
    /// sections the player might.
    pub fn section_cells(&self) -> Vec<Vec<u8>> {
        let bytes = vis::row_bytes(self.cells.clusters.len().max(1));
        let mut masks = vec![vec![0u8; bytes]; self.section_count()];
        for chunk in &self.chunks {
            let Some(mask) = masks.get_mut(chunk.section as usize) else {
                continue;
            };
            if chunk.cell_count == 0 {
                mask.fill(0xff);
            }
            for &cell in self.cells_of(chunk) {
                vis::row_set(mask, cell as usize);
            }
        }
        masks
    }

    /// Which cubemap a point should reflect, or [`NO_PROBE`].
    ///
    /// The nearest it can see, and failing that the nearest at all. Nearest
    /// alone lets a probe in the next room win through a wall, and a corridor
    /// floor then reflects a room it is not in.
    pub fn probe_for(&self, point: Vec3) -> u32 {
        let Some(cubemaps) = &self.cubemaps else {
            return NO_PROBE;
        };
        let mut order: Vec<usize> = (0..cubemaps.probes.len()).collect();
        order.sort_by(|&a, &b| {
            let far = |i: usize| cubemaps.probes[i].origin.distance_squared(point);
            far(a).total_cmp(&far(b)).then(a.cmp(&b))
        });
        order
            .iter()
            .copied()
            .find(|&i| {
                let probe = cubemaps.probes[i].origin;
                self.is_visible_between(point, probe, contents::MASK_OPAQUE)
            })
            .or(order.first().copied())
            .map_or(NO_PROBE, |i| i as u32)
    }

    /// Check that every index points at something real.
    ///
    /// Runs at load. A dangling index here becomes a crash deep inside the
    /// renderer, where the cause is invisible; catching it at the door costs
    /// one pass over the file and names the actual problem.
    pub fn validate(&self) -> Result<(), String> {
        self.collision.validate()?;
        self.cells.validate()?;
        let materials = self.materials.len();
        for (i, s) in self.sections.iter().enumerate() {
            let indices = s.first_index as usize..(s.first_index + s.index_count) as usize;
            let Some(indices) = self.indices.get(indices) else {
                return Err(format!("section {i}'s triangles run past the end"));
            };
            if (s.first_vertex as usize + s.vertex_count as usize) > self.vertices.len() {
                return Err(format!("section {i}'s vertices run past the end"));
            }
            if indices.iter().any(|&v| v >= s.vertex_count) {
                return Err(format!("section {i} has a triangle with no such corner"));
            }
        }
        for (i, c) in self.chunks.iter().enumerate() {
            let problem = if c.material as usize >= materials {
                "a material"
            } else if c.section as usize >= self.sections.len() {
                "a section"
            } else if c.page != NO_PAGE && c.page as usize >= self.lightmaps.len() {
                "a lightmap"
            } else if c.model as usize >= self.models.len() {
                "a model"
            } else if c.first_index as usize + c.index_count as usize > self.indices.len() {
                "triangles"
            } else if c.first_cell as usize + c.cell_count as usize > self.chunk_cells.len() {
                "cells"
            } else {
                continue;
            };
            return Err(format!("chunk {i} has {problem} that the file does not"));
        }
        for (i, c) in self.charts.iter().enumerate() {
            let fits = self
                .lightmaps
                .get(c.page as usize)
                .is_some_and(|p| c.x + c.width <= p.width && c.y + c.height <= p.height);
            if !fits
                || c.section as usize >= self.sections.len()
                || c.first_index as usize + c.index_count as usize > self.indices.len()
            {
                return Err(format!("lightmap chart {i} is off its page"));
            }
        }
        for (i, m) in self.models.iter().enumerate() {
            if m.first_chunk as usize + m.chunk_count as usize > self.chunks.len() {
                return Err(format!("model {i}'s chunks run past the end"));
            }
            if m.tree != NO_TREE && m.tree as usize >= self.collision.nodes.len() {
                return Err(format!("model {i}'s collision is not there"));
            }
        }
        for (i, p) in self.lightmaps.iter().enumerate() {
            let needs = p.width as usize * p.height as usize;
            if !p.texels.is_empty() && p.texels.len() != needs {
                return Err(format!(
                    "lightmap {i} has {} of {needs} texels",
                    p.texels.len()
                ));
            }
        }
        if let Some(acoustics) = &self.acoustics {
            acoustics.validate(self.cells.clusters.len())?;
        }
        Ok(())
    }

    /// A number a line, for the compilers' output and `map_stats`.
    pub fn stats(&self) -> Vec<(&'static str, usize)> {
        let rooms = self.acoustics.as_ref().map_or(0, |a| a.rooms.len());
        let probes = self.cubemaps.as_ref().map_or(0, |c| c.probes.len());
        vec![
            ("triangles", self.indices.len() / 3),
            ("vertices", self.vertices.len()),
            ("chunks", self.chunks.len()),
            ("materials", self.materials.len()),
            ("models", self.models.len()),
            ("convex solids", self.collision.hulls.len()),
            ("solid triangles", self.collision.triangles.len()),
            ("clusters", self.cells.clusters.len()),
            ("vis bytes", self.visibility.len()),
            ("lightmap charts", self.charts.len()),
            ("lightmap pages", self.lightmaps.len()),
            (
                "lightmap texels",
                self.lightmaps
                    .iter()
                    .map(|p| (p.width * p.height) as usize)
                    .sum(),
            ),
            ("acoustic rooms", rooms),
            ("cubemaps", probes),
            (
                "light points",
                self.lightgrid.as_ref().map_or(0, LightGrid::len),
            ),
            ("sections", self.section_count()),
            ("walkable faces", self.walk.len()),
        ]
    }
}
