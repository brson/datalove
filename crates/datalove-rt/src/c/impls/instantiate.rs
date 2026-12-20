//! Descriptors built at run time, from templates.
//!
//! A generic is compiled once whatever its type parameters are bound to, and
//! is handed one descriptor per type parameter. The descriptor of anything it
//! writes in terms of them -- a `(T, u32)`, a `[?T]` -- is not known until a
//! call, so the compiler emits a template for it: the static descriptor of
//! the type with a `TyTag::Param` wherever a parameter stood. This module
//! instantiates one against the descriptors a call was handed.
//!
//! What is built is kept, per runtime handle, until the runtime shuts down.
//! It is not allocated from the runtime's allocator, because `reset` discards
//! everything that allocator holds and a built descriptor has to outlive that:
//! a descriptor is not a value, and an error that frees values does not free
//! the types they had. Kept out of the allocator, it is out of leak checking
//! too.
//!
//! The cache is keyed by the template's address and the parameters'
//! addresses. Those are static descriptors that live as long as the code that
//! emitted them, which outlives the runtime handle the code runs on, so no key
//! outlives what it names. A miss for a type something else already has a
//! descriptor for builds a second one, which is harmless: descriptors are
//! compared by structure.

// The runtime does not depend on bcts, which brings salsa, so it cannot use
// `LookupMap`. Its maps here are only looked up in.
#![allow(clippy::disallowed_types)]

use datalove_rtdt as rtdt;
use rmx::rustc_hash::FxHashMap;
use rtdt::{TyDesc, TyTag, build};

/// The descriptors built on one runtime handle, and the memory behind them.
pub struct TyDescCache {
    /// Built descriptors by `key_hash` of their template and parameters.
    /// Collisions share a bucket and are told apart by comparing the key.
    entries: FxHashMap<u64, Vec<Entry>>,
    /// Everything allocated here, freed when the cache is dropped.
    owned: Vec<Owned>,
}

struct Entry {
    template: *const TyDesc,
    params: Box<[*const TyDesc]>,
    built: *const TyDesc,
}

enum Owned {
    Desc(*mut TyDesc),
    TupleFields(*mut [rtdt::TyInfoTupleField]),
    StructFields(*mut [rtdt::TyInfoStructField]),
    EnumVariants(*mut [rtdt::TyInfoEnumVariant]),
    TableColumns(*mut [rtdt::TyInfoTableColumn]),
}

impl TyDescCache {
    pub fn new() -> TyDescCache {
        TyDescCache { entries: FxHashMap::default(), owned: Vec::new() }
    }

    /// The descriptor `template` describes with its parameters bound to
    /// `params`, by position.
    ///
    /// A template with no parameter in it is its own instance, and comes back
    /// unchanged.
    ///
    /// # Safety
    ///
    /// `template` and every descriptor in `params` must be valid for as long
    /// as this cache, and every parameter the template names must be in
    /// `params`.
    pub unsafe fn instantiate(&mut self, template: *const TyDesc, params: &[*const TyDesc]) -> *const TyDesc {
        let hash = key_hash(template, params);
        if let Some(bucket) = self.entries.get(&hash) {
            for entry in bucket {
                if entry.template == template && *entry.params == *params {
                    return entry.built;
                }
            }
        }
        let built = unsafe { self.build(template, params) };
        self.entries.entry(hash).or_default().push(Entry {
            template,
            params: params.into(),
            built,
        });
        built
    }

    /// Build the instance of `template`, or return the template itself if
    /// nothing in it is a parameter.
    ///
    /// The parts of a template are built here too, not looked up: only what a
    /// generic asks for is cached. Within one instance, though, a part is
    /// built once however many times the template points at it, so the work
    /// is linear in the template's graph and not in the tree it unfolds to.
    ///
    /// A template can hold a recursive type, whose descriptor is a cycle. Its
    /// body has no parameter in it (T066), so it reaches none and is
    /// returned whole, without walking around the cycle.
    unsafe fn build(&mut self, template: *const TyDesc, params: &[*const TyDesc]) -> *const TyDesc {
        let graph = unsafe { TemplateGraph::new(template) };
        let n = graph.nodes.len();
        let mut walk = Walk { graph: &graph, params, built: vec![None; n], on_path: vec![false; n] };
        unsafe { walk.build(self, 0) }
    }

    /// Keep a descriptor whose parts are already kept.
    fn keep(&mut self, desc: TyDesc) -> *const TyDesc {
        let ptr = Box::into_raw(Box::new(desc));
        self.owned.push(Owned::Desc(ptr));
        ptr
    }

    fn keep_slice<T>(&mut self, items: Vec<T>, owned: fn(*mut [T]) -> Owned) -> *mut T {
        let ptr = Box::into_raw(items.into_boxed_slice());
        self.owned.push(owned(ptr));
        ptr as *mut T
    }
}

impl Drop for TyDescCache {
    fn drop(&mut self) {
        for owned in self.owned.drain(..) {
            unsafe {
                match owned {
                    Owned::Desc(p) => drop(Box::from_raw(p)),
                    Owned::TupleFields(p) => drop(Box::from_raw(p)),
                    Owned::StructFields(p) => drop(Box::from_raw(p)),
                    Owned::EnumVariants(p) => drop(Box::from_raw(p)),
                    Owned::TableColumns(p) => drop(Box::from_raw(p)),
                }
            }
        }
    }
}

/// The descriptors a template reaches, each once, and which of them reach a
/// parameter.
struct TemplateGraph {
    nodes: Vec<*const TyDesc>,
    index: FxHashMap<*const TyDesc, u32>,
    reaches_param: Vec<bool>,
}

impl TemplateGraph {
    /// # Safety
    ///
    /// `root` is a valid descriptor, and so is everything it points to.
    unsafe fn new(root: *const TyDesc) -> TemplateGraph {
        let mut nodes = vec![root];
        let mut index = FxHashMap::default();
        index.insert(root, 0u32);
        // Each edge, from a part to what holds it, to search backwards from
        // the parameters.
        let mut holders: Vec<Vec<u32>> = vec![Vec::new()];
        let mut i = 0;
        while i < nodes.len() {
            for part in unsafe { parts(nodes[i]) } {
                let next = nodes.len() as u32;
                let j = *index.entry(part).or_insert(next);
                if j == next {
                    nodes.push(part);
                    holders.push(Vec::new());
                }
                holders[j as usize].push(i as u32);
            }
            i += 1;
        }
        let mut reaches_param = vec![false; nodes.len()];
        let mut todo: Vec<u32> = (0..nodes.len() as u32)
            .filter(|&i| unsafe { (*nodes[i as usize]).type_tag } == TyTag::Param)
            .collect();
        for &i in &todo {
            reaches_param[i as usize] = true;
        }
        while let Some(i) = todo.pop() {
            for &h in &holders[i as usize] {
                if !reaches_param[h as usize] {
                    reaches_param[h as usize] = true;
                    todo.push(h);
                }
            }
        }
        TemplateGraph { nodes, index, reaches_param }
    }
}

/// The descriptors a descriptor points to directly.
///
/// # Safety
///
/// `td` is a valid descriptor.
unsafe fn parts(td: *const TyDesc) -> Vec<*const TyDesc> {
    let d = unsafe { &*td };
    let mut out = Vec::new();
    unsafe {
        match d.type_tag {
            TyTag::Param | TyTag::Bool | TyTag::U8 | TyTag::I8 | TyTag::U16 | TyTag::I16
            | TyTag::U32 | TyTag::I32 | TyTag::U64 | TyTag::I64 | TyTag::Index | TyTag::Offset
            | TyTag::F32 | TyTag::F64 | TyTag::Int | TyTag::String | TyTag::Data
            | TyTag::Error | TyTag::Atom => {}
            TyTag::List => out.push(d.type_info.list.element_tydesc),
            TyTag::Set => out.push(d.type_info.set.element_tydesc),
            TyTag::Map => out.extend([d.type_info.map.key_tydesc, d.type_info.map.value_tydesc]),
            TyTag::Tensor => out.push(d.type_info.tensor.element_tydesc),
            TyTag::Option => out.push(d.type_info.option.inner_tydesc),
            TyTag::Result => out.push(d.type_info.result.ok_tydesc),
            TyTag::Term => out.push(d.type_info.term.payload),
            TyTag::Table => {
                let info = d.type_info.table;
                let columns = std::slice::from_raw_parts(info.columns, info.num_columns as usize);
                out.extend(columns.iter().map(|c| c.tydesc));
            }
            TyTag::Tuple => {
                let info = d.type_info.tuple;
                let fields = std::slice::from_raw_parts(info.fields, info.num_fields as usize);
                out.extend(fields.iter().map(|f| f.tydesc));
            }
            TyTag::Struct => {
                let info = d.type_info.struct_;
                let fields = std::slice::from_raw_parts(info.fields, info.num_fields as usize);
                out.extend(fields.iter().map(|f| f.tydesc));
            }
            TyTag::Enum => {
                let info = d.type_info.enum_;
                let variants = std::slice::from_raw_parts(info.variants, info.num_variants as usize);
                out.extend(variants.iter().map(|v| v.payload).filter(|p| !p.is_null()));
            }
        }
    }
    out
}

/// One instantiation's walk over its template.
struct Walk<'g> {
    graph: &'g TemplateGraph,
    params: &'g [*const TyDesc],
    /// What each node was built into, once it has been.
    built: Vec<Option<*const TyDesc>>,
    /// Whether each node is being built around the one being built now, to
    /// catch a cycle that reaches a parameter.
    on_path: Vec<bool>,
}

impl Walk<'_> {
    unsafe fn part(&mut self, cache: &mut TyDescCache, p: *const TyDesc) -> *const TyDesc {
        if p.is_null() {
            return p;
        }
        let i = self.graph.index[&p];
        unsafe { self.build(cache, i) }
    }

    unsafe fn build(&mut self, cache: &mut TyDescCache, i: u32) -> *const TyDesc {
        let template = self.graph.nodes[i as usize];
        if !self.graph.reaches_param[i as usize] {
            return template;
        }
        if let Some(built) = self.built[i as usize] {
            return built;
        }
        assert!(!self.on_path[i as usize], "a recursive type in a template has a type parameter in it");
        self.on_path[i as usize] = true;
        let built = unsafe { self.build_node(cache, template) };
        self.on_path[i as usize] = false;
        self.built[i as usize] = Some(built);
        built
    }

    /// Build a template node that reaches a parameter, so every node built
    /// here differs from its template.
    unsafe fn build_node(&mut self, cache: &mut TyDescCache, template: *const TyDesc) -> *const TyDesc {
        let td = unsafe { &*template };
        unsafe {
            match td.type_tag {
                TyTag::Param => {
                    let index = td.type_info.param.index as usize;
                    let Some(&bound) = self.params.get(index) else {
                        panic!("a template names type parameter {index} of {}", self.params.len());
                    };
                    bound
                }

                TyTag::Bool | TyTag::U8 | TyTag::I8 | TyTag::U16 | TyTag::I16 | TyTag::U32
                | TyTag::I32 | TyTag::U64 | TyTag::I64 | TyTag::Index | TyTag::Offset
                | TyTag::F32 | TyTag::F64 | TyTag::Int | TyTag::String | TyTag::Data
                | TyTag::Error | TyTag::Atom => unreachable!("a {:?} has no parameter in it", td.type_tag),

                TyTag::List => {
                    let element = self.part(cache, td.type_info.list.element_tydesc);
                    cache.keep(build::list(element))
                }

                TyTag::Set => {
                    let element = self.part(cache, td.type_info.set.element_tydesc);
                    cache.keep(build::set(element))
                }

                TyTag::Map => {
                    let info = td.type_info.map;
                    let key = self.part(cache, info.key_tydesc);
                    let value = self.part(cache, info.value_tydesc);
                    cache.keep(build::map(key, value))
                }

                TyTag::Tensor => {
                    let info = td.type_info.tensor;
                    let element = self.part(cache, info.element_tydesc);
                    cache.keep(build::tensor(element, info.rank))
                }

                TyTag::Table => {
                    let info = td.type_info.table;
                    let columns = std::slice::from_raw_parts(info.columns, info.num_columns as usize);
                    let built: Vec<_> = columns.iter().map(|c| rtdt::TyInfoTableColumn {
                        tydesc: self.part(cache, c.tydesc),
                        ..*c
                    }).collect();
                    let columns = cache.keep_slice(built, Owned::TableColumns);
                    let columns = std::slice::from_raw_parts(columns, info.num_columns as usize);
                    cache.keep(build::table(columns))
                }

                TyTag::Option => {
                    let inner = self.part(cache, td.type_info.option.inner_tydesc);
                    cache.keep(build::option(inner))
                }

                TyTag::Result => {
                    let ok = self.part(cache, td.type_info.result.ok_tydesc);
                    cache.keep(build::result(ok))
                }

                TyTag::Term => {
                    let info = td.type_info.term;
                    let payload = self.part(cache, info.payload);
                    let name = std::str::from_utf8_unchecked(
                        std::slice::from_raw_parts(info.name, info.name_len as usize));
                    cache.keep(build::term(name, payload))
                }

                TyTag::Tuple => {
                    let info = td.type_info.tuple;
                    let fields = std::slice::from_raw_parts(info.fields, info.num_fields as usize);
                    let built: Vec<_> = fields.iter().map(|f| rtdt::TyInfoTupleField {
                        tydesc: self.part(cache, f.tydesc),
                        ..*f
                    }).collect();
                    let fields = cache.keep_slice(built, Owned::TupleFields);
                    let fields = std::slice::from_raw_parts_mut(fields, info.num_fields as usize);
                    cache.keep(build::tuple(fields))
                }

                TyTag::Struct => {
                    let info = td.type_info.struct_;
                    let fields = std::slice::from_raw_parts(info.fields, info.num_fields as usize);
                    let built: Vec<_> = fields.iter().map(|f| rtdt::TyInfoStructField {
                        tydesc: self.part(cache, f.tydesc),
                        ..*f
                    }).collect();
                    let fields = cache.keep_slice(built, Owned::StructFields);
                    let fields = std::slice::from_raw_parts_mut(fields, info.num_fields as usize);
                    cache.keep(build::struct_(fields))
                }

                TyTag::Enum => {
                    let info = td.type_info.enum_;
                    let variants = std::slice::from_raw_parts(info.variants, info.num_variants as usize);
                    let built: Vec<_> = variants.iter().map(|v| rtdt::TyInfoEnumVariant {
                        payload: self.part(cache, v.payload),
                        ..*v
                    }).collect();
                    let variants = cache.keep_slice(built, Owned::EnumVariants);
                    let variants = std::slice::from_raw_parts_mut(variants, info.num_variants as usize);
                    cache.keep(build::enum_(variants))
                }
            }
        }
    }
}

/// The hash of a cache key: a template and the parameters it is bound to.
///
/// FxHash's step over the addresses. The keys are a handful of pointers, so a
/// general-purpose hasher's setup costs more than the mixing does.
#[inline]
fn key_hash(template: *const TyDesc, params: &[*const TyDesc]) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let step = |hash: u64, word: u64| (hash.rotate_left(5) ^ word).wrapping_mul(K);
    params.iter().fold(step(0, template.addr() as u64), |hash, p| step(hash, p.addr() as u64))
}
