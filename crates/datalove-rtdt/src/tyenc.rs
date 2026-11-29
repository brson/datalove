//! The binary encoding of datalit types, and the order of types it defines.
//!
//! A type is written as a tag byte for its constructor and then its parts:
//! names as escaped strings, counts and ranks as ordered varints, and the
//! types inside it. The encoding is canonical, so two types are the same
//! exactly when their encodings are, and the order of types is the byte order
//! of their encodings. That is the order a `data` sorts by before its value.
//!
//! A descriptor of a recursive type is a graph with a cycle in it, and the
//! runtime takes two descriptors to be one type when they unfold to the same
//! infinite tree. So the encoding is a function of that tree: walking down
//! from the root, a type equal to one of its own ancestors is written as a
//! reference back to it, and an ancestor referred to is written with a `rec`
//! binder before it. A recursive type and any unfolding of it, at any depth,
//! encode alike.

use crate::bisim::{Graph, GraphPiece};
use crate::ordered::write_varint;
use crate::{TyDescRef, TyTag};

pub use crate::bisim::same_type;

/// The tag bytes of the type encoding.
///
/// These are the format, not the runtime's `TyTag` numbering, though they
/// happen to agree with it: changing one must not change the other.
pub mod tag {
    pub const BOOL: u8 = 0x01;
    pub const U8: u8 = 0x10;
    pub const I8: u8 = 0x11;
    pub const U16: u8 = 0x12;
    pub const I16: u8 = 0x13;
    pub const U32: u8 = 0x14;
    pub const I32: u8 = 0x15;
    pub const U64: u8 = 0x16;
    pub const I64: u8 = 0x17;
    pub const INDEX: u8 = 0x18;
    pub const OFFSET: u8 = 0x19;
    pub const F32: u8 = 0x20;
    pub const F64: u8 = 0x21;
    pub const INT: u8 = 0x30;
    pub const TUPLE: u8 = 0x40;
    pub const STRUCT: u8 = 0x41;
    pub const ENUM: u8 = 0x42;
    pub const ATOM: u8 = 0x43;
    pub const TERM: u8 = 0x44;
    pub const LIST: u8 = 0x50;
    pub const STRING: u8 = 0x51;
    pub const MAP: u8 = 0x52;
    pub const SET: u8 = 0x53;
    pub const TENSOR: u8 = 0x54;
    pub const TABLE: u8 = 0x55;
    pub const OPTION: u8 = 0x60;
    pub const RESULT: u8 = 0x61;
    pub const DATA: u8 = 0x70;
    pub const ERROR: u8 = 0x71;
    /// A binder: the type after it may refer back to it.
    pub const REC: u8 = 0x90;
    /// A reference to an enclosing binder, by de Bruijn index.
    pub const VAR: u8 = 0x91;
}

/// Append the encoding of a type.
///
/// The descriptor's graph is numbered by bisimilarity class first, so that
/// finding whether a type equals one of its ancestors is a lookup by class.
/// The work is that of the classes, O(m log n) for a graph of n nodes and m
/// parts, and then a step per byte written.
///
/// # Panics
///
/// On a template's type parameter, which is never the type of a value.
pub fn encode_type(td: TyDescRef<'_>, out: &mut Vec<u8>) {
    let graph = Graph::new(td);
    assert!(
        graph.nodes.iter().all(|n| n.td.type_tag() != TyTag::Param),
        "a template's parameter is not the type of a value",
    );
    let classes = graph.classes();
    let mut fold = Fold {
        graph: &graph,
        classes: &classes,
        on_path: vec![NOT_ON_PATH; graph.nodes.len()],
        referred_to: Vec::new(),
    };
    let tree = fold.fold(0);
    let mut binders = Binders { written: Vec::new(), before: vec![0] };
    write_tree(&graph, &tree, &mut binders, out);
}

/// The encoding of a type.
pub fn type_bytes(td: TyDescRef<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    encode_type(td, &mut out);
    out
}

/// The order of two types: the byte order of their encodings.
pub fn cmp_types(a: TyDescRef<'_>, b: TyDescRef<'_>) -> std::cmp::Ordering {
    if std::ptr::eq(a.as_ptr(), b.as_ptr()) {
        return std::cmp::Ordering::Equal;
    }
    type_bytes(a).cmp(&type_bytes(b))
}

/// An enum's variants in name order, the order the encoding writes them in.
pub fn sorted_variants<'a>(td: TyDescRef<'a>) -> Vec<(&'a str, Option<TyDescRef<'a>>)> {
    let mut variants: Vec<_> = td.iter_enum_variants().map(|v| (v.name(), v.payload())).collect();
    variants.sort_by(|a, b| a.0.cmp(b.0));
    variants
}

/// A type as it will be written, with its recursion folded.
enum Folded {
    /// A node of the graph, and the trees of its parts in order.
    Node { node: u32, parts: Vec<Folded>, referred_to: bool },
    /// A reference back to the ancestor at this depth.
    Back(usize),
}

const NOT_ON_PATH: u32 = u32::MAX;

struct Fold<'g, 'a> {
    graph: &'g Graph<'a>,
    classes: &'g [u32],
    /// For each class, the depth of the ancestor of that class on the path
    /// from the root, if there is one. There is at most one: had there been
    /// two, the lower would have been folded into the upper.
    on_path: Vec<u32>,
    /// For each ancestor on the path, whether something below refers to it.
    referred_to: Vec<bool>,
}

impl Fold<'_, '_> {
    fn fold(&mut self, node: u32) -> Folded {
        let class = self.classes[node as usize] as usize;
        let depth = self.on_path[class];
        if depth != NOT_ON_PATH {
            self.referred_to[depth as usize] = true;
            return Folded::Back(depth as usize);
        }
        self.on_path[class] = self.referred_to.len() as u32;
        self.referred_to.push(false);
        let parts = self.graph.nodes[node as usize].pieces.iter()
            .filter_map(|piece| match piece {
                GraphPiece::Part(p) => Some(*p),
                GraphPiece::Bytes(_) => None,
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|p| self.fold(p))
            .collect();
        let referred_to = self.referred_to.pop().expect("pushed above");
        self.on_path[class] = NOT_ON_PATH;
        Folded::Node { node, parts, referred_to }
    }
}

/// The ancestors of what is being written, and which were written with a
/// binder.
struct Binders {
    written: Vec<bool>,
    /// How many of the ancestors above each depth have a binder: `before[d]`
    /// counts those above depth `d`, so a reference's de Bruijn index is a
    /// subtraction.
    before: Vec<u32>,
}

fn write_tree(graph: &Graph<'_>, tree: &Folded, binders: &mut Binders, out: &mut Vec<u8>) {
    match tree {
        Folded::Back(depth) => {
            debug_assert!(binders.written[*depth], "a reference is to a binder");
            let index = binders.before[binders.written.len()] - binders.before[depth + 1];
            out.push(tag::VAR);
            write_varint(out, index as u64);
        }
        Folded::Node { node, parts, referred_to } => {
            if *referred_to {
                out.push(tag::REC);
            }
            let above = binders.before[binders.written.len()];
            binders.written.push(*referred_to);
            binders.before.push(above + *referred_to as u32);
            let mut parts = parts.iter();
            for piece in &graph.nodes[*node as usize].pieces {
                match piece {
                    GraphPiece::Bytes(b) => out.extend_from_slice(b),
                    GraphPiece::Part(_) => {
                        let part = parts.next().expect("a tree for each part");
                        write_tree(graph, part, binders, out);
                    }
                }
            }
            binders.written.pop();
            binders.before.pop();
        }
    }
}
