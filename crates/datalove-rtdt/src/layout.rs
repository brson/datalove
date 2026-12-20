//! Layout computation for datalit runtime types.

use crate::*;
use std::option::Option;

/// Align a value up to the given alignment.
///
/// Alignment must be a power of 2. Panics if the result does not fit a
/// `u32`, as every layout function here does: see `mul_bytes`.
#[inline]
pub fn align_up(value: u32, align: u32) -> u32 {
    checked_align_up(value, align).unwrap_or_else(|| too_large())
}

/// Align a value up, or `None` if the result does not fit a `u32`.
#[inline]
pub fn checked_align_up(value: u32, align: u32) -> Option<u32> {
    Some(value.checked_add(align - 1)? & !(align - 1))
}

/// Multiply two byte counts of a layout, panicking past `u32::MAX`.
///
/// Sizes and offsets are `u32`s, so a value or node larger than that cannot
/// be laid out at all. Wrapping instead would lay it out short, and a write
/// to its last part would land past its end.
#[inline]
fn mul_bytes(a: u32, b: u32) -> u32 {
    a.checked_mul(b).unwrap_or_else(|| too_large())
}

#[cold]
fn too_large() -> ! {
    panic!("a layout larger than {} bytes, the most a size can say", u32::MAX)
}

/// Size and alignment of a value, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeLayout {
    pub size: u32,
    pub align: u32,
}

/// The layout of a sum: its size and alignment, and where its payload starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SumLayout {
    pub layout: TypeLayout,
    pub payload_offset: u32,
}

/// The size of an enum's discriminant, a `u32`, which is also its alignment.
pub const ENUM_DISCRIMINANT_SIZE: u32 = 4;

/// The size of the tag of a `?T` or `!T`, a `u8`.
pub const TAG_SIZE: u32 = 1;

/// The layout of the error a `!T` carries in its `Err` arm.
pub const ERROR_LAYOUT: TypeLayout = TypeLayout {
    size: std::mem::size_of::<Error>() as u32,
    align: std::mem::align_of::<Error>() as u32,
};

/// Compute the payload offset for an Option<T> type.
///
/// The payload starts after the tag (u8), aligned to the inner type's alignment.
#[inline]
pub fn option_payload_offset(inner_align: u32) -> u32 {
    align_up(TAG_SIZE, inner_align)
}

/// Compute the payload offset for an enum variant, given the payload's
/// alignment.
///
/// The payload starts after the u32 discriminant, aligned to the payload.
#[inline]
pub fn enum_payload_offset(payload_align: u32) -> u32 {
    align_up(ENUM_DISCRIMINANT_SIZE, payload_align)
}

/// Compute the payload offset for a Result<T> type.
///
/// The payload starts after the tag (u8), aligned to the maximum of
/// the ok type's alignment and the error alignment.
#[inline]
pub fn result_payload_offset(ok_align: u32) -> u32 {
    align_up(TAG_SIZE, ok_align.max(ERROR_LAYOUT.align))
}

/// Lay out parts in order, each at the first offset past the last that its
/// alignment allows.
///
/// This is the layout of a tuple or struct, and the C rule: `place` is given
/// each part's offset in turn, and the whole is aligned to its most aligned
/// part, at least 1, and sized to end on that alignment.
pub fn sequence_layout(parts: impl IntoIterator<Item = TypeLayout>, place: impl FnMut(u32)) -> TypeLayout {
    checked_sequence_layout(parts, place).unwrap_or_else(|| too_large())
}

/// Lay out parts as `sequence_layout` does, or `None` if the whole does not
/// fit a `u32`.
///
/// `place` may have been given the offsets of some of the parts by then.
pub fn checked_sequence_layout(
    parts: impl IntoIterator<Item = TypeLayout>,
    mut place: impl FnMut(u32),
) -> Option<TypeLayout> {
    let mut offset = 0u32;
    let mut align = 1u32;
    for part in parts {
        offset = checked_align_up(offset, part.align)?;
        place(offset);
        offset = offset.checked_add(part.size)?;
        align = align.max(part.align);
    }
    Some(TypeLayout { size: checked_align_up(offset, align)?, align })
}

/// Lay out `count` values of layout `elem` one after another, as the
/// runtime reads a list's, a tensor's or a table's buffer.
///
/// A value's size is already a multiple of its alignment, so each element
/// starts `elem.size` bytes after the last, and the whole is aligned as one
/// element is. Panics past `u32::MAX`, as the other layouts do.
pub fn array_layout(elem: TypeLayout, count: u32) -> TypeLayout {
    debug_assert!(elem.size & (elem.align - 1) == 0, "a size of {} at an alignment of {}", elem.size, elem.align);
    TypeLayout { size: mul_bytes(elem.size, count), align: elem.align }
}

/// Lay out an enum: a `u32` discriminant, then room for its largest payload.
///
/// The shared payload offset is the one the most aligned payload needs; a
/// variant's own payload sits at `enum_payload_offset` of its alignment,
/// which is no later.
pub fn enum_layout_of(payloads: impl IntoIterator<Item = TypeLayout>) -> SumLayout {
    let mut size = 0u32;
    let mut align = ENUM_DISCRIMINANT_SIZE;
    for payload in payloads {
        size = size.max(payload.size);
        align = align.max(payload.align);
    }
    tagged_layout(ENUM_DISCRIMINANT_SIZE, TypeLayout { size, align })
}

/// Lay out a `?T`: a tag byte, then the payload.
pub fn option_layout_of(inner: TypeLayout) -> SumLayout {
    tagged_layout(TAG_SIZE, inner)
}

/// Lay out a `!T`: a tag byte, then room for the larger of the ok value and
/// the error, at the alignment of the more aligned.
pub fn result_layout_of(ok: TypeLayout) -> SumLayout {
    tagged_layout(TAG_SIZE, TypeLayout {
        size: ok.size.max(ERROR_LAYOUT.size),
        align: ok.align.max(ERROR_LAYOUT.align),
    })
}

/// A tag of `tag_size` bytes followed by a payload, as one sequence.
fn tagged_layout(tag_size: u32, payload: TypeLayout) -> SumLayout {
    let tag = TypeLayout { size: tag_size, align: 1 };
    let mut payload_offset = 0;
    let layout = sequence_layout([tag, payload], |offset| payload_offset = offset);
    SumLayout { layout, payload_offset }
}

/// The size and alignment a descriptor gives a value.
fn layout_of_tydesc(tydesc: TyDescRef) -> TypeLayout {
    TypeLayout { size: tydesc.size(), align: tydesc.align() }
}

/// Compute the memory layout for a tuple type.
pub fn compute_tuple_layout(tydesc: TyDescRef) -> TupleLayout {
    debug_assert_eq!(tydesc.type_tag(), TyTag::Tuple);
    let mut field_offsets = Vec::with_capacity(tydesc.tuple_info().num_fields() as usize);
    let fields = tydesc.iter_tuple_fields().map(|field| layout_of_tydesc(field.tydesc()));
    let TypeLayout { size, align } = sequence_layout(fields, |offset| field_offsets.push(offset));
    TupleLayout { size, align, field_offsets }
}

/// Compute the memory layout for a struct type, which is a tuple's.
pub fn compute_struct_layout(tydesc: TyDescRef) -> StructLayout {
    debug_assert_eq!(tydesc.type_tag(), TyTag::Struct);
    let mut field_offsets = Vec::with_capacity(tydesc.struct_info().num_fields() as usize);
    let fields = tydesc.iter_struct_fields().map(|field| layout_of_tydesc(field.tydesc()));
    let TypeLayout { size, align } = sequence_layout(fields, |offset| field_offsets.push(offset));
    StructLayout { size, align, field_offsets }
}

/// Compute the memory layout for an enum type.
///
/// A variant without a payload is given an offset of 0.
pub fn compute_enum_layout(tydesc: TyDescRef) -> EnumLayout {
    debug_assert_eq!(tydesc.type_tag(), TyTag::Enum);
    let payloads = || tydesc.iter_enum_variants().filter_map(|variant| variant.payload()).map(layout_of_tydesc);
    let SumLayout { layout, payload_offset } = enum_layout_of(payloads());
    let variant_offsets = tydesc.iter_enum_variants().map(|variant| {
        variant.payload().map_or(0, |payload| enum_payload_offset(payload.align()))
    }).collect();
    EnumLayout {
        size: layout.size,
        align: layout.align,
        discriminant_size: ENUM_DISCRIMINANT_SIZE,
        payload_offset,
        variant_offsets,
    }
}

/// Compute the memory layout for an Option<T> type.
#[inline]
pub fn compute_option_layout(tydesc: TyDescRef) -> OptionLayout {
    debug_assert_eq!(tydesc.type_tag(), TyTag::Option);
    let SumLayout { layout, payload_offset } = option_layout_of(layout_of_tydesc(tydesc.option_inner_ty()));
    OptionLayout { size: layout.size, align: layout.align, tag_size: TAG_SIZE, payload_offset }
}

/// Compute the memory layout for a Result<T> type.
#[inline]
pub fn compute_result_layout(tydesc: TyDescRef) -> ResultLayout {
    debug_assert_eq!(tydesc.type_tag(), TyTag::Result);
    let SumLayout { layout, payload_offset } = result_layout_of(layout_of_tydesc(tydesc.result_ok_ty()));
    ResultLayout { size: layout.size, align: layout.align, tag_size: TAG_SIZE, payload_offset }
}

/// The largest request the runtime allocator serves from its size classes.
///
/// The classes are the powers of two from 8 bytes to this; anything larger,
/// or aligned past a page, is mapped on its own. The allocator
/// (`datalove-rt/src/c/impls/alloc.rs`) takes its classes from here, so that
/// `alloc_block_size` and it agree.
pub const ALLOC_MAX_CLASS: u32 = 128 * 1024;

/// The page size the runtime allocator maps by.
pub const ALLOC_PAGE_SIZE: u32 = 4096;

/// How many bytes the runtime allocator sets aside for a request of `size`
/// bytes aligned to `align`: the request's size class, or for a request too
/// large for the classes, its size to the next page.
///
/// A request aligned past a page is given only what it asked for here. The
/// allocator maps more than that, to find an aligned address within it, but
/// how much of the excess follows that address depends on where the mapping
/// landed.
pub fn alloc_block_size(size: u32, align: u32) -> u64 {
    let request = size.max(align).max(8);
    if align > ALLOC_PAGE_SIZE {
        size as u64
    } else if request <= ALLOC_MAX_CLASS {
        request.next_power_of_two() as u64
    } else {
        (size as u64).next_multiple_of(ALLOC_PAGE_SIZE as u64)
    }
}

/// A node layout's size and alignment, for `fill_block` to fit it by.
trait NodeLayout: Copy {
    fn size_align(&self) -> (u32, u32);
}

impl NodeLayout for MapNodeLeafLayout {
    fn size_align(&self) -> (u32, u32) { (self.size, self.align) }
}

impl NodeLayout for SetNodeLeafLayout {
    fn size_align(&self) -> (u32, u32) { (self.size, self.align) }
}

impl NodeLayout for MapNodeInternalLayout {
    fn size_align(&self) -> (u32, u32) { (self.size, self.align) }
}

impl NodeLayout for SetNodeInternalLayout {
    fn size_align(&self) -> (u32, u32) { (self.size, self.align) }
}

/// The layout of the leaf with the most room, no fewer than
/// `NODE_BASE_CAPACITY` entries and no more than `NODE_MAX_CAPACITY`, that
/// fits in the allocator block a leaf of `NODE_BASE_CAPACITY` takes.
///
/// Eleven entries rarely fill their block: a `{u32: u32}`'s leaf of eleven is
/// 104 bytes, in a block of 128, which holds twelve. Growing a node only
/// into room it already had costs no memory, and a map of them takes fewer.
///
/// Internal nodes are fitted only where their keys are `NodeKeys::Lanes`, and
/// to a block of their own; see `map_internal_node_layout`.
///
/// `at` lays out a node of the given capacity, or gives `None` if that does
/// not fit a `u32`. Panics if the base capacity does not.
fn fill_block<L: NodeLayout>(at: impl Fn(u32) -> Option<L>) -> L {
    let base = at(NODE_BASE_CAPACITY).unwrap_or_else(|| too_large());
    let (size, align) = base.size_align();
    fill_block_to(at, alloc_block_size(size, align))
}

/// The layout with the most room, no fewer than `NODE_BASE_CAPACITY` entries
/// and no more than `NODE_MAX_CAPACITY`, that fits in `block` bytes, or of
/// `NODE_BASE_CAPACITY` if none larger does.
fn fill_block_to<L: NodeLayout>(at: impl Fn(u32) -> Option<L>, block: u64) -> L {
    let mut best = at(NODE_BASE_CAPACITY).unwrap_or_else(|| too_large());
    for capacity in NODE_BASE_CAPACITY + 1..=NODE_MAX_CAPACITY {
        match at(capacity) {
            Some(layout) if layout.size_align().0 as u64 <= block => best = layout,
            _ => break,
        }
    }
    best
}

/// How a node's keys are searched, which decides what the node keeps beside
/// them and how many an internal node has room for.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum NodeKeys {
    /// One at a time, in order, by the key type's own comparison.
    Compared,
    /// Strings, each with a prefix in an array before the keys,
    /// `string_prefix`.
    ///
    /// A string's bytes are out of line, and a search that compared them
    /// would load from another cache line for each key it passed. Comparing
    /// prefixes reads the node alone, and the bytes only where two prefixes
    /// tie.
    Prefixed,
    /// Integers of four or eight bytes, which a search counts the keys less
    /// than its probe of, without a branch on any of them; the runtime's
    /// `btree_lanes`. Four-byte keys are counted a vector of
    /// `NODE_LANE_BYTES` at a time, over every slot of the node.
    ///
    /// The keys take a whole number of vectors, so that such a count reads
    /// only the node's own keys, and an internal node is fitted to a block of
    /// `NODE_LANES_INTERNAL_BLOCK` bytes, since a search pays little for each
    /// key it counts and much for each level it descends.
    Lanes,
}

/// How a node searches keys of the type `key_tydesc` describes.
pub fn node_keys(key_tydesc: TyDescRef) -> NodeKeys {
    match key_tydesc.type_tag() {
        TyTag::String => NodeKeys::Prefixed,
        TyTag::U32 | TyTag::I32 | TyTag::U64 | TyTag::I64 | TyTag::Index | TyTag::Offset => NodeKeys::Lanes,
        _ => NodeKeys::Compared,
    }
}

/// Compute the memory layout for a Map internal node.
///
/// Internal node layout:
/// 1. tag (u8) - MapNodeTag::Internal
/// 2. padding to align len
/// 3. len (u32) - actual keys currently stored (0 <= len <= capacity)
/// 4. prefixes[capacity] array, if `NodeKeys::Prefixed`
/// 5. padding to align keys array
/// 6. keys[capacity] array, padded to whole vectors if `NodeKeys::Lanes`
/// 7. padding to align child_ptrs array
/// 8. child_ptrs[capacity+1] array
///
/// The capacity is as `map_internal_node_layout` chooses.
pub fn compute_map_internal_node_layout(
    key_tydesc: TyDescRef,
) -> MapNodeInternalLayout {
    map_internal_node_layout(key_tydesc.size(), key_tydesc.align(), node_keys(key_tydesc))
}

/// The same, from the key's size and alignment and how it is searched, for a
/// producer that writes descriptors out rather than holding them.
///
/// An internal node of keys searched one at a time keeps `NODE_BASE_CAPACITY`
/// and is not fitted to its block as a leaf is. A lookup scans the keys of
/// every internal node on its way down, and twenty `string` keys where there
/// were eleven cost `benchvs/wordfreq` 4% of its cycles under the JIT.
/// Internal nodes are a tenth of a tree's nodes or fewer, so filling them
/// saved little memory to pay that for. Keys searched in lanes are compared
/// a vector at a time, so that more of them cost a search little and save it
/// levels; their internal nodes are fitted to `NODE_LANES_INTERNAL_BLOCK`.
pub fn map_internal_node_layout(key_size: u32, key_align: u32, keys: NodeKeys) -> MapNodeInternalLayout {
    let at = |capacity| map_internal_node_layout_at(capacity, key_size, key_align, keys);
    match keys {
        NodeKeys::Lanes => fill_block_to(at, NODE_LANES_INTERNAL_BLOCK as u64),
        NodeKeys::Compared | NodeKeys::Prefixed => at(NODE_BASE_CAPACITY).unwrap_or_else(|| too_large()),
    }
}

/// A map's internal node with room for `capacity` keys, or `None` if it is
/// larger than a `u32` can say.
pub fn map_internal_node_layout_at(capacity: u32, key_size: u32, key_align: u32, keys: NodeKeys) -> Option<MapNodeInternalLayout> {
    let InternalParts { prefixes_offset, keys_offset, child_ptrs_offset, size, align } =
        internal_node_parts(capacity, key_size, key_align, keys)?;
    Some(MapNodeInternalLayout { size, align, keys_offset, prefixes_offset, child_ptrs_offset, capacity })
}

/// Compute the memory layout for a Map leaf node.
///
/// Leaf node layout:
/// 1. tag (u8) - MapNodeTag::Leaf
/// 2. padding to align len
/// 3. len (u32) - actual key-value pairs currently stored (0 <= len <= capacity)
/// 4. next_leaf (*const MapNode) - pointer to next leaf in chain
/// 5. prefixes[capacity] array, if `NodeKeys::Prefixed`
/// 6. padding to align keys array
/// 7. keys[capacity] array, padded to whole vectors if `NodeKeys::Lanes`
/// 8. padding to align values array
/// 9. values[capacity] array
///
/// The capacity is as `fill_block` chooses.
pub fn compute_map_leaf_node_layout(
    key_tydesc: TyDescRef,
    value_tydesc: TyDescRef,
) -> MapNodeLeafLayout {
    map_leaf_node_layout(
        key_tydesc.size(), key_tydesc.align(), node_keys(key_tydesc), value_tydesc.size(), value_tydesc.align())
}

/// The same, from sizes and alignments and how the key is searched.
pub fn map_leaf_node_layout(key_size: u32, key_align: u32, keys: NodeKeys, value_size: u32, value_align: u32) -> MapNodeLeafLayout {
    fill_block(|capacity| map_leaf_node_layout_at(capacity, key_size, key_align, keys, value_size, value_align))
}

/// A map's leaf node with room for `capacity` entries, or `None` if it is
/// larger than a `u32` can say.
pub fn map_leaf_node_layout_at(
    capacity: u32,
    key_size: u32,
    key_align: u32,
    keys: NodeKeys,
    value_size: u32,
    value_align: u32,
) -> Option<MapNodeLeafLayout> {
    let LeafKeys { next_leaf_offset, prefixes_offset, keys_offset, keys_end, align } =
        leaf_node_keys(capacity, key_size, key_align, keys)?;

    let values_offset = checked_align_up(keys_end, value_align)?;
    let values_end = values_offset.checked_add(value_size.checked_mul(capacity)?)?;

    let align = align.max(value_align);
    let size = checked_align_up(values_end, align)?;

    Some(MapNodeLeafLayout { size, align, next_leaf_offset, keys_offset, prefixes_offset, values_offset, capacity })
}

/// Compute the memory layout for a Set internal node, which is laid out as a
/// map's, and as a map's is given room.
pub fn compute_set_internal_node_layout(
    key_tydesc: TyDescRef,
) -> SetNodeInternalLayout {
    set_internal_node_layout(key_tydesc.size(), key_tydesc.align(), node_keys(key_tydesc))
}

/// The same, from the element's size and alignment and how it is searched.
pub fn set_internal_node_layout(key_size: u32, key_align: u32, keys: NodeKeys) -> SetNodeInternalLayout {
    let at = |capacity| set_internal_node_layout_at(capacity, key_size, key_align, keys);
    match keys {
        NodeKeys::Lanes => fill_block_to(at, NODE_LANES_INTERNAL_BLOCK as u64),
        NodeKeys::Compared | NodeKeys::Prefixed => at(NODE_BASE_CAPACITY).unwrap_or_else(|| too_large()),
    }
}

/// A set's internal node with room for `capacity` keys, or `None` if it is
/// larger than a `u32` can say.
pub fn set_internal_node_layout_at(capacity: u32, key_size: u32, key_align: u32, keys: NodeKeys) -> Option<SetNodeInternalLayout> {
    let InternalParts { prefixes_offset, keys_offset, child_ptrs_offset, size, align } =
        internal_node_parts(capacity, key_size, key_align, keys)?;
    Some(SetNodeInternalLayout { size, align, keys_offset, prefixes_offset, child_ptrs_offset, capacity })
}

/// Compute the memory layout for a Set leaf node.
///
/// Leaf node layout:
/// 1. tag (u8) - SetNodeTag::Leaf
/// 2. padding to align len
/// 3. len (u32) - actual elements currently stored (0 <= len <= capacity)
/// 4. next_leaf (*const SetNode) - pointer to next leaf in chain
/// 5. prefixes[capacity] array, if `NodeKeys::Prefixed`
/// 6. padding to align keys array
/// 7. keys[capacity] array (set elements), padded to whole vectors if
///    `NodeKeys::Lanes`
///
/// The capacity is as `fill_block` chooses.
pub fn compute_set_leaf_node_layout(
    key_tydesc: TyDescRef,
) -> SetNodeLeafLayout {
    set_leaf_node_layout(key_tydesc.size(), key_tydesc.align(), node_keys(key_tydesc))
}

/// The same, from the element's size and alignment and how it is searched.
pub fn set_leaf_node_layout(key_size: u32, key_align: u32, keys: NodeKeys) -> SetNodeLeafLayout {
    fill_block(|capacity| set_leaf_node_layout_at(capacity, key_size, key_align, keys))
}

/// A set's leaf node with room for `capacity` elements, or `None` if it is
/// larger than a `u32` can say.
pub fn set_leaf_node_layout_at(capacity: u32, key_size: u32, key_align: u32, keys: NodeKeys) -> Option<SetNodeLeafLayout> {
    let LeafKeys { next_leaf_offset, prefixes_offset, keys_offset, keys_end, align } =
        leaf_node_keys(capacity, key_size, key_align, keys)?;
    let size = checked_align_up(keys_end, align)?;
    Some(SetNodeLeafLayout { size, align, next_leaf_offset, keys_offset, prefixes_offset, capacity })
}

/// The alignment of a node's header: the pointers in it, which are aligned
/// at least as much as its `u32` length.
const NODE_HEADER_ALIGN: u32 = std::mem::align_of::<*const u8>() as u32;

/// Where a node's keys start: after the tag (u8) and the length (u32 at a
/// 4-byte offset), which a node of either kind begins with.
const NODE_LEN_END: u32 = 8;

/// The size and alignment of one of a node's key prefixes, a `u64`.
const PREFIX_SIZE: u32 = 8;

/// An internal node's parts, of either collection.
struct InternalParts {
    prefixes_offset: u32,
    keys_offset: u32,
    child_ptrs_offset: u32,
    size: u32,
    align: u32,
}

/// Where an internal node's prefixes, keys and children go, of either
/// collection.
fn internal_node_parts(capacity: u32, key_size: u32, key_align: u32, keys: NodeKeys) -> Option<InternalParts> {
    let ptr_size = std::mem::size_of::<*const u8>() as u32;

    let (prefixes_offset, prefixes_end, align) = node_prefixes(NODE_LEN_END, capacity, keys)?;
    let keys_offset = checked_align_up(prefixes_end, key_align)?;
    let keys_end = keys_offset.checked_add(node_keys_size(capacity, key_size, keys)?)?;

    // One more child than keys.
    let child_ptrs_offset = checked_align_up(keys_end, NODE_HEADER_ALIGN)?;
    let children_end = child_ptrs_offset.checked_add(ptr_size.checked_mul(capacity.checked_add(1)?)?)?;

    let align = align.max(key_align);
    let size = checked_align_up(children_end, align)?;
    Some(InternalParts { prefixes_offset, keys_offset, child_ptrs_offset, size, align })
}

/// A leaf's next-leaf pointer, prefixes and keys, of either collection, and
/// the alignment they need.
struct LeafKeys {
    next_leaf_offset: u32,
    prefixes_offset: u32,
    keys_offset: u32,
    keys_end: u32,
    align: u32,
}

/// Where a leaf's next-leaf pointer, prefixes and keys go.
fn leaf_node_keys(capacity: u32, key_size: u32, key_align: u32, keys: NodeKeys) -> Option<LeafKeys> {
    let ptr_size = std::mem::size_of::<*const u8>() as u32;
    let next_leaf_offset = checked_align_up(NODE_LEN_END, NODE_HEADER_ALIGN)?;
    let (prefixes_offset, prefixes_end, align) = node_prefixes(next_leaf_offset + ptr_size, capacity, keys)?;
    let keys_offset = checked_align_up(prefixes_end, key_align)?;
    let keys_end = keys_offset.checked_add(node_keys_size(capacity, key_size, keys)?)?;
    Some(LeafKeys { next_leaf_offset, prefixes_offset, keys_offset, keys_end, align: align.max(key_align) })
}

/// A node's prefixes, after its header ends at `header_end`: their offset,
/// or 0 for a node without them, where they end, and the alignment the
/// header and they need.
fn node_prefixes(header_end: u32, capacity: u32, keys: NodeKeys) -> Option<(u32, u32, u32)> {
    if keys != NodeKeys::Prefixed {
        return Some((0, header_end, NODE_HEADER_ALIGN));
    }
    let offset = checked_align_up(header_end, PREFIX_SIZE)?;
    let end = offset.checked_add(PREFIX_SIZE.checked_mul(capacity)?)?;
    Some((offset, end, NODE_HEADER_ALIGN.max(PREFIX_SIZE)))
}

/// The bytes a node's keys take: `capacity` of them, and for
/// `NodeKeys::Lanes` as many more as make whole vectors of `NODE_LANE_BYTES`.
fn node_keys_size(capacity: u32, key_size: u32, keys: NodeKeys) -> Option<u32> {
    let size = key_size.checked_mul(capacity)?;
    match keys {
        NodeKeys::Lanes => checked_align_up(size, NODE_LANE_BYTES),
        NodeKeys::Compared | NodeKeys::Prefixed => Some(size),
    }
}

/// Align a usize value up to the given alignment.
#[inline]
fn align_up_usize(value: usize, align: u32) -> usize {
    let a = align as usize;
    value.checked_add(a - 1).expect("table data size overflow") & !(a - 1)
}

/// Compute byte offset of a column within a table's data allocation.
///
/// Iterates through prior columns, accumulating their aligned sizes.
#[inline]
pub fn table_column_offset(
    column_tydescs: &[&TyDesc],
    column_index: usize,
    capacity: IndexRepr,
) -> usize {
    let columns: Vec<(u32, u32)> = column_tydescs.iter().map(|tydesc| (tydesc.size, tydesc.align)).collect();
    table_column_offset_of(&columns, column_index, capacity)
}

/// The same, from each column's element size and alignment, for a reader
/// that knows the column types and holds no descriptors.
#[inline]
pub fn table_column_offset_of(
    columns: &[(u32, u32)],
    column_index: usize,
    capacity: IndexRepr,
) -> usize {
    let mut offset = 0usize;
    for (size, align) in &columns[..column_index] {
        offset = align_up_usize(offset, *align);
        offset += (*size as usize) * (capacity as usize);
    }
    align_up_usize(offset, columns[column_index].1)
}

/// Compute total allocation size for a table's data.
///
/// Panics if the total exceeds `u32::MAX`. The allocator takes sizes as `u32`,
/// so a larger table cannot be allocated at all; truncating here would instead
/// allocate a short buffer and let the caller write past it.
#[inline]
pub fn table_data_allocation_size(
    column_tydescs: &[&TyDesc],
    capacity: IndexRepr,
) -> u32 {
    if column_tydescs.is_empty() || capacity == 0 {
        return 0;
    }
    let mut offset = 0usize;
    let mut max_align = 1u32;
    for tydesc in column_tydescs {
        offset = align_up_usize(offset, tydesc.align);
        let column_bytes = (tydesc.size as usize)
            .checked_mul(capacity as usize)
            .expect("table column size overflow");
        offset = offset.checked_add(column_bytes)
            .expect("table data size overflow");
        max_align = max_align.max(tydesc.align);
    }
    let total = align_up_usize(offset, max_align);
    u32::try_from(total).unwrap_or_else(|_| {
        panic!("table data of {} bytes exceeds the {} byte maximum", total, u32::MAX)
    })
}

/// Compute required alignment for a table's data allocation.
#[inline]
pub fn table_data_alignment(column_tydescs: &[&TyDesc]) -> u32 {
    column_tydescs.iter().map(|td| td.align).max().unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_tydesc(size: u32, align: u32) -> TyDesc {
        TyDesc {
            type_tag: TyTag::U8,
            flags: 0,
            size,
            align,
            type_info: TyInfo {
                nothing: TyInfoNothing { unused: 0 },
            },
        }
    }

    // table_column_offset tests

    #[test]
    fn test_table_column_offset_first_column() {
        let td = make_tydesc(4, 4);
        let tydescs: Vec<&TyDesc> = vec![&td];
        assert_eq!(table_column_offset(&tydescs, 0, 10), 0);
    }

    #[test]
    fn test_table_column_offset_second_column_same_align() {
        let td1 = make_tydesc(4, 4);
        let td2 = make_tydesc(4, 4);
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2];
        // Column 0: 10 elements * 4 bytes = 40 bytes at offset 0.
        // Column 1: starts at offset 40 (already aligned).
        assert_eq!(table_column_offset(&tydescs, 1, 10), 40);
    }

    #[test]
    fn test_table_column_offset_alignment_padding() {
        let td1 = make_tydesc(1, 1); // u8
        let td2 = make_tydesc(8, 8); // u64
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2];
        // Column 0: 10 elements * 1 byte = 10 bytes at offset 0.
        // Column 1: needs 8-byte alignment, so aligns 10 -> 16.
        assert_eq!(table_column_offset(&tydescs, 1, 10), 16);
    }

    #[test]
    fn test_table_column_offset_three_columns() {
        let td1 = make_tydesc(1, 1); // u8
        let td2 = make_tydesc(4, 4); // u32
        let td3 = make_tydesc(8, 8); // u64
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2, &td3];
        // Column 0: 5 elements * 1 byte = 5 bytes at offset 0.
        // Column 1: needs 4-byte alignment, aligns 5 -> 8, then 5*4=20 bytes.
        // Column 2: offset after col1 = 8 + 20 = 28, needs 8-byte alignment -> 32.
        assert_eq!(table_column_offset(&tydescs, 0, 5), 0);
        assert_eq!(table_column_offset(&tydescs, 1, 5), 8);
        assert_eq!(table_column_offset(&tydescs, 2, 5), 32);
    }

    // table_data_allocation_size tests

    #[test]
    fn test_table_data_allocation_size_empty() {
        let tydescs: Vec<&TyDesc> = vec![];
        assert_eq!(table_data_allocation_size(&tydescs, 10), 0);
    }

    #[test]
    fn test_table_data_allocation_size_zero_capacity() {
        let td = make_tydesc(4, 4);
        let tydescs: Vec<&TyDesc> = vec![&td];
        assert_eq!(table_data_allocation_size(&tydescs, 0), 0);
    }

    #[test]
    fn test_table_data_allocation_size_single_column() {
        let td = make_tydesc(4, 4);
        let tydescs: Vec<&TyDesc> = vec![&td];
        // 10 elements * 4 bytes = 40 bytes, already aligned to 4.
        assert_eq!(table_data_allocation_size(&tydescs, 10), 40);
    }

    #[test]
    fn test_table_data_allocation_size_multiple_columns() {
        let td1 = make_tydesc(1, 1); // u8
        let td2 = make_tydesc(4, 4); // u32
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2];
        // Column 0: 5 * 1 = 5 bytes at offset 0.
        // Column 1: align 5 -> 8, then 5 * 4 = 20 bytes.
        // Total: 8 + 20 = 28, align to max_align=4 -> 28.
        assert_eq!(table_data_allocation_size(&tydescs, 5), 28);
    }

    #[test]
    fn test_table_data_allocation_size_final_alignment() {
        let td1 = make_tydesc(1, 1); // u8
        let td2 = make_tydesc(8, 8); // u64
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2];
        // Column 0: 3 * 1 = 3 bytes at offset 0.
        // Column 1: align 3 -> 8, then 3 * 8 = 24 bytes.
        // Total: 8 + 24 = 32, already aligned to max_align=8.
        assert_eq!(table_data_allocation_size(&tydescs, 3), 32);
    }

    #[test]
    fn test_table_data_allocation_size_needs_final_padding() {
        let td1 = make_tydesc(8, 8); // u64
        let td2 = make_tydesc(1, 1); // u8
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2];
        // Column 0: 3 * 8 = 24 bytes at offset 0.
        // Column 1: 3 * 1 = 3 bytes at offset 24.
        // Total: 24 + 3 = 27, align to max_align=8 -> 32.
        assert_eq!(table_data_allocation_size(&tydescs, 3), 32);
    }

    // table_data_alignment tests

    #[test]
    #[should_panic(expected = "exceeds the")]
    fn test_table_data_allocation_size_rejects_oversized() {
        // 16 bytes per row times 2^28 rows is exactly 2^32, one past what the
        // allocator can express. This used to wrap to 0.
        let td = make_tydesc(16, 8);
        let tydescs: Vec<&TyDesc> = vec![&td];
        let _ = table_data_allocation_size(&tydescs, 1 << 28 as IndexRepr);
    }

    #[test]
    fn test_table_data_allocation_size_allows_largest_valid() {
        // One byte short of the limit still computes.
        let td = make_tydesc(1, 1);
        let tydescs: Vec<&TyDesc> = vec![&td];
        assert_eq!(table_data_allocation_size(&tydescs, u32::MAX as IndexRepr), u32::MAX);
    }

    #[test]
    #[should_panic(expected = "a layout larger than")]
    fn a_sequence_past_u32_panics() {
        let parts = [TypeLayout { size: u32::MAX, align: 1 }, TypeLayout { size: 1, align: 1 }];
        sequence_layout(parts, |_| ());
    }

    #[test]
    fn an_array_is_its_elements_end_to_end() {
        let elem = TypeLayout { size: 12, align: 4 };
        assert_eq!(array_layout(elem, 3), TypeLayout { size: 36, align: 4 });
        assert_eq!(array_layout(elem, 0), TypeLayout { size: 0, align: 4 });
    }

    #[test]
    #[should_panic(expected = "a layout larger than")]
    fn an_array_past_u32_panics() {
        array_layout(TypeLayout { size: 1 << 16, align: 8 }, 1 << 16);
    }

    #[test]
    #[should_panic(expected = "a layout larger than")]
    fn a_node_past_u32_panics() {
        map_leaf_node_layout(1 << 30, 8, NodeKeys::Compared, 8, 8);
    }

    const ALL_KEYS: [NodeKeys; 3] = [NodeKeys::Compared, NodeKeys::Prefixed, NodeKeys::Lanes];

    /// Every leaf fills the block a leaf of the base capacity would take,
    /// with room for no fewer entries and no more than fit. Internal nodes
    /// keep the base capacity, but for keys in lanes, which fill a block of
    /// `NODE_LANES_INTERNAL_BLOCK`.
    #[test]
    fn nodes_fill_their_block() {
        let fields = [(0, 1), (1, 1), (2, 2), (4, 4), (8, 8), (12, 4), (16, 8), (24, 8), (40, 8),
            (64, 16), (100, 4), (1000, 8), (4096, 4096), (20000, 8)];
        let check = |capacity: u32, size: u32, align: u32, block: u64, next: core::option::Option<u32>| {
            assert!((NODE_BASE_CAPACITY..=NODE_MAX_CAPACITY).contains(&capacity));
            assert!(size as u64 <= block, "a node of {size} bytes in a block of {block}");
            if capacity < NODE_MAX_CAPACITY {
                let next = next.expect("one more entry fits a u32");
                assert!(next as u64 > block, "a capacity of {capacity} where one more fits in {block}");
            }
            assert_eq!(alloc_block_size(size, align), block, "a wider node in a larger block");
        };
        for (ks, ka) in fields {
            for k in ALL_KEYS {
                let l = set_leaf_node_layout(ks, ka, k);
                let base = set_leaf_node_layout_at(NODE_BASE_CAPACITY, ks, ka, k).unwrap();
                check(l.capacity, l.size, l.align, alloc_block_size(base.size, base.align),
                    set_leaf_node_layout_at(l.capacity + 1, ks, ka, k).map(|l| l.size));
                assert_eq!(set_leaf_node_layout_at(l.capacity, ks, ka, k), Some(l));

                let set_internal = set_internal_node_layout(ks, ka, k);
                let map_internal = map_internal_node_layout(ks, ka, k);
                let base = set_internal_node_layout_at(NODE_BASE_CAPACITY, ks, ka, k).unwrap();
                if k == NodeKeys::Lanes && base.size <= NODE_LANES_INTERNAL_BLOCK {
                    let l = set_internal;
                    check(l.capacity, l.size, l.align, NODE_LANES_INTERNAL_BLOCK as u64,
                        set_internal_node_layout_at(l.capacity + 1, ks, ka, k).map(|l| l.size));
                } else {
                    assert_eq!(set_internal, base);
                }
                assert_eq!(map_internal_node_layout_at(set_internal.capacity, ks, ka, k), Some(map_internal));

                for (vs, va) in fields {
                    let l = map_leaf_node_layout(ks, ka, k, vs, va);
                    let base = map_leaf_node_layout_at(NODE_BASE_CAPACITY, ks, ka, k, vs, va).unwrap();
                    check(l.capacity, l.size, l.align, alloc_block_size(base.size, base.align),
                        map_leaf_node_layout_at(l.capacity + 1, ks, ka, k, vs, va).map(|l| l.size));
                }
            }
        }
    }

    /// The capacities botdocs/plan-allocator.md and botdocs/btree.md report.
    #[test]
    fn node_capacities_of_common_maps() {
        let u32_leaf = map_leaf_node_layout(4, 4, NodeKeys::Lanes, 4, 4);
        assert_eq!((u32_leaf.capacity, u32_leaf.size), (12, 112));
        let u32_internal = map_internal_node_layout(4, 4, NodeKeys::Lanes);
        assert_eq!((u32_internal.capacity, u32_internal.size), (32, 400));
        let u64_internal = map_internal_node_layout(8, 8, NodeKeys::Lanes);
        assert_eq!((u64_internal.capacity, u64_internal.size), (30, 496));
        let string_leaf = map_leaf_node_layout(16, 8, NodeKeys::Prefixed, 4, 4);
        assert_eq!((string_leaf.capacity, string_leaf.size), (17, 496));
        let string_set_leaf = set_leaf_node_layout(16, 8, NodeKeys::Prefixed);
        assert_eq!((string_set_leaf.capacity, string_set_leaf.size), (20, 496));
        // Entries that take no bytes fit any number.
        assert_eq!(set_leaf_node_layout(0, 1, NodeKeys::Compared).capacity, NODE_MAX_CAPACITY);
    }

    /// Keys in lanes take whole vectors, whatever their count.
    #[test]
    fn lane_keys_take_whole_vectors() {
        for (size, align) in [(4, 4), (8, 8)] {
            for capacity in NODE_BASE_CAPACITY..=NODE_MAX_CAPACITY {
                let l = set_leaf_node_layout_at(capacity, size, align, NodeKeys::Lanes).unwrap();
                assert!(l.size - l.keys_offset >= (size * capacity).next_multiple_of(NODE_LANE_BYTES));
                let l = map_internal_node_layout_at(capacity, size, align, NodeKeys::Lanes).unwrap();
                assert!(l.child_ptrs_offset - l.keys_offset >= (size * capacity).next_multiple_of(NODE_LANE_BYTES));
            }
        }
    }

    #[test]
    fn alloc_block_sizes() {
        assert_eq!(alloc_block_size(0, 1), 8);
        assert_eq!(alloc_block_size(9, 8), 16);
        assert_eq!(alloc_block_size(152, 8), 256);
        assert_eq!(alloc_block_size(ALLOC_MAX_CLASS, 8), ALLOC_MAX_CLASS as u64);
        assert_eq!(alloc_block_size(ALLOC_MAX_CLASS + 1, 8), (ALLOC_MAX_CLASS + ALLOC_PAGE_SIZE) as u64);
        assert_eq!(alloc_block_size(100, 8192), 100);
    }

    #[test]
    fn test_table_data_alignment_empty() {
        let tydescs: Vec<&TyDesc> = vec![];
        assert_eq!(table_data_alignment(&tydescs), 1);
    }

    #[test]
    fn test_table_data_alignment_single_column() {
        let td = make_tydesc(4, 4);
        let tydescs: Vec<&TyDesc> = vec![&td];
        assert_eq!(table_data_alignment(&tydescs), 4);
    }

    #[test]
    fn test_table_data_alignment_max_of_columns() {
        let td1 = make_tydesc(1, 1); // u8
        let td2 = make_tydesc(8, 8); // u64
        let td3 = make_tydesc(4, 4); // u32
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2, &td3];
        assert_eq!(table_data_alignment(&tydescs), 8);
    }

    #[test]
    fn test_table_data_alignment_all_same() {
        let td1 = make_tydesc(4, 4);
        let td2 = make_tydesc(4, 4);
        let tydescs: Vec<&TyDesc> = vec![&td1, &td2];
        assert_eq!(table_data_alignment(&tydescs), 4);
    }
}

#[cfg(kani)]
mod kani_proofs {
    //! Bounded proofs of the layout arithmetic, for every size and alignment
    //! a descriptor can carry; see botdocs/kani.md.

    use super::*;

    /// The pointer size and alignment the node layouts place children by.
    const PTR: u32 = std::mem::size_of::<*const u8>() as u32;

    /// A power of two no larger than a page, which is every alignment a
    /// descriptor can carry.
    fn any_align() -> u32 {
        let align: u32 = kani::any();
        kani::assume(align.is_power_of_two() && align <= 4096);
        align
    }

    /// A size a descriptor can give a value of alignment `align`: a multiple
    /// of it, and small enough that a node of eleven cannot overflow.
    fn any_size(align: u32) -> u32 {
        let size: u32 = kani::any();
        kani::assume(size <= 1 << 20 && size & (align - 1) == 0);
        size
    }

    /// That a part at `offset` follows one ending at `end`, aligned to
    /// `align`, with no more padding between than the alignment needs.
    ///
    /// With every part checked this way, the layout is the unique one the
    /// alignments allow, which is what the runtime, the backends and a
    /// writer of descriptors each compute on their own.
    fn follows(end: u32, offset: u32, align: u32) {
        assert!(offset >= end);
        assert!(offset & (align - 1) == 0);
        assert!(offset - end < align);
    }

    /// `align_up` rounds up to the nearest multiple, and no further.
    ///
    /// Bounded away from the top of `u32`, where `value + align - 1`
    /// overflows; the harness checks that too, by its absence.
    #[kani::proof]
    fn align_up_rounds_up() {
        let align = any_align();
        let value: u32 = kani::any();
        kani::assume(value <= u32::MAX - align);
        follows(value, align_up(value, align), align);
    }

    /// Each payload follows its tag, aligned to the payload.
    #[kani::proof]
    fn payload_offsets_follow_their_tags() {
        let align = any_align();
        follows(1, option_payload_offset(align), align);
        follows(4, enum_payload_offset(align), align);
        let result_align = align.max(PTR);
        follows(1, result_payload_offset(align), result_align);
    }

    /// A size and alignment a descriptor can give a value: the size a
    /// multiple of the alignment, and under a mebibyte.
    fn any_layout() -> TypeLayout {
        let align = any_align();
        TypeLayout { size: any_size(align), align }
    }

    /// Up to four parts are laid out each after the last, aligned, with
    /// only the padding alignment needs; the whole is aligned to the most
    /// aligned part and padded only to that.
    ///
    /// Four is past where a mistake in carrying the offset from one part to
    /// the next would first show. The loops run at most four times.
    #[kani::proof]
    #[kani::unwind(5)]
    fn sequence_pads_minimally() {
        let parts = [any_layout(), any_layout(), any_layout(), any_layout()];
        let len: usize = kani::any();
        kani::assume(len <= parts.len());
        let parts = &parts[..len];

        let mut offsets = [0u32; 4];
        let mut placed = 0;
        let whole = sequence_layout(parts.iter().copied(), |offset| {
            offsets[placed] = offset;
            placed += 1;
        });
        assert!(placed == len);

        let mut end = 0;
        let mut align = 1;
        for (part, offset) in parts.iter().zip(offsets) {
            follows(end, offset, part.align);
            end = offset + part.size;
            align = align.max(part.align);
        }
        assert!(whole.align == align);
        follows(end, whole.size, whole.align);
    }

    /// Up to three parts of any size their alignment allows, and the size
    /// of the sequence they make, worked out in `u64`, where it cannot wrap.
    fn any_parts_and_true_size() -> ([TypeLayout; 3], usize, u64) {
        let mut parts = [TypeLayout { size: 0, align: 1 }; 3];
        for part in parts.iter_mut() {
            let align = any_align();
            let size: u32 = kani::any();
            kani::assume(size & (align - 1) == 0);
            *part = TypeLayout { size, align };
        }
        let len: usize = kani::any();
        kani::assume(len <= parts.len());
        let mut end = 0u64;
        let mut align = 1u64;
        for part in &parts[..len] {
            let part_align = part.align as u64;
            end = ((end + part_align - 1) & !(part_align - 1)) + part.size as u64;
            align = align.max(part_align);
        }
        (parts, len, (end + align - 1) & !(align - 1))
    }

    /// A sequence is laid out exactly when its true size fits a `u32`, and
    /// then at that size, whatever its parts' sizes.
    ///
    /// The checked form is proved rather than the panicking one because
    /// `kani::should_panic` passes if any path panics, so it cannot show
    /// that none wraps.
    #[kani::proof]
    #[kani::unwind(4)]
    fn sequence_fits_exactly_when_its_true_size_does() {
        let (parts, len, size) = any_parts_and_true_size();
        let laid_out = checked_sequence_layout(parts[..len].iter().copied(), |_| ());
        match laid_out {
            Some(layout) => assert!(layout.size as u64 == size),
            None => assert!(size > u32::MAX as u64),
        }
    }

    /// That a sum's payload follows its tag of `tag_size` bytes at the
    /// payload's alignment, and the whole is padded only to that.
    fn sum_follows(sum: SumLayout, tag_size: u32, payload: TypeLayout) {
        follows(tag_size, sum.payload_offset, payload.align);
        assert!(sum.layout.align == payload.align);
        follows(sum.payload_offset + payload.size, sum.layout.size, sum.layout.align);
    }

    /// An enum of up to three payloads holds its largest after the
    /// discriminant, and each variant's own payload, at the offset its
    /// alignment gives, fits inside it.
    #[kani::proof]
    #[kani::unwind(4)]
    fn enum_pads_minimally() {
        let payloads = [any_layout(), any_layout(), any_layout()];
        let len: usize = kani::any();
        kani::assume(len <= payloads.len());
        let payloads = &payloads[..len];

        let sum = enum_layout_of(payloads.iter().copied());
        let mut largest = TypeLayout { size: 0, align: ENUM_DISCRIMINANT_SIZE };
        for payload in payloads {
            largest.size = largest.size.max(payload.size);
            largest.align = largest.align.max(payload.align);
            let offset = enum_payload_offset(payload.align);
            assert!(offset <= sum.payload_offset);
            assert!(offset + payload.size <= sum.layout.size);
        }
        sum_follows(sum, ENUM_DISCRIMINANT_SIZE, largest);
    }

    /// A `?T` holds its payload after the tag, at the offset the payload
    /// offset function gives.
    #[kani::proof]
    fn option_pads_minimally() {
        let inner = any_layout();
        let sum = option_layout_of(inner);
        assert!(sum.payload_offset == option_payload_offset(inner.align));
        sum_follows(sum, TAG_SIZE, inner);
    }

    /// A `!T` holds the ok value and the error both, each aligned, after the
    /// tag, at the offset the payload offset function gives, and is padded
    /// only as the more aligned of the two needs.
    #[kani::proof]
    fn result_pads_minimally() {
        let ok = any_layout();
        let sum = result_layout_of(ok);
        assert!(sum.payload_offset == result_payload_offset(ok.align));
        let align = ok.align.max(ERROR_LAYOUT.align);
        assert!(sum.layout.align == align);
        follows(TAG_SIZE, sum.payload_offset, align);
        for arm in [ok, ERROR_LAYOUT] {
            assert!(sum.payload_offset & (arm.align - 1) == 0);
            assert!(sum.payload_offset + arm.size <= sum.layout.size);
        }
        let end = sum.payload_offset + ok.size.max(ERROR_LAYOUT.size);
        follows(end, sum.layout.size, align);
    }

    /// A node capacity `fill_block` may choose.
    fn any_capacity() -> u32 {
        let capacity: u32 = kani::any();
        kani::assume((NODE_BASE_CAPACITY..=NODE_MAX_CAPACITY).contains(&capacity));
        capacity
    }

    /// A node's prefixes, if it has them, follow the header ending at
    /// `header_end`; gives where they end, or the header does, and the
    /// alignment the two need.
    fn prefixes_follow(header_end: u32, prefixes_offset: u32, capacity: u32, keys: NodeKeys) -> (u32, u32) {
        if keys == NodeKeys::Prefixed {
            follows(header_end, prefixes_offset, PREFIX_SIZE);
            (prefixes_offset + PREFIX_SIZE * capacity, PTR.max(PREFIX_SIZE))
        } else {
            assert!(prefixes_offset == 0);
            (header_end, PTR)
        }
    }

    /// Where a node's keys end: after `capacity` of them, and keys in lanes
    /// after the last whole vector of them.
    fn keys_end(keys_offset: u32, key_size: u32, capacity: u32, keys: NodeKeys) -> u32 {
        let end = keys_offset + key_size * capacity;
        if keys == NodeKeys::Lanes {
            let padded = keys_offset + (key_size * capacity + NODE_LANE_BYTES - 1) / NODE_LANE_BYTES * NODE_LANE_BYTES;
            assert!(padded - end < NODE_LANE_BYTES);
            padded
        } else {
            end
        }
    }

    /// The map's internal node: tag, length, prefixes, keys, then children,
    /// each part after the last and the whole sized to its alignment, at any
    /// capacity a node may be given, however its keys are searched.
    #[kani::proof]
    fn map_internal_node_pads_minimally() {
        let key_align = any_align();
        let key_size = any_size(key_align);
        let capacity = any_capacity();
        let keys: NodeKeys = kani::any();
        let l = map_internal_node_layout_at(capacity, key_size, key_align, keys).expect("a node of a megabyte keys fits");
        assert!(l.capacity == capacity);
        let (header_end, header_align) = prefixes_follow(8, l.prefixes_offset, capacity, keys);
        follows(header_end, l.keys_offset, key_align);
        let keys_end = keys_end(l.keys_offset, key_size, capacity, keys);
        follows(keys_end, l.child_ptrs_offset, PTR);
        let children_end = l.child_ptrs_offset + PTR * (capacity + 1);
        assert!(l.align == key_align.max(header_align));
        follows(children_end, l.size, l.align);
    }

    /// The map's leaf node: tag, length, next leaf, prefixes, keys, then
    /// values.
    #[kani::proof]
    fn map_leaf_node_pads_minimally() {
        let key_align = any_align();
        let key_size = any_size(key_align);
        let value_align = any_align();
        let value_size = any_size(value_align);
        let capacity = any_capacity();
        let keys: NodeKeys = kani::any();
        let l = map_leaf_node_layout_at(capacity, key_size, key_align, keys, value_size, value_align)
            .expect("a node of megabyte entries fits");
        assert!(l.capacity == capacity);
        follows(8, l.next_leaf_offset, PTR);
        let (header_end, header_align) = prefixes_follow(l.next_leaf_offset + PTR, l.prefixes_offset, capacity, keys);
        follows(header_end, l.keys_offset, key_align);
        let keys_end = keys_end(l.keys_offset, key_size, capacity, keys);
        follows(keys_end, l.values_offset, value_align);
        let values_end = l.values_offset + value_size * capacity;
        assert!(l.align == key_align.max(value_align).max(header_align));
        follows(values_end, l.size, l.align);
    }

    /// The set's internal node, laid out as the map's.
    #[kani::proof]
    fn set_internal_node_pads_minimally() {
        let key_align = any_align();
        let key_size = any_size(key_align);
        let capacity = any_capacity();
        let keys: NodeKeys = kani::any();
        let l = set_internal_node_layout_at(capacity, key_size, key_align, keys).expect("a node of a megabyte keys fits");
        assert!(l.capacity == capacity);
        let (header_end, header_align) = prefixes_follow(8, l.prefixes_offset, capacity, keys);
        follows(header_end, l.keys_offset, key_align);
        let keys_end = keys_end(l.keys_offset, key_size, capacity, keys);
        follows(keys_end, l.child_ptrs_offset, PTR);
        let children_end = l.child_ptrs_offset + PTR * (capacity + 1);
        assert!(l.align == key_align.max(header_align));
        follows(children_end, l.size, l.align);
    }

    /// The set's leaf node: tag, length, next leaf, prefixes, then keys.
    #[kani::proof]
    fn set_leaf_node_pads_minimally() {
        let key_align = any_align();
        let key_size = any_size(key_align);
        let capacity = any_capacity();
        let keys: NodeKeys = kani::any();
        let l = set_leaf_node_layout_at(capacity, key_size, key_align, keys).expect("a node of a megabyte keys fits");
        assert!(l.capacity == capacity);
        follows(8, l.next_leaf_offset, PTR);
        let (header_end, header_align) = prefixes_follow(l.next_leaf_offset + PTR, l.prefixes_offset, capacity, keys);
        follows(header_end, l.keys_offset, key_align);
        let keys_end = keys_end(l.keys_offset, key_size, capacity, keys);
        assert!(l.align == key_align.max(header_align));
        follows(keys_end, l.size, l.align);
    }

    /// A table's columns follow one another in its data allocation, each
    /// aligned, and the allocation holds the last and is sized to the whole.
    ///
    /// Three columns of up to a kilobyte each, at a capacity up to a thousand
    /// rows. The alignment checks are masks rather than remainders: a 64-bit
    /// remainder by a symbolic divisor is a circuit the solver runs out of
    /// memory on, three times over. The loop bounds are the column count.
    #[kani::proof]
    #[kani::unwind(4)]
    fn table_columns_follow_one_another() {
        let mut columns = [(0u32, 0u32); 3];
        for column in columns.iter_mut() {
            let align = any_align();
            let size: u32 = kani::any();
            kani::assume(size <= 1024 && size & (align - 1) == 0);
            *column = (size, align);
        }
        let tydescs = columns.map(|(size, align)| tydesc(size, align));
        let tydescs: [&TyDesc; 3] = [&tydescs[0], &tydescs[1], &tydescs[2]];
        let capacity: IndexRepr = kani::any();
        kani::assume(capacity <= 1000);

        let total = table_data_allocation_size(&tydescs, capacity) as usize;
        let align = table_data_alignment(&tydescs) as usize;
        let mut end = 0usize;
        for (i, (size, align)) in columns.iter().enumerate() {
            let offset = table_column_offset_of(&columns, i, capacity);
            let align = *align as usize;
            assert!(offset >= end);
            assert!(offset & (align - 1) == 0);
            assert!(offset - end < align);
            end = offset + *size as usize * capacity as usize;
        }
        if capacity == 0 {
            assert!(total == 0);
        } else {
            assert!(total >= end);
            assert!(total & (align - 1) == 0);
            assert!(total - end < align);
        }
    }

    /// A table of no columns asks for no bytes at an alignment of one, at
    /// every capacity. The allocator answers that with a block like any
    /// other, so a table of no columns with rows never holds a null buffer,
    /// which is the empty table's alone.
    #[kani::proof]
    fn table_of_no_columns_needs_no_bytes() {
        let capacity: IndexRepr = kani::any();
        assert!(table_data_allocation_size(&[], capacity) == 0);
        assert!(table_data_alignment(&[]) == 1);
    }

    /// A descriptor of a scalar shape with the given size and alignment.
    fn tydesc(size: u32, align: u32) -> TyDesc {
        TyDesc {
            type_tag: TyTag::U8,
            flags: 0,
            size,
            align,
            type_info: TyInfo { nothing: TyInfoNothing { unused: 0 } },
        }
    }
}
