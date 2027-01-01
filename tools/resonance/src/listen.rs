// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! Listening to a compiled scene.
//!
//! A scene's open space is already divided into clusters, each knowing how
//! much space it holds and how wide it opens onto the next. So: stand in each
//! one, throw rays ([`probe`]), and gather those that sound alike into rooms
//! ([`rooms`](crate::rooms)).

use crate::materials::Absorption;
use crate::overrides::Override;
use crate::probe::{self, LeafAcoustics, MASK, Met, Options, Skipped};
use crate::rng::Pcg32;
use crate::rooms::Adjacency;
use crate::{Progress, Report};
use kerosene_math::{Aabb, Vec3};
use kerosene_world::{Acoustics, World, contents, surf};
use rayon::prelude::*;

/// Work out what each part of a scene sounds like.
pub fn compute(world: &World, absorption: &Absorption, options: &Options) -> (Acoustics, Report) {
    let clusters = &world.cells.clusters;
    let mut open: Vec<Vec<Vec3>> = vec![Vec::new(); clusters.len()];
    for (middle, cluster) in world.cells.open() {
        open[usize::from(cluster)].push(middle);
    }

    let progress = Progress::new("probing", clusters.len());
    let mut heard: Vec<Result<LeafAcoustics, Skipped>> = (0..clusters.len())
        .into_par_iter()
        .map(|i| {
            let result = hear(world, i, &open[i], absorption, options);
            progress.tick();
            result
        })
        .collect();

    let bounds: Vec<Aabb> = clusters
        .iter()
        .map(|c| Aabb::new(c.mins.into(), c.maxs.into()))
        .collect();
    let volumes: Vec<f32> = clusters.iter().map(|c| c.volume).collect();
    crate::gather(
        &mut heard,
        &bounds,
        &volumes,
        &Adjacency::from_links(&world.cells.links),
        &Override::all(world.entities_kv()),
        |p| world.cluster_at(p).map(usize::from),
    )
}

/// What it sounds like in one cluster, whose open voxels these are.
fn hear(
    world: &World,
    index: usize,
    open: &[Vec3],
    absorption: &Absorption,
    options: &Options,
) -> Result<LeafAcoustics, Skipped> {
    let cluster = &world.cells.clusters[index];
    let size = Vec3::from(cluster.maxs) - Vec3::from(cluster.mins);
    if open.is_empty() || size.length() < probe::TINY {
        return Err(Skipped::Tiny);
    }
    let mut rng = Pcg32::new(index as u64, 0x5eed);
    // The middle, and then a voxel out of each stretch of the list, which
    // runs through the cluster a row at a time.
    let more = (size.length() / 512.0) as usize;
    let stretch = open.len() as f32 / more.max(1) as f32;
    let mut points = vec![Vec3::from(cluster.centre)];
    points.extend((0..more.min(7)).map(|i| {
        let at = (i as f32 + rng.next_f32()) * stretch;
        open[(at as usize).min(open.len() - 1)]
    }));

    let meet = |from: Vec3, to: Vec3| {
        let trace = world.trace_ray(from, to, MASK);
        if trace.start_solid {
            Met::Inside
        } else if !trace.hit() || trace.surface_flags & surf::SKY != 0 {
            Met::Sky(trace.endpos)
        } else {
            trace.plane.map_or(Met::Inside, |plane| Met::Wall {
                at: trace.endpos,
                normal: plane.normal,
                absorption: absorption.of(trace.material.map(|m| m as usize)),
            })
        }
    };
    let water = cluster.contents & contents::WATER != 0;
    probe::listen(&points, water, options, &mut rng, &meet)
}
