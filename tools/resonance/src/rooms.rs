// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0
//! From clusters to rooms.
//!
//! Cleave divides a hall into a few clusters, and the ear hears one hall.
//! Storing a record for each would be copies of the same numbers with a
//! little noise in each, and walking across a boundary no player could see
//! would nudge the reverb. So clusters that touch and sound alike are
//! gathered into rooms: union-find over what opens onto what, widest opening
//! first, merging only while the merged average still sounds like both
//! halves. A doorway between a hall and a cupboard stays a boundary because
//! the two sides disagree. Where there is nothing between two clusters at all
//! they are one place that was cut up, and it takes much more to part them.
//!
//! Clusters too small to probe take the figures of the neighbour they open
//! onto the widest, which is almost always the room they are a corner of.

use crate::probe::{Heard, OUTDOOR_OPENNESS, Skipped};
use kerosene_math::{Aabb, Vec3};
use kerosene_world::acoustics::{AcousticRoom, Acoustics, MAX_ROOMS, NO_ROOM, room_flags};
use kerosene_world::cells::Link;

/// An opening between two clusters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub a: usize,
    pub b: usize,
    /// How big it is, in square units.
    pub area: f32,
    /// How much of where the two meet it is: 1 with nothing between them.
    pub open: f32,
}

/// Which clusters touch which, and how much.
#[derive(Clone, Debug, Default)]
pub struct Adjacency {
    pub edges: Vec<Edge>,
}

impl Adjacency {
    /// From what Cleave found opens onto what.
    pub fn from_links(links: &[Link], bounds: &[Aabb]) -> Adjacency {
        let edge = |l: &Link| {
            let (a, b) = (l.a as usize, l.b as usize);
            // Two boxes side by side meet in a rectangle, as thin as nothing
            // one way.
            let (min, max) = (
                bounds[a].min.max(bounds[b].min),
                bounds[a].max.min(bounds[b].max),
            );
            let meet = (max - min).max(Vec3::ZERO);
            let meet = (meet.x * meet.y).max(meet.y * meet.z).max(meet.z * meet.x);
            Edge {
                a,
                b,
                area: l.area.max(1.0),
                open: (l.area / meet.max(1.0)).min(1.0),
            }
        };
        Adjacency {
            edges: links.iter().map(edge).collect(),
        }
    }

    /// The neighbours of every cluster, with the weight of each join.
    fn neighbours(&self, count: usize) -> Vec<Vec<(usize, f32)>> {
        let mut out = vec![Vec::new(); count];
        for e in &self.edges {
            out[e.a].push((e.b, e.area));
            out[e.b].push((e.a, e.area));
        }
        out
    }
}

/// Give every unprobed cluster the figures of the neighbour it
/// shares the widest join with, repeating until nothing changes so a chain
/// of slivers fills in from the far end.
pub fn inherit(heard: &mut [Result<Heard, Skipped>], adjacency: &Adjacency) -> usize {
    let neighbours = adjacency.neighbours(heard.len());
    let mut inherited = 0;
    loop {
        let mut changed = false;
        for i in 0..heard.len() {
            if heard[i].is_ok() {
                continue;
            }
            let best = neighbours[i]
                .iter()
                .filter_map(|&(n, w)| heard[n].ok().map(|a| (w, a)))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, mut acoustics)) = best {
                acoustics.inherited = true;
                heard[i] = Ok(acoustics);
                inherited += 1;
                changed = true;
            }
        }
        if !changed {
            return inherited;
        }
    }
}

/// How different two clusters may be and still be one room.
#[derive(Clone, Copy, Debug)]
pub struct Tolerance {
    /// Ratio of decay times, per band.
    pub rt60_ratio: f32,
    /// Ratio of mean free paths.
    pub path_ratio: f32,
    /// Difference in openness.
    pub openness: f32,
    /// Difference in pre-delay, seconds.
    pub predelay: f32,
}

impl Tolerance {
    pub const DEFAULT: Tolerance = Tolerance {
        rt60_ratio: 1.25,
        path_ratio: 1.5,
        openness: 0.15,
        predelay: 0.008,
    };

    /// The same, `k` times looser.
    pub fn scaled(&self, k: f32) -> Tolerance {
        Tolerance {
            rt60_ratio: self.rt60_ratio.powf(k),
            path_ratio: self.path_ratio.powf(k),
            openness: self.openness * k,
            predelay: self.predelay * k,
        }
    }
}

/// The volume-weighted sum of a set's figures, so the mean of a merge is a
/// sum and a division rather than a walk over its clusters.
#[derive(Clone, Copy, Debug, Default)]
struct Sums {
    volume: f64,
    ln_rt60: [f64; 4],
    absorption: [f64; 4],
    ln_path: f64,
    predelay: f64,
    openness: f64,
    diffusion: f64,
    wet: f64,
    water: bool,
    all_inherited: bool,
    clusters: u32,
}

impl Sums {
    fn of(a: &Heard, volume: f32) -> Sums {
        let v = volume.max(1.0) as f64;
        let mut s = Sums {
            volume: v,
            ln_path: (a.mean_free_path.max(1.0) as f64).ln() * v,
            predelay: a.predelay as f64 * v,
            openness: a.openness as f64 * v,
            diffusion: a.diffusion as f64 * v,
            wet: a.wet as f64 * v,
            water: a.water,
            all_inherited: a.inherited,
            clusters: 1,
            ..Default::default()
        };
        for b in 0..4 {
            s.ln_rt60[b] = (a.rt60[b] as f64).ln() * v;
            s.absorption[b] = a.absorption[b] as f64 * v;
        }
        s
    }

    fn plus(&self, other: &Sums) -> Sums {
        let mut s = *self;
        s.volume += other.volume;
        for b in 0..4 {
            s.ln_rt60[b] += other.ln_rt60[b];
            s.absorption[b] += other.absorption[b];
        }
        s.ln_path += other.ln_path;
        s.predelay += other.predelay;
        s.openness += other.openness;
        s.diffusion += other.diffusion;
        s.wet += other.wet;
        s.water |= other.water;
        s.all_inherited &= other.all_inherited;
        s.clusters += other.clusters;
        s
    }

    fn mean(&self) -> Mean {
        let v = self.volume.max(1.0);
        let mut m = Mean {
            ln_rt60: [0.0; 4],
            ln_path: (self.ln_path / v) as f32,
            openness: (self.openness / v) as f32,
            predelay: (self.predelay / v) as f32,
        };
        for b in 0..4 {
            m.ln_rt60[b] = (self.ln_rt60[b] / v) as f32;
        }
        m
    }

    fn compatible(&self, other: &Sums, tolerance: &Tolerance) -> bool {
        if self.water != other.water {
            return false;
        }
        let a = self.mean();
        let b = other.mean();
        a.ln_rt60
            .iter()
            .zip(b.ln_rt60)
            .all(|(x, y)| (x - y).abs() < tolerance.rt60_ratio.ln())
            && (a.ln_path - b.ln_path).abs() < tolerance.path_ratio.ln()
            && (a.openness - b.openness).abs() < tolerance.openness
            && (a.predelay - b.predelay).abs() < tolerance.predelay
    }

    fn room(&self, bounds: &Aabb) -> AcousticRoom {
        let v = self.volume.max(1.0);
        let mut rt60 = [0.0f32; 4];
        let mut absorption = [0.0f32; 4];
        for b in 0..4 {
            rt60[b] = (self.ln_rt60[b] / v).exp() as f32;
            absorption[b] = (self.absorption[b] / v) as f32;
        }
        let openness = (self.openness / v) as f32;
        let mut flags = 0;
        if self.water {
            flags |= room_flags::WATER;
        }
        if openness > OUTDOOR_OPENNESS {
            flags |= room_flags::OUTDOOR;
        }
        if self.all_inherited {
            flags |= room_flags::INHERITED;
        }
        AcousticRoom {
            rt60,
            absorption,
            mean_free_path: (self.ln_path / v).exp() as f32,
            predelay: (self.predelay / v) as f32,
            openness,
            wet: (self.wet / v) as f32,
            diffusion: (self.diffusion / v) as f32,
            centre: bounds.center().to_array(),
            radius: bounds.size().length() * 0.5,
            volume: self.volume as f32,
            flags,
            clusters: self.clusters,
        }
    }
}

struct Mean {
    ln_rt60: [f32; 4],
    ln_path: f32,
    openness: f32,
    predelay: f32,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> UnionFind {
        UnionFind {
            parent: (0..n).collect(),
        }
    }
    fn find(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }
    fn union(&mut self, a: usize, b: usize) -> usize {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[rb] = ra;
        }
        ra
    }
}

/// Sets with less volume than this are absorbed into the neighbour they
/// open onto the widest, whatever it sounds like: a 64-unit cube is a
/// niche or a doorway, not a room, and it sounds like the room it opens
/// onto. A doorway in particular measures as a blend of both sides and
/// would otherwise be a third room a pace wide.
const SMALL_ROOM: f64 = 64.0 * 64.0 * 64.0;

/// How open the join between two clusters is for them to be one place that
/// was cut up, and how many times looser they are then judged. A cave mouth
/// can still be told from the back of the cave.
const ONE_PLACE: f32 = 0.7;
const ONE_PLACE_TOLERANCE: f32 = 3.0;

/// Gather the clusters into rooms.
///
/// `heard` is one entry per cluster, and those that are `Err` end up in
/// [`NO_ROOM`]. `volumes` is how much space each really holds, which can be
/// less than its box does.
pub fn cluster(
    heard: &[Result<Heard, Skipped>],
    bounds: &[Aabb],
    volumes: &[f32],
    adjacency: &Adjacency,
    tolerance: Tolerance,
) -> Acoustics {
    let mut tolerance = tolerance;
    loop {
        let acoustics = cluster_once(heard, bounds, volumes, adjacency, &tolerance);
        if acoustics.rooms.len() <= MAX_ROOMS {
            return acoustics;
        }
        log::warn!(
            "resonance: {} rooms is more than the format holds; merging more loosely",
            acoustics.rooms.len()
        );
        tolerance = tolerance.scaled(1.5);
    }
}

fn cluster_once(
    heard: &[Result<Heard, Skipped>],
    bounds: &[Aabb],
    volumes: &[f32],
    adjacency: &Adjacency,
    tolerance: &Tolerance,
) -> Acoustics {
    let n = heard.len();
    let mut sums: Vec<Option<Sums>> = heard
        .iter()
        .enumerate()
        .map(|(i, l)| l.ok().map(|a| Sums::of(&a, volumes[i])))
        .collect();
    let mut sets = UnionFind::new(n);

    let mut edges: Vec<Edge> = adjacency
        .edges
        .iter()
        .copied()
        .filter(|e| sums[e.a].is_some() && sums[e.b].is_some())
        .collect();
    edges.sort_by(|x, y| {
        let widest = y.area.total_cmp(&x.area);
        widest.then((x.a, x.b).cmp(&(y.a, y.b)))
    });

    // Join two sets if they are alike within `tolerance`, or regardless
    // when no tolerance is given -- except that water and air never mix.
    let try_merge = |sets: &mut UnionFind,
                     sums: &mut Vec<Option<Sums>>,
                     a: usize,
                     b: usize,
                     tolerance: Option<&Tolerance>|
     -> bool {
        let (ra, rb) = (sets.find(a), sets.find(b));
        if ra == rb {
            return false;
        }
        let (Some(sa), Some(sb)) = (sums[ra], sums[rb]) else {
            return false;
        };
        if sa.water != sb.water {
            return false;
        }
        let merged = sa.plus(&sb);
        if let Some(tolerance) = tolerance
            && (!sa.compatible(&sb, tolerance)
                || !merged.compatible(&sa, tolerance)
                || !merged.compatible(&sb, tolerance))
        {
            return false;
        }
        let root = sets.union(ra, rb);
        sums[root] = Some(merged);
        sums[if root == ra { rb } else { ra }] = None;
        true
    };

    let loose = tolerance.scaled(ONE_PLACE_TOLERANCE);
    for e in &edges {
        let tolerance = if e.open > ONE_PLACE {
            &loose
        } else {
            tolerance
        };
        try_merge(&mut sets, &mut sums, e.a, e.b, Some(tolerance));
    }

    // Niches: a set too small to be a room joins the neighbouring set it
    // opens onto the widest.
    loop {
        let mut merged_any = false;
        let mut small: Vec<usize> = (0..n)
            .filter(|&i| sets.find(i) == i && sums[i].is_some_and(|s| s.volume < SMALL_ROOM))
            .collect();
        small.sort_unstable();
        for root in small {
            if sets.find(root) != root {
                continue;
            }
            let mut best: Option<(f32, usize)> = None;
            let mut weight_to: std::collections::HashMap<usize, f32> =
                std::collections::HashMap::new();
            for e in &edges {
                let (ra, rb) = (sets.find(e.a), sets.find(e.b));
                let other = if ra == root && rb != root {
                    rb
                } else if rb == root && ra != root {
                    ra
                } else {
                    continue;
                };
                *weight_to.entry(other).or_insert(0.0) += e.area;
            }
            for (other, w) in weight_to {
                if best.is_none_or(|(bw, bo)| w > bw || (w == bw && other < bo)) {
                    best = Some((w, other));
                }
            }
            if let Some((_, other)) = best
                && try_merge(&mut sets, &mut sums, root, other, None)
            {
                merged_any = true;
            }
        }
        if !merged_any {
            break;
        }
    }

    // Number the rooms, largest first, and point every cluster at its own.
    let mut roots: Vec<usize> = (0..n)
        .filter(|&i| sets.find(i) == i && sums[i].is_some())
        .collect();
    roots.sort_by(|&a, &b| {
        sums[b]
            .unwrap()
            .volume
            .total_cmp(&sums[a].unwrap().volume)
            .then(a.cmp(&b))
    });
    let mut room_of_root = vec![NO_ROOM; n];
    for (index, &root) in roots.iter().enumerate() {
        room_of_root[root] = index as u16;
    }
    let mut cluster_room = vec![NO_ROOM; n];
    let mut room_bounds: Vec<Aabb> = vec![Aabb::EMPTY; roots.len()];
    for i in 0..n {
        if heard[i].is_err() {
            continue;
        }
        let room = room_of_root[sets.find(i)];
        cluster_room[i] = room;
        if room != NO_ROOM {
            let rb = &mut room_bounds[room as usize];
            *rb = rb.union(&bounds[i]);
        }
    }
    let rooms = roots
        .iter()
        .enumerate()
        .map(|(index, &root)| sums[root].unwrap().room(&room_bounds[index]))
        .collect();

    Acoustics {
        rooms,
        cluster_room,
        paths: Vec::new(),
    }
}
