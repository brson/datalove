//! Seeded random numbers, the only ones the workspace uses.
//!
//! Nothing here needs strong randomness: random numbers pick test programs,
//! edits and JIT decisions, and what matters is that a seed picks the same
//! ones again, in any run, on any machine and toolchain, so that a failure can
//! be repeated. So every generator is a [`SeededRng`], which is Pcg64, an
//! algorithm fixed by name, and `clippy.toml` keeps out the others: `StdRng`,
//! whose algorithm rand may replace in any version, `ThreadRng` and the rest.
//!
//! A fuzzer is the one consumer that wants no seed: [`SeededRng::from_bytes`]
//! reads its draws from the fuzzer's input instead, so that a generator
//! written against a seed becomes one the fuzzer steers, a byte changed in
//! the input being a choice changed in what is generated.
//!
//! Seeds come from three places:
//!
//! - a number, written in a test or counted from a start, for
//!   [`SeededRng::new`], or a range of them given in the environment through
//!   [`env_seeds`];
//! - content, such as a fixture's source, through [`seed_of`];
//! - the OS, through [`fresh_seed`], which prints what it drew so that the
//!   run can be repeated with it. The CLI does this, and a generative suite
//!   does when asked with `random` for its first seed; a test's seeds are
//!   otherwise fixed, so that a failure is a change and not a draw.
//!
//! Two consumers of one seed must not draw the same stream, as a generated
//! program and the edits made to it would if both took `SeededRng::new(seed)`.
//! So the second takes [`SeededRng::derive`] with a key of its own. A key is
//! also how to make a choice that must not depend on the order choices are
//! made in, such as one per call site in a compile salsa may run in any order:
//! derive a generator from the site and draw once.
//!
//! Seeds are hashed with [`SeedHasher`], which is defined here and must not
//! change, rather than `DefaultHasher`, whose algorithm std may change in any
//! release, or FxHash, which `BCTS_LOOKUP_SEED` varies on purpose.
//!
//! The values drawn still come from rand's sampling, `random_range` and the
//! like, which a major version of rand may change. A rand upgrade can so
//! change what a seed makes, and tests tuned to a seed may need it moved.

#![allow(clippy::disallowed_types, clippy::disallowed_methods)]

use rmx::prelude::*;
use rmx::rand::rand_core::{Infallible, TryRng};
use rmx::rand_pcg::Pcg64;
use rmx::std::hash::{BuildHasher, Hash, Hasher, RandomState};
use rmx::std::collections::BTreeMap;
use rmx::std::sync::Mutex;

use crate::lookup::mix;

/// A deterministic random number generator.
///
/// It is a rand [`Rng`](rmx::rand::Rng), so the prelude's `RngExt` gives it
/// `random_range`, `random_bool` and the rest, and `SliceRandom` gives
/// `shuffle`.
#[derive(Clone, Debug)]
pub struct SeededRng(Draws);

/// Where a generator's draws come from.
#[derive(Clone, Debug)]
enum Draws {
    Seeded(Pcg64),
    /// Read from bytes, `at` the next unread, then from `after` once they
    /// run out.
    Bytes { bytes: Vec<u8>, at: usize, after: Pcg64 },
}

impl SeededRng {
    /// The generator for `seed`.
    pub fn new(seed: u64) -> SeededRng {
        SeededRng(Draws::Seeded(Pcg64::seed_from_u64(seed)))
    }

    /// A generator whose draws are `bytes`, in order, then a generator
    /// seeded with their hash: for a fuzzer, whose input is then the
    /// generator's choices.
    ///
    /// The draws after the end must still vary. A generator that draws until
    /// it gets something new, such as a name not yet used, would draw
    /// forever from a constant, and a fuzzer's input is often shorter than
    /// the draws a generator makes.
    pub fn from_bytes(bytes: &[u8]) -> SeededRng {
        let after = Pcg64::seed_from_u64(seed_of(bytes));
        SeededRng(Draws::Bytes { bytes: bytes.to_vec(), at: 0, after })
    }

    /// A generator for `seed` and `key`, independent of `new(seed)` and of
    /// the generator for any other key.
    pub fn derive(seed: u64, key: impl Hash) -> SeededRng {
        SeededRng::new(derive_seed(seed, key))
    }
}

impl TryRng for SeededRng {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        match &mut self.0 {
            Draws::Seeded(pcg) => pcg.try_next_u32(),
            Draws::Bytes { .. } => {
                let mut word = [0; 4];
                self.try_fill_bytes(&mut word)?;
                Ok(u32::from_le_bytes(word))
            }
        }
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        match &mut self.0 {
            Draws::Seeded(pcg) => pcg.try_next_u64(),
            Draws::Bytes { .. } => {
                let mut word = [0; 8];
                self.try_fill_bytes(&mut word)?;
                Ok(u64::from_le_bytes(word))
            }
        }
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        match &mut self.0 {
            Draws::Seeded(pcg) => pcg.try_fill_bytes(dst),
            Draws::Bytes { bytes, at, after } => {
                let available = bytes.len().saturating_sub(*at).min(dst.len());
                dst[..available].copy_from_slice(&bytes[*at..*at + available]);
                *at += available;
                after.try_fill_bytes(&mut dst[available..])
            }
        }
    }
}

/// The seed `SeededRng::derive(seed, key)` uses, for a consumer that takes a
/// seed rather than a generator.
pub fn derive_seed(seed: u64, key: impl Hash) -> u64 {
    seed_of((seed, key))
}

/// A seed made from content, the same for the same content.
pub fn seed_of(content: impl Hash) -> u64 {
    let mut hasher = SeedHasher::default();
    content.hash(&mut hasher);
    hasher.finish()
}

/// A seed drawn from the OS, printed to stderr as `{name}={seed}`.
///
/// `name` is what the seed is given back through, an environment variable or
/// an option, so that the line printed says how to repeat the run.
pub fn fresh_seed(name: &str) -> u64 {
    let seed: u64 = os_seed();
    eprintln!("{name}={seed}");
    seed
}

/// A seed drawn from the OS.
///
/// Rustmax's portable profile has no `rand::rng`, so the draw goes through
/// std's `RandomState`, whose keys the OS supplies on native targets.
fn os_seed() -> u64 {
    RandomState::new().hash_one(())
}

/// The seeds a generative suite runs, a run of consecutive ones.
///
/// Every suite that generates its cases from seeds takes them the same way,
/// through [`env_seeds`], so that each is run and repeated alike.
#[derive(Clone, Debug)]
pub struct Seeds {
    /// The first seed.
    pub start: u64,
    /// How many seeds.
    pub count: u64,
    default: bool,
}

impl Seeds {
    /// The seeds in order, wrapping past `u64::MAX`, which a drawn start may
    /// be near.
    pub fn iter(&self) -> impl Iterator<Item = u64> + use<> {
        let start = self.start;
        (0..self.count).map(move |i| start.wrapping_add(i))
    }

    /// Whether these are the suite's default seeds.
    ///
    /// A suite may check, beside what must hold of every seed, how much its
    /// seeds exercised, with floors met by its default seeds and not by every
    /// run of as many. Those floors are for the default seeds alone.
    pub fn is_default(&self) -> bool {
        self.default
    }
}

/// The seeds `{prefix}_SEED` and `{prefix}_COUNT` give, each defaulting.
///
/// `{prefix}_SEED` is a number or `random`, which draws the first seed from
/// the OS, once a process for each prefix, so that every test of a suite
/// asking runs the same seeds. The seeds are printed to stderr as the
/// variables that give them, so that a run, a drawn one above all, can be
/// repeated.
pub fn env_seeds(prefix: &str, default_start: u64, default_count: u64) -> Seeds {
    let var = |suffix: &str| {
        let name = fmt!("{prefix}_{suffix}");
        let value = rmx::std::env::var(&name).ok();
        (name, value)
    };
    let number = |name: &str, text: &str| -> u64 {
        text.parse().unwrap_or_else(|_| panic!("{name} is not a number: {text:?}"))
    };
    let start = match var("SEED") {
        (_, Some(text)) if text == "random" => {
            static DRAWN: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
            *DRAWN.lock().X().entry(prefix.S()).or_insert_with(|| os_seed())
        }
        (name, Some(text)) => number(&name, &text),
        (_, None) => default_start,
    };
    let count = match var("COUNT") {
        (name, Some(text)) => number(&name, &text),
        (_, None) => default_count,
    };
    eprintln!("{prefix}_SEED={start} {prefix}_COUNT={count}");
    Seeds { start, count, default: start == default_start && count == default_count }
}

/// The hasher seeds are made with: FNV-1a, finished with splitmix64.
///
/// Integers are fed little-endian and `usize` as 64 bits, so that a seed is
/// the same on every target. Changing any of this changes every seed made
/// from content or a key.
#[derive(Clone, Debug)]
pub struct SeedHasher(u64);

impl Default for SeedHasher {
    fn default() -> SeedHasher {
        SeedHasher(0xcbf29ce484222325)
    }
}

impl Hasher for SeedHasher {
    fn finish(&self) -> u64 {
        mix(self.0)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ *byte as u64).wrapping_mul(0x100000001b3);
        }
    }

    fn write_u8(&mut self, i: u8) {
        self.write(&[i]);
    }

    fn write_u16(&mut self, i: u16) {
        self.write(&i.to_le_bytes());
    }

    fn write_u32(&mut self, i: u32) {
        self.write(&i.to_le_bytes());
    }

    fn write_u64(&mut self, i: u64) {
        self.write(&i.to_le_bytes());
    }

    fn write_u128(&mut self, i: u128) {
        self.write(&i.to_le_bytes());
    }

    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }

    fn write_i8(&mut self, i: i8) {
        self.write_u8(i as u8);
    }

    fn write_i16(&mut self, i: i16) {
        self.write_u16(i as u16);
    }

    fn write_i32(&mut self, i: i32) {
        self.write_u32(i as u32);
    }

    fn write_i64(&mut self, i: i64) {
        self.write_u64(i as u64);
    }

    fn write_i128(&mut self, i: i128) {
        self.write_u128(i as u128);
    }

    fn write_isize(&mut self, i: isize) {
        self.write_u64(i as i64 as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draws(rng: &mut SeededRng) -> Vec<u64> {
        (0..4).map(|_| rng.random()).collect()
    }

    /// The streams and seeds are fixed: these values must never change.
    #[test]
    fn streams_are_pinned() {
        assert_eq!(draws(&mut SeededRng::new(0)), [
            0x20ae25dad4e2bc53, 0x58f938e12bbf69fb, 0xb5b235d60cf8e231, 0x09f71ee2b019a7da,
        ]);
        assert_eq!(seed_of("fixture"), 0xa6ef8fa5f19a257d);
        assert_eq!(derive_seed(7, "changes"), 0xb1b20c8128f4f1a0);
    }

    #[test]
    fn same_seed_same_stream() {
        assert_eq!(draws(&mut SeededRng::new(42)), draws(&mut SeededRng::new(42)));
        assert_eq!(draws(&mut SeededRng::derive(42, "a")), draws(&mut SeededRng::derive(42, "a")));
    }

    /// Past the end of its bytes a generator still varies, so one that draws
    /// until it gets something new, a name not yet used, ends. Drawing zeros
    /// there instead once hung worldgen's fuzz target.
    #[test]
    fn bytes_run_out_into_varied_draws() {
        let mut rng = SeededRng::from_bytes(&[0; 3]);
        let past_the_end: Vec<u64> = (0..8).map(|_| rng.random()).collect();
        let distinct: std::collections::BTreeSet<u64> = past_the_end.iter().copied().collect();
        assert_eq!(distinct.len(), past_the_end.len());
        assert_eq!(draws(&mut SeededRng::from_bytes(&[1, 2, 3])), draws(&mut SeededRng::from_bytes(&[1, 2, 3])));
    }

    #[test]
    fn derived_streams_are_independent() {
        let base = draws(&mut SeededRng::new(42));
        let a = draws(&mut SeededRng::derive(42, "a"));
        let b = draws(&mut SeededRng::derive(42, "b"));
        assert_ne!(base, a);
        assert_ne!(base, b);
        assert_ne!(a, b);
    }
}
