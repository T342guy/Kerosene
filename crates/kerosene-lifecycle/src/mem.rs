// SPDX-License-Identifier: GPL-3.0-or-later WITH AdditionRef-Kerosene-Exception-1.0

//! Memory tracking: a global allocator that counts.
//!
//! Install it once, in the binary (a library cannot choose the allocator):
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOC: kerosene::lifecycle::TrackingAllocator = kerosene::lifecycle::TrackingAllocator::new();
//! ```
//!
//! [`snapshot`] then reports live and peak bytes and the allocation count,
//! overall and per *tag*. A tag is a name -- a module's, for the threads the
//! manager starts -- and every allocation is counted under the tag of the
//! thread that made it. A free is counted under the tag of the thread that
//! frees, so a buffer handed from one thread to another moves with it; a
//! tag's live figure can therefore dip below zero, and is shown signed.
//!
//! A developer can set a budget -- [`set_limit`] for the whole process,
//! [`set_tag_limit`] for one module -- and the engine calls [`check`] every
//! frame and logs a warning when a figure first passes its budget. The
//! allocator itself only raises a flag when that happens: it cannot log,
//! because logging allocates.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicUsize, Ordering};

/// How many distinct tags there can be, `misc` included.
const MAX_TAGS: usize = 32;

/// A limit that is not set.
const NO_LIMIT: usize = usize::MAX;

/// The bit in `WARNED` for the overall figure; tags use their own index.
const TOTAL_BIT: u32 = 63;

/// A name allocations are counted under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag(u8);

impl Tag {
    /// Allocations nothing else claims.
    pub const MISC: Tag = Tag(0);
}

static INSTALLED: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);
static TAG_LIVE: [AtomicIsize; MAX_TAGS] = [const { AtomicIsize::new(0) }; MAX_TAGS];
static TAG_ALLOCS: [AtomicUsize; MAX_TAGS] = [const { AtomicUsize::new(0) }; MAX_TAGS];
static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static TOTAL_LIMIT: AtomicUsize = AtomicUsize::new(NO_LIMIT);
static TAG_LIMIT: [AtomicUsize; MAX_TAGS] = [const { AtomicUsize::new(NO_LIMIT) }; MAX_TAGS];
// Set by the allocator when a figure passes its limit. The allocator cannot
// log -- logging allocates -- so it only raises this, and `check` reports.
static OVER: AtomicBool = AtomicBool::new(false);
// Which figures have been warned about and not yet fallen back; one bit each.
static WARNED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    // A `Cell<u8>` with a constant start: no allocation and no destructor, so
    // the allocator can read it without recursing.
    static CURRENT: Cell<u8> = const { Cell::new(0) };
}

/// The tag for `name`, made on first use. Past the limit, new names share
/// `misc`.
pub fn tag(name: &'static str) -> Tag {
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = names.iter().position(|n| *n == name) {
        return Tag(i as u8 + 1);
    }
    if names.len() + 1 >= MAX_TAGS {
        return Tag::MISC;
    }
    names.push(name);
    Tag(names.len() as u8)
}

/// Count this thread's allocations under `tag` from now on.
pub fn set_thread_tag(tag: Tag) {
    let _ = CURRENT.try_with(|c| c.set(tag.0));
}

/// Counts this thread's allocations under a tag until dropped, then
/// restores the tag it had.
#[must_use = "the tag is only held while the scope is alive"]
pub struct Scope {
    previous: u8,
}

/// Count this thread's allocations under `tag` for as long as the returned
/// guard lives. For main-thread phases that have no thread of their own.
pub fn scope(tag: Tag) -> Scope {
    let previous = CURRENT.try_with(|c| c.replace(tag.0)).unwrap_or(0);
    Scope { previous }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let _ = CURRENT.try_with(|c| c.set(self.previous));
    }
}

fn current() -> usize {
    CURRENT.try_with(Cell::get).unwrap_or(0) as usize
}

fn record_alloc(size: usize) {
    INSTALLED.store(true, Ordering::Relaxed);
    let live = LIVE.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(live, Ordering::Relaxed);
    ALLOCS.fetch_add(1, Ordering::Relaxed);
    let tag = current();
    let tag_live = TAG_LIVE[tag].fetch_add(size as isize, Ordering::Relaxed) + size as isize;
    TAG_ALLOCS[tag].fetch_add(1, Ordering::Relaxed);
    let tag_over = tag_live > 0 && tag_live as usize > TAG_LIMIT[tag].load(Ordering::Relaxed);
    if (live > TOTAL_LIMIT.load(Ordering::Relaxed) || tag_over) && !OVER.load(Ordering::Relaxed) {
        OVER.store(true, Ordering::Relaxed);
    }
}

fn record_free(size: usize) {
    LIVE.fetch_sub(size, Ordering::Relaxed);
    FREES.fetch_add(1, Ordering::Relaxed);
    TAG_LIVE[current()].fetch_sub(size as isize, Ordering::Relaxed);
}

/// A global allocator that forwards to another (the system's, by default)
/// and counts what passes through. See the [module docs](self).
pub struct TrackingAllocator<A = System>(A);

impl TrackingAllocator<System> {
    /// Track the system allocator.
    pub const fn new() -> Self {
        Self(System)
    }
}

impl Default for TrackingAllocator<System> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> TrackingAllocator<A> {
    /// Track `inner`, which may be any allocator.
    pub const fn wrapping(inner: A) -> Self {
        Self(inner)
    }
}

// SAFETY: every method forwards to the wrapped allocator with the arguments
// it was given, and only reads or writes counters besides. The counters never
// allocate (atomics and a constant-initialised thread local), so the
// allocator cannot re-enter itself.
unsafe impl<A: GlobalAlloc> GlobalAlloc for TrackingAllocator<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract for
        // `layout`, which is passed on unchanged.
        let ptr = unsafe { self.0.alloc(layout) };
        if !ptr.is_null() {
            record_alloc(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as for `alloc`.
        let ptr = unsafe { self.0.alloc_zeroed(layout) };
        if !ptr.is_null() {
            record_alloc(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and `layout` are the pair the caller got from this
        // allocator, which handed them out by forwarding to `self.0`.
        unsafe { self.0.dealloc(ptr, layout) };
        record_free(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as for `dealloc`, with `new_size` checked by the caller.
        let new = unsafe { self.0.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            record_free(layout.size());
            record_alloc(new_size);
        }
        new
    }
}

/// One tag's share of the counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagStats {
    /// The tag's name; `misc` for everything untagged.
    pub name: &'static str,
    /// Bytes allocated minus bytes freed under this tag. Signed; see the
    /// [module docs](self).
    pub live: isize,
    /// Allocations made under this tag.
    pub allocs: usize,
}

/// The counts at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemStats {
    /// Whether a [`TrackingAllocator`] is installed and counting. If not,
    /// every figure here is zero.
    pub installed: bool,
    /// Bytes allocated and not yet freed.
    pub live: usize,
    /// The most `live` has been since the start, or since [`reset_peak`].
    pub peak: usize,
    /// Allocations made.
    pub allocs: usize,
    /// Allocations freed.
    pub frees: usize,
    /// Per tag, those that have seen any allocation, `misc` first.
    pub tags: Vec<TagStats>,
}

/// Read the counters.
pub fn snapshot() -> MemStats {
    let names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let mut tags = Vec::new();
    for i in 0..MAX_TAGS {
        let allocs = TAG_ALLOCS[i].load(Ordering::Relaxed);
        if allocs == 0 && i != 0 {
            continue;
        }
        let name = if i == 0 {
            "misc"
        } else {
            names.get(i - 1).copied().unwrap_or("?")
        };
        tags.push(TagStats {
            name,
            live: TAG_LIVE[i].load(Ordering::Relaxed),
            allocs,
        });
    }
    MemStats {
        installed: INSTALLED.load(Ordering::Relaxed),
        live: LIVE.load(Ordering::Relaxed),
        peak: PEAK.load(Ordering::Relaxed),
        allocs: ALLOCS.load(Ordering::Relaxed),
        frees: FREES.load(Ordering::Relaxed),
        tags,
    }
}

/// Start the peak over from what is live now.
pub fn reset_peak() {
    PEAK.store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// Warn when the overall live figure passes `bytes`; `None` turns it off.
/// See [`check`].
pub fn set_limit(bytes: Option<usize>) {
    TOTAL_LIMIT.store(bytes.unwrap_or(NO_LIMIT), Ordering::Relaxed);
    OVER.store(true, Ordering::Relaxed); // so `check` looks again
}

/// The overall limit, if one is set.
pub fn limit() -> Option<usize> {
    Some(TOTAL_LIMIT.load(Ordering::Relaxed)).filter(|&l| l != NO_LIMIT)
}

/// Warn when `tag`'s live figure passes `bytes`; `None` turns it off. The
/// tag is a module's, so a game can hold one module to a budget of its own.
pub fn set_tag_limit(tag: Tag, bytes: Option<usize>) {
    TAG_LIMIT[tag.0 as usize].store(bytes.unwrap_or(NO_LIMIT), Ordering::Relaxed);
    OVER.store(true, Ordering::Relaxed);
}

/// The tag already made for `name`, without making one.
pub fn find_tag(name: &str) -> Option<Tag> {
    if name == "misc" {
        return Some(Tag::MISC);
    }
    let names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    names
        .iter()
        .position(|n| *n == name)
        .map(|i| Tag(i as u8 + 1))
}

/// A figure that has passed its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Warning {
    /// `total`, or the tag that went over.
    pub scope: &'static str,
    /// Bytes live under it now.
    pub live: usize,
    /// The limit it passed.
    pub limit: usize,
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "memory: {} is using {}, over its limit of {}",
            self.scope,
            format_bytes(self.live as i128),
            format_bytes(self.limit as i128)
        )
    }
}

/// The figures that have passed a limit since the last call.
///
/// Each is reported once, when it crosses, and is armed again once it has
/// fallen to nine tenths of its limit, so a figure hovering at the line does
/// not repeat itself every frame. Cheap when nothing is over or limited:
/// the engine calls it every frame, and logs what it returns.
pub fn check() -> Vec<Warning> {
    let mut out = Vec::new();
    if !OVER.swap(false, Ordering::Relaxed) && WARNED.load(Ordering::Relaxed) == 0 {
        return out;
    }
    let mut warned = WARNED.load(Ordering::Relaxed);
    let live = LIVE.load(Ordering::Relaxed);
    let limit = TOTAL_LIMIT.load(Ordering::Relaxed);
    step(&mut warned, &mut out, TOTAL_BIT, "total", live, limit);
    for i in 0..MAX_TAGS {
        let limit = TAG_LIMIT[i].load(Ordering::Relaxed);
        if limit == NO_LIMIT && warned & (1 << i) == 0 {
            continue;
        }
        let live = TAG_LIVE[i].load(Ordering::Relaxed).max(0) as usize;
        let scope = if i == 0 {
            "misc"
        } else {
            let names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
            names.get(i - 1).copied().unwrap_or("?")
        };
        step(&mut warned, &mut out, i as u32, scope, live, limit);
    }
    WARNED.store(warned, Ordering::Relaxed);
    out
}

/// One figure against its limit: warn on the way over, re-arm on the way
/// back under nine tenths.
fn step(
    warned: &mut u64,
    out: &mut Vec<Warning>,
    bit: u32,
    scope: &'static str,
    live: usize,
    limit: usize,
) {
    let mask = 1u64 << bit;
    if live > limit {
        if *warned & mask == 0 {
            *warned |= mask;
            out.push(Warning { scope, live, limit });
        }
    } else if limit == NO_LIMIT || live <= limit - limit / 10 {
        *warned &= !mask;
    }
}

/// `bytes` as a person reads it: `1.5 MiB`.
pub fn format_bytes(bytes: i128) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let sign = if bytes < 0 { "-" } else { "" };
    let mut value = bytes.unsigned_abs() as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{sign}{} B", value as u64)
    } else {
        format!("{sign}{value:.1} {}", UNITS[unit])
    }
}

impl MemStats {
    /// The lines the `mem` console command prints.
    pub fn report(&self) -> Vec<String> {
        if !self.installed {
            return vec![
                "memory tracking is not installed: add a `#[global_allocator]` of \
                 `kerosene::lifecycle::TrackingAllocator` to the binary"
                    .to_string(),
            ];
        }
        let mut lines = vec![format!(
            "live {}  peak {}  allocations {}  freed {}",
            format_bytes(self.live as i128),
            format_bytes(self.peak as i128),
            self.allocs,
            self.frees
        )];
        if let Some(limit) = limit() {
            lines.push(format!("  warning limit {}", format_bytes(limit as i128)));
        }
        for tag in &self.tags {
            let budget = find_tag(tag.name)
                .map(|t| TAG_LIMIT[t.0 as usize].load(Ordering::Relaxed))
                .filter(|&l| l != NO_LIMIT)
                .map(|l| format!("  (limit {})", format_bytes(l as i128)))
                .unwrap_or_default();
            lines.push(format!(
                "  {:<12} {:>10}  {} allocations{budget}",
                tag.name,
                format_bytes(tag.live as i128),
                tag.allocs
            ));
        }
        lines
    }
}
