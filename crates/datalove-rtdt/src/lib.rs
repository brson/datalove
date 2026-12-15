//! Datalove runtime data types.

pub mod any;
pub mod layout;
pub mod bytes;
pub mod anypack;
pub mod tydesc_ref;
pub mod ordered;
pub mod tyenc;
pub mod bisim;
pub mod build;
pub mod shapes;
pub mod temporal;

pub use any::{AnyMut, AnyOut, AnyOwned, AnyRef};

pub use tydesc_ref::{
    TyDescRef,
    TupleInfo, TupleFieldRef, TupleFieldIter,
    StructInfo, StructFieldRef, StructFieldIter,
    EnumInfo, EnumVariantRef, EnumVariantIter,
    TableColumnRef, TableColumnIter,
};



// ## Basic scalars

#[repr(transparent)]
pub struct Bool(pub u8);

#[repr(transparent)]
pub struct U8(pub u8);

#[repr(transparent)]
pub struct I8(pub i8);

#[repr(transparent)]
pub struct U16(pub u16);

#[repr(transparent)]
pub struct I16(pub i16);

#[repr(transparent)]
pub struct U32(pub u32);

#[repr(transparent)]
pub struct I32(pub i32);

#[repr(transparent)]
pub struct U64(pub u64);

#[repr(transparent)]
pub struct I64(pub i64);

// Collection index types - configurable size.
#[cfg(not(feature = "index-64"))]
mod index_types {
    pub type IndexRepr = u32;
    pub type OffsetRepr = i32;
    pub const INDEX_SIZE: u32 = 4;
    pub const INDEX_ALIGN: u32 = 4;
}
#[cfg(feature = "index-64")]
mod index_types {
    pub type IndexRepr = u64;
    pub type OffsetRepr = i64;
    pub const INDEX_SIZE: u32 = 8;
    pub const INDEX_ALIGN: u32 = 8;
}
pub use index_types::*;


#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Index(pub IndexRepr);

#[derive(Copy, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Offset(pub OffsetRepr);


impl Index {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(1);

    #[inline]
    pub const fn new(val: IndexRepr) -> Self {
        Self(val)
    }

    #[inline]
    pub const fn get(self) -> IndexRepr {
        self.0
    }

    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

impl Offset {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(1);

    #[inline]
    pub const fn new(val: OffsetRepr) -> Self {
        Self(val)
    }

    #[inline]
    pub const fn get(self) -> OffsetRepr {
        self.0
    }

    #[inline]
    pub const fn as_isize(self) -> isize {
        self.0 as isize
    }
}

impl From<IndexRepr> for Index {
    #[inline]
    fn from(val: IndexRepr) -> Self {
        Self(val)
    }
}

impl From<Index> for IndexRepr {
    #[inline]
    fn from(val: Index) -> Self {
        val.0
    }
}

// Only implement From<u32> when IndexRepr != u32 (i.e., when index-64 is enabled).
#[cfg(feature = "index-64")]
impl From<u32> for Index {
    #[inline]
    fn from(val: u32) -> Self {
        Self(val as IndexRepr)
    }
}

impl From<usize> for Index {
    #[inline]
    fn from(val: usize) -> Self {
        Self(val as IndexRepr)
    }
}

impl From<OffsetRepr> for Offset {
    #[inline]
    fn from(val: OffsetRepr) -> Self {
        Self(val)
    }
}

impl From<Offset> for OffsetRepr {
    #[inline]
    fn from(val: Offset) -> Self {
        val.0
    }
}

// Only implement From<i32> when OffsetRepr != i32 (i.e., when index-64 is enabled).
#[cfg(feature = "index-64")]
impl From<i32> for Offset {
    #[inline]
    fn from(val: i32) -> Self {
        Self(val as OffsetRepr)
    }
}

impl From<isize> for Offset {
    #[inline]
    fn from(val: isize) -> Self {
        Self(val as OffsetRepr)
    }
}

impl core::fmt::Debug for Index {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Index({})", self.0)
    }
}

impl core::fmt::Display for Index {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl core::fmt::Debug for Offset {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Offset({})", self.0)
    }
}

impl core::fmt::Display for Offset {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl core::ops::Add for Index {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0)
    }
}

impl core::ops::Sub for Index {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0)
    }
}

impl core::ops::Mul for Index {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self(self.0 * rhs.0)
    }
}

impl core::ops::Div for Index {
    type Output = Self;
    #[inline]
    fn div(self, rhs: Self) -> Self {
        Self(self.0 / rhs.0)
    }
}

impl core::ops::Rem for Index {
    type Output = Self;
    #[inline]
    fn rem(self, rhs: Self) -> Self {
        Self(self.0 % rhs.0)
    }
}

impl core::ops::AddAssign for Index {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.0 += rhs.0;
    }
}

impl core::ops::SubAssign for Index {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.0 -= rhs.0;
    }
}

impl core::ops::MulAssign for Index {
    #[inline]
    fn mul_assign(&mut self, rhs: Self) {
        self.0 *= rhs.0;
    }
}

impl core::iter::Sum for Index {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |a, b| a + b)
    }
}

impl core::iter::Product for Index {
    fn product<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ONE, |a, b| a * b)
    }
}

impl core::ops::Add for Offset {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0)
    }
}

impl core::ops::Sub for Offset {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0)
    }
}

impl core::ops::Mul for Offset {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self(self.0 * rhs.0)
    }
}

impl core::ops::Div for Offset {
    type Output = Self;
    #[inline]
    fn div(self, rhs: Self) -> Self {
        Self(self.0 / rhs.0)
    }
}

impl core::ops::Rem for Offset {
    type Output = Self;
    #[inline]
    fn rem(self, rhs: Self) -> Self {
        Self(self.0 % rhs.0)
    }
}

impl core::ops::Neg for Offset {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self(-self.0)
    }
}

impl core::ops::AddAssign for Offset {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.0 += rhs.0;
    }
}

impl core::ops::SubAssign for Offset {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.0 -= rhs.0;
    }
}

impl core::ops::MulAssign for Offset {
    #[inline]
    fn mul_assign(&mut self, rhs: Self) {
        self.0 *= rhs.0;
    }
}

impl core::iter::Sum for Offset {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, |a, b| a + b)
    }
}

impl core::iter::Product for Offset {
    fn product<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ONE, |a, b| a * b)
    }
}

#[repr(transparent)]
pub struct F32(pub f32);

#[repr(transparent)]
pub struct F64(pub f64);


// ## Bigints

// Similar to GMP and others.
#[repr(C)]
pub struct Int {
    // "limbs"
    pub data: *const u32,
    // abs(size_and_sign) == number of limbs;
    // sign(size_and_sign) == sign of self.
    //
    // An offset, so that under index-64 no int can have more limbs than an
    // address space holds, and one too large to hold is out of memory.
    pub size_and_sign: OffsetRepr,
    // Limbs allocated.
    pub capacity: Index,
}

impl Int {
    /// The most limbs an `Int` holds, as many as its size counts.
    ///
    /// Under index-64 that is more than an address space holds, so an int
    /// too large to hold cannot be told from one there is no memory for.
    pub const MAX_LIMBS: usize = if OffsetRepr::MAX as u64 > usize::MAX as u64 {
        usize::MAX
    } else {
        OffsetRepr::MAX as usize
    };

    /// The `size_and_sign` of an int of `len` limbs, negative if `negative`.
    ///
    /// `len` is at most [`Int::MAX_LIMBS`].
    #[inline]
    pub const fn signed_size(len: usize, negative: bool) -> OffsetRepr {
        debug_assert!(len <= Self::MAX_LIMBS, "more limbs than an int holds");
        let size = len as OffsetRepr;
        if negative { -size } else { size }
    }

    /// The value written in base ten.
    ///
    /// Reading the limbs is all this needs, so it lives here beside them
    /// rather than in the runtime: a rider formatting an `int` is doing
    /// arithmetic on data it already holds, not asking the runtime for
    /// anything.
    ///
    /// # Safety
    ///
    /// `data` must point to `abs(size_and_sign)` readable limbs.
    pub unsafe fn to_decimal_string(&self) -> std::string::String {
        let abs_size = self.size_and_sign.unsigned_abs() as usize;
        let is_negative = self.size_and_sign < 0;

        if abs_size == 0 {
            return "0".to_string();
        }

        let limbs = unsafe { std::slice::from_raw_parts(self.data, abs_size) };
        let mut working = limbs.to_vec();

        // Divide by 10^9 until nothing is left, which yields the decimal
        // digits nine at a time, least significant chunk first.
        const DIVISOR: u64 = 1_000_000_000;
        let mut chunks = Vec::new();

        loop {
            let mut remainder: u64 = 0;
            let mut all_zero = true;

            for i in (0..working.len()).rev() {
                let current = (remainder << 32) | (working[i] as u64);
                working[i] = (current / DIVISOR) as u32;
                remainder = current % DIVISOR;

                if working[i] != 0 {
                    all_zero = false;
                }
            }

            chunks.push(remainder as u32);

            if all_zero {
                break;
            }
        }

        let mut result = std::string::String::new();

        if is_negative {
            result.push('-');
        }

        // The most significant chunk is written as it is; the rest carry
        // their leading zeros, being digits in the middle of a number.
        result.push_str(&chunks.last().unwrap().to_string());
        for i in (0..chunks.len() - 1).rev() {
            result.push_str(&format!("{:09}", chunks[i]));
        }

        result
    }

    /// The value as an `i128`, or none when it does not fit in one.
    ///
    /// # Safety
    ///
    /// `data` must point to `abs(size_and_sign)` readable limbs.
    pub unsafe fn to_i128(&self) -> std::option::Option<i128> {
        let limbs = unsafe { self.limbs() };
        if limbs.len() > 4 {
            return std::option::Option::None;
        }
        let magnitude = limbs.iter().rev().fold(0u128, |acc, &limb| (acc << 32) | limb as u128);
        if self.size_and_sign < 0 {
            0i128.checked_sub_unsigned(magnitude)
        } else {
            i128::try_from(magnitude).ok()
        }
    }

    /// The low 64 bits of the value in two's complement, which is the value
    /// wrapped to 64 bits.
    ///
    /// # Safety
    ///
    /// `data` must point to `abs(size_and_sign)` readable limbs.
    pub unsafe fn low_u64(&self) -> u64 {
        let limbs = unsafe { self.limbs() };
        let low = limbs.iter().take(2).rev().fold(0u64, |acc, &limb| (acc << 32) | limb as u64);
        if self.size_and_sign < 0 {
            low.wrapping_neg()
        } else {
            low
        }
    }

    /// The limbs, least significant first.
    ///
    /// # Safety
    ///
    /// `data` must point to `abs(size_and_sign)` readable limbs.
    pub unsafe fn limbs(&self) -> &[u32] {
        let abs_size = self.size_and_sign.unsigned_abs() as usize;
        if abs_size == 0 {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.data, abs_size) }
    }
}








// ## Tuples, structs, and enums

/// Computed layout information for a tuple.
pub struct TupleLayout {
    pub size: u32,
    pub align: u32,
    pub field_offsets: Vec<u32>,
}

/// Computed layout information for a struct (same as tuple).
pub struct StructLayout {
    pub size: u32,
    pub align: u32,
    pub field_offsets: Vec<u32>,
}

/// Computed layout information for an enum.
pub struct EnumLayout {
    pub size: u32,
    pub align: u32,
    pub discriminant_size: u32,
    pub payload_offset: u32,
    pub variant_offsets: Vec<u32>,
}




// ##  Collection types
    
#[repr(C)]
pub struct List {
    pub data: *const u8, // type-aligned
    pub size: Index, // in elements,
    pub capacity: Index, // in elements,
}

/// Columnar table storage.
///
/// All column data stored in a single contiguous allocation. Column offsets
/// are computed dynamically from the type descriptors in TyInfoTable.
#[repr(C)]
pub struct Table {
    pub len: Index,
    pub capacity: Index,
    pub data: *const u8,
}

/// A string the runtime owns.
///
/// Its contents are UTF-8, which is what lets [`as_str`](Self::as_str) be
/// safe: `data` is null, with `size` and `capacity` zero, or points at an
/// allocation of `capacity` bytes the runtime made, whose first `size` are
/// UTF-8. The fields are private so that nothing outside the unsafe
/// constructors and setters can break that; the runtime makes strings
/// through them, checking bytes from anywhere they could be other than
/// UTF-8. Compiled code reads and writes the same layout without Rust's
/// privacy, and keeps to the same invariant.
#[repr(C)]
pub struct String {
    data: *const u8,
    size: Index,
    capacity: Index,
}

/// The first eight bytes of a string, big-endian and padded with zeros, which
/// a B-tree node whose keys are strings keeps beside them.
///
/// Two strings whose prefixes differ order as their prefixes do, so a search
/// compares prefixes in line and reads a key's bytes only where they tie.
/// Padding ties a string with its extension by zeros, as it does `"ab"` with
/// `"ab\0"`, and so a tie says nothing.
///
/// A node takes the prefix of each key's bytes after the first `skip`
/// (`MapNode::skip`), which all its keys share, and so do all the keys a
/// search brings to it: every key between two separators shares their
/// common prefix. Keys that share their first eight bytes, as paths and
/// generated names do, then differ in their prefixes too.
///
/// Eight bytes or more are one load. Fewer are assembled a byte at a time,
/// since a copy of a length the compiler cannot see is a call to libc's
/// `memcpy`, which a search made for every node it passed.
#[inline]
pub fn string_prefix(bytes: &[u8]) -> u64 {
    if let Some(first) = bytes.first_chunk::<8>() {
        return u64::from_be_bytes(*first);
    }
    let mut prefix = 0u64;
    for (i, &byte) in bytes.iter().enumerate() {
        prefix |= (byte as u64) << (56 - 8 * i);
    }
    prefix
}

/// How many leading bytes two strings share, up to `u16::MAX`, the most a
/// node's `skip` holds.
///
/// A node's skip is this of the separators on either side of it, and any
/// smaller count is as true of its keys, so the cap loses only prefixes.
#[inline]
pub fn common_prefix_len(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len()).min(u16::MAX as usize);
    a[..n].iter().zip(&b[..n]).position(|(x, y)| x != y).unwrap_or(n)
}

impl String {
    /// Where each field is, for code that lays a string out without Rust's
    /// help: the compiled backends, and the ABI fingerprint.
    pub const DATA_OFFSET: usize = std::mem::offset_of!(String, data);
    pub const SIZE_OFFSET: usize = std::mem::offset_of!(String, size);
    pub const CAPACITY_OFFSET: usize = std::mem::offset_of!(String, capacity);

    /// The empty string, holding no buffer.
    pub const fn new() -> String {
        String { data: std::ptr::null(), size: Index::ZERO, capacity: Index::ZERO }
    }

    /// A string of the parts given.
    ///
    /// # Safety
    ///
    /// The parts keep the invariant: `data` null with `size` and `capacity`
    /// zero, or an allocation of `capacity` bytes of which the first `size`
    /// are UTF-8.
    pub const unsafe fn from_raw_parts(data: *const u8, size: Index, capacity: Index) -> String {
        String { data, size, capacity }
    }

    pub fn as_str(&self) -> &str {
        // SAFETY: the type's invariant.
        unsafe { std::str::from_utf8_unchecked(self.as_bytes()) }
    }

    pub fn as_bytes(&self) -> &[u8] {
        if self.data.is_null() || self.size == Index::ZERO {
            return &[];
        }
        // SAFETY: the type's invariant.
        unsafe { std::slice::from_raw_parts(self.data, self.size.as_usize()) }
    }

    /// Its eight bytes after the first `skip`, as `string_prefix` reads
    /// them. Panics if it is shorter than `skip`, which a node's keys never
    /// are.
    pub fn prefix_after(&self, skip: usize) -> u64 {
        string_prefix(&self.as_bytes()[skip..])
    }

    /// Its length in bytes.
    pub fn size(&self) -> Index {
        self.size
    }

    pub fn len(&self) -> usize {
        self.size.as_usize()
    }

    pub fn is_empty(&self) -> bool {
        self.size == Index::ZERO
    }

    pub fn capacity(&self) -> Index {
        self.capacity
    }

    /// Where its bytes are, for the runtime to copy or free them.
    pub fn data(&self) -> *const u8 {
        self.data
    }

    /// Its bytes, to change in place, for a change that keeps them UTF-8.
    ///
    /// # Safety
    ///
    /// The bytes are UTF-8 again by the time the string is next read.
    pub unsafe fn as_bytes_mut(&mut self) -> &mut [u8] {
        if self.data.is_null() || self.size == Index::ZERO {
            return &mut [];
        }
        // SAFETY: the invariant, and the caller's.
        unsafe { std::slice::from_raw_parts_mut(self.data as *mut u8, self.size.as_usize()) }
    }

    /// Shorten or lengthen it within its buffer.
    ///
    /// # Safety
    ///
    /// `size` is within the capacity, and the first `size` bytes are UTF-8.
    pub unsafe fn set_size(&mut self, size: Index) {
        self.size = size;
    }

    /// Replace its parts, as in moving it to a new buffer.
    ///
    /// # Safety
    ///
    /// As for [`from_raw_parts`](Self::from_raw_parts). Whatever buffer it
    /// held before is the caller's to free.
    pub unsafe fn set_raw_parts(&mut self, data: *const u8, size: Index, capacity: Index) {
        *self = String { data, size, capacity };
    }
}

#[repr(C)]
pub struct Map {
    pub root: *const MapNode,
    pub len: Index,
}

/// The fewest entries a map or set node has room for.
///
/// Rust's `BTreeMap` holds eleven. An internal node has room for this many; a
/// leaf for this or more, as many as fit in the allocator block eleven would
/// take (`layout::fill_block`). A node's layout carries the capacity it was
/// given.
pub const NODE_BASE_CAPACITY: u32 = 11;

/// The most entries a map or set node is given room for.
///
/// Bounds the capacity of a node whose entries take no bytes, which any
/// number fit in.
pub const NODE_MAX_CAPACITY: u32 = 32;

/// The bytes of `layout::NodeKeys::Lanes` keys a search compares at once,
/// one SSE2 vector: a node's keys take a whole number of them.
pub const NODE_LANE_BYTES: u32 = 16;

/// The allocator block an internal node of `layout::NodeKeys::Lanes` keys is
/// fitted to: thirty-two `u32` keys, or thirty `u64`s.
pub const NODE_LANES_INTERNAL_BLOCK: u32 = 512;

/// The fewest entries a node other than the root holds, given its capacity.
///
/// Half the capacity, rounded down, less one at even capacities: an internal
/// node that splits keeps that many on its smaller side, having passed one
/// key up. Two siblings at the minimum, one of them a key short and the
/// separator between them, then always fit in one node, which is what lets
/// a remove merge them.
pub const fn node_min_len(capacity: u32) -> u32 {
    (capacity - 1) / 2
}

/// B+tree node with fixed-capacity variable-sized data following the fixed header.
///
/// Memory layout depends on node type:
/// - Internal nodes: CAPACITY keys → CAPACITY+1 child pointers
/// - Leaf nodes: CAPACITY keys → CAPACITY values (matching key-value pairs)
///
/// Arrays are not interleaved for cache locality and alignment efficiency.
/// Each node has room for its layout's `capacity` entries.
#[repr(C)]
pub struct MapNode {
    pub tag: MapNodeTag,
    /// How many bytes of each key a node of string keys passes over before
    /// the prefix it keeps; 0 in any other node. See `string_prefix`.
    pub skip: u16,
    pub len: u32,
    // Variable-sized data follows (use compute_map_*_node_layout to determine offsets):
    // Internal: padding, [prefixes[CAPACITY]], keys[CAPACITY], padding, child_ptrs[CAPACITY+1]
    // Leaf: next_leaf (*const MapNode), [prefixes[CAPACITY]], padding, keys[CAPACITY], padding, values[CAPACITY]
}

#[repr(u8)]
pub enum MapNodeTag {
    Internal = 1,
    Leaf = 2,
}

#[repr(C)]
pub struct Set {
    pub root: *const SetNode,
    pub len: Index,
}

/// B+tree node with fixed-capacity variable-sized data following the fixed header.
///
/// Memory layout depends on node type:
/// - Internal nodes: CAPACITY keys → CAPACITY+1 child pointers
/// - Leaf nodes: CAPACITY keys (set elements stored as keys)
///
/// Arrays are not interleaved for cache locality and alignment efficiency.
/// Each node has room for its layout's `capacity` entries.
#[repr(C)]
pub struct SetNode {
    pub tag: SetNodeTag,
    /// How many bytes of each key a node of string keys passes over before
    /// the prefix it keeps; 0 in any other node. See `string_prefix`.
    pub skip: u16,
    pub len: u32,
    // Variable-sized data follows (use compute_set_*_node_layout to determine offsets):
    // Internal: padding, [prefixes[CAPACITY]], keys[CAPACITY], padding, child_ptrs[CAPACITY+1]
    // Leaf: next_leaf (*const SetNode), [prefixes[CAPACITY]], padding, keys[CAPACITY]
}

#[repr(u8)]
pub enum SetNodeTag {
    Internal = 1,
    Leaf = 2,
}

/// Computed layout information for a Map internal node.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MapNodeInternalLayout {
    pub size: u32,
    pub align: u32,
    pub keys_offset: u32,
    /// Where the keys' prefixes start, or 0 for a node without them; see
    /// `layout::NodeKeys::Prefixed`.
    pub prefixes_offset: u32,
    pub child_ptrs_offset: u32,
    /// How many entries the node has room for.
    pub capacity: u32,
}

/// Computed layout information for a Map leaf node.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MapNodeLeafLayout {
    pub size: u32,
    pub align: u32,
    pub next_leaf_offset: u32,
    pub keys_offset: u32,
    /// Where the keys' prefixes start, or 0 for a node without them; see
    /// `layout::NodeKeys::Prefixed`.
    pub prefixes_offset: u32,
    pub values_offset: u32,
    /// How many entries the node has room for.
    pub capacity: u32,
}

/// Computed layout information for a Set internal node.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SetNodeInternalLayout {
    pub size: u32,
    pub align: u32,
    pub keys_offset: u32,
    /// Where the keys' prefixes start, or 0 for a node without them; see
    /// `layout::NodeKeys::Prefixed`.
    pub prefixes_offset: u32,
    pub child_ptrs_offset: u32,
    /// How many entries the node has room for.
    pub capacity: u32,
}

/// Computed layout information for a Set leaf node.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SetNodeLeafLayout {
    pub size: u32,
    pub align: u32,
    pub next_leaf_offset: u32,
    pub keys_offset: u32,
    /// Where the keys' prefixes start, or 0 for a node without them; see
    /// `layout::NodeKeys::Prefixed`.
    pub prefixes_offset: u32,
    /// How many entries the node has room for.
    pub capacity: u32,
}

/// Heap-allocated strided multidimensional array.
///
/// Tensors store a pointer to the base allocation plus an offset to the view's
/// first element. This design supports linear types: when transforming an owned
/// tensor to a view, the base pointer is preserved for proper deallocation.
///
/// The rank (number of dimensions) is known at compile time via the type descriptor.
/// Shape and strides are heap-allocated arrays of length rank.
#[repr(C)]
pub struct Tensor {
    pub ptr_base: *mut u8,
    pub capacity_elems: Index,
    pub offset_elems: Index,
    // Index x rank
    pub shape: *const Index,
    // Index x rank (can be negative for reversed dimensions, but stored unsigned)
    pub strides: *const Index,
    pub layout: TensorLayout,
}

/// How many elements a tensor of this shape holds: the product of its extents.
///
/// A tensor has at least one axis. An empty tensor keeps its shape, with a
/// zero somewhere in it, so the product is what answers here too. Saturating,
/// as the extents before that zero may multiply past what fits.
pub fn tensor_element_count(extents: &[usize]) -> usize {
    assert!(!extents.is_empty(), "a tensor has at least one axis");
    if extents.contains(&0) {
        return 0;
    }
    extents.iter().fold(1, |n: usize, &e| n.saturating_mul(e))
}

/// Memory layout convention for tensors.
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TensorLayout {
    RowMajor = 1,
    ColMajor = 2,
    RowMajorTransposed = 3,
    ColMajorTransposed = 4,
}

/// Computed layout information for a Tensor.
pub struct TensorLayoutInfo {
    pub size: u32,
    pub align: u32,
}

/// Range specification for tensor slicing.
///
/// Represents a half-open interval [start, end).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SliceRange {
    pub start: IndexRepr,
    pub end: IndexRepr,
}




// ## Cursors
//
// A `for` loop walks a collection with a cursor: begin, then advance until
// done. Each is plain data owning nothing, and holds pointers into the
// collection's storage, which the language keeps frozen for the walk. The
// runtime's `*_cursor_*` functions begin and advance a walk; whether it is
// done and its current element are read off these fields directly.
//
// Begin is where a walk reads the collection and its descriptor, and it puts
// in the cursor everything the rest of the walk needs. Advance reads only the
// cursor, and a tree's advance the leaf chain through offsets the cursor
// carries. Compiled code may open-code advance, but only as the runtime's
// advance does it, on these fields and with these meanings, since a cursor the
// interpreter built can be continued by compiled code. The runtime's functions
// are the reference for what each step does.

/// A walk over a list or a rank-1 tensor.
///
/// It counts elements rather than comparing against an end pointer: a
/// zero-sized element has its end pointer equal to its start. The count is
/// the current element's position, which an indexed `for` binds.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct StrideCursor {
    /// The current element.
    pub elem: *const u8,
    /// Bytes from one element to the next. A tensor's stride may stand for a
    /// negative one, so it is added with wrapping.
    pub stride: usize,
    /// The current element's position; equal to `len` is done.
    pub index: Index,
    /// How many elements the walk visits.
    pub len: Index,
}

/// A walk over the rows of a tensor of rank above 1.
///
/// The current row is a view held in the cursor, the same view a borrowed
/// `t[i]?` builds: capacity zero, aliasing the parent's buffer, its shape
/// and strides one past the parent's.
#[repr(C)]
pub struct RowCursor {
    /// The current row.
    pub view: Tensor,
    /// Elements from one row to the next: the parent's first stride.
    pub stride: Index,
    /// The current row's position; equal to `len` is done.
    pub index: Index,
    /// How many rows the walk visits.
    pub len: Index,
}

/// A walk over a set's elements or a map's entries, in order.
///
/// It follows the chain through the leaves, and is done when the chain
/// ends; an empty collection has no root and is done from the start. Begin
/// fills in the strides and the leaf offsets from the descriptor, so advance
/// needs nothing but the cursor: within a leaf it steps by the strides, and at
/// the end of one it follows `next_leaf_offset` to the next, reading that
/// leaf's `len` from its header.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TreeCursor {
    /// The current leaf; null is done.
    pub leaf: *const u8,
    /// The current key; a set's element.
    pub elem: *const u8,
    /// A map's current value; null for a set, and it stays null.
    pub value: *const u8,
    /// Bytes from one key to the next within a leaf.
    pub elem_stride: usize,
    /// Bytes from one value to the next within a leaf; zero for a set.
    pub value_stride: usize,
    /// The current key's slot within the leaf.
    pub slot: u32,
    /// How many keys the current leaf holds.
    pub leaf_len: u32,
    /// Where a leaf keeps its pointer to the next leaf.
    pub next_leaf_offset: u32,
    /// Where a leaf's keys start.
    pub keys_offset: u32,
    /// Where a leaf's values start; zero for a set.
    pub values_offset: u32,
}

// A tree cursor's advance reads a leaf's `len` at one offset for sets and maps
// alike.
const _: () = assert!(std::mem::offset_of!(SetNode, len) == std::mem::offset_of!(MapNode, len));

// The runtime keeps a set as a map whose values have no size, reading a set's
// header as a map's and its nodes as a map's.
const _: () = {
    assert!(std::mem::size_of::<Set>() == std::mem::size_of::<Map>());
    assert!(std::mem::offset_of!(Set, root) == std::mem::offset_of!(Map, root));
    assert!(std::mem::offset_of!(Set, len) == std::mem::offset_of!(Map, len));
    assert!(std::mem::offset_of!(SetNode, tag) == std::mem::offset_of!(MapNode, tag));
    assert!(std::mem::offset_of!(SetNode, skip) == std::mem::offset_of!(MapNode, skip));
    assert!(std::mem::size_of::<SetNode>() == std::mem::size_of::<MapNode>());
    assert!(SetNodeTag::Internal as u8 == MapNodeTag::Internal as u8);
    assert!(SetNodeTag::Leaf as u8 == MapNodeTag::Leaf as u8);
};

/// Where a set or map node keeps its `len`.
pub const TREE_NODE_LEN_OFFSET: usize = std::mem::offset_of!(SetNode, len);




// ## Special generic containers

// Option<T> has a tag (u8) followed by optional payload.
// Memory layout: tag (u8) + padding + payload of type T.
// - None (tag=1): no payload
// - Some (tag=2): payload of type T at offset align_up(1, align(T))
#[repr(C)]
pub struct Option /* <T> */ {
    pub tag: OptionTag,
    // Variable-sized data follows:
    // Some: value of type T at computed offset
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OptionTag {
    None = 1,
    Some = 2,
}

// Result<T> has a tag (u8) followed by payload space for max(T, Error).
// Memory layout: tag (u8) + padding + max(sizeof(T), sizeof(Error)) payload.
// - Ok (tag=1): payload contains value of type T at offset align_up(1, max(align(T), align(Error)))
// - Err (tag=2): payload contains Error at offset align_up(1, max(align(T), align(Error)))
#[repr(C)]
pub struct Result /* <T> */ {
    pub tag: ResultTag,
    // Variable-sized data follows:
    // Ok: value of type T at computed offset
    // Err: Error value at computed offset
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ResultTag {
    Ok = 1,
    Err = 2,
}

/// Computed layout information for ?T.
pub struct OptionLayout {
    pub size: u32,
    pub align: u32,
    pub tag_size: u32,
    pub payload_offset: u32,
}

/// Computed layout information for a !T. 
pub struct ResultLayout {
    pub size: u32,
    pub align: u32,
    pub tag_size: u32,
    pub payload_offset: u32,
}




// ## Dynamic types

// Encoding is described in anypack.
// Fields are pointers to preserve provenance through tagged pointer manipulation.
#[repr(C)]
pub struct Data {
    primary: *const (),
    secondary: *const (),
}

// Encoding is described in anypack.
// Fields are pointers to preserve provenance through tagged pointer manipulation.
#[repr(C)]
pub struct Error {
    primary: *const (),
    secondary: *const (),
}





// ## Type descriptors

#[repr(C)]
pub struct TyDesc {
    pub type_tag: TyTag,
    /// Facts about the type that let the runtime skip walking its values.
    ///
    /// In the padding after the tag, so a descriptor is no bigger for it. A
    /// clear bit only means the runtime does not know, and takes the general
    /// path, so a producer that leaves this zero is slow rather than wrong.
    pub flags: u8,
    pub size: u32,
    pub align: u32,
    pub type_info: TyInfo,
}

impl TyDesc {
    /// The value owns nothing: a bitwise copy of it is a clone, and destroying
    /// it does nothing. `IrType::is_copy`, carried to run time.
    pub const PLAIN: u8 = 1;

    /// The flags this descriptor's type has, worked out from its own form and
    /// the flags of its parts.
    ///
    /// For a producer to fill `flags` with once the descriptors it points to
    /// are built. The parts' flags are read, not worked out again, so this
    /// costs a step per part however deep the type is. A part whose producer
    /// left its flags clear makes this one clear too, which is slow rather
    /// than wrong.
    pub fn computed_flags(&self) -> u8 {
        if is_plain(self) { TyDesc::PLAIN } else { 0 }
    }
}

/// Whether a value of this type owns nothing, from its form and its parts'
/// flags.
fn is_plain(td: &TyDesc) -> bool {
    let component = |ptr: *const TyDesc| ptr.is_null() || unsafe { (*ptr).flags } & TyDesc::PLAIN != 0;
    match td.type_tag {
        TyTag::Bool | TyTag::U8 | TyTag::I8 | TyTag::U16 | TyTag::I16 | TyTag::U32
        | TyTag::I32 | TyTag::U64 | TyTag::I64 | TyTag::Index | TyTag::Offset
        | TyTag::F32 | TyTag::F64 | TyTag::Atom => true,
        TyTag::Int | TyTag::List | TyTag::String | TyTag::Map | TyTag::Set
        | TyTag::Tensor | TyTag::Table | TyTag::Data | TyTag::Error => false,
        // Not known until a call binds it. Instantiation works the flags of
        // what it builds out again.
        TyTag::Param => false,
        // The error side of a result is an `error`, which is boxed.
        TyTag::Result => false,
        TyTag::Option => component(unsafe { td.type_info.option.inner_tydesc }),
        TyTag::Term => component(unsafe { td.type_info.term.payload }),
        TyTag::Tuple => {
            let info = unsafe { td.type_info.tuple };
            (0..info.num_fields as usize).all(|i| component(unsafe { (*info.fields.add(i)).tydesc }))
        }
        TyTag::Struct => {
            let info = unsafe { td.type_info.struct_ };
            (0..info.num_fields as usize).all(|i| component(unsafe { (*info.fields.add(i)).tydesc }))
        }
        TyTag::Enum => {
            let info = unsafe { td.type_info.enum_ };
            (0..info.num_variants as usize).all(|i| component(unsafe { (*info.variants.add(i)).payload }))
        }
    }
}

/// The descriptor for a type that packs into a `data`'s own words.
///
/// A narrow scalar rides in a `data` as a tag and a value, with no descriptor
/// pointer beside it, so a value taken back out of one has none to give. These
/// are the descriptors it would have had. They are constants, not something
/// made up at run time: the size and alignment of `u8` are as fixed as its
/// name.
///
/// `None` for anything else, including the types that pack with their
/// descriptor already in hand.
pub fn packed_tydesc(tag: TyTag) -> core::option::Option<&'static TyDesc> {
    // A `TyDesc` holds a union of pointers, so it is not `Sync` and cannot be
    // a plain `static`. These are read-only and never point anywhere, so the
    // wrapper carries the promise rather than each one.
    struct Packed(TyDesc);
    // SAFETY: the union is read as `nothing` for every one of these, which
    // holds no pointer, and nothing writes to them.
    unsafe impl Sync for Packed {}

    macro_rules! desc {
        ($name:ident, $tag:expr, $size:expr) => {{
            static $name: Packed = Packed(TyDesc {
                type_tag: $tag,
                flags: TyDesc::PLAIN,
                size: $size,
                align: $size,
                type_info: TyInfo { nothing: TyInfoNothing { unused: 0 } },
            });
            &$name.0
        }};
    }
    core::option::Option::Some(match tag {
        TyTag::Bool => desc!(BOOL, TyTag::Bool, 1),
        TyTag::U8 => desc!(U8, TyTag::U8, 1),
        TyTag::I8 => desc!(I8, TyTag::I8, 1),
        TyTag::U16 => desc!(U16, TyTag::U16, 2),
        TyTag::I16 => desc!(I16, TyTag::I16, 2),
        TyTag::U32 => desc!(U32, TyTag::U32, 4),
        TyTag::I32 => desc!(I32, TyTag::I32, 4),
        TyTag::F32 => desc!(F32, TyTag::F32, 4),
        _ => return core::option::Option::None,
    })
}

/// The descriptor of `()`, the tuple of no fields.
///
/// The runtime keeps a set as a map whose values are this: no bytes, nothing
/// to clone or destroy, and every one equal to every other.
pub fn unit_tydesc() -> &'static TyDesc {
    // Not `Sync` for its union of pointers, as in `packed_tydesc`. Its one
    // pointer is a dangling one to no fields, never read.
    struct Unit(TyDesc);
    // SAFETY: nothing writes to it, and its fields pointer is read for no
    // fields at all.
    unsafe impl Sync for Unit {}
    static UNIT: Unit = Unit(TyDesc {
        type_tag: TyTag::Tuple,
        flags: TyDesc::PLAIN,
        size: 0,
        align: 1,
        type_info: TyInfo { tuple: TyInfoTuple { num_fields: 0, fields: std::ptr::NonNull::dangling().as_ptr() } },
    });
    &UNIT.0
}

/// An operator applied to values whose type only a descriptor says.
///
/// A generic bounded to `float` may add, subtract, multiply, divide and compare
/// its parameter, but which float it is is not known until the call. The
/// operation travels as one of these and the runtime reads the descriptor.
///
/// The numbering is the ABI: every backend passes it and the runtime reads it,
/// so it is written down once here rather than in each of them.
#[repr(u8)]
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum DynOp {
    Add = 0,
    Sub = 1,
    Mul = 2,
    Div = 3,
    Eq = 4,
    Ne = 5,
    Lt = 6,
    Le = 7,
    Gt = 8,
    Ge = 9,
    AddWrap = 10,
    SubWrap = 11,
    MulWrap = 12,
    AddSat = 13,
    SubSat = 14,
    MulSat = 15,
}

impl DynOp {
    pub fn from_code(code: u8) -> core::option::Option<DynOp> {
        core::option::Option::Some(match code {
            0 => DynOp::Add,
            1 => DynOp::Sub,
            2 => DynOp::Mul,
            3 => DynOp::Div,
            4 => DynOp::Eq,
            5 => DynOp::Ne,
            6 => DynOp::Lt,
            7 => DynOp::Le,
            8 => DynOp::Gt,
            9 => DynOp::Ge,
            10 => DynOp::AddWrap,
            11 => DynOp::SubWrap,
            12 => DynOp::MulWrap,
            13 => DynOp::AddSat,
            14 => DynOp::SubSat,
            15 => DynOp::MulSat,
            _ => return None,
        })
    }

    /// Whether the result is a bool rather than the operands' own type.
    pub fn gives_bool(&self) -> bool {
        matches!(self, DynOp::Eq | DynOp::Ne | DynOp::Lt | DynOp::Le | DynOp::Gt | DynOp::Ge)
    }
}

/// A constant every fixed-width integer has.
///
/// A literal has to be written at some type, and inside a generic the type is
/// not known where the literal is written. These are asked for by number and
/// made at whatever type the call site's descriptor names.
///
/// Numbered like `DynOp`, and for the same reason: the number is the ABI.
#[repr(u8)]
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum DynConst {
    Zero = 0,
    One = 1,
    MinValue = 2,
    MaxValue = 3,
}

impl DynConst {
    pub fn from_code(code: u8) -> core::option::Option<DynConst> {
        core::option::Option::Some(match code {
            0 => DynConst::Zero,
            1 => DynConst::One,
            2 => DynConst::MinValue,
            3 => DynConst::MaxValue,
            _ => return None,
        })
    }
}

/// A constant every float has.
///
/// The same bargain `DynConst` makes for the integers: a literal has to be
/// written at some type, and inside a generic the type is not known where the
/// literal is. These are asked for by number and made at whatever width the
/// call site's descriptor names.
///
/// Numbered like `DynOp`, and for the same reason: the number is the ABI.
#[repr(u8)]
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum DynFloatConst {
    Zero = 0,
    One = 1,
    Nan = 2,
    Infinity = 3,
    NegInfinity = 4,
    MinValue = 5,
    MaxValue = 6,
    MinPositive = 7,
    Epsilon = 8,
    Pi = 9,
    E = 10,
}

impl DynFloatConst {
    pub fn from_code(code: u8) -> core::option::Option<DynFloatConst> {
        core::option::Option::Some(match code {
            0 => DynFloatConst::Zero,
            1 => DynFloatConst::One,
            2 => DynFloatConst::Nan,
            3 => DynFloatConst::Infinity,
            4 => DynFloatConst::NegInfinity,
            5 => DynFloatConst::MinValue,
            6 => DynFloatConst::MaxValue,
            7 => DynFloatConst::MinPositive,
            8 => DynFloatConst::Epsilon,
            9 => DynFloatConst::Pi,
            10 => DynFloatConst::E,
            _ => return None,
        })
    }
}

/// A one-operand operation on a value whose type only a descriptor says.
///
/// Numbered like `DynOp`, and for the same reason: the number is the ABI.
#[repr(u8)]
#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum DynUnOp {
    Abs = 0,
    Sqrt = 1,
    Floor = 2,
    Ceil = 3,
    Round = 4,
    Trunc = 5,
    Fract = 6,
    Recip = 7,
    Signum = 8,
    Neg = 9,
    NegWrap = 10,
    NegSat = 11,
}

impl DynUnOp {
    pub fn from_code(code: u8) -> core::option::Option<DynUnOp> {
        core::option::Option::Some(match code {
            0 => DynUnOp::Abs,
            1 => DynUnOp::Sqrt,
            2 => DynUnOp::Floor,
            3 => DynUnOp::Ceil,
            4 => DynUnOp::Round,
            5 => DynUnOp::Trunc,
            6 => DynUnOp::Fract,
            7 => DynUnOp::Recip,
            8 => DynUnOp::Signum,
            9 => DynUnOp::Neg,
            10 => DynUnOp::NegWrap,
            11 => DynUnOp::NegSat,
            _ => return core::option::Option::None,
        })
    }
}

#[repr(u8)]
#[derive(Debug, PartialEq, Eq, Hash, Copy, Clone)]
pub enum TyTag {
    Bool = 0x01,

    U8 = 0x10,
    I8 = 0x11,
    U16 = 0x12,
    I16 = 0x13,
    U32 = 0x14,
    I32 = 0x15,
    U64 = 0x16,
    I64 = 0x17,
    Index = 0x18,
    Offset = 0x19,

    F32 = 0x20,
    F64 = 0x21,

    Int = 0x30,

    Tuple = 0x40,
    Struct = 0x41,
    Enum = 0x42,
    Atom = 0x43,
    Term = 0x44,

    List = 0x50,
    String = 0x51,
    Map = 0x52,
    Set = 0x53,
    Tensor = 0x54,
    Table = 0x55,

    Option = 0x60,
    Result = 0x61,

    Data = 0x70,
    Error = 0x71,

    /// A type parameter, in a template; see [`TyInfoParam`].
    Param = 0x80,
}

impl TyTag {
    /// Convert a raw tag byte, or `None` if it names no type.
    ///
    /// The discriminants are sparse, so most byte values are not tags.
    /// Transmuting one would be undefined behaviour.
    #[inline]
    pub fn from_u8(raw: u8) -> core::option::Option<TyTag> {
        let tag = match raw {
            0x01 => TyTag::Bool,

            0x10 => TyTag::U8,
            0x11 => TyTag::I8,
            0x12 => TyTag::U16,
            0x13 => TyTag::I16,
            0x14 => TyTag::U32,
            0x15 => TyTag::I32,
            0x16 => TyTag::U64,
            0x17 => TyTag::I64,
            0x18 => TyTag::Index,
            0x19 => TyTag::Offset,

            0x20 => TyTag::F32,
            0x21 => TyTag::F64,

            0x30 => TyTag::Int,

            0x40 => TyTag::Tuple,
            0x41 => TyTag::Struct,
            0x42 => TyTag::Enum,
            0x43 => TyTag::Atom,
            0x44 => TyTag::Term,

            0x50 => TyTag::List,
            0x51 => TyTag::String,
            0x52 => TyTag::Map,
            0x53 => TyTag::Set,
            0x54 => TyTag::Tensor,
            0x55 => TyTag::Table,

            0x60 => TyTag::Option,
            0x61 => TyTag::Result,

            0x70 => TyTag::Data,
            0x71 => TyTag::Error,

            0x80 => TyTag::Param,

            _ => return core::option::Option::None,
        };
        core::option::Option::Some(tag)
    }
}


#[repr(C)]
pub union TyInfo {
    // For scalars etc.
    pub nothing: TyInfoNothing,
    pub tuple: TyInfoTuple,
    pub struct_: TyInfoStruct,
    pub enum_: TyInfoEnum,
    pub list: TyInfoList,
    pub map: TyInfoMap,
    pub set: TyInfoSet,
    pub tensor: TyInfoTensor,
    pub table: TyInfoTable,
    pub option: TyInfoOption,
    pub result: TyInfoResult,
    pub atom: TyInfoAtom,
    pub term: TyInfoTerm,
    pub param: TyInfoParam,
}

/// The arm for a type that describes itself: a scalar, or a string.
///
/// Its `type_tag`, `size` and `align` say everything, so none of the other
/// arms applies and nothing ever reads this one. It exists because a union
/// has to be initialized by naming an arm -- `TyInfo {}` is not a thing you
/// can write -- and this is the honest name for having nothing to say.
///
/// The field is here so that the type is one C can express. A struct with no
/// members is a GNU extension rather than C, and this type crosses into C: the
/// AOT backend emits the matching union, and `datalove-rti` declares functions
/// taking a `TyDesc`. One byte costs nothing, the arm being the smallest in a
/// union whose size a pointer-bearing arm sets.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoNothing {
    pub unused: u8,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoTuple {
    pub num_fields: u32,
    pub fields: *const TyInfoTupleField,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoTupleField {
    pub offset: u32,
    pub tydesc: *const TyDesc,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoStruct {
    pub fields: *const TyInfoStructField,
    pub num_fields: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoStructField {
    pub name: *const u8,
    pub name_len: u32,
    pub offset: u32,
    pub tydesc: *const TyDesc,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoEnum {
    pub variants: *const TyInfoEnumVariant,
    pub num_variants: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoEnumVariant {
    pub name: *const u8,
    pub name_len: u32,
    pub offset: u32,
    pub payload: *const TyDesc,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoList {
    pub element_tydesc: *const TyDesc,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoMap {
    pub key_tydesc: *const TyDesc,
    pub value_tydesc: *const TyDesc,
    /// The layouts of the map's nodes, which follow from the key and value
    /// types. Kept here because every operation on a node needs them, and
    /// working them out again each time was a measurable share of a run.
    pub leaf: MapNodeLeafLayout,
    pub internal: MapNodeInternalLayout,
}

impl TyInfoMap {
    /// The map arm for a key and value type, its node layouts worked out.
    ///
    /// # Safety
    ///
    /// Both descriptors must be valid.
    pub unsafe fn new(key_tydesc: *const TyDesc, value_tydesc: *const TyDesc) -> TyInfoMap {
        let (key, value) = unsafe { (TyDescRef::from_ptr(key_tydesc), TyDescRef::from_ptr(value_tydesc)) };
        TyInfoMap {
            key_tydesc,
            value_tydesc,
            leaf: layout::compute_map_leaf_node_layout(key, value),
            internal: layout::compute_map_internal_node_layout(key),
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoSet {
    pub element_tydesc: *const TyDesc,
    /// The layouts of the set's nodes, as for a map.
    pub leaf: SetNodeLeafLayout,
    pub internal: SetNodeInternalLayout,
}

impl TyInfoSet {
    /// The set arm for an element type, its node layouts worked out.
    ///
    /// # Safety
    ///
    /// The descriptor must be valid.
    pub unsafe fn new(element_tydesc: *const TyDesc) -> TyInfoSet {
        let element = unsafe { TyDescRef::from_ptr(element_tydesc) };
        TyInfoSet {
            element_tydesc,
            leaf: layout::compute_set_leaf_node_layout(element),
            internal: layout::compute_set_internal_node_layout(element),
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoTensor {
    pub element_tydesc: *const TyDesc,
    pub rank: u32,
}

/// Type information for Table.
///
/// Column type descriptors determine the data layout. Column names
/// are compile-time only and not stored at runtime.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoTable {
    pub num_columns: u32,
    pub columns: *const TyInfoTableColumn,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoTableColumn {
    pub name: *const u8,
    pub name_len: u32,
    pub tydesc: *const TyDesc,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoOption {
    pub inner_tydesc: *const TyDesc,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoResult {
    pub ok_tydesc: *const TyDesc,
}

/// Type information for Atom (named zero-sized type).
#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoAtom {
    pub name: *const u8,
    pub name_len: u32,
}

/// Type information for Term (named wrapper around a payload type).
#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoTerm {
    pub name: *const u8,
    pub name_len: u32,
    pub payload: *const TyDesc,
}

/// Type information for a type parameter, standing in a template.
///
/// A generic is compiled once whatever its type parameters are bound to, so
/// the descriptor of a type it writes in terms of them, like `(T, u32)`, is
/// not known until a call. The compiler emits a template instead: the static
/// descriptor of that type with one of these wherever a parameter stood, and
/// the runtime instantiates it against the descriptors the call was handed
/// (`dtlv_rti_tydesc_instantiate`). Everything else the descriptor holds --
/// field and variant names, and the shape around the parameters -- comes from
/// the template as written.
///
/// A template is never the descriptor of a value. Its `size` and `align` are
/// meaningless wherever a parameter is inside it, and nothing but
/// instantiation reads one.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct TyInfoParam {
    /// The parameter's position in the generic's declaration.
    pub index: u32,
}

#[cfg(kani)]
mod kani_proofs {
    //! Bounded proofs of what a B-tree node's string prefixes say of the
    //! strings; see botdocs/kani.md.

    use super::*;

    /// Two strings whose prefixes differ order as their prefixes do, which
    /// is what lets a search order a key by its prefix alone.
    ///
    /// Strings to nine bytes, one past a prefix, so that a byte a prefix
    /// leaves out is among those that differ.
    #[kani::proof]
    #[kani::unwind(10)]
    fn prefixes_order_as_their_strings() {
        let a: [u8; 9] = kani::any();
        let b: [u8; 9] = kani::any();
        let a_len: usize = kani::any();
        let b_len: usize = kani::any();
        kani::assume(a_len <= 9 && b_len <= 9);
        let (a, b) = (&a[..a_len], &b[..b_len]);
        if string_prefix(a) < string_prefix(b) {
            assert!(a < b);
        }
    }

    /// The same of the prefixes a node keeps after a skip, of two strings
    /// that share the bytes skipped.
    #[kani::proof]
    #[kani::unwind(12)]
    fn prefixes_after_a_skip_order_as_their_strings() {
        let a: [u8; 11] = kani::any();
        let b: [u8; 11] = kani::any();
        let (a_len, b_len, skip): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
        kani::assume(a_len <= 11 && b_len <= 11 && skip <= 2 && skip <= a_len && skip <= b_len);
        let (a, b) = (&a[..a_len], &b[..b_len]);
        kani::assume(a[..skip] == b[..skip]);
        if string_prefix(&a[skip..]) < string_prefix(&b[skip..]) {
            assert!(a < b);
        }
    }

    /// Every string between two others shares their common prefix, which is
    /// what lets a node skip it: a search brings a node only keys between the
    /// separators on either side of it, and keeps only such keys in it.
    #[kani::proof]
    #[kani::unwind(6)]
    fn strings_between_two_share_their_common_prefix() {
        let lo: [u8; 4] = kani::any();
        let hi: [u8; 4] = kani::any();
        let x: [u8; 4] = kani::any();
        let (lo_len, hi_len, x_len): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
        kani::assume(lo_len <= 4 && hi_len <= 4 && x_len <= 4);
        let (lo, hi, x) = (&lo[..lo_len], &hi[..hi_len], &x[..x_len]);
        kani::assume(lo <= x && x < hi);
        let n = common_prefix_len(lo, hi);
        assert!(x.len() >= n && x[..n] == lo[..n]);
    }
}
