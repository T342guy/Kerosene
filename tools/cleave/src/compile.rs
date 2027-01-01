// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! The compile, start to finish.
//!
//! ```text
//!   .kmap -> shapes -> hidden surfaces cut away -> solids in a tree
//!                                                        |
//!             .kscene_c <- chunks <- charts <- surfaces <- open space measured
//! ```
//!
//! Each stage is a module of its own and reports its own numbers: "the
//! compile got slower" is a question level designers ask, and the only useful
//! answer names a stage.

use crate::Warning;
use crate::charts::{self, Group, Page};
use crate::faces::{self, Fragment};
use crate::hidden;
use crate::prefabs::{self, is_world};
use crate::sections::SectionTable;
use crate::shape::{Placing, Shape};
use crate::space::{Facing, Space};
use kerosene_entity::Schema;
use kerosene_kv::KeyValues;
use kerosene_map::{Entity, Map, Mesh, WalkmapRule};
use kerosene_math::{Aabb, Vec3, Winding};
use kerosene_walk::{WalkFace, Walkmap};
use kerosene_world::{
    Chart, Chunk, LightPage, Material, Model, NO_PAGE, NO_PROBE, NO_TREE, Section, Vertex, World,
    contents, surf,
};
use rayon::prelude::*;
use std::collections::HashMap;
use std::time::Instant;

/// What is known of a material's texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Texture {
    pub size: (u32, u32),
    /// Its average colour, linear.
    pub reflectivity: [f32; 3],
    /// Glass or a fence: something light and sight go through.
    pub see_through: bool,
}

/// What a material is taken to be when its texture cannot be found. Wrong for
/// almost everything, which is the point of the warning that comes with it.
pub const UNKNOWN_TEXTURE: Texture = Texture {
    size: (512, 512),
    reflectivity: [0.5; 3],
    see_through: false,
};

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// By lower-case material name, those the caller could find. Texture
    /// coordinates are divided by the size, so one that is wrong tiles every
    /// surface wearing it at the wrong scale.
    pub textures: HashMap<String, Texture>,
    /// Compile only what is inside this box.
    pub cordon: Option<Aabb>,
    /// Keep the surfaces that face outside. For looking at what goes.
    pub keep_outside: bool,
    /// The game's classes, whose schema says which keys hold names.
    pub classes: Schema,
}

/// Numbers, printed after a compile.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub shapes: usize,
    pub hidden: usize,
    pub outside: usize,
    pub convex: usize,
    pub solid_triangles: usize,
    pub clusters: usize,
    pub voxel: f32,
    /// Whether entities can get out.
    pub open: bool,
    pub surfaces: usize,
    pub triangles: usize,
    pub chunks: usize,
    pub charts: usize,
    /// How long each stage took, in seconds.
    pub stages: Vec<(&'static str, f32)>,
}

pub struct Output {
    pub world: World,
    pub warnings: Vec<Warning>,
    pub stats: Stats,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("there is no geometry to compile")]
    Nothing,
    #[error("there are more than 65535 {0}")]
    TooMany(&'static str),
}

/// A box of this size sets what is drawn together.
const BUCKET: f32 = 1024.0;
/// A floor is anything flatter than about 45 degrees, as Source has it.
const WALK_SLOPE: f32 = 0.7;
/// A convex mesh with more faces than this is quicker to collide with as
/// triangles.
const MOST_HULL_FACES: usize = 32;
/// How far apart the points are that say what a surface faces.
const SAMPLE: f32 = 96.0;

pub fn compile(map: &Map, options: &Options) -> Result<Output, Error> {
    let mut stats = Stats::default();
    let mut warnings: Vec<Warning> = Vec::new();
    let mut clock = Clock(Instant::now());
    let cut;
    let map = match options.cordon {
        Some(bounds) => {
            let (map, said) = crate::sections::cordon(map, bounds);
            warnings.extend(said);
            cut = map;
            &cut
        }
        None => map,
    };

    let mut world = World::default();
    // To be put in other scenes while the game runs, and lit where it is put:
    // there is no outside to it, nothing to bake, and it need not be seen.
    let prefab = map.world.get("prefab").is_some_and(|v| v.trim() == "1");
    let (mut shapes, owners) = gather(map, &mut world, options, &mut warnings);
    if shapes.is_empty() && !(prefab && !map.entities.is_empty()) {
        return Err(Error::Nothing);
    }
    if world.materials.len() > usize::from(u16::MAX) {
        return Err(Error::TooMany("materials"));
    }
    stats.shapes = shapes.len();
    clock.lap("shapes", &mut stats);

    stats.hidden = hidden::remove(&mut shapes);
    clock.lap("hidden", &mut stats);

    let pivots = pivots(map, &owners, &shapes);
    build_collision(&mut world, &shapes, &pivots);
    for (model, &owner) in world.models[1..].iter_mut().zip(&owners) {
        let a = map.entities[owner].angles();
        model.angles = [a.pitch, a.yaw, a.roll];
    }
    stats.convex = world.collision.hulls.len();
    stats.solid_triangles = world.collision.triangles.len();
    clock.lap("collision", &mut stats);

    let around = shapes
        .iter()
        .filter(|s| s.slot == 0)
        .fold(Aabb::EMPTY, |b, s| b.union(&s.bounds));
    let entities: Vec<Vec3> = map
        .entities
        .iter()
        .filter(|e| !has_geometry(e))
        // A prefab stands on the floor, and its corner may well be in it.
        .filter(|e| !e.classname().eq_ignore_ascii_case(prefabs::INSTANCE))
        .filter_map(|e| e.get_vec3("origin"))
        .collect();
    let space = (!prefab).then(|| Space::measure(&world, around, &entities));
    if let Some(space) = &space {
        for p in &space.buried {
            warnings.push(Warning {
                id: 0,
                message: format!("an entity at {} {} {} is inside something", p.x, p.y, p.z),
            });
        }
        stats.open = space.open;
        stats.clusters = space.cells.clusters.len();
        stats.voxel = space.cells.size;
    }
    clock.lap("space", &mut stats);

    let mut fragments = faces::collect(&shapes);
    let before = fragments.len();
    if let Some(space) = &space {
        fragments
            .par_iter_mut()
            .filter(|f| shapes[f.shape as usize].slot == 0)
            .for_each(|f| f.cells = faced(&world, space, &shapes, f));
    }
    if !options.keep_outside {
        fragments.retain(|f| shapes[f.shape as usize].slot != 0 || f.cells != [OUTSIDE]);
    }
    for f in &mut fragments {
        f.cells.retain(|c| *c != OUTSIDE);
    }
    stats.outside = before - fragments.len();
    world.walk = walkmap(&world, &shapes, &fragments);
    clock.lap("outside", &mut stats);

    let mut by_model: Vec<Vec<Fragment>> = vec![Vec::new(); pivots.len()];
    for f in fragments {
        by_model[shapes[f.shape as usize].slot].push(f);
    }
    by_model.par_iter_mut().for_each(faces::join);
    let fragments: Vec<Fragment> = by_model.into_iter().flatten().collect();
    stats.surfaces = fragments.len();
    clock.lap("joining", &mut stats);

    let (groups, pages) = charts::lay_out(&shapes, &fragments, !prefab);
    clock.lap("charts", &mut stats);

    world.cells = space.map(|s| s.cells).unwrap_or_default();
    emit(&mut world, &shapes, &fragments, groups, &pages, &pivots);
    world.entities = entity_text(map, &owners, &pivots, &options.classes);
    stats.triangles = world.indices.len() / 3;
    stats.chunks = world.chunks.len();
    stats.charts = world.charts.len();
    clock.lap("writing", &mut stats);

    for material in &world.materials {
        let known = options
            .textures
            .contains_key(&material.name.to_ascii_lowercase());
        // Tool materials that never draw have no texture to be sized by.
        let drawn = crate::material::flags_for(&material.name).emits_face;
        if drawn && !known {
            let (w, h) = UNKNOWN_TEXTURE.size;
            warnings.push(Warning {
                id: 0,
                message: format!(
                    "material '{}' has no compiled texture; its faces are scaled as if it were {w}x{h}",
                    material.name
                ),
            });
        }
    }
    debug_assert_eq!(world.validate(), Ok(()));
    Ok(Output {
        world,
        warnings,
        stats,
    })
}

struct Clock(Instant);

impl Clock {
    fn lap(&mut self, stage: &'static str, stats: &mut Stats) {
        stats.stages.push((stage, self.0.elapsed().as_secs_f32()));
        self.0 = Instant::now();
    }
}

fn has_geometry(e: &Entity) -> bool {
    !e.solids.is_empty() || !e.meshes.is_empty()
}

/// Every mesh of the map as a shape, and which entity each slot after the
/// first is.
fn gather(
    map: &Map,
    world: &mut World,
    options: &Options,
    warnings: &mut Vec<Warning>,
) -> (Vec<Shape>, Vec<usize>) {
    let mut sections = SectionTable::default();
    let mut shapes: Vec<Shape> = Vec::new();
    let mut owners: Vec<usize> = Vec::new();

    let parts = std::iter::once((None, &map.world))
        .chain(map.entities.iter().enumerate().map(|(i, e)| (Some(i), e)));
    for (index, entity) in parts {
        if !has_geometry(entity) {
            continue;
        }
        let slot = match index {
            Some(i) if !is_world(entity) => {
                owners.push(i);
                owners.len()
            }
            _ => 0,
        };
        let meshes = entity
            .solids
            .iter()
            .map(|s| {
                let mut mesh = Mesh::from_solid(s, || 0);
                mesh.id = s.id;
                mesh
            })
            .chain(entity.meshes.iter().cloned());
        for mesh in meshes {
            if mesh.faces.is_empty() {
                warnings.push(Warning {
                    id: mesh.id,
                    message: "encloses no volume and was dropped".into(),
                });
                continue;
            }
            let section = match slot {
                0 => sections.assign(&mesh),
                _ => 0,
            };
            let placing = Placing {
                slot,
                section,
                classname: match slot {
                    0 => "worldspawn",
                    _ => entity.classname(),
                },
            };
            let material = |name: &str| intern(world, options, name);
            let mut shape = Shape::new(&mesh, &placing, material, warnings);
            if let Some(shape) = &mut shape
                && shape.contents & contents::SOLID != 0
                && is_glass(&mesh, options)
            {
                shape.contents = shape.contents & !contents::SOLID | contents::WINDOW;
            }
            shapes.extend(shape);
        }
    }

    // Sections nothing ended up in are dropped, and the rest closed up.
    let mut number = vec![u16::MAX; sections.sections.len()];
    number[0] = 0;
    for s in &shapes {
        number[s.section as usize] = 0;
    }
    for (i, section) in sections.sections.iter().enumerate() {
        if number[i] == 0 {
            number[i] = world.sections.len() as u16;
            world.sections.push(Section {
                name: section.name.clone(),
                bounds: section.bounds,
                ..Default::default()
            });
        }
    }
    for s in &mut shapes {
        s.section = number[s.section as usize];
    }
    (shapes, owners)
}

/// Whether everything of a mesh that is drawn can be seen through. Such a
/// thing stops a person and a bullet, and neither light nor sight.
fn is_glass(mesh: &Mesh, options: &Options) -> bool {
    let mut drawn = mesh
        .faces
        .iter()
        .filter(|f| crate::material::flags_for(&f.material).emits_face)
        .peekable();
    drawn.peek().is_some()
        && drawn.all(|f| {
            let texture = options.textures.get(&f.material.to_ascii_lowercase());
            texture.is_some_and(|t| t.see_through)
        })
}

fn intern(world: &mut World, options: &Options, name: &str) -> u32 {
    if let Some(i) = world.materials.iter().position(|m| m.name == name) {
        return i as u32;
    }
    let texture = options
        .textures
        .get(&name.to_ascii_lowercase())
        .unwrap_or(&UNKNOWN_TEXTURE);
    let mut flags = crate::material::flags_for(name).surface;
    if texture.see_through {
        flags |= surf::TRANS;
    }
    world.materials.push(Material {
        name: name.to_string(),
        size: texture.size,
        reflectivity: texture.reflectivity,
        flags,
    });
    world.materials.len() as u32 - 1
}

/// What each model turns about, in the world: its entity's `origin`, which is
/// how a designer says where a hinge is, or else the middle of it.
fn pivots(map: &Map, owners: &[usize], shapes: &[Shape]) -> Vec<Vec3> {
    let mut bounds = vec![Aabb::EMPTY; owners.len() + 1];
    for s in shapes {
        bounds[s.slot] = bounds[s.slot].union(&s.bounds);
    }
    std::iter::once(Vec3::ZERO)
        .chain(owners.iter().zip(&bounds[1..]).map(|(&entity, b)| {
            let middle = if b.is_empty() { Vec3::ZERO } else { b.center() };
            map.entities[entity].get_vec3("origin").unwrap_or(middle)
        }))
        .collect()
}

fn build_collision(world: &mut World, shapes: &[Shape], pivots: &[Vec3]) {
    for (slot, &pivot) in pivots.iter().enumerate() {
        let (mut hulls, mut triangles) = (Vec::new(), Vec::new());
        for s in shapes.iter().filter(|s| s.slot == slot) {
            if s.contents == contents::EMPTY {
                continue;
            }
            let (section, c) = (u32::from(s.section), &mut world.collision);
            let mut planes = s.planes();
            if s.closed && s.convex && planes.len() <= MOST_HULL_FACES {
                for (plane, _) in &mut planes {
                    plane.dist -= plane.normal.dot(pivot);
                }
                let corners: Vec<Vec3> = s.corners().into_iter().map(|p| p - pivot).collect();
                let edges: Vec<(Vec3, Vec3)> = s
                    .edges()
                    .into_iter()
                    .map(|(a, b)| (a - pivot, b - pivot))
                    .collect();
                hulls.push(c.add_hull(&planes, &corners, &edges, s.contents, section));
                continue;
            }
            let mut points = Vec::new();
            let mut faces = Vec::new();
            for piece in &s.pieces {
                let first = points.len() as u32;
                points.extend(piece.winding.points.iter().map(|p| *p - pivot));
                let material = s.looks[piece.look].material;
                let over = faces::triangles(&piece.winding.points, piece.plane.normal);
                faces.extend(over.into_iter().map(|t| (t.map(|i| first + i), material)));
            }
            triangles.extend(c.add_mesh(&points, &faces, s.contents, section));
        }
        let tree = world.collision.build_tree(&hulls, &triangles);
        let bounds = shapes
            .iter()
            .filter(|s| s.slot == slot)
            .fold(Aabb::EMPTY, |b, s| b.union(&s.bounds));
        let bounds = if bounds.is_empty() {
            Aabb::new(Vec3::ZERO, Vec3::ZERO)
        } else {
            Aabb::new(bounds.min - pivot, bounds.max - pivot)
        };
        world.models.push(Model {
            mins: bounds.min.to_array(),
            maxs: bounds.max.to_array(),
            origin: pivot.to_array(),
            tree,
            ..Default::default()
        });
    }
    debug_assert!(
        world
            .models
            .iter()
            .all(|m| { m.tree == NO_TREE || (m.tree as usize) < world.collision.nodes.len() })
    );
}

/// Stands for all the space nothing can get to, among a surface's cells.
const OUTSIDE: u16 = u16::MAX;

/// The clusters a surface faces, looked for all over it. [`OUTSIDE`] alone
/// when that is certainly all there is in front of it.
fn faced(world: &World, space: &Space, shapes: &[Shape], f: &Fragment) -> Vec<u16> {
    let normal = shapes[f.shape as usize].pieces[f.piece as usize]
        .plane
        .normal;
    let middle = f.points.iter().copied().sum::<Vec3>() / f.points.len() as f32;
    let mut found: Vec<u16> = Vec::new();
    let mut unsure = false;
    let mut look = |p: Vec3| {
        let cell = match space.facing(world, p + normal) {
            Facing::Inside(c) => c,
            Facing::Outside => OUTSIDE,
            Facing::Buried => return,
            Facing::Unknown => {
                unsure = true;
                return;
            }
        };
        if !found.contains(&cell) {
            found.push(cell);
        }
    };
    look(middle);
    for (i, &a) in f.points.iter().enumerate() {
        let b = f.points[(i + 1) % f.points.len()];
        // Just in from the corner, and then evenly over the triangle the
        // edge makes with the middle.
        let inwards = middle - a;
        look(a + inwards * (4.0 / inwards.length().max(8.0)));
        let longest = a
            .distance(b)
            .max(a.distance(middle))
            .max(b.distance(middle));
        let n = (longest / SAMPLE).ceil() as u32;
        for u in 0..n {
            for v in 0..n - u {
                let at = |k: u32| (k as f32 + 1.0 / 3.0) / n as f32;
                look(middle + (a - middle) * at(u) + (b - middle) * at(v));
            }
        }
    }
    if unsure || found.iter().any(|c| *c != OUTSIDE) {
        found.retain(|c| *c != OUTSIDE);
    } else {
        // Nothing but outside and rock.
        found = vec![OUTSIDE];
    }
    found.sort_unstable();
    found
}

/// The floors, for things that walk: what points up, is ordinary ground, and
/// has room above it.
fn walkmap(world: &World, shapes: &[Shape], fragments: &[Fragment]) -> Walkmap {
    let faces = fragments
        .iter()
        .filter_map(|f| {
            let shape = &shapes[f.shape as usize];
            let piece = &shape.pieces[f.piece as usize];
            let (look, normal) = (&shape.looks[piece.look], piece.plane.normal);
            let ground = match look.walkmap {
                WalkmapRule::Deny => false,
                WalkmapRule::Always => true,
                WalkmapRule::Allow | WalkmapRule::Avoid => {
                    normal.z >= WALK_SLOPE && look.surface & (surf::SKY | surf::WARP) == 0
                }
            };
            let winding = Winding::new(f.points.clone());
            // Entities that move are not ground: a closed door is open later.
            (shape.slot == 0
                && ground
                && winding.area() >= 1.0
                && !world.is_solid(winding.center() + normal))
            .then(|| WalkFace {
                bounds: winding.bounds(),
                vertices: winding.points,
                normal,
                rule: look.walkmap,
            })
        })
        .collect();
    Walkmap { faces }
}

/// Write out the triangles, charts and chunks.
fn emit(
    world: &mut World,
    shapes: &[Shape],
    fragments: &[Fragment],
    mut groups: Vec<Group>,
    pages: &[Page],
    pivots: &[Vec3],
) {
    world.lightmaps = pages
        .iter()
        .map(|p| LightPage {
            width: p.width,
            height: p.height,
            section: u32::from(p.section),
            texels: Vec::new(),
        })
        .collect();

    // Streamed sections first and the one that is always there last, so that
    // a section's triangles and a model's chunks are both one run of theirs.
    let glass: Vec<bool> = world
        .materials
        .iter()
        .map(|m| m.flags & surf::TRANS != 0)
        .collect();
    let key = |g: &Group| {
        let first = &fragments[g.fragments[0] as usize];
        let shape = &shapes[first.shape as usize];
        let material = shape.looks[shape.pieces[first.piece as usize].look].material;
        let middle = g
            .fragments
            .iter()
            .flat_map(|f| &fragments[*f as usize].points)
            .fold(Aabb::EMPTY, |mut b, p| {
                b.add_point(*p);
                b
            })
            .center();
        let page = g.chart.as_ref().map_or(NO_PAGE, |c| c.page);
        let section = u32::from(shape.section);
        let order = if section == 0 { u32::MAX } else { section };
        let bucket = if shape.slot == 0 { bucket(middle) } else { 0 };
        // Glass is drawn farthest first, which takes a pane at a time.
        let pane = match glass[material as usize] {
            true => g.fragments[0] + 1,
            false => 0,
        };
        (order, shape.slot as u32, material, page, bucket, pane)
    };
    groups.sort_by_cached_key(|g| (key(g), g.fragments[0]));

    let mut last = None;
    let mut seen: HashMap<Vec<u32>, u32> = HashMap::new();
    let mut cells: Vec<u16> = Vec::new();
    let close = |world: &mut World, cells: &mut Vec<u16>| {
        if let Some(chunk) = world.chunks.last_mut() {
            cells.sort_unstable();
            cells.dedup();
            chunk.first_cell = world.chunk_cells.len() as u32;
            chunk.cell_count = cells.len() as u32;
            chunk.index_count = world.indices.len() as u32 - chunk.first_index;
            world.chunk_cells.append(cells);
        }
    };
    for group in &groups {
        let this = key(group);
        let (_, slot, material, page, ..) = this;
        let section =
            u32::from(shapes[fragments[group.fragments[0] as usize].shape as usize].section);
        if last != Some(this) {
            close(world, &mut cells);
            if world.chunks.last().is_none_or(|c| c.section != section) {
                let s = &mut world.sections[section as usize];
                s.first_vertex = world.vertices.len() as u32;
                s.first_index = world.indices.len() as u32;
                seen.clear();
            }
            world.chunks.push(Chunk {
                mins: [f32::INFINITY; 3],
                maxs: [f32::NEG_INFINITY; 3],
                material,
                page,
                section,
                model: slot,
                first_index: world.indices.len() as u32,
                ..Default::default()
            });
            last = Some(this);
        }
        let first_index = world.indices.len() as u32;
        let base = world.sections[section as usize].first_vertex;
        let size = world.materials[material as usize].size;
        for (k, &f) in group.fragments.iter().enumerate() {
            let f = &fragments[f as usize];
            let shape = &shapes[f.shape as usize];
            let piece = &shape.pieces[f.piece as usize];
            let look = &shape.looks[piece.look];
            cells.extend(&f.cells);
            let numbers: Vec<u32> = (0..f.points.len())
                .map(|i| {
                    let lightmap_uv = group.chart.as_ref().map_or([0.0; 2], |c| {
                        let p = &pages[c.page as usize];
                        let at = c.corners[k][i];
                        [
                            (c.x as f32 + at.x + 0.5) / p.width as f32,
                            (c.y as f32 + at.y + 0.5) / p.height as f32,
                        ]
                    });
                    let (p, normal) = (f.points[i], f.normals[i]);
                    let vertex = Vertex {
                        position: (p - pivots[slot as usize]).to_array(),
                        normal: normal.to_array(),
                        uv: [
                            look.uaxis.project(p) / size.0.max(1) as f32,
                            look.vaxis.project(p) / size.1.max(1) as f32,
                        ],
                        lightmap_uv,
                        tangent: tangent(look.uaxis.axis, look.vaxis.axis, normal),
                        probe: NO_PROBE,
                    };
                    let bits: Vec<u32> = bytemuck::cast_slice(&[vertex]).to_vec();
                    *seen.entry(bits).or_insert_with(|| {
                        world.vertices.push(vertex);
                        world.vertices.len() as u32 - 1 - base
                    })
                })
                .collect();
            for t in faces::triangles(&f.points, piece.plane.normal) {
                world.indices.extend(t.map(|i| numbers[i as usize]));
            }
            if let Some(chunk) = world.chunks.last_mut() {
                for p in &f.points {
                    let p = *p - pivots[slot as usize];
                    for a in 0..3 {
                        chunk.mins[a] = chunk.mins[a].min(p[a]);
                        chunk.maxs[a] = chunk.maxs[a].max(p[a]);
                    }
                }
            }
        }
        let s = &mut world.sections[section as usize];
        s.vertex_count = world.vertices.len() as u32 - s.first_vertex;
        s.index_count = world.indices.len() as u32 - s.first_index;
        if let Some(c) = &group.chart {
            world.charts.push(Chart {
                page: c.page,
                x: c.x,
                y: c.y,
                width: c.width,
                height: c.height,
                first_index,
                index_count: world.indices.len() as u32 - first_index,
                section,
                model: slot,
                material,
            });
        }
    }
    close(world, &mut cells);

    for (i, chunk) in world.chunks.iter().enumerate() {
        let model = &mut world.models[chunk.model as usize];
        if model.chunk_count == 0 {
            model.first_chunk = i as u32;
        }
        model.chunk_count += 1;
    }
    let all = world.models[0].bounds();
    world.sections[0].bounds = all;
    world.sections[0].name = kerosene_world::WORLD_SECTION.into();
}

/// Where a surface is, coarsely, numbered so that near is near.
fn bucket(p: Vec3) -> u64 {
    let at = (p / BUCKET).floor().as_ivec3() + (1 << 20);
    let spread = |v: i32| (0..21).fold(0u64, |out, bit| out | ((v as u64 >> bit & 1) << (bit * 3)));
    spread(at.x) | spread(at.y) << 1 | spread(at.z) << 2
}

/// The basis a normal map's directions are given in.
///
/// From the way the texture is laid on, and not from the triangles: that is
/// the definition of it, and anything else agrees only by luck. `w` says
/// whether the texture is mirrored, without which writing on a mirrored wall
/// is lit inside out.
fn tangent(u: Vec3, v: Vec3, normal: Vec3) -> [f32; 4] {
    let along = (u - normal * normal.dot(u))
        .try_normalize()
        // Laid on edge-on: any direction will do, there is nothing to see.
        .unwrap_or_else(|| normal.any_orthonormal_vector());
    let mirrored = normal.cross(along).dot(v) < 0.0;
    along.extend(if mirrored { -1.0 } else { 1.0 }).to_array()
}

/// The entities, as the engine reads them. One with geometry is given its
/// model and where that model is.
fn entity_text(map: &Map, owners: &[usize], pivots: &[Vec3], classes: &Schema) -> String {
    let mut root = KeyValues::new("");
    let mut world = KeyValues::new("entity");
    for (k, v) in &map.world.properties {
        world.push(k.clone(), v.clone());
    }
    if !world.contains_key("classname") {
        world.push("classname", "worldspawn");
    }
    world.set("model", "*0");
    root.push_block(world);

    for (i, entity) in map.entities.iter().enumerate() {
        if has_geometry(entity) && is_world(entity) {
            continue;
        }
        let mut kv = KeyValues::new("entity");
        for (k, v) in &entity.properties {
            kv.push(k.clone(), v.clone());
        }
        if let Some(slot) = owners.iter().position(|&e| e == i) {
            use kerosene_kv::format_float as f;
            let p = pivots[slot + 1];
            kv.set("model", format!("*{}", slot + 1));
            kv.set("origin", format!("{} {} {}", f(p.x), f(p.y), f(p.z)));
        }
        // For when this scene is itself put in another while the game runs.
        let names = prefabs::name_keys(classes, entity);
        if !names.is_empty() {
            kv.set("namekeys", names.join(" "));
        }
        if !entity.connections.is_empty() {
            let mut connections = KeyValues::new("connections");
            for c in &entity.connections {
                connections.push(c.output.clone(), c.to_value());
            }
            kv.push_block(connections);
        }
        root.push_block(kv);
    }
    root.to_document()
}

#[cfg(test)]
mod tests;
