// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Reading and writing `.kscene_c`: the engine's standard container, a block
//! for each part.

use crate::*;
use bytemuck::{Pod, cast_slice, cast_slice_mut};
use kerosene_resource::bytes::{Reader, Writer};
use kerosene_resource::{ResourceError, ResourceFile, ResourceType, ResourceView};

/// Why a compiled scene would not read.
pub type WorldError = ResourceError;

mod block {
    pub const ENTITIES: [u8; 4] = *b"ENTS";
    pub const MATERIALS: [u8; 4] = *b"MATL";
    pub const SECTIONS: [u8; 4] = *b"SECT";
    pub const VERTICES: [u8; 4] = *b"VERT";
    pub const INDICES: [u8; 4] = *b"INDX";
    pub const CHUNKS: [u8; 4] = *b"CHNK";
    pub const CHUNK_CELLS: [u8; 4] = *b"CHCL";
    pub const MODELS: [u8; 4] = *b"MODL";
    pub const CHARTS: [u8; 4] = *b"CHRT";
    pub const LIGHTMAPS: [u8; 4] = *b"LITE";
    pub const HULLS: [u8; 4] = *b"HULL";
    pub const PLANES: [u8; 4] = *b"PLAN";
    pub const POINTS: [u8; 4] = *b"PNTS";
    pub const TRIANGLES: [u8; 4] = *b"TRIS";
    pub const NODES: [u8; 4] = *b"NODE";
    pub const ITEMS: [u8; 4] = *b"ITEM";
    pub const CELLS: [u8; 4] = *b"CELL";
    pub const CLUSTERS: [u8; 4] = *b"CLUS";
    pub const LINKS: [u8; 4] = *b"LINK";
    pub const VISIBILITY: [u8; 4] = *b"VISI";
    pub const ROOMS: [u8; 4] = *b"ROOM";
    pub const CELL_ROOMS: [u8; 4] = *b"RMCL";
    pub const CUBEMAPS: [u8; 4] = *b"CUBE";
    pub const LIGHT_GRID: [u8; 4] = *b"GRID";
    pub const WALK: [u8; 4] = *b"WALK";
}

/// Copy records out of bytes, which promise nothing about alignment. Bytes
/// left over at the end are dropped.
pub(crate) fn records<T: Pod>(bytes: &[u8]) -> Vec<T> {
    let size = std::mem::size_of::<T>();
    let count = bytes.len() / size;
    let mut out = vec![T::zeroed(); count];
    cast_slice_mut(&mut out).copy_from_slice(&bytes[..count * size]);
    out
}

impl World {
    /// The file's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut file = ResourceFile::new(World::KIND, World::VERSION);
        file.push(block::ENTITIES, self.entities.clone().into_bytes());

        let mut w = Writer::new();
        w.u32(self.materials.len() as u32);
        for m in &self.materials {
            w.str(&m.name);
            w.u32(m.size.0).u32(m.size.1).u32(m.flags);
            for c in m.reflectivity {
                w.f32(c);
            }
        }
        file.push(block::MATERIALS, w.finish());
        w.u32(self.sections.len() as u32);
        for s in &self.sections {
            w.str(&s.name);
            let b = s.bounds;
            for v in b.min.to_array().into_iter().chain(b.max.to_array()) {
                w.f32(v);
            }
            w.u32(s.first_vertex).u32(s.vertex_count);
            w.u32(s.first_index).u32(s.index_count);
        }
        file.push(block::SECTIONS, w.finish());

        file.push(block::VERTICES, cast_slice(&self.vertices).to_vec());
        file.push(block::INDICES, cast_slice(&self.indices).to_vec());
        file.push(block::CHUNKS, cast_slice(&self.chunks).to_vec());
        file.push(block::CHUNK_CELLS, cast_slice(&self.chunk_cells).to_vec());
        file.push(block::MODELS, cast_slice(&self.models).to_vec());
        file.push(block::CHARTS, cast_slice(&self.charts).to_vec());

        w.u32(self.lightmaps.len() as u32);
        for p in &self.lightmaps {
            w.u32(p.width).u32(p.height).u32(p.section);
            w.u32(p.texels.len() as u32);
        }
        let mut pages = w.finish();
        for p in &self.lightmaps {
            pages.extend_from_slice(cast_slice(&p.texels));
        }
        file.push(block::LIGHTMAPS, pages);

        let c = &self.collision;
        file.push(block::HULLS, cast_slice(&c.hulls).to_vec());
        file.push(block::PLANES, cast_slice(&c.planes).to_vec());
        file.push(block::POINTS, cast_slice(&c.points).to_vec());
        file.push(block::TRIANGLES, cast_slice(&c.triangles).to_vec());
        file.push(block::NODES, cast_slice(&c.nodes).to_vec());
        file.push(block::ITEMS, cast_slice(&c.items).to_vec());
        file.push(block::CELLS, self.cells.encode());
        file.push(block::CLUSTERS, cast_slice(&self.cells.clusters).to_vec());
        file.push(block::LINKS, cast_slice(&self.cells.links).to_vec());

        // The rest only once there is any: a scene not through that compiler
        // yet has no such block, which is not the same as an empty one.
        if !self.visibility.is_empty() {
            file.push(block::VISIBILITY, self.visibility.clone());
        }
        if let Some(acoustics) = &self.acoustics {
            let (rooms, cells) = acoustics.encode();
            file.push(block::ROOMS, rooms);
            file.push(block::CELL_ROOMS, cells);
        }
        if let Some(cubemaps) = &self.cubemaps {
            file.push(block::CUBEMAPS, cubemaps.encode());
        }
        if let Some(grid) = &self.lightgrid {
            file.push(block::LIGHT_GRID, grid.encode());
        }
        file.push(block::WALK, self.walk.to_bytes());
        file.set_refs(
            self.materials
                .iter()
                .map(|m| format!("materials/{}.kmat_c", m.name)),
        );
        file.to_bytes()
    }

    /// Read one from disk.
    pub fn load(path: impl AsRef<std::path::Path>) -> std::io::Result<World> {
        let bytes = std::fs::read(path)?;
        World::from_bytes(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    /// Write it to disk, returning how big it came out.
    pub fn save(&self, path: impl AsRef<std::path::Path>) -> std::io::Result<usize> {
        let bytes = self.to_bytes();
        std::fs::write(path, &bytes)?;
        Ok(bytes.len())
    }

    /// Read a compiled scene, checking everything in it.
    pub fn from_bytes(bytes: &[u8]) -> Result<World, WorldError> {
        kerosene_resource::decode(bytes)
    }
}

impl ResourceType for World {
    const KIND: [u8; 4] = *b"KSCN";
    const VERSION: u32 = crate::FORMAT;

    fn decode(file: &ResourceView<'_>) -> Result<World, ResourceError> {
        let bad = |tag: [u8; 4], reason: String| ResourceError::BadBlock {
            tag: String::from_utf8_lossy(&tag).into_owned(),
            reason,
        };
        let entities = String::from_utf8(file.require(block::ENTITIES)?.to_vec())
            .map_err(|e| bad(block::ENTITIES, e.to_string()))?;

        let mut materials = Vec::new();
        let mut r = Reader::new(file.require(block::MATERIALS)?);
        for _ in 0..r.u32()? {
            materials.push(Material {
                name: r.str()?.to_string(),
                size: (r.u32()?, r.u32()?),
                flags: r.u32()?,
                reflectivity: [r.f32()?, r.f32()?, r.f32()?],
            });
        }
        let mut sections = Vec::new();
        let mut r = Reader::new(file.require(block::SECTIONS)?);
        for _ in 0..r.u32()? {
            sections.push(Section {
                name: r.str()?.to_string(),
                bounds: Aabb::new(
                    Vec3::new(r.f32()?, r.f32()?, r.f32()?),
                    Vec3::new(r.f32()?, r.f32()?, r.f32()?),
                ),
                first_vertex: r.u32()?,
                vertex_count: r.u32()?,
                first_index: r.u32()?,
                index_count: r.u32()?,
            });
        }

        let pages = file.require(block::LIGHTMAPS)?;
        let mut r = Reader::new(pages);
        let count = r.u32()? as usize;
        let mut at = 4 + count * 16;
        let mut lightmaps = Vec::new();
        for _ in 0..count {
            let (width, height, section) = (r.u32()?, r.u32()?, r.u32()?);
            let end = at + r.u32()? as usize * 4;
            let texels = pages
                .get(at..end)
                .ok_or_else(|| bad(block::LIGHTMAPS, "cut short".into()))?;
            at = end;
            lightmaps.push(LightPage {
                width,
                height,
                section,
                texels: records(texels),
            });
        }

        let mut cells =
            Cells::decode(file.require(block::CELLS)?).map_err(|e| bad(block::CELLS, e))?;
        cells.clusters = records(file.require(block::CLUSTERS)?);
        cells.links = records(file.require(block::LINKS)?);

        let world = World {
            entities,
            materials,
            sections,
            vertices: records(file.require(block::VERTICES)?),
            indices: records(file.require(block::INDICES)?),
            chunks: records(file.require(block::CHUNKS)?),
            chunk_cells: records(file.require(block::CHUNK_CELLS)?),
            models: records(file.require(block::MODELS)?),
            charts: records(file.require(block::CHARTS)?),
            lightmaps,
            collision: Collision {
                hulls: records(file.require(block::HULLS)?),
                planes: records(file.require(block::PLANES)?),
                points: records(file.require(block::POINTS)?),
                triangles: records(file.require(block::TRIANGLES)?),
                nodes: records(file.require(block::NODES)?),
                items: records(file.require(block::ITEMS)?),
            },
            cells,
            visibility: file.block(block::VISIBILITY).unwrap_or_default().to_vec(),
            acoustics: Acoustics::parse(
                file.block(block::ROOMS).unwrap_or_default(),
                file.block(block::CELL_ROOMS).unwrap_or_default(),
            )
            .map_err(|e| bad(block::ROOMS, e))?,
            cubemaps: Cubemaps::parse(file.block(block::CUBEMAPS).unwrap_or_default())
                .map_err(|e| bad(block::CUBEMAPS, e))?,
            lightgrid: LightGrid::parse(file.block(block::LIGHT_GRID).unwrap_or_default())
                .map_err(|e| bad(block::LIGHT_GRID, e))?,
            walk: kerosene_walk::Walkmap::parse(file.require(block::WALK)?)
                .map_err(|e| bad(block::WALK, e.to_string()))?,
        };
        world.validate().map_err(ResourceError::Invalid)?;
        Ok(world)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::{BLOCK, CLEAR, NOWHERE};
    use crate::contents::SOLID;

    /// Two rooms with a wall between, and a little of everything.
    fn sample() -> World {
        let mut w = World {
            entities: "entity\n{\n\t\"classname\"\t\"worldspawn\"\n}\n".into(),
            ..Default::default()
        };
        let material = w.intern_material("dev/wall");
        assert_eq!(w.intern_material("dev/wall"), material);
        let wall = Aabb::new(Vec3::new(120.0, 0.0, 0.0), Vec3::new(136.0, 256.0, 256.0));
        let hull = w.collision.add_box(wall, material, SOLID);
        let tree = w.collision.build_tree(&[hull], &[]);
        w.vertices = vec![Vertex::default(); 3];
        w.indices = vec![0, 1, 2];
        w.sections.push(Section {
            name: WORLD_SECTION.into(),
            bounds: wall,
            vertex_count: 3,
            index_count: 3,
            ..Default::default()
        });
        w.chunk_cells = vec![0, 1];
        w.chunks.push(Chunk {
            page: 0,
            index_count: 3,
            cell_count: 2,
            ..Default::default()
        });
        w.lightmaps.push(LightPage {
            width: 4,
            height: 2,
            section: 0,
            texels: (0..8).collect(),
        });
        w.charts.push(Chart {
            width: 4,
            height: 2,
            index_count: 3,
            ..Default::default()
        });
        w.models.push(Model {
            tree,
            chunk_count: 1,
            mins: wall.min.to_array(),
            maxs: wall.max.to_array(),
            ..Default::default()
        });
        // A block of space each side of the plane x = 128, in 32-unit voxels:
        // the wall takes the last voxel of one and the first of the other.
        let side = BLOCK * 32;
        w.cells = Cells::pack(
            Vec3::new(128.0 - side as f32, 0.0, 0.0),
            32.0,
            [2, 1, 1],
            |i| match i % (2 * BLOCK) {
                x if x < BLOCK - 1 => CLEAR,
                x if x == BLOCK - 1 => 0,
                x if x == BLOCK => 1,
                x if x < 2 * BLOCK - 1 => 1 | CLEAR,
                _ => NOWHERE,
            },
        );
        w.cells.clusters = vec![Cluster::default(); 2];
        w.cells.links.push(Link {
            a: 0,
            b: 1,
            area: 64.0,
        });
        let mut vis = VisBuilder::new(2);
        vis.set_visible(0, 0);
        vis.set_visible(1, 1);
        vis.derive_pas();
        w.visibility = vis.build();
        w.lightgrid = Some(LightGrid::pack(Vec3::ZERO, 64.0, [1; 3], |[x, ..]| {
            let light = kerosene_math::light::Around::even(Vec3::splat(x as f32));
            LightPoint::new(light, Vec3::ZERO)
        }));
        w
    }

    #[test]
    fn a_world_reads_back_as_it_was_written() {
        let w = sample();
        let bytes = w.to_bytes();
        let back = World::from_bytes(&bytes).unwrap();
        assert_eq!(back.to_bytes(), bytes);
        assert_eq!(back.entities, w.entities);
        assert_eq!(back.materials, w.materials);
        assert_eq!(back.sections, w.sections);
        assert_eq!(back.chunks, w.chunks);
        assert_eq!(back.charts, w.charts);
        assert_eq!(back.lightmaps, w.lightmaps);
        assert_eq!(back.models, w.models);
        assert_eq!(back.cells, w.cells);
        assert_eq!(back.lightgrid, w.lightgrid);
        assert!(back.acoustics.is_none() && back.cubemaps.is_none());
    }

    #[test]
    fn a_damaged_file_is_an_error_and_never_a_crash() {
        let bytes = sample().to_bytes();
        for end in (0..bytes.len()).step_by(7) {
            let _ = World::from_bytes(&bytes[..end]);
        }
        for at in 0..bytes.len() {
            let mut bad = bytes.clone();
            bad[at] ^= 0xff;
            if let Ok(w) = World::from_bytes(&bad) {
                // Whatever still reads has to be safe to ask things of.
                let p = Vec3::new(0.0, 100.0, 100.0);
                let _ = w.trace_ray(p, p + Vec3::X * 300.0, SOLID);
                let _ = w.trace_box(p, p + Vec3::X * 300.0, -Vec3::ONE, Vec3::ONE, SOLID);
                let _ = (w.contents_at(p), w.visible_from(w.cluster_at(p)));
                let _ = (w.section_cells(), w.light_at(p));
            }
        }
    }

    #[test]
    fn a_dangling_index_is_named() {
        let mut w = sample();
        w.chunks[0].material = 9;
        assert!(w.validate().unwrap_err().contains("material"));
        let mut w = sample();
        w.indices[1] = 50;
        assert!(w.validate().unwrap_err().contains("corner"));
        let mut w = sample();
        w.charts[0].x = 1;
        assert!(w.validate().unwrap_err().contains("chart"));
    }

    #[test]
    fn a_point_by_a_wall_is_on_its_own_side_of_it() {
        let w = sample();
        let at = |x: f32| w.cluster_at(Vec3::new(x, 100.0, 100.0));
        assert_eq!(at(0.0), Some(0));
        assert_eq!(at(119.0), Some(0));
        // In the wall.
        assert_eq!(at(128.0), None);
        // This voxel's middle is clear of the wall, its near side is not.
        assert_eq!(at(137.0), Some(1));
        assert_eq!(at(250.0), Some(1));
        // Far off everything.
        assert_eq!(at(9000.0), None);
        assert_eq!(at(-9000.0), None);
    }

    #[test]
    fn what_cannot_be_seen_is_not_visible() {
        let w = sample();
        assert!(w.reaches(Some(0), Some(0), VisKind::Pvs));
        assert!(!w.reaches(Some(0), Some(1), VisKind::Pvs));
        // Not known to be anywhere, so seen from everywhere.
        assert!(w.reaches(None, Some(1), VisKind::Pvs));
        assert_eq!(w.visible_from(None), None);
        assert_eq!(w.section_cells(), vec![vec![0b11]]);
    }
}
