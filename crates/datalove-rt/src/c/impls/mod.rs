//! Internal implementation modules.
//!
//! This module exposes the internal implementation for use by other crates
//! during the transition period. Eventually, most external callers should
//! migrate to the safe Rust API in the `rust` module.

pub(crate) mod alloc;
pub(crate) mod rt_local;
pub(crate) mod clone;
pub(crate) mod string;
pub(crate) mod pretty;
pub(crate) mod btreemap;
pub(crate) mod btree_entries;
pub(crate) mod btree_lanes;
pub(crate) mod set;
pub(crate) mod list;
pub(crate) mod tensor;
pub(crate) mod destroy;
pub(crate) mod cmp;
pub(crate) mod int_math;
pub(crate) mod debuglog;
pub(crate) mod boxing;
pub(crate) mod dyn_ops;
pub(crate) mod table;
pub(crate) mod instantiate;
pub(crate) mod shadow;
pub(crate) mod cursor;
#[cfg(all(feature = "alloc-census", not(target_arch = "wasm32")))]
pub(crate) mod census;
