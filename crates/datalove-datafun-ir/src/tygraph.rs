//! IR types as a graph of shared nodes, for the backends that emit their
//! descriptors as static data.
//!
//! An `IrType` is a tree of boxes. A backend that looks each part of a type
//! up by the whole part, or asks each part its layout, is quadratic in the
//! type's depth: every question about a part walks everything below it. So
//! an emitter interns its types into a [`TyGraph`] first, bottom up: each
//! node names its parts by [`TyId`], equal nodes get one id, and interning a
//! type costs its size once. What a node is -- dynamic, copy, its layout --
//! is worked out as it is interned, from its parts' answers.
//!
//! [`emit`] then walks a type's graph for an [`Emit`]ter, handing it each
//! node once with its parts' outputs and layouts. A recursive type is not
//! unfolded: its output is reserved first, its body emitted into it, and a
//! reference back to it is the reservation. Its layout is its body's, which
//! is worked out with what collections hold left out: the type recurs only
//! inside collections, whose layouts do not depend on what they hold.
//!
//! The layouts are the IR's, as [`crate::layout::layout_of`] gives them: a
//! dynamic type is laid out as a pointer.

use rmx::prelude::*;
use bct::lookup::LookupMap;
use datalove_rtdt::layout as rtl;

use crate::IrType;
use crate::layout::{TypeLayout, dynamic_layout, layout_of};

/// A node's number within its [`TyGraph`].
pub type TyId = u32;

/// One node of a type, its parts named by id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TyNode {
    /// A type with no parts: a scalar, `Unit`, an atom, a cursor, a type
    /// parameter.
    Leaf(IrType),
    Tuple(Vec<TyId>),
    Struct(Vec<(String, TyId)>),
    Enum(Vec<(String, Option<TyId>)>),
    Table(Vec<(String, TyId)>),
    Term(String, TyId),
    List(TyId),
    Set(TyId),
    Map(TyId, TyId),
    Option(TyId),
    Result(TyId),
    Tensor(TyId, u32),
    Ref(TyId),
    /// A recursive type: its body, in which `Var(0)` is the whole.
    Rec(TyId),
    /// A reference to an enclosing `Rec` by de Bruijn index.
    Var(u32),
}

impl TyNode {
    /// The node's parts in order: an enum's payloads, skipping variants with
    /// none.
    pub fn parts(&self) -> Vec<TyId> {
        match self {
            TyNode::Leaf(_) | TyNode::Var(_) => Vec::new(),
            TyNode::Tuple(fs) => fs.clone(),
            TyNode::Struct(fs) | TyNode::Table(fs) => fs.iter().map(|(_, f)| *f).collect(),
            TyNode::Enum(vs) => vs.iter().filter_map(|(_, p)| *p).collect(),
            TyNode::Term(_, p) | TyNode::List(p) | TyNode::Set(p) | TyNode::Option(p) | TyNode::Result(p)
            | TyNode::Tensor(p, _) | TyNode::Ref(p) | TyNode::Rec(p) => vec![*p],
            TyNode::Map(k, v) => vec![*k, *v],
        }
    }

    fn is_collection(&self) -> bool {
        matches!(self, TyNode::List(_) | TyNode::Set(_) | TyNode::Map(..) | TyNode::Tensor(..) | TyNode::Table(_))
    }
}

/// What a node is, worked out as it is interned.
#[derive(Clone, Debug)]
struct Info {
    dynamic: bool,
    copy: bool,
    /// How many binders out the node refers: 0 for a closed node.
    free: u32,
    /// The node's layout, if it does not depend on the recursive types
    /// around it.
    layout: Option<TypeLayout>,
}

/// Interned IR types.
#[derive(Clone, Default)]
pub struct TyGraph {
    nodes: Vec<TyNode>,
    ids: LookupMap<TyNode, TyId>,
    info: Vec<Info>,
}

impl TyGraph {
    pub fn new() -> TyGraph {
        TyGraph::default()
    }

    /// How many nodes there are, which bounds every id.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn node(&self, id: TyId) -> &TyNode {
        &self.nodes[id as usize]
    }

    /// How a map's or set's nodes search keys of this type,
    /// `IrType::node_keys`.
    pub fn node_keys(&self, id: TyId) -> datalove_rtdt::layout::NodeKeys {
        match self.node(id) {
            TyNode::Leaf(ty) => ty.node_keys(),
            _ => datalove_rtdt::layout::NodeKeys::Compared,
        }
    }

    /// Whether the type mentions a type parameter.
    pub fn is_dynamic(&self, id: TyId) -> bool {
        self.info[id as usize].dynamic
    }

    /// `IrType::is_copy` of the type.
    pub fn is_copy(&self, id: TyId) -> bool {
        self.info[id as usize].copy
    }

    /// Whether the node refers to no binder outside itself.
    pub fn is_closed(&self, id: TyId) -> bool {
        self.info[id as usize].free == 0
    }

    /// The id of a type, interning it and its parts.
    pub fn intern(&mut self, ty: &IrType) -> TyId {
        let node = node_with(ty, &mut |part| self.intern(part));
        self.intern_node(node)
    }

    /// The id of a type with each of its type parameters `Param(i)` replaced
    /// by the node `subst[i]`.
    pub fn intern_subst(&mut self, ty: &IrType, subst: &[TyId]) -> TyId {
        match ty {
            IrType::Param(i) => subst[*i as usize],
            _ => {
                let node = node_with(ty, &mut |part| self.intern_subst(part, subst));
                self.intern_node(node)
            }
        }
    }

    /// The id of a type already interned, if it is.
    pub fn find(&self, ty: &IrType) -> Option<TyId> {
        let mut missing = false;
        let node = node_with(ty, &mut |p| self.find(p).unwrap_or_else(|| {
            missing = true;
            0
        }));
        if missing {
            return None;
        }
        self.ids.get(&node).copied()
    }

    /// A node's type, its parts each given by `part`.
    pub fn rebuild(&self, id: TyId, part: &mut dyn FnMut(TyId) -> IrType) -> IrType {
        let mut boxed = |p: TyId| Box::new(part(p));
        match self.node(id).C() {
            TyNode::Leaf(ty) => ty,
            TyNode::Tuple(fs) => IrType::Tuple(fs.into_iter().map(|f| *boxed(f)).collect()),
            TyNode::Struct(fs) => IrType::Struct(fs.into_iter().map(|(n, f)| (n, *boxed(f))).collect()),
            TyNode::Enum(vs) => IrType::Enum(vs.into_iter().map(|(n, p)| (n, p.map(|p| *boxed(p)))).collect()),
            TyNode::Table(cs) => IrType::Table(cs.into_iter().map(|(n, c)| (n, boxed(c))).collect()),
            TyNode::Term(n, p) => IrType::Term(n, boxed(p)),
            TyNode::List(e) => IrType::List(boxed(e)),
            TyNode::Set(e) => IrType::Set(boxed(e)),
            TyNode::Map(k, v) => {
                let k = boxed(k);
                IrType::Map(k, boxed(v))
            }
            TyNode::Option(i) => IrType::Option(boxed(i)),
            TyNode::Result(o) => IrType::Result(boxed(o)),
            TyNode::Tensor(e, rank) => IrType::Tensor(boxed(e), rank),
            TyNode::Ref(i) => IrType::Ref(boxed(i)),
            TyNode::Rec(b) => IrType::Rec(boxed(b)),
            TyNode::Var(i) => IrType::RecVar(i),
        }
    }

    /// A node's type, whole.
    pub fn to_ir(&self, id: TyId) -> IrType {
        self.rebuild(id, &mut |p| self.to_ir(p))
    }

    /// The id of a node whose parts are interned already.
    pub fn intern_node(&mut self, node: TyNode) -> TyId {
        if let Some(&id) = self.ids.get(&node) {
            return id;
        }
        let info = self.info_of(&node);
        let id = self.nodes.len() as TyId;
        self.nodes.push(node.C());
        self.ids.insert(node, id);
        self.info.push(info);
        id
    }

    fn info_of(&self, node: &TyNode) -> Info {
        let parts = node.parts();
        let part = |p: &TyId| &self.info[*p as usize];
        let dynamic = match node {
            TyNode::Leaf(ty) => matches!(ty, IrType::Param(_)),
            TyNode::Var(_) => false,
            _ => parts.iter().any(|p| part(p).dynamic),
        };
        let copy = match node {
            TyNode::Leaf(ty) => ty.is_copy(),
            TyNode::Rec(_) | TyNode::Var(_) => false,
            TyNode::List(_) | TyNode::Set(_) | TyNode::Map(..) | TyNode::Tensor(..) | TyNode::Table(_) => false,
            // A reference owns nothing; a result's error side is an `error`.
            TyNode::Ref(_) => true,
            TyNode::Result(_) => false,
            TyNode::Tuple(_) | TyNode::Struct(_) | TyNode::Enum(_) | TyNode::Term(..) | TyNode::Option(_) => {
                parts.iter().all(|p| part(p).copy)
            }
        };
        let free = match node {
            TyNode::Var(i) => i + 1,
            TyNode::Rec(body) => part(body).free.saturating_sub(1),
            _ => parts.iter().map(|p| part(p).free).max().unwrap_or(0),
        };
        let layout = node_layout(node, dynamic, &mut |p| part(&p).layout);
        Info { dynamic, copy, free, layout }
    }
}

/// The node of a type, its parts each given by `part`.
fn node_with(ty: &IrType, part: &mut dyn FnMut(&IrType) -> TyId) -> TyNode {
    match ty {
        IrType::Tuple(fields) => TyNode::Tuple(fields.iter().map(|f| part(f)).collect()),
        IrType::Struct(fields) => TyNode::Struct(fields.iter().map(|(n, t)| (n.C(), part(t))).collect()),
        IrType::Enum(variants) => TyNode::Enum(
            variants.iter().map(|(n, p)| (n.C(), p.as_ref().map(|p| part(p)))).collect(),
        ),
        IrType::Table(columns) => TyNode::Table(columns.iter().map(|(n, c)| (n.C(), part(c))).collect()),
        IrType::Term(name, payload) => TyNode::Term(name.C(), part(payload)),
        IrType::List(e) => TyNode::List(part(e)),
        IrType::Set(e) => TyNode::Set(part(e)),
        IrType::Map(k, v) => {
            let k = part(k);
            TyNode::Map(k, part(v))
        }
        IrType::Option(i) => TyNode::Option(part(i)),
        IrType::Result(o) => TyNode::Result(part(o)),
        IrType::Tensor(e, rank) => TyNode::Tensor(part(e), *rank),
        IrType::Ref(i) => TyNode::Ref(part(i)),
        IrType::Rec(body) => TyNode::Rec(part(body)),
        IrType::RecVar(i) => TyNode::Var(*i),
        leaf => TyNode::Leaf(leaf.C()),
    }
}

/// A node's layout from its parts', as `layout_of` would give it, or none if
/// a part it reads has none.
fn node_layout(node: &TyNode, dynamic: bool, part: &mut dyn FnMut(TyId) -> Option<TypeLayout>) -> Option<TypeLayout> {
    if dynamic {
        return Some(dynamic_layout());
    }
    let header = |ty: IrType| Some(layout_of(&ty));
    match node {
        TyNode::Leaf(ty) => Some(layout_of(ty)),
        TyNode::Var(_) => None,
        // A container is its header whatever it holds, and so is a reference.
        TyNode::List(_) => header(IrType::List(Box::new(IrType::Unit))),
        TyNode::Set(_) => header(IrType::Set(Box::new(IrType::Unit))),
        TyNode::Map(..) => header(IrType::Map(Box::new(IrType::Unit), Box::new(IrType::Unit))),
        TyNode::Tensor(_, rank) => header(IrType::Tensor(Box::new(IrType::Unit), *rank)),
        TyNode::Table(_) => header(IrType::Table(Vec::new())),
        TyNode::Ref(_) => Some(dynamic_layout()),
        TyNode::Term(_, p) | TyNode::Rec(p) => part(*p),
        TyNode::Tuple(_) | TyNode::Struct(_) => {
            let layouts: Option<Vec<_>> = node.parts().into_iter().map(&mut *part).collect();
            Some(rtl::sequence_layout(layouts?.into_iter(), |_| ()))
        }
        TyNode::Enum(_) => {
            let layouts: Option<Vec<_>> = node.parts().into_iter().map(&mut *part).collect();
            Some(rtl::enum_layout_of(layouts?.into_iter()).layout)
        }
        TyNode::Option(p) => Some(rtl::option_layout_of(part(*p)?).layout),
        TyNode::Result(p) => Some(rtl::result_layout_of(part(*p)?).layout),
    }
}

/// What an emitter is handed for a node besides its parts' outputs.
pub struct Facts<'a> {
    pub layout: TypeLayout,
    pub dynamic: bool,
    pub copy: bool,
    /// The layouts of the node's parts, in the order of [`TyNode::parts`].
    pub parts: &'a [TypeLayout],
}

impl Facts<'_> {
    /// A tuple's or struct's field offsets, or zeros for a template's, which
    /// are the instance's to work out.
    pub fn field_offsets(&self) -> Vec<u32> {
        if self.dynamic {
            return vec![0; self.parts.len()];
        }
        let mut offsets = Vec::with_capacity(self.parts.len());
        rtl::sequence_layout(self.parts.iter().copied(), |o| offsets.push(o));
        offsets
    }

    /// An enum's payload offsets, one per variant, 0 where there is no
    /// payload, or zeros for a template's.
    pub fn variant_offsets(&self, variants: &[(String, Option<TyId>)]) -> Vec<u32> {
        let mut payloads = self.parts.iter();
        variants.iter()
            .map(|(_, p)| match p {
                None => 0,
                Some(_) => {
                    let layout = payloads.next().expect("a layout for each payload");
                    if self.dynamic { 0 } else { rtl::enum_payload_offset(layout.align) }
                }
            })
            .collect()
    }
}

/// An emitter of descriptors for [`emit`] to drive.
pub trait Emit {
    type Out: Copy;
    type Error;

    /// Reserve the output a recursive type's descriptor is emitted into, for
    /// its body's references to it to name.
    fn reserve(&mut self, graph: &TyGraph, rec: TyId) -> Result<Self::Out, Self::Error>;

    /// Emit a node other than a binder or a reference to one, given its
    /// parts' outputs in the order of [`TyNode::parts`]: into `into` if it is
    /// the body of a recursive type reserved there.
    fn node(
        &mut self,
        graph: &TyGraph,
        id: TyId,
        facts: &Facts<'_>,
        parts: &[Self::Out],
        into: Option<Self::Out>,
    ) -> Result<Self::Out, Self::Error>;
}

/// Emit a closed type's descriptors, each node once.
///
/// `memo` holds what was emitted for each closed node, by id, and is kept by
/// the emitter between calls.
pub fn emit<E: Emit>(graph: &TyGraph, memo: &mut Vec<Option<E::Out>>, emitter: &mut E, id: TyId) -> Result<E::Out, E::Error> {
    assert!(graph.is_closed(id), "a type that refers to binders outside it");
    memo.resize(graph.len(), None);
    Walk { graph, memo, emitter, levels: Vec::new() }.walk(id, None)
}

struct Walk<'a, E: Emit> {
    graph: &'a TyGraph,
    memo: &'a mut Vec<Option<E::Out>>,
    emitter: &'a mut E,
    levels: Vec<Level<E::Out>>,
}

/// A binder around what is being walked.
struct Level<O> {
    /// What the binder's descriptor is emitted into; none while only its
    /// layout is being worked out.
    out: Option<O>,
    /// The binder's layout, once worked out. Until then nothing may read it.
    layout: Option<TypeLayout>,
    /// The open nodes emitted inside the binder, and their layouts, which
    /// are what they are only there.
    made: LookupMap<TyId, O>,
    layouts: LookupMap<TyId, TypeLayout>,
}

impl<O> Level<O> {
    fn new(out: Option<O>) -> Level<O> {
        Level { out, layout: None, made: LookupMap::default(), layouts: LookupMap::default() }
    }
}

impl<E: Emit> Walk<'_, E> {
    fn binder(&self, index: u32) -> &Level<E::Out> {
        &self.levels[self.levels.len() - 1 - index as usize]
    }

    fn walk(&mut self, id: TyId, into: Option<E::Out>) -> Result<E::Out, E::Error> {
        let closed = self.graph.is_closed(id);
        if into.is_none() {
            let found = if closed {
                self.memo[id as usize]
            } else {
                self.levels.last().expect("an open node is inside a binder").made.get(&id).copied()
            };
            if let Some(out) = found {
                return Ok(out);
            }
        }
        let out = match self.graph.node(id) {
            TyNode::Var(index) => {
                assert!(into.is_none(), "a recursive type's body is a reference to it");
                self.binder(*index).out.expect("a binder's output is reserved before its body")
            }
            TyNode::Rec(body) => {
                let body = *body;
                let out = match into {
                    Some(out) => out,
                    None => self.emitter.reserve(self.graph, id)?,
                };
                self.levels.push(Level::new(Some(out)));
                let layout = self.layout(body);
                self.levels.last_mut().expect("just pushed").layout = Some(layout);
                let built = self.walk(body, Some(out));
                self.levels.pop();
                built?
            }
            node => {
                let part_ids = node.parts();
                let mut parts = Vec::with_capacity(part_ids.len());
                let mut layouts = Vec::with_capacity(part_ids.len());
                for &p in &part_ids {
                    parts.push(self.walk(p, None)?);
                    layouts.push(self.layout(p));
                }
                let facts = Facts {
                    layout: self.layout(id),
                    dynamic: self.graph.is_dynamic(id),
                    copy: self.graph.is_copy(id),
                    parts: &layouts,
                };
                self.emitter.node(self.graph, id, &facts, &parts, into)?
            }
        };
        if closed {
            self.memo[id as usize] = Some(out);
        } else {
            self.levels.last_mut().expect("an open node is inside a binder").made.insert(id, out);
        }
        Ok(out)
    }

    /// A node's layout among the binders around it.
    fn layout(&mut self, id: TyId) -> TypeLayout {
        if let Some(layout) = self.graph.info[id as usize].layout {
            return layout;
        }
        if let Some(&layout) = self.levels.last().expect("an open node is inside a binder").layouts.get(&id) {
            return layout;
        }
        let node = self.graph.node(id).C();
        let layout = match node {
            TyNode::Var(index) => self.binder(index).layout
                .unwrap_or_else(|| panic!("a recursive type recurs other than inside a collection")),
            TyNode::Rec(body) => {
                self.levels.push(Level::new(None));
                let layout = self.layout(body);
                self.levels.pop();
                layout
            }
            // A collection's layout is known without its parts, so it had one.
            ref other if other.is_collection() => unreachable!("a collection's layout is its header's"),
            ref other => node_layout(other, self.graph.is_dynamic(id), &mut |p| Some(self.layout(p)))
                .expect("every part has a layout among the binders"),
        };
        self.levels.last_mut().expect("an open node is inside a binder").layouts.insert(id, layout);
        layout
    }
}
