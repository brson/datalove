//! Runtime implementation of BTreeMap (ordered map), and of sets.
//!
//! A B+tree of nodes with room for eleven entries or, in a leaf, as many more
//! as fit in the allocator block eleven take: a capacity each node layout
//! carries.
//!
//! A set is a map whose values are `()`, of no size (`MapTy::of_set`). Its
//! descriptor, header and nodes are its own, but laid out as a map's with no
//! values array, so the set operations in `set.rs` are these.

use crate::c::impls::rt_local::RtResult;
use rmx::prelude::*;
use crate::c::impls::rt_local::RtLocal;
use datalove_rtdt as rtdt;
use datalove_rtdt::*;
use crate::rust::AlignedBuffer;
use crate::c::impls::btree_entries::Entries;
use crate::c::impls::btree_lanes::LaneKey;

// Offset constants for MapNode header fields.
const TAG_OFFSET: u32 = 0;
const LEN_OFFSET: u32 = 4;  // Aligned to u32.

/// A map's key and value types and node layouts.
///
/// Read out of the map's descriptor once per operation and handed down, where
/// the layouts used to be worked out again from the key and value types at
/// every node visited.
#[derive(Copy, Clone)]
pub(crate) struct MapTy<'a> {
    pub key: rtdt::TyDescRef<'a>,
    pub value: rtdt::TyDescRef<'a>,
    pub leaf: MapNodeLeafLayout,
    pub internal: MapNodeInternalLayout,
    pub ord: super::cmp::KeyOrd<'a>,
}

impl<'a> MapTy<'a> {
    /// Whether the map's nodes keep prefixes of their keys, which are then
    /// strings.
    #[inline]
    pub fn prefixed(&self) -> bool {
        self.leaf.prefixes_offset != 0
    }

    pub fn of(map_tydesc: rtdt::TyDescRef<'a>) -> MapTy<'a> {
        MapTy {
            key: map_tydesc.map_key_ty(),
            value: map_tydesc.map_value_ty(),
            leaf: *map_tydesc.map_leaf_layout(),
            internal: *map_tydesc.map_internal_layout(),
            ord: super::cmp::KeyOrd::of(map_tydesc.map_key_ty()),
        }
    }

    /// A set, as a map from its elements to `()`.
    pub fn of_set(set_tydesc: rtdt::TyDescRef<'a>) -> MapTy<'a> {
        Self::set_of(set_tydesc.set_element_ty(), set_tydesc.set_leaf_layout(), set_tydesc.set_internal_layout())
    }

    /// A set of `elem`, with layouts worked out from it, for a caller that
    /// has the element type and not the set's descriptor.
    pub fn of_set_elements(elem: rtdt::TyDescRef<'a>) -> MapTy<'a> {
        let leaf = rtdt::layout::compute_set_leaf_node_layout(elem);
        let internal = rtdt::layout::compute_set_internal_node_layout(elem);
        Self::set_of(elem, &leaf, &internal)
    }

    /// The values array of no bytes is put where the keys are: a pointer
    /// into the node, which no copy of nothing reads.
    #[inline]
    fn set_of(elem: rtdt::TyDescRef<'a>, leaf: &SetNodeLeafLayout, internal: &SetNodeInternalLayout) -> MapTy<'a> {
        MapTy {
            key: elem,
            value: rtdt::TyDescRef::from_ref(rtdt::unit_tydesc()),
            leaf: MapNodeLeafLayout {
                size: leaf.size,
                align: leaf.align,
                next_leaf_offset: leaf.next_leaf_offset,
                keys_offset: leaf.keys_offset,
                prefixes_offset: leaf.prefixes_offset,
                values_offset: leaf.keys_offset,
                capacity: leaf.capacity,
            },
            internal: MapNodeInternalLayout {
                size: internal.size,
                align: internal.align,
                keys_offset: internal.keys_offset,
                prefixes_offset: internal.prefixes_offset,
                child_ptrs_offset: internal.child_ptrs_offset,
                capacity: internal.capacity,
            },
            ord: super::cmp::KeyOrd::of(elem),
        }
    }
}

/// The nodes from a tree's root down to a leaf, for an insert to split back up.
///
/// On the stack: it was a `Vec`, allocated by every insert. A non-root node has
/// at least `node_min_len(NODE_BASE_CAPACITY) + 1` children, and a set's the same, so a tree of as many
/// entries as an index can count is well under this deep.
///
/// Each node is kept with its fences, which a split of it lays its halves'
/// skips by.
pub(crate) struct NodePath<N> {
    nodes: [(*mut N, Fences); 32],
    len: usize,
}

impl<N> NodePath<N> {
    pub(crate) fn new() -> Self {
        NodePath { nodes: [(std::ptr::null_mut(), Fences::NONE); 32], len: 0 }
    }

    pub(crate) fn push(&mut self, node: *mut N, fences: Fences) {
        assert!(self.len < self.nodes.len(), "a tree deeper than any index can fill");
        self.nodes[self.len] = (node, fences);
        self.len += 1;
    }
}

impl<N> std::ops::Deref for NodePath<N> {
    type Target = [(*mut N, Fences)];
    fn deref(&self) -> &[(*mut N, Fences)] {
        &self.nodes[..self.len]
    }
}

/// The separators on either side of a node, the nearest below and above it
/// among its ancestors' keys, between which all its keys are: the lower
/// inclusive and the upper not. A null fence is none, at the tree's edge.
///
/// Only the nodes of string keys use them: the common prefix of a node's
/// fences is the skip its keys' prefixes are taken after. Each fence points
/// at a key in an ancestor, so it is good until that ancestor changes; an
/// insert splits a node before its parent, and a remove fixes a node before
/// returning to its parent, so the fences in use are always above what is
/// changing.
#[derive(Copy, Clone)]
pub(crate) struct Fences {
    lo: *const u8,
    hi: *const u8,
}

impl Fences {
    /// The root's, which has none.
    const NONE: Fences = Fences { lo: std::ptr::null(), hi: std::ptr::null() };

    /// The fences of child `i` of an internal node with these fences and
    /// `len` keys.
    #[inline]
    unsafe fn child(self, entries: Entries, len: usize, i: usize) -> Fences {
        unsafe {
            Fences {
                lo: if i == 0 { self.lo } else { entries.key(i - 1) },
                hi: if i == len { self.hi } else { entries.key(i) },
            }
        }
    }

    /// The skip for a node between these fences: the bytes every key
    /// between them shares, none at the tree's edge.
    unsafe fn skip(self) -> usize {
        if self.lo.is_null() || self.hi.is_null() {
            return 0;
        }
        unsafe {
            let (lo, hi) = (&*(self.lo as *const rtdt::String), &*(self.hi as *const rtdt::String));
            rtdt::common_prefix_len(lo.as_bytes(), hi.as_bytes())
        }
    }
}

/// Where `key` falls among the first `len` keys at `keys`: `Ok` with the
/// position of the one equal to it, or `Err` with the position it would go at.
///
/// In order, not by bisection. Bisecting compared fewer keys -- a node holds
/// eleven, or a leaf a few more -- but its branches go either way at random where a scan's go one
/// way until they stop, and on the store demo and `benchvs/wordfreq` the
/// mispredictions cost more cycles than the comparisons saved. Bisecting only
/// string keys, where a comparison costs most, did no better: `wordfreq` ran
/// 10% fewer instructions and took 35% more mispredictions, which a branchless
/// bisection didn't reduce, since they come from inside the string compare.
/// Cycles came out between -4% and +1% across the engines. A string key is
/// the exception: its node keeps a prefix of each key, scanned in order, and
/// only the keys whose prefixes tie with it are bisected, in `scan_prefixed`.
///
/// A node of four- or eight-byte integer keys is not scanned at all: the keys
/// less than the probe are counted, without a branch on any of them, in
/// `scan_lanes`, since a scan's stop mispredicted once a node.
///
/// The kind of key is matched once, and a fixed-width integer key compared in
/// line, and a string key by its prefix. Through `KeyOrd::cmp`,
/// which the compiler did not inline, every key was a call that matched on
/// the kind again, and the scan's loop kept its state on the stack around it.
/// Sets became maps without values and took the maps' scan, whose state is
/// larger, and `benchvs/maps`' set ran 13% more instructions and 10% more
/// cycles for it until this. Always inlined, since a search that is a call of
/// its own cost `wordfreq` 4% of its instructions.
#[inline(always)]
unsafe fn search_keys(entries: Entries, len: usize, key: *const u8, ty: MapTy) -> std::result::Result<usize, usize> {
    use super::cmp::KeyOrd;
    unsafe {
        match ty.ord {
            KeyOrd::U8 => scan_fixed::<u8>(entries, len, key),
            KeyOrd::I8 => scan_fixed::<i8>(entries, len, key),
            KeyOrd::U16 => scan_fixed::<u16>(entries, len, key),
            KeyOrd::I16 => scan_fixed::<i16>(entries, len, key),
            KeyOrd::U32 => scan_lanes::<u32>(entries, len, key),
            KeyOrd::I32 => scan_lanes::<i32>(entries, len, key),
            KeyOrd::U64 => scan_lanes::<u64>(entries, len, key),
            KeyOrd::I64 => scan_lanes::<i64>(entries, len, key),
            KeyOrd::Index => scan_lanes::<rtdt::IndexRepr>(entries, len, key),
            KeyOrd::Offset => scan_lanes::<rtdt::OffsetRepr>(entries, len, key),
            KeyOrd::String => scan_prefixed(entries, len, key),
            KeyOrd::Other(_) => scan_by(entries, len, key, |a, b| ty.ord.cmp(a, b)),
        }
    }
}

/// `search_keys` by a comparison of the key with each of the node's.
#[inline(always)]
unsafe fn scan_by(
    entries: Entries,
    len: usize,
    key: *const u8,
    cmp: impl Fn(*const u8, *const u8) -> crate::c::RtOrdering,
) -> std::result::Result<usize, usize> {
    unsafe {
        for i in 0..len {
            match cmp(key, entries.key(i)) {
                crate::c::RtOrdering::Less => return Err(i),
                crate::c::RtOrdering::Greater => {}
                crate::c::RtOrdering::Equal => return Ok(i),
                crate::c::RtOrdering::Error => unreachable!("two values of one type always order"),
            }
        }
        Err(len)
    }
}

/// `search_keys` for string keys, by their prefixes, `rtdt::string_prefix`,
/// which the node keeps beside them.
///
/// A key whose prefix differs from the probe's orders as its prefix does, so a
/// scan of the prefixes, in the node, finds the run of keys whose prefixes tie
/// with the probe's, and only those keys' bytes, which are elsewhere on the
/// heap, are read. The prefixes are of the bytes after the node's skip, which
/// its keys and the probe share, so keys that share their first bytes, as
/// `key number 0000001234` do, still differ in their prefixes far enough down
/// the tree. Where they tie anyway the run is bisected; where they do not, it
/// is a key or none.
#[inline(always)]
unsafe fn scan_prefixed(entries: Entries, len: usize, key: *const u8) -> std::result::Result<usize, usize> {
    unsafe {
        debug_assert!(!entries.prefixes().is_null(), "a node of string keys keeps their prefixes");
        let probe = &*(key as *const rtdt::String);
        let skip = entries.skip();
        let prefix = probe.prefix_after(skip);
        let prefixes = entries.prefixes();
        let mut lo = 0;
        while lo < len && *prefixes.add(lo) < prefix {
            lo += 1;
        }
        let mut hi = lo;
        while hi < len && *prefixes.add(hi) == prefix {
            hi += 1;
        }
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match cmp_tied(probe, &*(entries.key(mid) as *const rtdt::String), skip) {
                std::cmp::Ordering::Less => hi = mid,
                std::cmp::Ordering::Greater => lo = mid + 1,
                std::cmp::Ordering::Equal => return Ok(mid),
            }
        }
        Err(lo)
    }
}

/// Two strings whose prefixes after `skip` tie, and which share their
/// first `skip` bytes.
///
/// Two with eight bytes or fewer past those differ, if at all, only in how
/// many zeros the shorter lacks, and so order by length without reading their
/// bytes.
#[inline(always)]
fn cmp_tied(a: &rtdt::String, b: &rtdt::String, skip: usize) -> std::cmp::Ordering {
    if a.len() - skip <= 8 && b.len() - skip <= 8 {
        a.len().cmp(&b.len())
    } else {
        a.as_bytes()[skip..].cmp(&b.as_bytes()[skip..])
    }
}

/// `search_keys` for keys of the fixed-width integer type `T`, which are
/// `size_of::<T>()` apart.
#[inline(always)]
unsafe fn scan_fixed<T: Ord + Copy>(entries: Entries, len: usize, key: *const u8) -> std::result::Result<usize, usize> {
    unsafe {
        let key = *(key as *const T);
        let keys = entries.keys() as *const T;
        for i in 0..len {
            match key.cmp(&*keys.add(i)) {
                std::cmp::Ordering::Less => return Err(i),
                std::cmp::Ordering::Greater => {}
                std::cmp::Ordering::Equal => return Ok(i),
            }
        }
        Err(len)
    }
}

/// `search_keys` for keys a node compares a vector at a time: the count of
/// keys less than `key` is where it goes, and the key there is it or not.
#[inline(always)]
unsafe fn scan_lanes<T: LaneKey>(entries: Entries, len: usize, key: *const u8) -> std::result::Result<usize, usize> {
    unsafe {
        let key = *(key as *const T);
        let keys = entries.keys() as *const T;
        let i = T::count_less(keys, entries.capacity().next_multiple_of(T::LANES), len, key);
        if i < len && *keys.add(i) == key { Ok(i) } else { Err(i) }
    }
}

/// Zero a new node's keys where a search reads every slot of them,
/// `btree_lanes`, so that it reads none unwritten.
#[inline]
unsafe fn zero_lane_keys(entries: Entries, ty: MapTy) {
    if ty.ord.lanes() {
        let size = (entries.capacity() * ty.key.size() as usize).next_multiple_of(rtdt::NODE_LANE_BYTES as usize);
        unsafe { std::ptr::write_bytes(entries.keys(), 0, size) };
    }
}

/// The child of an internal node to descend into for `key`.
///
/// A separator is the least key in the subtree to its right, so a key equal to
/// one goes right.
#[inline]
unsafe fn child_index(entries: Entries, len: usize, key: *const u8, ty: MapTy) -> usize {
    unsafe {
        match search_keys(entries, len, key, ty) {
            Ok(i) => i + 1,
            Err(i) => i,
        }
    }
}

/// The sizes of `parts` runs that `n` items split into, as even as they go: the
/// first `n % parts` one larger than the rest.
///
/// A bulk build fills its nodes by this. Filling each but the last to the same
/// size left the last whatever remained: of 111 entries, ten leaves of eleven
/// and one of a single entry, far under the least a node may hold.
pub(crate) fn split_evenly(n: usize, parts: usize) -> impl Iterator<Item = usize> {
    let (each, larger) = (n / parts, n % parts);
    (0..parts).map(move |i| each + usize::from(i < larger))
}

/// Allocate and initialize a new internal node.
unsafe fn alloc_internal_node(
    rt: &mut RtLocal,
    ty: MapTy,
) -> RtResult<*mut MapNode> {
    unsafe {
        let layout = ty.internal;

        // Allocate the node.
        let ptr = rt.try_alloc(layout.size, layout.align, 1)?;

        let node = ptr as *mut MapNode;

        // Initialize header.
        write_node_tag(node, MapNodeTag::Internal);
        (*node).skip = 0;
        write_node_len(node, 0);
        zero_lane_keys(Entries::internal(node, ty), ty);

        Ok(node)
    }
}

/// Allocate and initialize a new leaf node.
unsafe fn alloc_leaf_node(
    rt: &mut RtLocal,
    ty: MapTy,
) -> RtResult<*mut MapNode> {
    unsafe {
        let layout = ty.leaf;

        // Allocate the node.
        let ptr = rt.try_alloc(layout.size, layout.align, 1)?;

        let node = ptr as *mut MapNode;

        // Initialize header.
        write_node_tag(node, MapNodeTag::Leaf);
        (*node).skip = 0;
        write_node_len(node, 0);
        zero_lane_keys(Entries::leaf(node, ty), ty);

        // Initialize next_leaf pointer to null.
        let next_ptr = leaf_next_ptr_mut(node, ty);
        *next_ptr = std::ptr::null_mut();

        Ok(node)
    }
}

/// Free a node and its contents.
unsafe fn free_node(
    rt: &mut RtLocal,
    node: *mut MapNode,
    ty: MapTy,
) {
    unsafe {
        if node.is_null() {
            return;
        }

        let tag = read_node_tag(node);

        match tag {
            MapNodeTag::Internal => {
                let layout = ty.internal;
                rt.alloc.free(layout.size, layout.align, 1, node as *mut u8);
            }
            MapNodeTag::Leaf => {
                let layout = ty.leaf;
                rt.alloc.free(layout.size, layout.align, 1, node as *mut u8);
            }
        };
    }
}

// Node header accessors.

#[inline]
unsafe fn read_node_tag(node: *const MapNode) -> MapNodeTag {
    unsafe {
        let tag_ptr = (node as *const u8).add(TAG_OFFSET as usize);
        let tag_val = *tag_ptr;
        match tag_val {
            1 => MapNodeTag::Internal,
            2 => MapNodeTag::Leaf,
            _ => panic!("Invalid MapNodeTag: {}", tag_val),
        }
    }
}

#[inline]
unsafe fn write_node_tag(node: *mut MapNode, tag: MapNodeTag) {
    unsafe {
        let tag_ptr = (node as *mut u8).add(TAG_OFFSET as usize);
        *tag_ptr = tag as u8;
    }
}

#[inline]
unsafe fn read_node_len(node: *const MapNode) -> u32 {
    unsafe {
        let len_ptr = (node as *const u8).add(LEN_OFFSET as usize) as *const u32;
        *len_ptr
    }
}

#[inline]
unsafe fn write_node_len(node: *mut MapNode, len: u32) {
    unsafe {
        let len_ptr = (node as *mut u8).add(LEN_OFFSET as usize) as *mut u32;
        *len_ptr = len;
    }
}

// Internal node accessors.

/// Get pointer to child pointers array in an internal node.
#[inline]
unsafe fn internal_child_ptrs_ptr(
    node: *mut MapNode,
    ty: MapTy,
) -> *mut *mut MapNode {
    unsafe {
        let layout = ty.internal;
        (node as *mut u8).add(layout.child_ptrs_offset as usize) as *mut *mut MapNode
    }
}

/// The first leaf of a tree, reached down the left spine.
///
/// Every walk of a map's entries or a set's elements in order starts here and
/// then follows the leaf chain. A root is only a leaf while the tree is small
/// enough to be one node, so code that starts at the root and reads it as a
/// leaf works until the tree grows a level and then reads an internal node's
/// child pointers as keys. The set pretty printer did exactly that.
pub(crate) unsafe fn leftmost_leaf(root: *mut MapNode, ty: MapTy) -> *mut MapNode {
    unsafe {
        let mut node = root;
        while matches!(read_node_tag(node), MapNodeTag::Internal) {
            node = *internal_child_ptrs_ptr(node, ty);
        }
        node
    }
}

// Leaf node accessors.

/// Get pointer to next_leaf field in a leaf node.
#[inline]
unsafe fn leaf_next_ptr_mut(
    node: *mut MapNode,
    ty: MapTy,
) -> *mut *mut MapNode {
    unsafe {
        let layout = ty.leaf;
        (node as *mut u8).add(layout.next_leaf_offset as usize) as *mut *mut MapNode
    }
}

/// Create an empty BTreeMap.
pub unsafe fn btreemap_create_impl(
    _rt: &mut RtLocal,
    value_out: *mut u8,
    _tydesc: rtdt::TyDescRef,
) {
    unsafe {
        assert!(!value_out.is_null(), "value_out is null");

        // Create an empty map (null root, zero length).
        let map_ptr = value_out as *mut Map;
        (*map_ptr).root = std::ptr::null_mut();
        (*map_ptr).len = rtdt::Index::ZERO;
    }
}

/// Destroy a BTreeMap and free all nodes.
pub unsafe fn btreemap_destroy_impl(
    rt: &mut RtLocal,
    value_in: *mut u8,
    tydesc: rtdt::TyDescRef,
) {
    unsafe {
        assert!(!value_in.is_null(), "value_in is null");
        destroy(rt, value_in as *mut Map, MapTy::of(tydesc))
    }
}

/// Destroy every key and value of a map and free its nodes, leaving it empty.
pub(crate) unsafe fn destroy(rt: &mut RtLocal, map_ptr: *mut Map, ty: MapTy) {
    unsafe {
        let root = (*map_ptr).root as *mut MapNode;

        if !root.is_null() {
            destroy_tree_recursive(rt, root, ty);
        }

        // Clear the map struct.
        (*map_ptr).root = std::ptr::null_mut();
        (*map_ptr).len = rtdt::Index::ZERO;
    }
}

/// Recursively destroy a subtree.
unsafe fn destroy_tree_recursive(
    rt: &mut RtLocal,
    node: *mut MapNode,
    ty: MapTy,
) {
    unsafe {
        if node.is_null() {
            return;
        }

        let tag = read_node_tag(node);

        match tag {
            MapNodeTag::Internal => {
                let len = read_node_len(node);

                // Destroy all keys in the internal node.
                let keys_ptr = Entries::internal(node, ty).keys();
                crate::c::impls::destroy::destroy_array(rt, keys_ptr, len as usize, ty.key);

                // Recursively destroy children.
                let children_ptr = internal_child_ptrs_ptr(node, ty);
                for i in 0..=(len as usize) {
                    let child = *children_ptr.add(i);
                    destroy_tree_recursive(rt, child, ty);
                }
            }
            MapNodeTag::Leaf => {
                let len = read_node_len(node);
                let entries = Entries::leaf(node, ty);

                // Destroy all keys and values in the leaf node.
                crate::c::impls::destroy::destroy_array(rt, entries.keys(), len as usize, ty.key);
                crate::c::impls::destroy::destroy_array(rt, entries.values(), len as usize, ty.value);
            }
        }

        // Free the node itself.
        free_node(rt, node, ty);
    }
}

/// The number of entries in a map.
pub unsafe fn btreemap_len_impl(
    map_value_ref: *const u8,
    len_out: *mut u8,
) {
    unsafe {
        let map = &*(map_value_ref as *const rtdt::Map);
        std::ptr::write(len_out as *mut rtdt::Index, map.len);
    }
}

pub unsafe fn btreemap_clear_impl(
    rt: &mut RtLocal,
    value_mut: *mut u8,
    tydesc: rtdt::TyDescRef,
) {
    unsafe {
        // Destroy the existing tree.
        btreemap_destroy_impl(rt, value_mut, tydesc);

        // Reinitialize as empty.
        btreemap_create_impl(rt, value_mut, tydesc)
    }
}

// Insert helper types and functions.

/// Result of attempting to insert into a leaf.
#[derive(Debug, PartialEq, Eq)]
enum LeafInsertResult {
    /// Key was newly inserted.
    Inserted,
    /// Key already existed, value was updated.
    Updated,
    /// Leaf is full, needs to be split.
    NeedsSplit,
}

/// Information about a node split.
struct SplitInfo {
    /// The separator key to insert into parent, owned until it is moved into
    /// a node; `destroy` it on a way out that does not.
    separator_key_buf: AlignedBuffer,
    /// The new right sibling node created by the split.
    new_node: *mut MapNode,
    /// The result of inserting the pending key during the split.
    insert_result: LeafInsertResult,
}

/// Find the leaf node where a key should be inserted.
unsafe fn find_leaf_for_key(
    mut node: *mut MapNode,
    key: *const u8,
    ty: MapTy,
) -> *mut MapNode {
    unsafe {
        loop {
            let tag = read_node_tag(node);
            match tag {
                MapNodeTag::Leaf => return node,
                MapNodeTag::Internal => {
                    let len = read_node_len(node);
                    let children_ptr = internal_child_ptrs_ptr(node, ty);

                    // Find the child to descend into.
                    // In a B+tree, separators represent the minimum key in the right subtree,
                    // so Equal should go right.
                    let child_idx = child_index(Entries::internal(node, ty), len as usize, key, ty);

                    node = *children_ptr.add(child_idx);
                }
            }
        }
    }
}

/// Try to insert or update a key-value pair in a leaf node.
unsafe fn leaf_insert_or_update(
    rt: &mut RtLocal,
    leaf: *mut MapNode,
    key: *const u8,
    value: *const u8,
    ty: MapTy,
) -> LeafInsertResult {
    unsafe {
        let len = read_node_len(leaf);

        if len >= ty.leaf.capacity {
            return LeafInsertResult::NeedsSplit;
        }

        let entries = Entries::leaf(leaf, ty);

        let insert_pos = match search_keys(entries, len as usize, key, ty) {
            Ok(i) => {
                // Key already exists, update the value.
                // Destroy the old value before overwriting.
                let value_slot = entries.value(i);
                crate::c::impls::destroy::any_destroy_local(rt, value_slot, ty.value.as_ref());
                // Move the new value (by-move semantics).
                std::ptr::copy_nonoverlapping(value, value_slot, ty.value.size() as usize);
                // Destroy the input key since we're not using it (key already exists in tree).
                crate::c::impls::destroy::any_destroy_local(rt, key as *mut u8, ty.key.as_ref());
                return LeafInsertResult::Updated;
            }
            Err(pos) => pos,
        };

        // Make room, and move the new key and value in.
        entries.shift(insert_pos, insert_pos + 1, len as usize - insert_pos);
        entries.put(insert_pos, key, value);

        write_node_len(leaf, len + 1);
        LeafInsertResult::Inserted
    }
}

/// Split a full leaf node and insert the pending key-value pair.
///
/// Returns split info for parent update.
unsafe fn split_leaf(
    rt: &mut RtLocal,
    leaf: *mut MapNode,
    fences: Fences,
    key: *const u8,
    value: *const u8,
    ty: MapTy,
) -> RtResult<SplitInfo> {
    unsafe {
        // Allocate a new sibling leaf, which takes the half it is given
        // with the skip they had.
        let new_leaf = alloc_leaf_node(rt, ty)?;
        let new_entries = Entries::leaf(new_leaf, ty).set_skip(Entries::leaf(leaf, ty).skip(), 0);

        let capacity = ty.leaf.capacity;
        let split_point = (capacity / 2) as usize;

        // Move upper half to new leaf.
        let move_count = capacity as usize - split_point;
        Entries::leaf(leaf, ty).move_to(split_point, new_entries, 0, move_count);

        write_node_len(leaf, split_point as u32);
        write_node_len(new_leaf, move_count as u32);

        // Update next_leaf pointers.
        let old_next = *leaf_next_ptr_mut(leaf, ty);
        *leaf_next_ptr_mut(leaf, ty) = new_leaf;
        *leaf_next_ptr_mut(new_leaf, ty) = old_next;

        // Clone the separator key (first key of new_leaf) into a buffer.
        // In a B+tree, the separator stays in the leaf, but internal nodes need their own copy.
        let mut separator_key_buf = AlignedBuffer::for_tydesc(ty.key.as_ref());
        crate::c::impls::clone::clone_value(
            rt,
            new_entries.key(0),
            ty.key.as_ref(),
            separator_key_buf.as_mut_ptr(),
        )?;

        // Determine which leaf should receive the new key.
        let cmp_result = ty.ord.cmp(key, separator_key_buf.as_ptr());
        let insert_result = match cmp_result {
            crate::c::RtOrdering::Less => {
                // Key goes in left leaf.
                leaf_insert_or_update(rt, leaf, key, value, ty)
            }
            crate::c::RtOrdering::Equal | crate::c::RtOrdering::Greater => {
                // Key goes in right leaf (new_leaf).
                // Equal goes right because separator represents min key of right subtree.
                leaf_insert_or_update(rt, new_leaf, key, value, ty)
            }
            crate::c::RtOrdering::Error => unreachable!("a key of the map's own type compares"),
        };
        assert_ne!(insert_result, LeafInsertResult::NeedsSplit, "half a leaf has room for one more");

        let separator = separator_key_buf.as_ptr();
        set_split_skips(leaf, new_leaf, Entries::leaf, fences, separator, ty);

        Ok(SplitInfo {
            separator_key_buf,
            new_node: new_leaf,
            insert_result,
        })
    }
}

/// Insert a separator key and child pointer into an internal node.
///
/// The key is moved in: whichever node it lands in owns it, this one or, if
/// this one was full and had to split, one of the halves.
///
/// Gives the split if the node was full and had to split, and none if the
/// key fit.
unsafe fn insert_into_internal(
    rt: &mut RtLocal,
    node: *mut MapNode,
    fences: Fences,
    separator_key: &[u8],
    right_child: *mut MapNode,
    ty: MapTy,
) -> RtResult<core::option::Option<SplitInfo>> {
    unsafe {
        let len = read_node_len(node);

        if len >= ty.internal.capacity {
            // Node is full, need to split.
            return Ok(core::option::Option::Some(split_internal_node(rt, node, fences, separator_key, right_child, ty)?));
        }

        let entries = Entries::internal(node, ty);
        let children_ptr = internal_child_ptrs_ptr(node, ty);

        // Before the first key greater; no key is equal, since the separator
        // is the least key of a subtree that was split off from beside it.
        let insert_pos = match search_keys(entries, len as usize, separator_key.as_ptr(), ty) {
            Ok(i) | Err(i) => i,
        };

        // Shift keys and child pointers to make room.
        let shift_count = len as usize - insert_pos;
        entries.shift(insert_pos, insert_pos + 1, shift_count);
        std::ptr::copy(children_ptr.add(insert_pos + 1), children_ptr.add(insert_pos + 2), shift_count);

        // Move the separator key into the node.
        entries.put_key(insert_pos, separator_key.as_ptr());

        // Insert the right child pointer.
        *children_ptr.add(insert_pos + 1) = right_child;

        write_node_len(node, len + 1);
        Ok(core::option::Option::None)
    }
}

/// Split a full internal node.
unsafe fn split_internal_node(
    rt: &mut RtLocal,
    node: *mut MapNode,
    fences: Fences,
    pending_key: &[u8],
    pending_child: *mut MapNode,
    ty: MapTy,
) -> RtResult<SplitInfo> {
    unsafe {
        // Allocate a new sibling internal node, which takes the half it is
        // given with the skip they had.
        let new_node = alloc_internal_node(rt, ty)?;
        let _ = Entries::internal(new_node, ty).set_skip(Entries::internal(node, ty).skip(), 0);

        let capacity = ty.internal.capacity;
        let split_point = (capacity / 2) as usize;

        let entries = Entries::internal(node, ty);
        let children_ptr = internal_child_ptrs_ptr(node, ty);
        let new_children_ptr = internal_child_ptrs_ptr(new_node, ty);

        // Move the middle key out as the separator to push up.
        let mut separator_key_buf = AlignedBuffer::for_tydesc(ty.key.as_ref());
        std::ptr::copy_nonoverlapping(
            entries.key(split_point),
            separator_key_buf.as_mut_ptr(),
            ty.key.size() as usize,
        );

        // Move keys after split_point (excluding the separator) to new node.
        let keys_to_move = capacity as usize - split_point - 1;
        entries.move_to(split_point + 1, Entries::internal(new_node, ty), 0, keys_to_move);

        // Move child pointers (split_point+1 onwards) to new node.
        let children_to_move = capacity as usize - split_point;
        std::ptr::copy_nonoverlapping(
            children_ptr.add(split_point + 1),
            new_children_ptr,
            children_to_move,
        );

        write_node_len(node, split_point as u32);
        write_node_len(new_node, keys_to_move as u32);

        // Now insert the pending key/child into the appropriate node.
        let cmp_result = ty.ord.cmp(pending_key.as_ptr(), separator_key_buf.as_ptr());

        // Neither half is full, so neither splits, and their fences go
        // unread.
        let insert_result = match cmp_result {
            crate::c::RtOrdering::Less => {
                insert_into_internal(rt, node, Fences::NONE, pending_key, pending_child, ty)?
            }
            _ => {
                insert_into_internal(rt, new_node, Fences::NONE, pending_key, pending_child, ty)?
            }
        };

        // After split, there should be room - if not, something is very wrong.
        assert!(insert_result.is_none(), "Split didn't make room for insertion");

        set_split_skips(node, new_node, Entries::internal, fences, separator_key_buf.as_ptr(), ty);

        Ok(SplitInfo {
            separator_key_buf,
            new_node,
            // Internal node splits always represent new separator insertions.
            insert_result: LeafInsertResult::Inserted,
        })
    }
}

/// Raise the skips of the two halves of a split node, `left` and `right`
/// either side of `separator`, to the common prefixes of their fences, which
/// are narrower than the node's were.
///
/// Each half has the node's skip until then, which is as true of its keys
/// but leaves the prefixes of keys that share more than it tying. A tree
/// grows by splits, so this is where its nodes' skips grow too.
unsafe fn set_split_skips(
    left: *mut MapNode,
    right: *mut MapNode,
    entries: unsafe fn(*mut MapNode, MapTy) -> Entries,
    fences: Fences,
    separator: *const u8,
    ty: MapTy,
) {
    if !ty.prefixed() {
        return;
    }
    unsafe {
        let left_skip = Fences { lo: fences.lo, hi: separator }.skip();
        let _ = entries(left, ty).set_skip(left_skip, read_node_len(left) as usize);
        let right_skip = Fences { lo: separator, hi: fences.hi }.skip();
        let _ = entries(right, ty).set_skip(right_skip, read_node_len(right) as usize);
    }
}

/// Add `amount` to the value under a key, counting from zero if it's absent.
///
/// One walk down the tree finds the key and adds into its value in place,
/// where `get` and then `insert` walk it twice. The key is borrowed, and
/// cloned only if it's new. The value type is a fixed-width integer, and a
/// sum that overflows leaves the map as it was and writes false to `fit_out`.
///
/// The amount is consumed.
pub unsafe fn btreemap_add_impl(
    rt: &mut RtLocal,
    btreemap_value_mut: *mut u8,
    btreemap_tydesc: rtdt::TyDescRef,
    key_ref: *const u8,
    key_tydesc: rtdt::TyDescRef,
    amount_in: *mut u8,
    amount_tydesc: rtdt::TyDescRef,
    fit_out: *mut bool,
) -> RtResult {
    unsafe {
        let ty = MapTy::of(btreemap_tydesc);
        let value_ty = btreemap_tydesc.map_value_ty();
        assert!(super::cmp::eq_tydesc(key_tydesc, ty.key), "a key of the map's own type");
        debug_assert!(super::cmp::eq_tydesc(amount_tydesc, value_ty), "an amount of the map's value type");

        // Every fixed-width integer fits in eight bytes.
        let mut amount = 0u64;
        let amount_ptr = &mut amount as *mut u64 as *mut u8;
        std::ptr::copy_nonoverlapping(amount_in, amount_ptr, value_ty.size() as usize);

        let map_ptr = btreemap_value_mut as *mut Map;
        let root = (*map_ptr).root as *mut MapNode;
        if !root.is_null() {
            let leaf = find_leaf_for_key(root, key_ref, ty);
            let len = read_node_len(leaf) as usize;
            let entries = Entries::leaf(leaf, ty);
            if let Ok(i) = search_keys(entries, len, key_ref, ty) {
                let value = entries.value(i);
                *fit_out = add_fixed_in_place(value_ty.type_tag(), value, amount_ptr);
                return Ok(());
            }
        }

        // A new key: its clone goes in with the amount, which zero plus it is.
        let mut key = AlignedBuffer::for_tydesc(ty.key.as_ref());
        let key_ptr = key.as_mut_ptr();
        super::clone::clone_value(rt, key_ref, key_tydesc.as_ref(), key_ptr)?;
        *fit_out = true;
        btreemap_insert_impl(
            rt,
            btreemap_value_mut,
            btreemap_tydesc,
            key_ptr,
            key_tydesc,
            amount_ptr,
            value_ty,
        )
    }
}

/// Add the fixed-width integer at `amount` into the one at `value`, if the
/// sum fits. Gives whether it did.
unsafe fn add_fixed_in_place(tag: rtdt::TyTag, value: *mut u8, amount: *const u8) -> bool {
    unsafe fn add<T: Copy + CheckedAdd>(value: *mut u8, amount: *const u8) -> bool {
        unsafe {
            let sum = (*(value as *const T)).checked(*(amount as *const T));
            if let Some(sum) = sum {
                *(value as *mut T) = sum;
            }
            sum.is_some()
        }
    }
    trait CheckedAdd: Sized {
        fn checked(self, other: Self) -> std::option::Option<Self>;
    }
    macro_rules! checked_add {
        ($($t:ty),*) => { $(impl CheckedAdd for $t {
            fn checked(self, other: Self) -> std::option::Option<Self> { self.checked_add(other) }
        })* };
    }
    checked_add!(u8, i8, u16, i16, u32, i32, u64, i64);
    unsafe {
        match tag {
            rtdt::TyTag::U8 => add::<u8>(value, amount),
            rtdt::TyTag::I8 => add::<i8>(value, amount),
            rtdt::TyTag::U16 => add::<u16>(value, amount),
            rtdt::TyTag::I16 => add::<i16>(value, amount),
            rtdt::TyTag::U32 => add::<u32>(value, amount),
            rtdt::TyTag::I32 => add::<i32>(value, amount),
            rtdt::TyTag::U64 => add::<u64>(value, amount),
            rtdt::TyTag::I64 => add::<i64>(value, amount),
            rtdt::TyTag::Index => add::<rtdt::IndexRepr>(value, amount),
            rtdt::TyTag::Offset => add::<rtdt::OffsetRepr>(value, amount),
            other => panic!("adding into a map of {:?}, which isn't a fixed-width integer", other),
        }
    }
}

/// Insert a key-value pair into the BTreeMap.
pub unsafe fn btreemap_insert_impl(
    rt: &mut RtLocal,
    btreemap_value_mut: *mut u8,
    btreemap_tydesc: rtdt::TyDescRef,
    key_in: *mut u8,
    _key_tydesc: rtdt::TyDescRef,
    value_in: *mut u8,
    _value_tydesc: rtdt::TyDescRef,
) -> RtResult {
    unsafe {
        assert!(!(btreemap_value_mut.is_null() || key_in.is_null() || value_in.is_null()), "an argument is null");
        insert(rt, btreemap_value_mut as *mut Map, key_in, value_in, MapTy::of(btreemap_tydesc))?;
        Ok(())
    }
}

/// Move a key and value into a map, or the value over the one already under
/// the key, destroying the key given. Gives whether the key was new.
pub(crate) unsafe fn insert(
    rt: &mut RtLocal,
    map_ptr: *mut Map,
    key_ptr: *mut u8,
    val_ptr: *mut u8,
    ty: MapTy,
) -> RtResult<bool> {
    unsafe {
        // A map as long as an index counts takes nothing more, even an
        // update: whether the key is new isn't known until it's in.
        if (*map_ptr).len.0 == rtdt::IndexRepr::MAX {
            return Err(rt.out_of_memory());
        }

        let root = (*map_ptr).root as *mut MapNode;

        // If map is empty, create the first leaf.
        if root.is_null() {
            let leaf = alloc_leaf_node(rt, ty)?;

            // Move the key and value into the empty leaf.
            Entries::leaf(leaf, ty).put(0, key_ptr, val_ptr);

            write_node_len(leaf, 1);
            (*map_ptr).root = leaf as *const MapNode;
            (*map_ptr).len = rtdt::Index::ONE;

            return Ok(true);
        }

        // Find the leaf where the key should be inserted, keeping track of the path.
        let mut path = NodePath::new();
        let (leaf, fences) = find_leaf_with_path(root, key_ptr, ty, &mut path);

        let inserted = match leaf_insert_or_update(rt, leaf, key_ptr, val_ptr, ty) {
            LeafInsertResult::Updated => false,
            LeafInsertResult::Inserted => true,
            LeafInsertResult::NeedsSplit => {
                // Leaf is full, need to split and propagate up.
                let split_info = split_leaf(rt, leaf, fences, key_ptr, val_ptr, ty)?;
                let inserted = split_info.insert_result == LeafInsertResult::Inserted;
                propagate_split_up(rt, &mut (*map_ptr).root, leaf, split_info, &path, ty)?;
                inserted
            }
        };
        if inserted {
            (*map_ptr).len += rtdt::Index::ONE;
        }
        Ok(inserted)
    }
}

/// Find the leaf node where a key should be inserted, tracking the path,
/// and give it with its fences.
unsafe fn find_leaf_with_path(
    mut node: *mut MapNode,
    key: *const u8,
    ty: MapTy,
    path: &mut NodePath<MapNode>,
) -> (*mut MapNode, Fences) {
    unsafe {
        let mut fences = Fences::NONE;
        loop {
            let tag = read_node_tag(node);
            match tag {
                MapNodeTag::Leaf => return (node, fences),
                MapNodeTag::Internal => {
                    path.push(node, fences);

                    let len = read_node_len(node) as usize;
                    let children_ptr = internal_child_ptrs_ptr(node, ty);

                    // Find the child to descend into.
                    // In a B+tree, separators represent the minimum key in the right subtree,
                    // so Equal should go right.
                    let entries = Entries::internal(node, ty);
                    let child_idx = child_index(entries, len, key, ty);

                    fences = fences.child(entries, len, child_idx);
                    node = *children_ptr.add(child_idx);
                }
            }
        }
    }
}

/// Propagate a split up the tree.
unsafe fn propagate_split_up(
    rt: &mut RtLocal,
    root_ptr: &mut *const MapNode,
    mut child: *mut MapNode,
    mut split_info: SplitInfo,
    path: &[(*mut MapNode, Fences)],
    ty: MapTy,
) -> RtResult {
    unsafe {
        // If there's no parent, child must be the root.
        if path.is_empty() {
            // Create new internal root.
            let new_root = alloc_internal_node(rt, ty)?;

            let root_children_ptr = internal_child_ptrs_ptr(new_root, ty);

            // Move separator key into new root.
            Entries::internal(new_root, ty).put_key(0, split_info.separator_key_buf.as_ptr());

            // Set children.
            *root_children_ptr.add(0) = child;
            *root_children_ptr.add(1) = split_info.new_node;

            write_node_len(new_root, 1);
            *root_ptr = new_root;
            return Ok(());
        }

        // Walk up the path, inserting separators into parents.
        for &(parent, fences) in path.iter().rev() {
            match insert_into_internal(
                rt,
                parent,
                fences,
                split_info.separator_key_buf.as_slice(),
                split_info.new_node,
                ty,
            )? {
                // The separator moved into the parent, or into one of its
                // halves if it split, and the split goes on up.
                core::option::Option::None => return Ok(()),
                core::option::Option::Some(new_split_info) => {
                    child = parent;
                    split_info = new_split_info;
                }
            }
        }

        // If we get here, the root split.
        let new_root = alloc_internal_node(rt, ty)?;

        let root_children_ptr = internal_child_ptrs_ptr(new_root, ty);

        // Move separator key into new root.
        Entries::internal(new_root, ty).put_key(0, split_info.separator_key_buf.as_ptr());

        *root_children_ptr.add(0) = child;
        *root_children_ptr.add(1) = split_info.new_node;

        write_node_len(new_root, 1);
        *root_ptr = new_root;
    }
    Ok(())
}

pub unsafe fn btreemap_get_impl(
    rt: &mut RtLocal,
    btreemap_value_ref: *const u8,
    btreemap_tydesc: rtdt::TyDescRef,
    key_ref: *const u8,
    key_tydesc: rtdt::TyDescRef,
    option_value_out: *mut u8,
    option_tydesc: rtdt::TyDescRef,
) -> RtResult {
    unsafe {
        let ty = MapTy::of(btreemap_tydesc);
        assert!(!(btreemap_value_ref.is_null() || key_ref.is_null() || option_value_out.is_null()), "an argument is null");

        // Get key and value type descriptors from map type.
        let map_value_ty = btreemap_tydesc.map_value_ty();

        let map_ptr = btreemap_value_ref as *const Map;
        let root = (*map_ptr).root as *mut MapNode;

        // Compute option layout.
        let option_layout = rtdt::layout::compute_option_layout(option_tydesc);
        let option_tag_ptr = option_value_out as *mut u8;
        let option_payload_ptr = option_value_out.add(option_layout.payload_offset as usize);

        // If map is empty, return None.
        // The key's descriptor is checked once here, where it used to be
        // checked at every comparison; a key of another type is in no map.
        if root.is_null() || !super::cmp::eq_tydesc(key_tydesc, ty.key) {
            *option_tag_ptr = rtdt::OptionTag::None as u8;
            return Ok(());
        }

        // Find the leaf node where the key would be.
        let leaf = find_leaf_for_key(root, key_ref, ty);

        let len = read_node_len(leaf);
        let entries = Entries::leaf(leaf, ty);

        // Search for the key in the leaf.
        if let Ok(i) = search_keys(entries, len as usize, key_ref, ty) {
            // Key found! Clone the value into the option payload.
            let value_slot = entries.value(i);
            crate::c::impls::clone::clone_value(
                rt,
                value_slot,
                map_value_ty.as_ref(),
                option_payload_ptr,
            )?;

            // Set option tag to Some.
            *option_tag_ptr = rtdt::OptionTag::Some as u8;
            return Ok(());
        }

        // Key not found, return None.
        *option_tag_ptr = rtdt::OptionTag::None as u8;
    }
    Ok(())
}

/// What `btreemap_collect_impl` takes out of each entry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MapPart {
    Keys,
    Values,
    /// The key and the value, as the two fields of a tuple.
    Entries,
}

/// Every key, value or entry of a map, in sort order, cloned onto the end of a
/// list.
///
/// One walk along the leaf chain.
pub unsafe fn btreemap_collect_impl(
    rt: &mut RtLocal,
    btreemap_value_ref: *const u8,
    btreemap_tydesc: rtdt::TyDescRef,
    part: MapPart,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
) -> RtResult {
    unsafe {
        collect(rt, btreemap_value_ref as *const Map, MapTy::of(btreemap_tydesc), part, list_value_mut, list_tydesc)
    }
}

/// `btreemap_collect_impl`, from the map's header and type.
pub(crate) unsafe fn collect(
    rt: &mut RtLocal,
    map_ptr: *const Map,
    ty: MapTy,
    part: MapPart,
    list_value_mut: *mut u8,
    list_tydesc: rtdt::TyDescRef,
) -> RtResult {
    unsafe {
        let (key_ty, value_ty) = (ty.key, ty.value);
        let element_ty = list_tydesc.list_element_ty();

        // The list may hold elements already, and with the map's be longer
        // than an index counts.
        crate::c::impls::list::list_reserve_impl(
            rt, list_value_mut, list_tydesc, (*map_ptr).len.0)?;
        let root = (*map_ptr).root as *mut MapNode;
        if root.is_null() {
            return Ok(());
        }

        let clone = crate::c::impls::clone::clone_value;
        let mut node = leftmost_leaf(root, ty);
        while !node.is_null() {
            let entries = Entries::leaf(node, ty);
            for i in 0..read_node_len(node) as usize {
                let key = entries.key(i);
                let value = entries.value(i);
                let slot = crate::c::impls::list::list_end_slot(list_value_mut, element_ty);
                match part {
                    MapPart::Keys => clone(rt, key, key_ty.as_ref(), slot)?,
                    MapPart::Values => clone(rt, value, value_ty.as_ref(), slot)?,
                    MapPart::Entries => {
                        let pair = element_ty.tuple_info();
                        let (Some(first), Some(second)) = (pair.field(0), pair.field(1)) else {
                            panic!("a map's entries are pairs");
                        };
                        clone(rt, key, key_ty.as_ref(), slot.add(first.offset() as usize))?;
                        clone(rt, value, value_ty.as_ref(), slot.add(second.offset() as usize))?;
                    }
                }
                crate::c::impls::list::list_count_last(list_value_mut, element_ty);
            }
            node = *leaf_next_ptr_mut(node, ty);
        }
        Ok(())
    }
}

/// Check if a map contains a given key.
///
/// Writes `true` to `result_out` if the key is found, `false` otherwise.
pub unsafe fn btreemap_contains_key_impl(
    btreemap_value_ref: *const u8,
    btreemap_tydesc: rtdt::TyDescRef,
    key_ref: *const u8,
    key_tydesc: rtdt::TyDescRef,
    result_out: *mut bool,
) {
    unsafe {
        let ty = MapTy::of(btreemap_tydesc);
        assert!(!(btreemap_value_ref.is_null() || key_ref.is_null() || result_out.is_null()), "an argument is null");

        // The key's descriptor is checked once here, where it used to be
        // checked at every comparison; a key of another type is in no map.
        *result_out = super::cmp::eq_tydesc(key_tydesc, ty.key)
            && contains(btreemap_value_ref as *const Map, key_ref, ty);
    }
}

/// Whether a map has a key, which is of its key type.
#[inline]
pub(crate) unsafe fn contains(map_ptr: *const Map, key: *const u8, ty: MapTy) -> bool {
    unsafe {
        let root = (*map_ptr).root as *mut MapNode;
        if root.is_null() {
            return false;
        }
        let leaf = find_leaf_for_key(root, key, ty);
        search_keys(Entries::leaf(leaf, ty), read_node_len(leaf) as usize, key, ty).is_ok()
    }
}

/// Get a pointer to a value in a map by key.
///
/// Writes the pointer to `value_ptr_out`. If the key is not found,
/// writes null.
pub unsafe fn btreemap_get_value_ref_impl(
    btreemap_value_ref: *const u8,
    btreemap_tydesc: rtdt::TyDescRef,
    key_ref: *const u8,
    key_tydesc: rtdt::TyDescRef,
    value_ptr_out: *mut *mut u8,
) {
    unsafe {
        let ty = MapTy::of(btreemap_tydesc);
        assert!(!(btreemap_value_ref.is_null() || key_ref.is_null() || value_ptr_out.is_null()), "an argument is null");

        let map_ptr = btreemap_value_ref as *const Map;
        let root = (*map_ptr).root as *mut MapNode;

        // The key's descriptor is checked once here, where it used to be
        // checked at every comparison; a key of another type is in no map.
        if root.is_null() || !super::cmp::eq_tydesc(key_tydesc, ty.key) {
            *value_ptr_out = std::ptr::null_mut();
            return;
        }

        let leaf = find_leaf_for_key(root, key_ref, ty);
        let len = read_node_len(leaf);
        let entries = Entries::leaf(leaf, ty);

        if let Ok(i) = search_keys(entries, len as usize, key_ref, ty) {
            *value_ptr_out = entries.value(i);
            return;
        }

        *value_ptr_out = std::ptr::null_mut();
    }
}

/// Set the value for an existing key in a map.
///
/// Finds the key, destroys the old value, and stores the new value.
/// Writes to `found_out` whether the key was found. The value is taken either
/// way: one that does not land is destroyed.
pub unsafe fn btreemap_set_value_impl(
    rt: &mut RtLocal,
    btreemap_value_ref: *mut u8,
    btreemap_tydesc: rtdt::TyDescRef,
    key_ref: *const u8,
    key_tydesc: rtdt::TyDescRef,
    value_in: *mut u8,
    value_tydesc: rtdt::TyDescRef,
    found_out: *mut bool,
) {
    unsafe {
        let ty = MapTy::of(btreemap_tydesc);
        let map_value_ty = btreemap_tydesc.map_value_ty();

        let map_ptr = btreemap_value_ref as *const Map;
        let root = (*map_ptr).root as *mut MapNode;

        *found_out = false;

        // The key's descriptor is checked once here, where it used to be
        // checked at every comparison; a key of another type is in no map.
        if root.is_null() || !super::cmp::eq_tydesc(key_tydesc, ty.key) {
            return crate::c::impls::destroy::any_destroy_local(rt, value_in, value_tydesc.as_ref());
        }

        let leaf = find_leaf_for_key(root, key_ref, ty);
        let len = read_node_len(leaf);
        let entries = Entries::leaf(leaf, ty);

        if let Ok(i) = search_keys(entries, len as usize, key_ref, ty) {
            let value_slot = entries.value(i);

            // Destroy old value.
            crate::c::impls::destroy::any_destroy_local(
                rt,
                value_slot,
                value_tydesc.as_ref(),
            );

            // Copy new value in.
            std::ptr::copy_nonoverlapping(
                value_in,
                value_slot,
                map_value_ty.size() as usize,
            );

            *found_out = true;
            return;
        }

        crate::c::impls::destroy::any_destroy_local(rt, value_in, value_tydesc.as_ref())
    }
}

impl MapTy<'_> {
    /// The fewest entries a leaf other than the root holds.
    fn leaf_min_len(&self) -> u32 {
        rtdt::node_min_len(self.leaf.capacity)
    }

    /// The fewest keys an internal node other than the root holds.
    fn internal_min_len(&self) -> u32 {
        rtdt::node_min_len(self.internal.capacity)
    }

    /// The fewest a node other than the root of the kind `tag` holds.
    fn min_len(&self, tag: &MapNodeTag) -> u32 {
        match tag {
            MapNodeTag::Leaf => self.leaf_min_len(),
            MapNodeTag::Internal => self.internal_min_len(),
        }
    }
}

/// Result of removing from a node.
#[derive(Debug, PartialEq, Eq)]
enum RemoveResult {
    /// Key was successfully removed.
    Removed,
    /// Key was not found.
    NotFound,
    /// Node underflowed after removal.
    Underflow,
}

/// Remove a key from a leaf node.
unsafe fn leaf_remove(
    rt: &mut RtLocal,
    leaf: *mut MapNode,
    key: *const u8,
    ty: MapTy,
) -> RemoveResult {
    unsafe {
        let len = read_node_len(leaf);
        let entries = Entries::leaf(leaf, ty);

        // Find the key in the leaf.
        if let Ok(i) = search_keys(entries, len as usize, key, ty) {
            // Found the key, destroy it and the value.
            crate::c::impls::destroy::any_destroy_local(rt, entries.key(i), ty.key.as_ref());
            crate::c::impls::destroy::any_destroy_local(rt, entries.value(i), ty.value.as_ref());

            // Shift remaining elements left.
            entries.shift(i + 1, i, (len - 1) as usize - i);

            write_node_len(leaf, len - 1);

            // Check if the leaf underflows.
            if len - 1 < ty.leaf_min_len() {
                return RemoveResult::Underflow;
            } else {
                return RemoveResult::Removed;
            }
        }

        RemoveResult::NotFound
    }
}

/// Borrow a key from the left sibling.
///
/// `skip` is the node's after: its range widens down to the key it takes.
/// So do the rest below, which take `skip` too.
unsafe fn borrow_from_left_leaf(
    rt: &mut RtLocal,
    parent: *mut MapNode,
    parent_key_idx: usize,
    left: *mut MapNode,
    node: *mut MapNode,
    skip: usize,
    ty: MapTy,
) -> RtResult {
    unsafe {
        let left_len = read_node_len(left);
        let node_len = read_node_len(node);

        let node_entries = Entries::leaf(node, ty).set_skip(skip, node_len as usize);

        // Shift node's elements right to make room, and move the last
        // element from left to node.
        node_entries.shift(0, 1, node_len as usize);
        Entries::leaf(left, ty).move_to((left_len - 1) as usize, node_entries, 0, 1);

        write_node_len(left, left_len - 1);
        write_node_len(node, node_len + 1);

        // Replace the parent's separator with a clone of the node's new first key.
        let parent_entries = Entries::internal(parent, ty);
        crate::c::impls::destroy::any_destroy_local(rt, parent_entries.key(parent_key_idx), ty.key.as_ref());
        parent_entries.clone_key_in(rt, parent_key_idx, node_entries.key(0), ty.key)?;
    }
    Ok(())
}

/// Borrow a key from the left sibling (internal node).
unsafe fn borrow_from_left_internal(
    _rt: &mut RtLocal,
    parent: *mut MapNode,
    parent_key_idx: usize,
    left: *mut MapNode,
    node: *mut MapNode,
    skip: usize,
    ty: MapTy,
) {
    unsafe {
        let left_len = read_node_len(left);
        let node_len = read_node_len(node);
        let left_entries = Entries::internal(left, ty);
        let left_children_ptr = internal_child_ptrs_ptr(left, ty);
        let node_entries = Entries::internal(node, ty).set_skip(skip, node_len as usize);
        let node_children_ptr = internal_child_ptrs_ptr(node, ty);
        let parent_entries = Entries::internal(parent, ty);

        // Shift node's keys and children right to make room. A node with no
        // keys left still has a child, which has to move too.
        node_entries.shift(0, 1, node_len as usize);
        std::ptr::copy(
            node_children_ptr,
            node_children_ptr.add(1),
            node_len as usize + 1,
        );

        // Move parent separator down to node, and the last key from left up
        // to the parent.
        parent_entries.move_to(parent_key_idx, node_entries, 0, 1);
        left_entries.move_to((left_len - 1) as usize, parent_entries, parent_key_idx, 1);

        // Move last child pointer from left to node.
        let left_last_child = *left_children_ptr.add(left_len as usize);
        *node_children_ptr.add(0) = left_last_child;

        write_node_len(left, left_len - 1);
        write_node_len(node, node_len + 1);
    }
}

/// Borrow a key from the right sibling (internal node).
unsafe fn borrow_from_right_internal(
    _rt: &mut RtLocal,
    parent: *mut MapNode,
    parent_key_idx: usize,
    node: *mut MapNode,
    right: *mut MapNode,
    skip: usize,
    ty: MapTy,
) {
    unsafe {
        let node_len = read_node_len(node);
        let node_entries = Entries::internal(node, ty).set_skip(skip, node_len as usize);
        let right_len = read_node_len(right);
        let node_children_ptr = internal_child_ptrs_ptr(node, ty);
        let right_entries = Entries::internal(right, ty);
        let right_children_ptr = internal_child_ptrs_ptr(right, ty);
        let parent_entries = Entries::internal(parent, ty);

        // Move parent separator down to node.
        parent_entries.move_to(parent_key_idx, node_entries, node_len as usize, 1);

        // Move first child pointer from right to node.
        let right_first_child = *right_children_ptr.add(0);
        *node_children_ptr.add(node_len as usize + 1) = right_first_child;

        // Move first key from right to parent.
        right_entries.move_to(0, parent_entries, parent_key_idx, 1);

        // Shift right's keys and children left.
        if right_len > 1 {
            right_entries.shift(1, 0, (right_len - 1) as usize);
            std::ptr::copy(
                right_children_ptr.add(1),
                right_children_ptr,
                right_len as usize,
            );
        }

        write_node_len(node, node_len + 1);
        write_node_len(right, right_len - 1);
    }
}

/// Borrow a key from the right sibling.
unsafe fn borrow_from_right_leaf(
    rt: &mut RtLocal,
    parent: *mut MapNode,
    parent_key_idx: usize,
    node: *mut MapNode,
    right: *mut MapNode,
    skip: usize,
    ty: MapTy,
) -> RtResult {
    unsafe {
        let node_len = read_node_len(node);
        let right_len = read_node_len(right);

        let right_entries = Entries::leaf(right, ty);
        let node_entries = Entries::leaf(node, ty).set_skip(skip, node_len as usize);

        // Move first element from right to node, and shift right's left.
        right_entries.move_to(0, node_entries, node_len as usize, 1);
        right_entries.shift(1, 0, (right_len - 1) as usize);

        write_node_len(node, node_len + 1);
        write_node_len(right, right_len - 1);

        // Replace the parent's separator with a clone of right's new first key.
        let parent_entries = Entries::internal(parent, ty);
        crate::c::impls::destroy::any_destroy_local(rt, parent_entries.key(parent_key_idx), ty.key.as_ref());
        parent_entries.clone_key_in(rt, parent_key_idx, right_entries.key(0), ty.key)?;
    }
    Ok(())
}

/// Merge node with its left sibling (internal node).
unsafe fn merge_with_left_internal(
    rt: &mut RtLocal,
    parent: *mut MapNode,
    parent_key_idx: usize,
    left: *mut MapNode,
    node: *mut MapNode,
    skip: usize,
    ty: MapTy,
) {
    unsafe {
        let left_len = read_node_len(left);
        let node_len = read_node_len(node);
        let left_entries = Entries::internal(left, ty).set_skip(skip, left_len as usize);
        let left_children_ptr = internal_child_ptrs_ptr(left, ty);
        let node_children_ptr = internal_child_ptrs_ptr(node, ty);

        // Move parent separator down to left; the caller removes its slot
        // from the parent without destroying it.
        Entries::internal(parent, ty).move_to(parent_key_idx, left_entries, left_len as usize, 1);

        // Move all keys from node to left.
        Entries::internal(node, ty).move_to(0, left_entries, (left_len + 1) as usize, node_len as usize);

        // Copy all child pointers from node to left.
        std::ptr::copy_nonoverlapping(
            node_children_ptr,
            left_children_ptr.add((left_len + 1) as usize),
            (node_len + 1) as usize,
        );

        write_node_len(left, left_len + 1 + node_len);

        // Free the merged node (but don't destroy keys/values, they're now in left).
        free_node(rt, node, ty);
    }
}

/// Merge node with its left sibling.
unsafe fn merge_with_left_leaf(
    rt: &mut RtLocal,
    left: *mut MapNode,
    node: *mut MapNode,
    skip: usize,
    ty: MapTy,
) {
    unsafe {
        let left_len = read_node_len(left);
        let node_len = read_node_len(node);

        // Move all elements from node to left.
        let left_entries = Entries::leaf(left, ty).set_skip(skip, left_len as usize);
        Entries::leaf(node, ty).move_to(0, left_entries, left_len as usize, node_len as usize);

        write_node_len(left, left_len + node_len);

        // Update next_leaf pointer.
        let node_next = *leaf_next_ptr_mut(node, ty);
        *leaf_next_ptr_mut(left, ty) = node_next;

        // Free the merged node.
        free_node(rt, node, ty);
    }
}

/// Remove a key from an internal node.
unsafe fn internal_remove_key(
    rt: &mut RtLocal,
    node: *mut MapNode,
    key_idx: usize,
    moved_out: bool,
    ty: MapTy,
) {
    unsafe {
        let len = read_node_len(node);
        let entries = Entries::internal(node, ty);
        let children_ptr = internal_child_ptrs_ptr(node, ty);

        // Destroy the key, unless it has been moved out.
        if !moved_out {
            crate::c::impls::destroy::any_destroy_local(rt, entries.key(key_idx), ty.key.as_ref());
        }

        // Shift keys left.
        entries.shift(key_idx + 1, key_idx, len as usize - 1 - key_idx);

        // Shift child pointers left.
        if key_idx + 1 < len as usize {
            std::ptr::copy(
                children_ptr.add(key_idx + 2),
                children_ptr.add(key_idx + 1),
                (len - 1 - key_idx as u32) as usize,
            );
        }

        write_node_len(node, len - 1);
    }
}

/// Fix underflow in a child of an internal node, `parent`, between `fences`.
///
/// The node that takes keys, from a sibling or by a merge, covers more than
/// it did, and its skip is lowered to the common prefix of its new fences
/// before they move in, which all its keys then share.
unsafe fn fix_underflow(
    rt: &mut RtLocal,
    parent: *mut MapNode,
    fences: Fences,
    child_idx: usize,
    ty: MapTy,
) -> RtResult<RemoveResult> {
    unsafe {
        let parent_len = read_node_len(parent);
        let children_ptr = internal_child_ptrs_ptr(parent, ty);
        let child = *children_ptr.add(child_idx);
        let child_tag = read_node_tag(child);
        let parent_entries = Entries::internal(parent, ty);
        let fences_of = |i: usize| fences.child(parent_entries, parent_len as usize, i);
        let key_of = |node: *mut MapNode, i: usize| match child_tag {
            MapNodeTag::Leaf => Entries::leaf(node, ty).key(i),
            MapNodeTag::Internal => Entries::internal(node, ty).key(i),
        };
        // The skip of a node between `lo` and `hi`, in a map that keeps any.
        let skip = |lo: *const u8, hi: *const u8| if ty.prefixed() { Fences { lo, hi }.skip() } else { 0 };

        // Try to borrow from left sibling.
        if child_idx > 0 {
            let left = *children_ptr.add(child_idx - 1);
            let left_len = read_node_len(left);

            if left_len > ty.min_len(&child_tag) {
                // The node's lower fence becomes the key it takes.
                let skip = skip(key_of(left, left_len as usize - 1), fences_of(child_idx).hi);
                match child_tag {
                    MapNodeTag::Leaf => {
                        borrow_from_left_leaf(
                            rt,
                            parent,
                            child_idx - 1,
                            left,
                            child,
                            skip,
                            ty,
                        )?;
                    }
                    MapNodeTag::Internal => {
                        borrow_from_left_internal(
                            rt,
                            parent,
                            child_idx - 1,
                            left,
                            child,
                            skip,
                            ty,
                        );
                    }
                }
                return Ok(RemoveResult::Removed);
            }
        }

        // Try to borrow from right sibling.
        if child_idx < parent_len as usize {
            let right = *children_ptr.add(child_idx + 1);
            let right_len = read_node_len(right);

            if right_len > ty.min_len(&child_tag) {
                // The node's upper fence becomes the right sibling's least
                // key after: a leaf's second, which its first leaves behind,
                // or an internal node's first, which moves up.
                let next = match child_tag {
                    MapNodeTag::Leaf => 1,
                    MapNodeTag::Internal => 0,
                };
                let skip = skip(fences_of(child_idx).lo, key_of(right, next));
                match child_tag {
                    MapNodeTag::Leaf => {
                        borrow_from_right_leaf(
                            rt,
                            parent,
                            child_idx,
                            child,
                            right,
                            skip,
                            ty,
                        )?;
                    }
                    MapNodeTag::Internal => {
                        borrow_from_right_internal(
                            rt,
                            parent,
                            child_idx,
                            child,
                            right,
                            skip,
                            ty,
                        );
                    }
                }
                return Ok(RemoveResult::Removed);
            }
        }

        // Must merge.
        if child_idx > 0 {
            // Merge with left sibling.
            let left = *children_ptr.add(child_idx - 1);
            let skip = skip(fences_of(child_idx - 1).lo, fences_of(child_idx).hi);
            let moved_out = match child_tag {
                MapNodeTag::Leaf => {
                    merge_with_left_leaf(rt, left, child, skip, ty);
                    false
                }
                MapNodeTag::Internal => {
                    merge_with_left_internal(rt, parent, child_idx - 1, left, child, skip, ty);
                    true
                }
            };
            internal_remove_key(rt, parent, child_idx - 1, moved_out, ty);
        } else {
            // Merge with right sibling.
            let right = *children_ptr.add(child_idx + 1);
            let skip = skip(fences_of(child_idx).lo, fences_of(child_idx + 1).hi);
            let moved_out = match child_tag {
                MapNodeTag::Leaf => {
                    merge_with_left_leaf(rt, child, right, skip, ty);
                    false
                }
                MapNodeTag::Internal => {
                    merge_with_left_internal(rt, parent, child_idx, child, right, skip, ty);
                    true
                }
            };
            internal_remove_key(rt, parent, child_idx, moved_out, ty);
        }

        // Check if parent underflows.
        let new_parent_len = read_node_len(parent);
        if new_parent_len < ty.internal_min_len() {
            Ok(RemoveResult::Underflow)
        } else {
            Ok(RemoveResult::Removed)
        }
    }
}

/// Remove a key from the subtree rooted at node.
unsafe fn remove_recursive(
    rt: &mut RtLocal,
    node: *mut MapNode,
    fences: Fences,
    key: *const u8,
    ty: MapTy,
) -> RtResult<RemoveResult> {
    unsafe {
        let tag = read_node_tag(node);
        match tag {
            MapNodeTag::Leaf => Ok(leaf_remove(rt, node, key, ty)),
            MapNodeTag::Internal => {
                let len = read_node_len(node) as usize;
                let children_ptr = internal_child_ptrs_ptr(node, ty);
                let entries = Entries::internal(node, ty);
                let child_idx = child_index(entries, len, key, ty);

                let child = *children_ptr.add(child_idx);
                let result = remove_recursive(rt, child, fences.child(entries, len, child_idx), key, ty)?;

                match result {
                    RemoveResult::Underflow => {
                        fix_underflow(rt, node, fences, child_idx, ty)
                    }
                    other => Ok(other),
                }
            }
        }
    }
}

/// Remove a key from the BTreeMap.
pub unsafe fn btreemap_remove_impl(
    rt: &mut RtLocal,
    btreemap_value_mut: *mut u8,
    btreemap_tydesc: rtdt::TyDescRef,
    key_ref: *const u8,
    _key_tydesc: rtdt::TyDescRef,
) -> RtResult {
    unsafe {
        assert!(!(btreemap_value_mut.is_null() || key_ref.is_null()), "an argument is null");
        remove(rt, btreemap_value_mut as *mut Map, key_ref, MapTy::of(btreemap_tydesc))?;
        Ok(())
    }
}

/// Remove a key and its value from a map, destroying both. Gives whether the
/// key was there.
///
/// A node left with too few entries borrows from a sibling or merges with
/// one, so no leaf but the root is ever empty, and a walk along the leaf
/// chain visits only leaves that hold something.
pub(crate) unsafe fn remove(rt: &mut RtLocal, map_ptr: *mut Map, key: *const u8, ty: MapTy) -> RtResult<bool> {
    unsafe {
        let root = (*map_ptr).root as *mut MapNode;
        if root.is_null() {
            return Ok(false);
        }

        let result = remove_recursive(rt, root, Fences::NONE, key, ty)?;
        if result == RemoveResult::NotFound {
            return Ok(false);
        }
        (*map_ptr).len -= rtdt::Index::ONE;

        // The root may hold as few as it likes, but not nothing: an internal
        // root left with one child hands the tree to it, and an empty leaf
        // root means an empty map.
        if result == RemoveResult::Underflow && read_node_len(root) == 0 {
            (*map_ptr).root = match read_node_tag(root) {
                MapNodeTag::Internal => *internal_child_ptrs_ptr(root, ty),
                MapNodeTag::Leaf => std::ptr::null(),
            };
            free_node(rt, root, ty);
        }
        Ok(true)
    }
}

/// Recursively clone a map subtree, collecting leaf nodes in order.
///
/// A failure leaves what was cloned so far to the runtime, which discards its
/// memory whole.
unsafe fn clone_tree_recursive(
    rt: &mut RtLocal,
    node: *const MapNode,
    ty: MapTy,
    leaves: &mut Vec<*mut MapNode>,
) -> RtResult<*mut MapNode> {
    unsafe {
        if node.is_null() {
            return Ok(std::ptr::null_mut());
        }

        let tag = read_node_tag(node);

        match tag {
            MapNodeTag::Internal => {
                // Allocate a new internal node.
                let new_node = alloc_internal_node(rt, ty)?;

                let len = read_node_len(node);
                write_node_len(new_node, len);

                let src = Entries::internal(node as *mut MapNode, ty);
                Entries::internal(new_node, ty).set_skip(src.skip(), 0).clone_from(rt, src, len as usize, ty)?;

                // Recursively clone all children.
                let children_ptr = internal_child_ptrs_ptr(node as *mut MapNode, ty);
                let new_children_ptr = internal_child_ptrs_ptr(new_node, ty);
                for i in 0..=(len as usize) {
                    let child = *children_ptr.add(i);
                    *new_children_ptr.add(i) = clone_tree_recursive(rt, child, ty, leaves)?;
                }

                Ok(new_node)
            }
            MapNodeTag::Leaf => {
                // Allocate a new leaf node.
                let new_leaf = alloc_leaf_node(rt, ty)?;

                let len = read_node_len(node);
                write_node_len(new_leaf, len);

                let src = Entries::leaf(node as *mut MapNode, ty);
                Entries::leaf(new_leaf, ty).set_skip(src.skip(), 0).clone_from(rt, src, len as usize, ty)?;

                // Collect this leaf in order (left-to-right traversal).
                leaves.push(new_leaf);

                Ok(new_leaf)
            }
        }
    }
}

/// Clone a map tree.
pub unsafe fn btreemap_clone_tree(
    rt: &mut RtLocal,
    root: *const MapNode,
    ty: MapTy,
) -> RtResult<*mut MapNode> {
    unsafe {
        let mut leaves = Vec::new();
        let new_root = clone_tree_recursive(rt, root, ty, &mut leaves)?;

        // Link leaf nodes via next_leaf pointers.
        if !leaves.is_empty() {
            let layout = ty.leaf;

            for i in 0..leaves.len() - 1 {
                let next_leaf_ptr = (leaves[i] as *mut u8).add(layout.next_leaf_offset as usize) as *mut *mut MapNode;
                *next_leaf_ptr = leaves[i + 1];
            }
        }

        Ok(new_root)
    }
}

/// Build a Map B-tree from sorted slices of already-instantiated keys and values.
///
/// Takes ownership of the keys and values by moving them from the input buffers
/// into the tree structure. The input buffers should not be used after this call.
/// Keys must already be sorted.
pub unsafe fn btreemap_build_from_sorted_slices(
    rt: &mut RtLocal,
    map_out: *mut Map,
    key_tydesc: rtdt::TyDescRef,
    value_tydesc: rtdt::TyDescRef,
    keys_ptr: *mut u8,
    values_ptr: *mut u8,
    num_entries: rtdt::IndexRepr,
) -> RtResult {
    unsafe {
        assert!(!map_out.is_null(), "map_out is null");

        // Called with the key and value types alone, so the layouts are worked
        // out here, once for the whole build.
        let ty = MapTy {
            key: key_tydesc,
            value: value_tydesc,
            leaf: rtdt::layout::compute_map_leaf_node_layout(key_tydesc, value_tydesc),
            internal: rtdt::layout::compute_map_internal_node_layout(key_tydesc),
            ord: super::cmp::KeyOrd::of(key_tydesc),
        };
        let num_entries = if keys_ptr.is_null() || values_ptr.is_null() { 0 } else { num_entries };
        build_from_sorted(rt, map_out, ty, keys_ptr, values_ptr, num_entries)
    }
}

/// `btreemap_build_from_sorted_slices`, for a map of type `ty`. A set's
/// values, of no size, may be at any pointer that is not null.
pub(crate) unsafe fn build_from_sorted(
    rt: &mut RtLocal,
    map_out: *mut Map,
    ty: MapTy,
    keys_ptr: *mut u8,
    values_ptr: *mut u8,
    num_entries: rtdt::IndexRepr,
) -> RtResult {
    unsafe {
        if num_entries == 0 {
            (*map_out).root = std::ptr::null();
            (*map_out).len = rtdt::Index::ZERO;
            return Ok(());
        }

        let key_size = ty.key.size() as usize;
        let value_size = ty.value.size() as usize;
        let leaf_layout = ty.leaf;

        // Step 1: Build all leaf nodes.
        let num_entries_usize = num_entries as usize;
        let num_leaves = num_entries_usize.div_ceil(leaf_layout.capacity as usize);
        let mut leaves: Vec<*mut MapNode> = Vec::with_capacity(num_leaves);

        let mut entry_idx = 0usize;

        for leaf_entries in split_evenly(num_entries_usize, num_leaves) {

            // Allocate leaf node.
            let leaf_node = rt.try_alloc(leaf_layout.size, leaf_layout.align, 1)?;

            // Initialize node header.
            *leaf_node = MapNodeTag::Leaf as u8;
            (*(leaf_node as *mut MapNode)).skip = 0;
            *(leaf_node.add(4) as *mut u32) = leaf_entries as u32;

            // Initialize next_leaf pointer to null (will be linked later).
            let next_leaf_ptr = leaf_node.add(leaf_layout.next_leaf_offset as usize) as *mut *mut MapNode;
            *next_leaf_ptr = std::ptr::null_mut();

            // Move keys and values from input buffers to leaf.
            let entries = Entries::leaf(leaf_node as *mut MapNode, ty);
            zero_lane_keys(entries, ty);
            for i in 0..leaf_entries {
                entries.put(
                    i,
                    keys_ptr.add((entry_idx + i) * key_size),
                    values_ptr.add((entry_idx + i) * value_size),
                );
            }

            leaves.push(leaf_node as *mut MapNode);
            entry_idx += leaf_entries;
        }

        // Link leaf nodes via next_leaf pointers.
        for i in 0..leaves.len() - 1 {
            let next_leaf_ptr = (leaves[i] as *mut u8).add(leaf_layout.next_leaf_offset as usize) as *mut *mut MapNode;
            *next_leaf_ptr = leaves[i + 1];
        }

        // If only one leaf, it's the root, whose skip stays 0.
        if leaves.len() == 1 {
            (*map_out).root = leaves[0] as *const MapNode;
            (*map_out).len = rtdt::Index(num_entries);
            return Ok(());
        }

        // Step 2: Build internal levels bottom-up.
        let internal_layout = ty.internal;
        let mut current_level = leaves;

        loop {
            let num_nodes = current_level.len();
            if num_nodes == 1 {
                (*map_out).root = current_level[0] as *const MapNode;
                (*map_out).len = rtdt::Index(num_entries);
                if ty.prefixed() {
                    set_skips(current_level[0], Fences::NONE, ty);
                }
                return Ok(());
            }

            // Build next level of internal nodes.
            let num_parents = num_nodes.div_ceil(internal_layout.capacity as usize + 1);
            let mut parents: Vec<*mut MapNode> = Vec::with_capacity(num_parents);

            let mut child_idx = 0usize;

            for num_children in split_evenly(num_nodes, num_parents) {

                // Allocate internal node.
                let internal_node = rt.try_alloc(internal_layout.size, internal_layout.align, 1)?;

                // Initialize node header: tag = Internal, len = num_children - 1 (number of keys).
                *internal_node = MapNodeTag::Internal as u8;
                (*(internal_node as *mut MapNode)).skip = 0;
                *(internal_node.add(4) as *mut u32) = (num_children - 1) as u32;

                let entries = Entries::internal(internal_node as *mut MapNode, ty);
                zero_lane_keys(entries, ty);
                let child_ptrs_array = internal_node.add(internal_layout.child_ptrs_offset as usize) as *mut *mut MapNode;

                // Set child pointers.
                for i in 0..num_children {
                    *child_ptrs_array.add(i) = current_level[child_idx + i];
                }

                // The separator before each child but the first is the least
                // key of that child's subtree: the first of its leftmost leaf.
                // An internal child's own first key is the least of its second
                // subtree only, and separating by it sent lookups for
                // everything in its first subtree to the wrong child.
                for i in 1..num_children {
                    let first = Entries::leaf(leftmost_leaf(current_level[child_idx + i], ty), ty).key(0);
                    entries.clone_key_in(rt, i - 1, first, ty.key)?;
                }

                parents.push(internal_node as *mut MapNode);
                child_idx += num_children;
            }

            current_level = parents;
        }
    }
}

/// Give every node below `node`, between `fences`, the skip of its fences,
/// for a tree built with none.
///
/// A bulk build makes its leaves before the separators that will fence them.
unsafe fn set_skips(node: *mut MapNode, fences: Fences, ty: MapTy) {
    unsafe {
        let len = read_node_len(node) as usize;
        match read_node_tag(node) {
            MapNodeTag::Leaf => {
                let _ = Entries::leaf(node, ty).set_skip(fences.skip(), len);
            }
            MapNodeTag::Internal => {
                let entries = Entries::internal(node, ty).set_skip(fences.skip(), len);
                let children = internal_child_ptrs_ptr(node, ty);
                for i in 0..=len {
                    set_skips(*children.add(i), fences.child(entries, len, i), ty);
                }
            }
        }
    }
}

/// Create a BTreeMap from a slice of key-value pairs.
///
/// Takes a slice of (K, V) tuples and creates a map by cloning and inserting each pair.
pub unsafe fn btreemap_clone_from_slice_impl(
    rt: &mut RtLocal,
    slice_ptr_ref: *const u8,
    slice_ptr_len: rtdt::IndexRepr,
    slice_element_tydesc: &TyDesc,
    btreemap_value_out: *mut u8,
    btreemap_tydesc: rtdt::TyDescRef,
) -> RtResult {
    unsafe {
        assert!(!btreemap_value_out.is_null(), "btreemap_value_out is null");

        // Create an empty map.
        btreemap_create_impl(rt, btreemap_value_out, btreemap_tydesc);

        // If the slice is empty, we're done.
        if slice_ptr_len == 0 || slice_ptr_ref.is_null() {
            return Ok(());
        }

        // Get map key and value type descriptors.
        let map_key_ty = btreemap_tydesc.map_key_ty();
        let map_value_ty = btreemap_tydesc.map_value_ty();

        // The slice element should be a tuple (K, V).
        let tuple_ty = rtdt::TyDescRef::from_ref(slice_element_tydesc);
        assert_eq!(tuple_ty.tuple_info().num_fields(), 2);

        let mut fields = tuple_ty.iter_tuple_fields();
        let key_field = fields.next().X();
        let value_field = fields.next().X();
        let element_size = tuple_ty.size() as usize;


        // Iterate through each element in the slice.
        for i in 0..slice_ptr_len {
            let element_ptr = slice_ptr_ref.add(i as usize * element_size);

            // Get pointers to key and value within the tuple.
            let key_ptr = element_ptr.add(key_field.offset() as usize);
            let value_ptr = element_ptr.add(value_field.offset() as usize);

            // Clone the key and value into temporary buffers.
            let mut key_buf = AlignedBuffer::for_tydesc(map_key_ty.as_ref());
            let mut value_buf = AlignedBuffer::for_tydesc(map_value_ty.as_ref());

            crate::c::impls::clone::clone_value(
                rt,
                key_ptr,
                key_field.tydesc().as_ref(),
                key_buf.as_mut_ptr(),
            )?;

            crate::c::impls::clone::clone_value(
                rt,
                value_ptr,
                value_field.tydesc().as_ref(),
                value_buf.as_mut_ptr(),
            )?;

            // Insert the cloned key-value pair into the map.
            btreemap_insert_impl(
                rt,
                btreemap_value_out,
                btreemap_tydesc,
                key_buf.as_mut_ptr(),
                map_key_ty,
                value_buf.as_mut_ptr(),
                map_value_ty,
            )?;

            // Note: btreemap_insert_impl takes ownership of key and value (by-move semantics),
            // so we don't need to destroy them here. The Vec will be dropped automatically.
        }
    }
    Ok(())
}

/// Starts a walk over a map at its least key; an empty map's walk is done
/// from the start.
pub unsafe fn btreemap_cursor_begin_impl(
    map_ref: *const u8,
    map_tydesc: rtdt::TyDescRef,
    cursor_out: *mut rtdt::TreeCursor,
) {
    unsafe {
        let ty = MapTy::of(map_tydesc);
        let layout = map_tydesc.map_leaf_layout();
        let root = (*(map_ref as *const Map)).root as *mut MapNode;
        let (leaf, elem, value, leaf_len) = if root.is_null() {
            (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0)
        } else {
            let leaf = leftmost_leaf(root, ty);
            let entries = Entries::leaf(leaf, ty);
            (leaf, entries.keys(), entries.values(), read_node_len(leaf))
        };
        cursor_out.write(rtdt::TreeCursor {
            leaf: leaf as *const u8,
            elem,
            value,
            elem_stride: map_tydesc.map_key_ty().size() as usize,
            value_stride: map_tydesc.map_value_ty().size() as usize,
            slot: 0,
            leaf_len,
            next_leaf_offset: layout.next_leaf_offset,
            keys_offset: layout.keys_offset,
            values_offset: layout.values_offset,
        });
    }
}
