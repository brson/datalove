//! A census of the runtime's allocations, by the line of the runtime that
//! asked for each, for deciding which allocations are worth optimizing.
//!
//! Built only with the `alloc-census` feature, and kept only when
//! `DATALOVE_ALLOC_CENSUS` is set, in which case the report goes to stderr when
//! the runtime shuts down. `AllocLocal::alloc` and `RtLocal::try_alloc` take
//! their caller's location under the feature, so a site is the runtime function
//! that allocated: a list growing, a map's leaf splitting, a string cloning.
//! Compiled code's own allocations come through `dtlv_rti_mem_alloc_local`.
//!
//! Lifetimes are counted in allocations: how many others were made between a
//! block's allocation and its free. A block freed within a few allocations of
//! its making is scratch, the kind a scope could have reused.

// Keyed by address and by location; nothing is walked in the order of a key.
#![allow(clippy::disallowed_types)]

use std::collections::HashMap;
use std::panic::Location;

/// Upper bounds of the lifetime buckets, in allocations; the last bucket is
/// everything longer.
const LIFETIMES: [u64; 3] = [16, 1024, 65536];

/// Upper bounds of the size buckets, in bytes; the last is everything larger.
const SIZES: [u64; 5] = [64, 512, 4096, 32768, 128 * 1024];

#[derive(Default)]
struct Site {
    count: u64,
    requested: u64,
    blocks: u64,
    /// Blocks freed, by how many allocations each lived.
    freed: [u64; LIFETIMES.len() + 1],
    /// Allocations by how many bytes were requested.
    sizes: [u64; SIZES.len() + 1],
}

/// What a live block is, for its free to find.
struct Live {
    site: &'static Location<'static>,
    born: u64,
    block: u64,
}

pub struct Census {
    clock: u64,
    sites: HashMap<&'static Location<'static>, Site>,
    live: HashMap<*mut u8, Live>,
    live_bytes: u64,
    peak_live_bytes: u64,
}

impl Census {
    /// A census if `DATALOVE_ALLOC_CENSUS` asks for one.
    pub fn from_env() -> Option<Census> {
        std::env::var_os("DATALOVE_ALLOC_CENSUS").map(|_| Census {
            clock: 0,
            sites: HashMap::new(),
            live: HashMap::new(),
            live_bytes: 0,
            peak_live_bytes: 0,
        })
    }

    pub fn alloc(&mut self, site: &'static Location<'static>, ptr: *mut u8, size: u32, align: u32, count: u64) {
        if ptr.is_null() {
            return;
        }
        let requested = size as u64 * count;
        let block = datalove_rtdt::layout::alloc_block_size(
            u32::try_from(requested).unwrap_or(u32::MAX), align);
        self.clock += 1;
        let stats = self.sites.entry(site).or_default();
        stats.count += 1;
        stats.requested += requested;
        stats.blocks += block;
        stats.sizes[SIZES.iter().position(|&b| requested <= b).unwrap_or(SIZES.len())] += 1;
        self.live.insert(ptr, Live { site, born: self.clock, block });
        self.live_bytes += block;
        self.peak_live_bytes = self.peak_live_bytes.max(self.live_bytes);
    }

    pub fn free(&mut self, ptr: *mut u8) {
        let Some(live) = self.live.remove(&ptr) else {
            return;
        };
        let age = self.clock - live.born;
        let stats = self.sites.get_mut(live.site).expect("a live block's site is counted");
        stats.freed[LIFETIMES.iter().position(|&b| age <= b).unwrap_or(LIFETIMES.len())] += 1;
        self.live_bytes -= live.block;
    }

    /// Everything was freed at once, by a reset or at shutdown.
    pub fn discard(&mut self) {
        self.live.clear();
        self.live_bytes = 0;
    }

    pub fn report(&self) {
        let total: u64 = self.sites.values().map(|s| s.count).sum();
        if total == 0 {
            return;
        }
        let requested: u64 = self.sites.values().map(|s| s.requested).sum();
        let blocks: u64 = self.sites.values().map(|s| s.blocks).sum();
        let mut out = String::new();
        use std::fmt::Write;
        writeln!(out, "\nallocation census: {total} allocations, {} requested, {} in blocks ({:.1}% rounding), peak live {}",
            mib(requested), mib(blocks), pct(blocks - requested, blocks), mib(self.peak_live_bytes)).unwrap();
        writeln!(out, "{:>6} {:>10} {:>6} {:>9} {:>6} | {:>5} {:>5} {:>5} {:>5} {:>5} | {:>5} {:>5} {:>5} {:>5} {:>5} {:>5} | site",
            "%alloc", "count", "%bytes", "avg B", "round", "<=16", "<=1K", "<=64K", "older", "live",
            "<=64", "<=512", "<=4K", "<=32K", "<=128K", "large").unwrap();
        let mut sites: Vec<_> = self.sites.iter().collect();
        sites.sort_by_key(|(site, s)| (std::cmp::Reverse(s.count), site.file(), site.line()));
        for (site, s) in sites.iter().take(30) {
            let still_live = s.count - s.freed.iter().sum::<u64>();
            let f = |n: u64| pct(n, s.count);
            writeln!(out, "{:>5.1}% {:>10} {:>5.1}% {:>9.0} {:>5.1}% | {:>4.0}% {:>4.0}% {:>4.0}% {:>4.0}% {:>4.0}% | {:>4.0}% {:>4.0}% {:>4.0}% {:>4.0}% {:>5.0}% {:>4.0}% | {}:{}",
                pct(s.count, total), s.count, pct(s.requested, requested),
                s.requested as f64 / s.count as f64, pct(s.blocks - s.requested, s.blocks),
                f(s.freed[0]), f(s.freed[1]), f(s.freed[2]), f(s.freed[3]), f(still_live),
                f(s.sizes[0]), f(s.sizes[1]), f(s.sizes[2]), f(s.sizes[3]), f(s.sizes[4]), f(s.sizes[5]),
                site.file().trim_start_matches("crates/datalove-rt/src/c/"), site.line()).unwrap();
        }
        if sites.len() > 30 {
            writeln!(out, "... and {} more sites", sites.len() - 30).unwrap();
        }
        eprint!("{out}");
    }
}

fn pct(part: u64, whole: u64) -> f64 {
    if whole == 0 { 0.0 } else { 100.0 * part as f64 / whole as f64 }
}

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}
