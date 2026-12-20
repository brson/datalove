//! The datalove runtime interface: what the runtime exports, without it.
//!
//! A rider is a package of native functions that a datalove program calls. It
//! calls the runtime back, and until now it did that by depending on
//! `datalove-rt`, which meant every rider carried a runtime of its own. Two
//! runtimes in one process is two copies of the code operating on one
//! `RtLocal`, so their idea of that type's layout had to agree, and nothing
//! said so or checked it.
//!
//! This crate holds the other half: the handle, the status types, and the
//! shape of every exported function, with no implementation of any of them.
//!
//! A rider does not link the runtime and does not name its symbols either. It
//! is handed a runtime handle, and the first word of what that points at is a
//! [`table`] of the runtime's functions; [`call`] wraps reading it. So a
//! rider library resolves nothing at load time -- it has no undefined
//! runtime symbols at all, and the process loading it need export none.
//!
//! There is then one runtime, one `RtLocal`, and the handle is opaque to
//! everyone holding it apart from that first word, which is what
//! `LocalRtHandle` being `*mut u8` was meant to mean.
//!
//! [`rtdt`](datalove_rtdt) is the companion to this: the data types that cross
//! the boundary, declared `#[repr(C)]` so their layout is specified rather
//! than agreed by accident. Between the two, a rider needs nothing of the
//! runtime's insides.

pub mod call;
pub mod rider_helpers;
pub mod table;

/// What a rider and a runtime must agree on, as one number.
///
/// A rider calls the runtime through a table it reaches at run time, so
/// nothing is resolved when its library loads and there is no link step to
/// fail. That is what makes the library portable, and it costs us the linker
/// as a checker: two sides that disagree do not fail to load, they call a
/// function with the wrong arguments or read a field at the wrong offset and
/// carry on. So they are compared on this instead, once, when the library is
/// loaded.
///
/// Each side computes it at compile time from its own copy of these crates,
/// so it differs exactly when their idea of the interface differs. What goes
/// in is the shape of the table and the layout of the `rtdt` types that cross
/// the boundary. What does not is the version of either crate: a release that
/// moves no field should not invalidate a rider, and a version number says
/// nothing about whether `index-64` is on, which changes layout by itself.
pub const ABI_VERSION: u64 = abi_version();

const fn abi_version() -> u64 {
    use datalove_rtdt as rtdt;
    use std::mem::{align_of, offset_of, size_of};

    let hash = mix(table::TABLE_SHAPE, table::EXPORTED as u64);

    // A descriptor reaches every native, and its union's size is set by the
    // widest arm, so a new kind of type shows up here.
    let hash = mix(hash, size_of::<rtdt::TyDesc>() as u64);
    let hash = mix(hash, align_of::<rtdt::TyDesc>() as u64);
    let hash = mix(hash, size_of::<rtdt::TyInfo>() as u64);
    let hash = mix(hash, offset_of!(rtdt::TyDesc, type_tag) as u64);
    let hash = mix(hash, offset_of!(rtdt::TyDesc, flags) as u64);
    let hash = mix(hash, rtdt::TyDesc::PLAIN as u64);
    let hash = mix(hash, offset_of!(rtdt::TyDesc, size) as u64);
    let hash = mix(hash, offset_of!(rtdt::TyDesc, align) as u64);
    let hash = mix(hash, offset_of!(rtdt::TyDesc, type_info) as u64);

    // The values a rider reads through and writes back. Sizes alone would
    // miss two fields of one width trading places, so the offsets are here
    // too. This list is what crosses today and has to grow with it.
    let hash = mix(hash, size_of::<rtdt::String>() as u64);
    let hash = mix(hash, rtdt::String::DATA_OFFSET as u64);
    let hash = mix(hash, rtdt::String::SIZE_OFFSET as u64);
    let hash = mix(hash, rtdt::String::CAPACITY_OFFSET as u64);

    let hash = mix(hash, size_of::<rtdt::Int>() as u64);
    let hash = mix(hash, offset_of!(rtdt::Int, data) as u64);
    let hash = mix(hash, offset_of!(rtdt::Int, size_and_sign) as u64);
    let hash = mix(hash, offset_of!(rtdt::Int, capacity) as u64);

    let hash = mix(hash, size_of::<rtdt::List>() as u64);
    let hash = mix(hash, offset_of!(rtdt::List, data) as u64);
    let hash = mix(hash, offset_of!(rtdt::List, size) as u64);
    let hash = mix(hash, offset_of!(rtdt::List, capacity) as u64);

    // A map or set descriptor carries its node layouts, and a rider is
    // handed descriptors and hands them back.
    let hash = mix(hash, offset_of!(rtdt::TyInfoMap, leaf) as u64);
    let hash = mix(hash, offset_of!(rtdt::TyInfoMap, internal) as u64);
    let hash = mix(hash, offset_of!(rtdt::TyInfoSet, leaf) as u64);
    let hash = mix(hash, offset_of!(rtdt::TyInfoSet, internal) as u64);
    let hash = mix(hash, size_of::<rtdt::MapNodeLeafLayout>() as u64);
    let hash = mix(hash, size_of::<rtdt::SetNodeLeafLayout>() as u64);
    let hash = mix(hash, size_of::<rtdt::MapNodeInternalLayout>() as u64);
    let hash = mix(hash, size_of::<rtdt::SetNodeInternalLayout>() as u64);
    let hash = mix(hash, offset_of!(rtdt::MapNodeLeafLayout, capacity) as u64);
    let hash = mix(hash, offset_of!(rtdt::MapNodeInternalLayout, capacity) as u64);
    let hash = mix(hash, offset_of!(rtdt::MapNodeLeafLayout, prefixes_offset) as u64);
    let hash = mix(hash, offset_of!(rtdt::MapNodeInternalLayout, prefixes_offset) as u64);
    let hash = mix(hash, offset_of!(rtdt::MapNode, skip) as u64);
    // A node's capacity is chosen to fill a block of the allocator's, so two
    // that disagree on the classes disagree on every node.
    let hash = mix(hash, rtdt::layout::ALLOC_MAX_CLASS as u64);
    let hash = mix(hash, rtdt::NODE_BASE_CAPACITY as u64);
    let hash = mix(hash, rtdt::NODE_MAX_CAPACITY as u64);
    let hash = mix(hash, rtdt::NODE_LANE_BYTES as u64);
    let hash = mix(hash, rtdt::NODE_LANES_INTERNAL_BLOCK as u64);

    // Which is `index-64`, the one feature that moves layout.
    mix(hash, size_of::<rtdt::IndexRepr>() as u64)
}

/// FNV-1a over one value's bytes. Detects difference; forging it is not a
/// threat anybody has.
const fn mix(mut hash: u64, value: u64) -> u64 {
    let bytes = value.to_le_bytes();
    let mut i = 0;
    while i < 8 {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x100000001b3);
        i += 1;
    }
    hash
}

/// The start of what a runtime handle points at: the whole of what a holder of
/// a handle may assume about it.
///
/// The runtime's own state begins with this, and the rest belongs to the
/// runtime. A rider reads only `table`. Compiled code also reads and writes
/// the other two fields in place, after every call and on entry to every
/// function, which is too often to call the runtime for: their offsets are
/// part of the ABI, so they are declared here rather than agreed by accident.
#[repr(C)]
pub struct RtHeader {
    /// The functions a rider calls the runtime through. First, and it has to
    /// stay first.
    pub table: &'static table::RtiTable,
    /// Why compiled code is abandoning the calls it is in -- one of the
    /// `ABANDONED_FOR_*` reasons -- or 0 if it is not.
    ///
    /// Compiled code has no way to return an interpreter's error: its results
    /// are values. So when an interpreted function it called fails, or it
    /// finds the stack too deep, this is set, and compiled code checks it
    /// after each call it makes and returns at once. The interpreter, where it
    /// entered the compiled code, takes the reason back and reports the error.
    /// Set through `dtlv_rti_abandon`, taken through `dtlv_rti_take_abandoned`.
    pub abandoning: u8,
    /// The lowest address compiled code lets the native stack grow to, or 0
    /// for no limit. Compiled code compares its stack pointer with it on
    /// entry to each function: the JIT's abandons for `ABANDONED_FOR_STACK`
    /// past it, and AOT code calls `dtlv_rti_stack_overflow`, which ends the
    /// process. `dtlv_rti_init` sets it for the thread that calls it, and the
    /// JIT again for the thread entering its code.
    pub stack_limit: usize,
    /// The first free byte of the shadow stack, where a value whose size is
    /// known only at run time is kept.
    ///
    /// Compiled code takes space by bumping this, if what it wants fits below
    /// `shadow_limit`, and calls `dtlv_rti_shadow_alloc` if not. It saves this
    /// and `shadow_limit` on entry to a function that takes any, and writes
    /// both back on exit: the stack grows by moving to another chunk, so the
    /// limit is part of where it stood.
    ///
    /// A pointer rather than an address, so that what is bumped from it keeps
    /// the provenance of the chunk it points into.
    pub shadow_top: *mut u8,
    /// The end of the shadow stack's current chunk.
    pub shadow_limit: *mut u8,
}

/// An interpreted callee of compiled code failed.
pub const ABANDONED_FOR_ERROR: u8 = 1;

/// Compiled code found the stack past `RtHeader::stack_limit`.
pub const ABANDONED_FOR_STACK: u8 = 2;

/// A call compiled code made to the runtime or a native returned
/// `RtStatus::Error`; the runtime keeps why, if it was told (`dtlv_rti_fail`).
pub const ABANDONED_FOR_FAILURE: u8 = 3;

/// The header of what `rt` points at.
///
/// # Safety
///
/// `rt` must be a handle the runtime gave out and has not shut down.
#[inline]
pub unsafe fn header(rt: LocalRtHandle) -> *mut RtHeader {
    rt as *mut RtHeader
}

/// The table of runtime functions a handle carries.
///
/// [`call`] is the readable way to reach these. Use this directly for the few
/// functions that take no handle and so have no wrapper.
///
/// # Safety
///
/// `rt` must be a handle the runtime gave out and has not shut down.
#[inline]
pub unsafe fn table(rt: LocalRtHandle) -> &'static table::RtiTable {
    unsafe { (*header(rt)).table }
}

/// A runtime handle. Needed for all calls.
///
/// This is the only native type used in the ABI directly;
/// everything else is an rtdt argument type.
///
/// It is deliberately opaque. What it points at belongs to the runtime, apart
/// from the [`RtHeader`] it starts with.
pub type LocalRtHandle = *mut u8;

/// Whether a call that can fail did.
///
/// Only a call the program can drive past a limit returns one -- memory that
/// cannot be had, a length past what an index counts, an int too large to
/// hold -- and `Error` is that failure, with why kept on the runtime
/// (`dtlv_rti_fail`). A bug in the caller panics instead, and a call that
/// cannot fail returns nothing.
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[must_use = "a failed call has to stop the program"]
pub enum RtStatus {
    Ok = 1,
    Error = 2,
}

#[repr(u8)]
#[derive(Debug, PartialEq, Eq)]
pub enum RtEq {
    Equals = 1,
    NotEquals = 2,
    /// Type mismatch.
    Error = 3,
}

#[repr(u8)]
#[derive(Debug, PartialEq, Eq)]
pub enum RtOrdering {
    Less = 1,
    Equal = 2,
    Greater = 3,
    /// Type mismatch.
    Error = 4,
}

/// Debug output mode for debuglog statements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(C)]
pub enum DebugOutputMode {
    /// Print to stderr with newline.
    Stderr = 0,
    /// Store in internal buffer (for tests).
    Buffer = 1,
    /// Do nothing (default).
    #[default]
    Disabled = 2,
}
