//! Which type descriptors describe the same type.
//!
//! A descriptor of a recursive type is a graph with a cycle in it, and two
//! descriptors are of one type when they unfold to the same infinite tree:
//! when they are bisimilar. Each node is looked at as its label -- the bytes
//! the type encoding writes for it, which hold its tag, names, counts and
//! rank -- and its parts in order. Two nodes are bisimilar when their labels
//! are equal and their parts are bisimilar, place by place.
//!
//! [`same_type`] decides that for two descriptors in near-linear time, with
//! the union-find of Hopcroft and Karp. [`Graph::classes`] numbers every node
//! of one graph by its bisimilarity class, in O(m log n) for m parts and n
//! nodes, with Valmari's partition refinement; the type encoding folds a
//! recursive type with it.

// This crate does not depend on bcts, which brings salsa, so it cannot use
// `LookupMap`. Its hash containers here are only looked up in, never walked.
#![allow(clippy::disallowed_types)]

use std::collections::HashMap;

use crate::ordered::{write_str, write_varint};
use crate::tyenc::{sorted_variants, tag};
use crate::{TyDesc, TyDescRef, TyTag};

/// A node's label byte for a template's parameter, which no type encoding
/// writes.
const PARAM: u8 = 0x80;

/// A piece of a node: bytes the type encoding writes, or a part.
pub(crate) enum Piece<'a> {
    Bytes(Vec<u8>),
    Part(TyDescRef<'a>),
}

/// A node's pieces in the order the type encoding writes them.
///
/// A template's parameter is labelled by its index, though the encoding
/// refuses one.
pub(crate) fn pieces(td: TyDescRef<'_>) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let bytes = |out: &mut Vec<Piece<'_>>, f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = Vec::new();
        f(&mut b);
        out.push(Piece::Bytes(b));
    };
    let one = |t: u8| move |b: &mut Vec<u8>| b.push(t);
    match td.type_tag() {
        TyTag::Bool => bytes(&mut out, &one(tag::BOOL)),
        TyTag::U8 => bytes(&mut out, &one(tag::U8)),
        TyTag::I8 => bytes(&mut out, &one(tag::I8)),
        TyTag::U16 => bytes(&mut out, &one(tag::U16)),
        TyTag::I16 => bytes(&mut out, &one(tag::I16)),
        TyTag::U32 => bytes(&mut out, &one(tag::U32)),
        TyTag::I32 => bytes(&mut out, &one(tag::I32)),
        TyTag::U64 => bytes(&mut out, &one(tag::U64)),
        TyTag::I64 => bytes(&mut out, &one(tag::I64)),
        TyTag::Index => bytes(&mut out, &one(tag::INDEX)),
        TyTag::Offset => bytes(&mut out, &one(tag::OFFSET)),
        TyTag::F32 => bytes(&mut out, &one(tag::F32)),
        TyTag::F64 => bytes(&mut out, &one(tag::F64)),
        TyTag::Int => bytes(&mut out, &one(tag::INT)),
        TyTag::String => bytes(&mut out, &one(tag::STRING)),
        TyTag::Data => bytes(&mut out, &one(tag::DATA)),
        TyTag::Error => bytes(&mut out, &one(tag::ERROR)),
        TyTag::Param => {
            let index = unsafe { td.as_ref().type_info.param.index };
            bytes(&mut out, &|b| {
                b.push(PARAM);
                write_varint(b, index as u64);
            });
        }
        TyTag::Atom => bytes(&mut out, &|b| {
            b.push(tag::ATOM);
            write_str(b, td.atom_info().0);
        }),
        TyTag::Term => {
            let (name, payload) = td.term_info();
            bytes(&mut out, &|b| {
                b.push(tag::TERM);
                write_str(b, name);
            });
            out.push(Piece::Part(payload));
        }
        TyTag::Tuple => {
            bytes(&mut out, &|b| {
                b.push(tag::TUPLE);
                write_varint(b, td.tuple_info().num_fields() as u64);
            });
            for field in td.iter_tuple_fields() {
                out.push(Piece::Part(field.tydesc()));
            }
        }
        TyTag::Struct => {
            bytes(&mut out, &|b| {
                b.push(tag::STRUCT);
                write_varint(b, td.struct_info().num_fields() as u64);
            });
            for field in td.iter_struct_fields() {
                bytes(&mut out, &|b| write_str(b, field.name()));
                out.push(Piece::Part(field.tydesc()));
            }
        }
        TyTag::Enum => {
            let variants = sorted_variants(td);
            bytes(&mut out, &|b| {
                b.push(tag::ENUM);
                write_varint(b, variants.len() as u64);
            });
            for (name, payload) in variants {
                bytes(&mut out, &|b| {
                    write_str(b, name);
                    b.push(payload.is_some() as u8);
                });
                if let Some(payload) = payload {
                    out.push(Piece::Part(payload));
                }
            }
        }
        TyTag::Table => {
            bytes(&mut out, &|b| {
                b.push(tag::TABLE);
                write_varint(b, td.table_num_columns() as u64);
            });
            for column in td.table_column_tydescs() {
                bytes(&mut out, &|b| write_str(b, column.name()));
                out.push(Piece::Part(column.tydesc()));
            }
        }
        TyTag::List => {
            bytes(&mut out, &one(tag::LIST));
            out.push(Piece::Part(td.list_element_ty()));
        }
        TyTag::Set => {
            bytes(&mut out, &one(tag::SET));
            out.push(Piece::Part(td.set_element_ty()));
        }
        TyTag::Map => {
            bytes(&mut out, &one(tag::MAP));
            out.push(Piece::Part(td.map_key_ty()));
            out.push(Piece::Part(td.map_value_ty()));
        }
        TyTag::Tensor => {
            bytes(&mut out, &one(tag::TENSOR));
            out.push(Piece::Part(td.tensor_element_ty()));
            bytes(&mut out, &|b| write_varint(b, td.tensor_rank() as u64));
        }
        TyTag::Option => {
            bytes(&mut out, &one(tag::OPTION));
            out.push(Piece::Part(td.option_inner_ty()));
        }
        TyTag::Result => {
            bytes(&mut out, &one(tag::RESULT));
            out.push(Piece::Part(td.result_ok_ty()));
        }
    }
    out
}

/// A node's label and parts: what bisimilarity compares.
fn label_and_parts(td: TyDescRef<'_>) -> (Vec<u8>, Vec<TyDescRef<'_>>) {
    let mut label = Vec::new();
    let mut parts = Vec::new();
    for piece in pieces(td) {
        match piece {
            Piece::Bytes(b) => label.extend_from_slice(&b),
            Piece::Part(p) => parts.push(p),
        }
    }
    (label, parts)
}

/// Whether two descriptors describe the same type: whether they unfold to the
/// same tree.
///
/// Sizes and offsets are not compared, as they follow from the structure.
///
/// Hopcroft and Karp's check: pairs found alike are merged in a union-find,
/// and a pair already in one set is not looked at again. Each merge joins
/// two sets, so there are fewer merges than nodes, and the work is near
/// linear in the two graphs.
pub fn same_type(a: TyDescRef<'_>, b: TyDescRef<'_>) -> bool {
    if std::ptr::eq(a.as_ptr(), b.as_ptr()) {
        return true;
    }
    let mut sets = UnionFind::default();
    let mut work = vec![(a, b)];
    while let Some((x, y)) = work.pop() {
        let (rx, ry) = (sets.find_ptr(x.as_ptr()), sets.find_ptr(y.as_ptr()));
        if rx == ry {
            continue;
        }
        if x.type_tag() != y.type_tag() {
            return false;
        }
        let (label_x, parts_x) = label_and_parts(x);
        let (label_y, parts_y) = label_and_parts(y);
        if label_x != label_y {
            return false;
        }
        sets.union(rx, ry);
        work.extend(parts_x.into_iter().zip(parts_y));
    }
    true
}

/// A union-find over descriptors, by address.
#[derive(Default)]
pub struct UnionFind {
    index: HashMap<*const TyDesc, u32>,
    parent: Vec<u32>,
}

impl UnionFind {
    /// The representative of the set a descriptor is in, which starts alone.
    pub fn find_ptr(&mut self, td: *const TyDesc) -> u32 {
        let next = self.parent.len() as u32;
        let i = *self.index.entry(td).or_insert(next);
        if i == next {
            self.parent.push(i);
        }
        self.find(i)
    }

    fn find(&mut self, mut i: u32) -> u32 {
        while self.parent[i as usize] != i {
            let grandparent = self.parent[self.parent[i as usize] as usize];
            self.parent[i as usize] = grandparent;
            i = grandparent;
        }
        i
    }

    /// Join two sets, given their representatives.
    pub fn union(&mut self, a: u32, b: u32) {
        self.parent[a as usize] = b;
    }
}

/// The nodes a descriptor reaches, each once, numbered from the root at 0.
pub(crate) struct Graph<'a> {
    pub(crate) nodes: Vec<Node<'a>>,
}

pub(crate) struct Node<'a> {
    pub(crate) td: TyDescRef<'a>,
    pub(crate) pieces: Vec<GraphPiece>,
}

/// A piece of a node in a graph, its part named by node number.
pub(crate) enum GraphPiece {
    Bytes(Vec<u8>),
    Part(u32),
}

impl<'a> Graph<'a> {
    pub(crate) fn new(root: TyDescRef<'a>) -> Graph<'a> {
        let mut index: HashMap<*const TyDesc, u32> = HashMap::new();
        let mut nodes: Vec<Node<'a>> = Vec::new();
        let mut number = |td: TyDescRef<'a>, nodes: &mut Vec<Node<'a>>, todo: &mut Vec<u32>| -> u32 {
            *index.entry(td.as_ptr()).or_insert_with(|| {
                let i = nodes.len() as u32;
                nodes.push(Node { td, pieces: Vec::new() });
                todo.push(i);
                i
            })
        };
        let mut todo = Vec::new();
        number(root, &mut nodes, &mut todo);
        while let Some(i) = todo.pop() {
            let td = nodes[i as usize].td;
            let graph_pieces = pieces(td).into_iter()
                .map(|piece| match piece {
                    Piece::Bytes(b) => GraphPiece::Bytes(b),
                    Piece::Part(p) => GraphPiece::Part(number(p, &mut nodes, &mut todo)),
                })
                .collect();
            nodes[i as usize].pieces = graph_pieces;
        }
        Graph { nodes }
    }

    /// Each node's bisimilarity class, numbered densely.
    ///
    /// The nodes are a deterministic automaton whose letters are places among
    /// a node's parts, and the classes are its states once minimized, with
    /// the nodes first divided by label. Valmari's algorithm for automata
    /// whose transitions may be missing ("Fast brief practical DFA
    /// minimization", 2012).
    pub(crate) fn classes(&self) -> Vec<u32> {
        let n = self.nodes.len();
        let mut labels: HashMap<Vec<u8>, u32> = HashMap::new();
        let mut node_keys = Vec::with_capacity(n);
        // A transition per part: from its node, to the part, at its place.
        let (mut tail, mut head, mut place) = (Vec::new(), Vec::new(), Vec::new());
        for (i, node) in self.nodes.iter().enumerate() {
            let mut label = Vec::new();
            let mut k = 0u32;
            for piece in &node.pieces {
                match piece {
                    GraphPiece::Bytes(b) => label.extend_from_slice(b),
                    GraphPiece::Part(p) => {
                        tail.push(i as u32);
                        head.push(*p);
                        place.push(k);
                        k += 1;
                    }
                }
            }
            let next = labels.len() as u32;
            node_keys.push(*labels.entry(label).or_insert(next));
        }
        let m = tail.len();

        let mut blocks = Refinable::by_key(&node_keys, labels.len());
        let places = place.iter().max().map_or(0, |&p| p as usize + 1);
        let mut cords = Refinable::by_key(&place, places);

        // The transitions into each node.
        let mut into_first = vec![0u32; n + 1];
        for &h in &head {
            into_first[h as usize + 1] += 1;
        }
        for q in 0..n {
            into_first[q + 1] += into_first[q];
        }
        let mut into = vec![0u32; m];
        let mut fill = into_first.clone();
        for (t, &h) in head.iter().enumerate() {
            into[fill[h as usize] as usize] = t as u32;
            fill[h as usize] += 1;
        }

        let (mut b, mut c) = (1, 0);
        while c < cords.sets {
            for i in cords.first[c]..cords.past[c] {
                blocks.mark(tail[cords.elems[i as usize] as usize]);
            }
            blocks.split();
            c += 1;
            while b < blocks.sets {
                for i in blocks.first[b]..blocks.past[b] {
                    let q = blocks.elems[i as usize] as usize;
                    for j in into_first[q]..into_first[q + 1] {
                        cords.mark(into[j as usize]);
                    }
                }
                cords.split();
                b += 1;
            }
        }
        blocks.set_of
    }
}

/// A partition of `0..n` that is refined by marking elements and splitting
/// each set touched into its marked and unmarked elements.
struct Refinable {
    sets: usize,
    /// The elements, each set's together.
    elems: Vec<u32>,
    /// Where each element is in `elems`.
    loc: Vec<u32>,
    set_of: Vec<u32>,
    /// Where each set's elements begin and end in `elems`.
    first: Vec<u32>,
    past: Vec<u32>,
    /// How many of each set's elements are marked: its first ones.
    marked: Vec<u32>,
    touched: Vec<u32>,
}

impl Refinable {
    /// The partition of `0..keys.len()` by key, each key below `num_keys`.
    fn by_key(keys: &[u32], num_keys: usize) -> Refinable {
        let n = keys.len();
        let mut start = vec![0u32; num_keys + 1];
        for &k in keys {
            start[k as usize + 1] += 1;
        }
        for k in 0..num_keys {
            start[k + 1] += start[k];
        }
        let mut elems = vec![0u32; n];
        let mut loc = vec![0u32; n];
        let mut fill = start.clone();
        for (e, &k) in keys.iter().enumerate() {
            let at = fill[k as usize];
            elems[at as usize] = e as u32;
            loc[e] = at;
            fill[k as usize] += 1;
        }
        let mut first = vec![0u32; n.max(1)];
        let mut past = vec![0u32; n.max(1)];
        let mut set_of = vec![0u32; n];
        let mut sets = 0;
        for k in 0..num_keys {
            if start[k] == start[k + 1] {
                continue;
            }
            first[sets] = start[k];
            past[sets] = start[k + 1];
            for i in start[k]..start[k + 1] {
                set_of[elems[i as usize] as usize] = sets as u32;
            }
            sets += 1;
        }
        Refinable { sets, elems, loc, set_of, first, past, marked: vec![0; n.max(1)], touched: Vec::new() }
    }

    /// Mark an element not yet marked.
    fn mark(&mut self, e: u32) {
        let s = self.set_of[e as usize] as usize;
        let i = self.loc[e as usize];
        let j = self.first[s] + self.marked[s];
        self.elems[i as usize] = self.elems[j as usize];
        self.loc[self.elems[i as usize] as usize] = i;
        self.elems[j as usize] = e;
        self.loc[e as usize] = j;
        if self.marked[s] == 0 {
            self.touched.push(s as u32);
        }
        self.marked[s] += 1;
    }

    /// Split each set touched in two, the smaller half becoming a new set.
    fn split(&mut self) {
        while let Some(s) = self.touched.pop() {
            let s = s as usize;
            let j = self.first[s] + self.marked[s];
            if j == self.past[s] {
                self.marked[s] = 0;
                continue;
            }
            let z = self.sets;
            if self.marked[s] <= self.past[s] - j {
                self.first[z] = self.first[s];
                self.past[z] = j;
                self.first[s] = j;
            } else {
                self.past[z] = self.past[s];
                self.first[z] = j;
                self.past[s] = j;
            }
            for i in self.first[z]..self.past[z] {
                self.set_of[self.elems[i as usize] as usize] = z as u32;
            }
            self.marked[s] = 0;
            self.marked[z] = 0;
            self.sets += 1;
        }
    }
}
