//! Types as shared shapes, and the descriptors made from them.
//!
//! A descriptor builder is handed types as trees: datalit's `Type`, the IR's
//! `IrType`, the binary decoder's `TyTree`. Looking each part of a tree up
//! by the whole part costs the part's size at every node, which is quadratic
//! in a deep type. So a builder first writes its tree into [`TyBuilder`] as
//! [`Shape`]s, bottom up, each naming its parts by [`ShapeId`]: equal parts
//! get one id, and each node costs its own size to intern. Descriptors are
//! then made from shapes, once per shape, every builder alike.
//!
//! A recursive type is a [`Shape::Rec`] whose body refers back to it with a
//! [`Shape::Var`], by de Bruijn index. Its descriptor is a copy of its body's,
//! made before the body is so that the body can point at it, and written
//! after. In between, what is made reads its size and alignment, so it stands
//! as a descriptor of the body laid out with every collection's contents left
//! out: the type recurs only inside collections, whose size does not depend
//! on what they hold, so that much of the body is laid out without it. That
//! layout is worked out once per shape in each binder, so nested recursive
//! types cost no more than others.

// This crate does not depend on bcts, which brings salsa, so it cannot use
// `LookupMap`. Its hash containers here are only looked up in, never walked.
#![allow(clippy::disallowed_types)]

use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::{TyDesc, TyInfoEnumVariant, TyInfoStructField, TyInfoTableColumn, TyInfoTupleField, TyTag, build};

/// A shape's number within its [`TyBuilder`].
pub type ShapeId = u32;

/// One node of a type, its parts named by id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    /// A number, `int`, `string`, `data` or `error`.
    Scalar(TyTag),
    /// A template's type parameter. See [`crate::TyInfoParam`].
    Param(u32),
    Atom(Rc<str>),
    Term(Rc<str>, ShapeId),
    List(ShapeId),
    Set(ShapeId),
    Map(ShapeId, ShapeId),
    Tensor(ShapeId, u32),
    Table(Vec<(Rc<str>, ShapeId)>),
    Option(ShapeId),
    Result(ShapeId),
    Tuple(Vec<ShapeId>),
    Struct(Vec<(Rc<str>, ShapeId)>),
    /// The variants in name order: a variant's discriminant is its place.
    Enum(Vec<(Rc<str>, Option<ShapeId>)>),
    /// A recursive type: its body, in which `Var(0)` is the whole.
    Rec(ShapeId),
    /// A reference to an enclosing `Rec` by de Bruijn index, inside a
    /// collection.
    Var(u32),
    /// A descriptor made elsewhere, which must outlive the builder's.
    Desc(*const TyDesc),
}

impl Shape {
    fn parts(&self) -> Vec<ShapeId> {
        match self {
            Shape::Scalar(_) | Shape::Param(_) | Shape::Atom(_) | Shape::Var(_) | Shape::Desc(_) => Vec::new(),
            Shape::Term(_, p) | Shape::List(p) | Shape::Set(p) | Shape::Tensor(p, _)
            | Shape::Option(p) | Shape::Result(p) | Shape::Rec(p) => vec![*p],
            Shape::Map(k, v) => vec![*k, *v],
            Shape::Table(cs) | Shape::Struct(cs) => cs.iter().map(|(_, c)| *c).collect(),
            Shape::Tuple(fs) => fs.clone(),
            Shape::Enum(vs) => vs.iter().filter_map(|(_, p)| *p).collect(),
        }
    }
}

/// Interned shapes, and the descriptors made from them, with everything the
/// descriptors point at.
///
/// Descriptors are handed out as raw pointers and live as long as the
/// builder, which must not be moved out of where it was made while they
/// are used; the descriptors themselves are boxed and do not move.
#[derive(Default)]
pub struct TyBuilder {
    shapes: Vec<Shape>,
    ids: HashMap<Shape, ShapeId>,
    /// How many binders out each shape refers: 0 for a closed shape.
    free: Vec<u32>,
    /// Each closed shape's descriptor, once made.
    built: Vec<Option<*const TyDesc>>,
    unit: Option<*const TyDesc>,
    // Boxed so that a descriptor stays where it is as more are kept: other
    // descriptors point at it.
    #[allow(clippy::vec_box)]
    tydescs: Vec<Box<TyDesc>>,
    #[allow(clippy::vec_box)]
    rec_tydescs: Vec<Box<UnsafeCell<TyDesc>>>,
    tuple_fields: Vec<Vec<TyInfoTupleField>>,
    struct_fields: Vec<Vec<TyInfoStructField>>,
    enum_variants: Vec<Vec<TyInfoEnumVariant>>,
    table_columns: Vec<Vec<TyInfoTableColumn>>,
}

/// The binders around a shape being made, innermost last.
#[derive(Default)]
struct Env {
    levels: Vec<Level>,
}

struct Level {
    /// The binder's descriptor, once its stand-in is in it. Until then the
    /// binder's own layout is being worked out, and nothing may read it.
    cell: Option<*const TyDesc>,
    /// The open shapes made inside the binder, which mean what they do only
    /// there.
    made: HashMap<ShapeId, *const TyDesc>,
    /// Likewise their stand-in layouts.
    shallow: HashMap<ShapeId, *const TyDesc>,
}

impl Env {
    fn push(&mut self) {
        self.levels.push(Level { cell: None, made: HashMap::new(), shallow: HashMap::new() });
    }

    fn innermost(&mut self) -> &mut Level {
        self.levels.last_mut().expect("an open shape is inside a binder")
    }

    /// The binder a reference refers to.
    fn binder(&self, index: u32) -> &Level {
        &self.levels[self.levels.len() - 1 - index as usize]
    }
}

impl TyBuilder {
    pub fn new() -> TyBuilder {
        TyBuilder::default()
    }

    /// The id of a shape, whose parts must already be interned.
    pub fn intern(&mut self, shape: Shape) -> ShapeId {
        if let Some(&id) = self.ids.get(&shape) {
            return id;
        }
        let free = match &shape {
            Shape::Var(i) => i + 1,
            Shape::Rec(body) => self.free[*body as usize].saturating_sub(1),
            other => other.parts().iter().map(|p| self.free[*p as usize]).max().unwrap_or(0),
        };
        let id = self.shapes.len() as ShapeId;
        self.shapes.push(shape.clone());
        self.ids.insert(shape, id);
        self.free.push(free);
        self.built.push(None);
        id
    }

    pub fn shape(&self, id: ShapeId) -> &Shape {
        &self.shapes[id as usize]
    }

    /// Whether a shape refers to no binder outside itself.
    pub fn is_closed(&self, id: ShapeId) -> bool {
        self.free[id as usize] == 0
    }

    /// How many descriptors have been made, stand-ins included.
    pub fn num_descs(&self) -> usize {
        self.tydescs.len() + self.rec_tydescs.len()
    }

    /// The descriptor of a closed shape.
    ///
    /// # Panics
    ///
    /// If the shape refers to a binder outside it, or a type recurs other
    /// than inside a collection.
    pub fn desc(&mut self, id: ShapeId) -> *const TyDesc {
        assert!(self.is_closed(id), "a descriptor of a shape that refers to binders outside it");
        self.make_in(id, &mut Env::default())
    }

    fn keep(&mut self, desc: TyDesc) -> *const TyDesc {
        self.tydescs.push(Box::new(desc));
        &**self.tydescs.last().expect("just pushed") as *const TyDesc
    }

    fn unit(&mut self) -> *const TyDesc {
        if let Some(unit) = self.unit {
            return unit;
        }
        let unit = self.keep(build::unit());
        self.unit = Some(unit);
        unit
    }

    fn make_in(&mut self, id: ShapeId, env: &mut Env) -> *const TyDesc {
        let closed = self.is_closed(id);
        if closed {
            if let Some(td) = self.built[id as usize] {
                return td;
            }
        } else {
            assert!(self.free[id as usize] as usize <= env.levels.len(), "a shape refers to a binder outside it");
            if let Some(&td) = env.innermost().made.get(&id) {
                return td;
            }
        }
        let shape = self.shapes[id as usize].clone();
        let td = match shape {
            Shape::Var(index) => env.binder(index).cell.expect("a binder's descriptor is made before its body"),
            Shape::Rec(body) => self.make_rec(body, env),
            Shape::Desc(td) => td,
            _ => self.make_node(&shape, &mut |b, p| b.make_in(p, env)),
        };
        if closed {
            self.built[id as usize] = Some(td);
        } else {
            env.innermost().made.insert(id, td);
        }
        td
    }

    /// The descriptor of a recursive type; see the module docs.
    fn make_rec(&mut self, body: ShapeId, env: &mut Env) -> *const TyDesc {
        env.push();
        let stand_in = self.shallow(body, env);
        // SAFETY: a descriptor owns nothing, so a copy of its bits is a
        // descriptor too.
        self.rec_tydescs.push(Box::new(UnsafeCell::new(unsafe { std::ptr::read(stand_in) })));
        // Taken from the box where it is kept: moving a box asserts it is the
        // only way to what it holds, so a pointer taken before the move would
        // be invalidated by it.
        let cell = self.rec_tydescs.last().expect("just pushed").get();
        env.innermost().cell = Some(cell);
        let built = self.make_in(body, env);
        env.levels.pop();
        // SAFETY: both are live descriptors of this builder, and nothing holds
        // a reference to the cell, only pointers.
        unsafe { std::ptr::copy_nonoverlapping(built, cell, 1) };
        cell
    }

    /// A descriptor laid out as the shape's is, with what collections hold
    /// left out: the stand-in for a recursive type while its body is made.
    ///
    /// A binder further out whose stand-in is in place is laid out already,
    /// and is read as it is.
    fn shallow(&mut self, id: ShapeId, env: &mut Env) -> *const TyDesc {
        if self.is_closed(id) {
            return self.desc(id);
        }
        if let Some(&td) = env.innermost().shallow.get(&id) {
            return td;
        }
        let shape = self.shapes[id as usize].clone();
        let td = match shape {
            Shape::Var(index) => env.binder(index).cell
                .unwrap_or_else(|| panic!("a recursive type recurs other than inside a collection")),
            Shape::Rec(body) => {
                env.push();
                let td = self.shallow(body, env);
                env.levels.pop();
                td
            }
            Shape::Desc(td) => td,
            Shape::List(_) | Shape::Set(_) | Shape::Map(..) | Shape::Tensor(..) | Shape::Table(_) => {
                self.make_node(&shape, &mut |b, _| b.unit())
            }
            _ => self.make_node(&shape, &mut |b, p| b.shallow(p, env)),
        };
        env.innermost().shallow.insert(id, td);
        td
    }

    /// Make the descriptor of a shape that is neither a binder, a reference
    /// to one, nor a descriptor already made, its parts with `part`.
    fn make_node(&mut self, shape: &Shape, part: &mut dyn FnMut(&mut TyBuilder, ShapeId) -> *const TyDesc) -> *const TyDesc {
        // SAFETY, for each constructor: the parts are made before what holds
        // them, the arrays are kept by the builder, and the names by the
        // shapes, which are never dropped while it lives.
        unsafe {
            let desc = match shape {
                Shape::Scalar(t) => build::scalar(*t),
                Shape::Param(i) => build::param(*i),
                Shape::Atom(name) => build::atom(name),
                Shape::Term(name, payload) => {
                    let payload = part(self, *payload);
                    build::term(name, payload)
                }
                Shape::List(e) => build::list(part(self, *e)),
                Shape::Set(e) => build::set(part(self, *e)),
                Shape::Map(k, v) => {
                    let k = part(self, *k);
                    let v = part(self, *v);
                    build::map(k, v)
                }
                Shape::Tensor(e, rank) => build::tensor(part(self, *e), *rank),
                Shape::Option(i) => build::option(part(self, *i)),
                Shape::Result(o) => build::result(part(self, *o)),
                Shape::Table(columns) => {
                    let info = columns.iter().map(|(n, c)| build::table_column(n, part(self, *c))).collect();
                    self.table_columns.push(info);
                    build::table(self.table_columns.last().expect("just pushed"))
                }
                Shape::Tuple(fields) => {
                    let info = fields.iter().map(|f| build::tuple_field(part(self, *f))).collect();
                    self.tuple_fields.push(info);
                    build::tuple(self.tuple_fields.last_mut().expect("just pushed"))
                }
                Shape::Struct(fields) => {
                    let info = fields.iter().map(|(n, f)| build::struct_field(n, part(self, *f))).collect();
                    self.struct_fields.push(info);
                    build::struct_(self.struct_fields.last_mut().expect("just pushed"))
                }
                Shape::Enum(variants) => {
                    let info = variants.iter()
                        .map(|(n, p)| build::enum_variant(n, p.map_or(std::ptr::null(), |p| part(self, p))))
                        .collect();
                    self.enum_variants.push(info);
                    build::enum_(self.enum_variants.last_mut().expect("just pushed"))
                }
                Shape::Rec(_) | Shape::Var(_) | Shape::Desc(_) => unreachable!("made by `make`"),
            };
            self.keep(desc)
        }
    }
}
