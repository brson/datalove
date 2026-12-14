//! Type descriptor emission for C code generation.
//!
//! A type codegen names a descriptor for is interned into the compiler's
//! [`TyGraph`], and the descriptor is named for its node. When a file is
//! finished, [`FileTydescs`] walks the graph from each type the file named,
//! writing each node's descriptor once, its parts' first, with its layout
//! worked out from theirs: linear in the types however deep they are. A
//! recursive type's name is reserved first and its body written under it;
//! see `tygraph`.

use rmx::prelude::*;
use std::fmt::Write;

use datalove_datafun_ir::IrType;
use datalove_datafun_ir::layout::TypeLayout;
use datalove_datafun_ir::tygraph::{self, Facts, TyGraph, TyId, TyNode};
use crate::CAotError;

/// The name of the descriptor numbered `n`.
pub fn tydesc_name(n: u32) -> String {
    format!("__tydesc_{n}")
}

/// The descriptors one file defines.
pub struct FileTydescs<'a> {
    /// The number each closed node's descriptor is named by, kept for the
    /// compiler's life so that a name codegen was handed is the one written.
    pub numbers: &'a mut Vec<Option<u32>>,
    pub next_number: &'a mut u32,
    /// The definitions, parts first.
    pub defs: String,
    /// Every name defined.
    pub names: Vec<u32>,
    /// Whether any descriptor is recursive, so that each must be declared
    /// before any is defined.
    pub recursive: bool,
    /// The closed tables written, whose rows are written after.
    pub tables: Vec<TyId>,
    /// Whether a result was written, whose error side needs `error`'s.
    pub results: bool,
}

impl FileTydescs<'_> {
    fn number(&mut self, graph: &TyGraph, id: TyId) -> u32 {
        number(self.numbers, self.next_number, graph, id)
    }
}

/// The number of a node's descriptor: a closed node's own, kept in
/// `numbers`, or a fresh one for an open node, which is a different
/// descriptor in each place it is written.
pub fn number(numbers: &mut Vec<Option<u32>>, next: &mut u32, graph: &TyGraph, id: TyId) -> u32 {
    let closed = graph.is_closed(id);
    if closed {
        numbers.resize(graph.len(), None);
        if let Some(n) = numbers[id as usize] {
            return n;
        }
    }
    let n = *next;
    *next += 1;
    if closed {
        numbers[id as usize] = Some(n);
    }
    n
}

/// Get the type tag for a scalar.
fn scalar_tag(ty: &IrType) -> u8 {
    match ty {
        IrType::Bool => 0x01,
        IrType::U8 => 0x10,
        IrType::I8 => 0x11,
        IrType::U16 => 0x12,
        IrType::I16 => 0x13,
        IrType::U32 => 0x14,
        IrType::I32 => 0x15,
        IrType::U64 => 0x16,
        IrType::I64 => 0x17,
        IrType::Index => 0x18,
        IrType::Offset => 0x19,
        IrType::F32 => 0x20,
        IrType::F64 => 0x21,
        IrType::Int => 0x30,
        IrType::String => 0x51,
        IrType::Data => 0x70,
        IrType::Error => 0x71,
        other => unreachable!("{other} is not a scalar"),
    }
}

impl tygraph::Emit for FileTydescs<'_> {
    type Out = u32;
    type Error = CAotError;

    fn reserve(&mut self, graph: &TyGraph, rec: TyId) -> Result<u32, CAotError> {
        self.recursive = true;
        Ok(self.number(graph, rec))
    }

    fn node(
        &mut self,
        graph: &TyGraph,
        id: TyId,
        facts: &Facts<'_>,
        parts: &[u32],
        into: Option<u32>,
    ) -> Result<u32, CAotError> {
        let n = match into {
            Some(n) => n,
            None => self.number(graph, id),
        };
        self.names.push(n);
        let name = tydesc_name(n);
        let part = |i: usize| tydesc_name(parts[i]);
        let TypeLayout { size, align } = facts.layout;
        // `TyDesc::PLAIN` where a value of the type owns nothing.
        let flags = if facts.copy { datalove_rtdt::TyDesc::PLAIN } else { 0 };
        let out = &mut self.defs;
        let plain = |out: &mut String, tag: u8, info: &str| {
            writeln!(out, "static const dtlv_tydesc_t {name} = {{ .type_tag = 0x{tag:02x}, .flags = {flags}, .size = {size}, .align = {align}, .type_info = {{ {info} }} }};").X();
        };
        match graph.node(id) {
            // Unit is a zero-field tuple.
            TyNode::Leaf(IrType::Unit) => plain(out, 0x40, ".tuple = { .num_fields = 0, .fields = DANGLING(dtlv_tuple_field_t) }"),
            TyNode::Leaf(IrType::Atom(atom_name)) => {
                writeln!(out, "static const dtlv_tydesc_t {name} = {{ .type_tag = 0x43, .flags = {flags}, .size = 0, .align = 1, .type_info = {{ .atom = {{ .name = \"{atom_name}\", .name_len = {} }} }} }};",
                    atom_name.len()).X();
            }
            // In a template; see `rtdt::TyInfoParam`.
            TyNode::Leaf(IrType::Param(index)) => {
                writeln!(out, "static const dtlv_tydesc_t {name} = {{ .type_tag = 0x80, .flags = 0, .size = 0, .align = 1, .type_info = {{ .param = {{ .index = {index} }} }} }};").X();
            }
            // Plain bytes to everything but the cursor instructions: a tuple of
            // no fields at the cursor's size.
            TyNode::Leaf(IrType::Cursor(_)) => plain(out, 0x40, ".tuple = { .num_fields = 0, .fields = DANGLING(dtlv_tuple_field_t) }"),
            TyNode::Leaf(ty) => plain(out, scalar_tag(ty), ".nothing = { .unused = 0 }"),
            TyNode::List(_) => plain(out, 0x50, &format!(".list = {{ .element_tydesc = &{} }}", part(0))),
            TyNode::Set(elem) => {
                let e = facts.parts[0];
                let prefixed = graph.key_prefixed(*elem);
                let leaf = datalove_rtdt::layout::set_leaf_node_layout(e.size, e.align, prefixed);
                let internal = datalove_rtdt::layout::set_internal_node_layout(e.size, e.align, prefixed);
                plain(out, 0x53, &format!(".set = {{ .element_tydesc = &{}, .leaf = {{ {}, {}, {}, {}, {}, {} }}, .internal = {{ {}, {}, {}, {}, {}, {} }} }}",
                    part(0), leaf.size, leaf.align, leaf.next_leaf_offset, leaf.keys_offset, leaf.prefixes_offset, leaf.capacity,
                    internal.size, internal.align, internal.keys_offset, internal.prefixes_offset, internal.child_ptrs_offset, internal.capacity));
            }
            TyNode::Map(key, _) => {
                let (k, v) = (facts.parts[0], facts.parts[1]);
                let prefixed = graph.key_prefixed(*key);
                let leaf = datalove_rtdt::layout::map_leaf_node_layout(k.size, k.align, prefixed, v.size, v.align);
                let internal = datalove_rtdt::layout::map_internal_node_layout(k.size, k.align, prefixed);
                plain(out, 0x52, &format!(".map = {{ .key_tydesc = &{}, .value_tydesc = &{}, .leaf = {{ {}, {}, {}, {}, {}, {}, {} }}, .internal = {{ {}, {}, {}, {}, {}, {} }} }}",
                    part(0), part(1), leaf.size, leaf.align, leaf.next_leaf_offset, leaf.keys_offset, leaf.prefixes_offset, leaf.values_offset, leaf.capacity,
                    internal.size, internal.align, internal.keys_offset, internal.prefixes_offset, internal.child_ptrs_offset, internal.capacity));
            }
            TyNode::Tensor(_, rank) => plain(out, 0x54, &format!(".tensor = {{ .element_tydesc = &{}, .rank = {rank} }}", part(0))),
            TyNode::Option(_) => plain(out, 0x60, &format!(".option = {{ .inner_tydesc = &{} }}", part(0))),
            TyNode::Result(_) => {
                self.results = true;
                plain(&mut self.defs, 0x61, &format!(".result = {{ .ok_tydesc = &{} }}", part(0)));
            }
            TyNode::Term(term_name, _) => plain(out, 0x44, &format!(".term = {{ .name = \"{term_name}\", .name_len = {}, .payload = &{} }}",
                term_name.len(), part(0))),
            // A reference is opaque bytes, as a cursor is: a tuple of no
            // fields at its size, which copies as bytes and drops as nothing.
            // An instruction that reads through one is given the descriptor
            // of what it points at.
            TyNode::Ref(_) => plain(out, 0x40, ".tuple = { .num_fields = 0, .fields = DANGLING(dtlv_tuple_field_t) }"),
            // A template's offsets are the instance's to work out; see
            // `rtdt::TyInfoParam`. Zero stands in for each.
            TyNode::Tuple(fields) => {
                if fields.is_empty() {
                    plain(out, 0x40, ".tuple = { .num_fields = 0, .fields = DANGLING(dtlv_tuple_field_t) }");
                } else {
                    let offsets = facts.field_offsets();
                    let entries: Vec<String> = (0..fields.len())
                        .map(|i| format!("{{ .offset = {}, .tydesc = &{} }}", offsets[i], part(i)))
                        .collect();
                    writeln!(out, "static const dtlv_tuple_field_t {name}_fields[] = {{ {} }};", entries.join(", ")).X();
                    plain(out, 0x40, &format!(".tuple = {{ .num_fields = {}, .fields = {name}_fields }}", fields.len()));
                }
            }
            TyNode::Struct(fields) => {
                if fields.is_empty() {
                    plain(out, 0x41, ".struct_ = { .fields = DANGLING(dtlv_struct_field_t), .num_fields = 0 }");
                } else {
                    let offsets = facts.field_offsets();
                    let entries: Vec<String> = fields.iter().enumerate()
                        .map(|(i, (field_name, _))| format!("{{ .name = \"{field_name}\", .name_len = {}, .offset = {}, .tydesc = &{} }}",
                            field_name.len(), offsets[i], part(i)))
                        .collect();
                    writeln!(out, "static const dtlv_struct_field_t {name}_fields[] = {{ {} }};", entries.join(", ")).X();
                    plain(out, 0x41, &format!(".struct_ = {{ .fields = {name}_fields, .num_fields = {} }}", fields.len()));
                }
            }
            TyNode::Enum(variants) => {
                if variants.is_empty() {
                    plain(out, 0x42, ".enum_ = { .variants = DANGLING(dtlv_enum_variant_t), .num_variants = 0 }");
                } else {
                    // Each variant's payload is placed at its own alignment,
                    // matching what codegen writes and what the runtime
                    // recomputes.
                    let offsets = facts.variant_offsets(variants);
                    let mut payloads = parts.iter();
                    let entries: Vec<String> = variants.iter().enumerate()
                        .map(|(i, (variant_name, payload))| {
                            let payload = match payload {
                                Some(_) => format!("&{}", tydesc_name(*payloads.next().expect("a part per payload"))),
                                None => "NULL".S(),
                            };
                            format!("{{ .name = \"{variant_name}\", .name_len = {}, .offset = {}, .payload = {payload} }}",
                                variant_name.len(), offsets[i])
                        })
                        .collect();
                    writeln!(out, "static const dtlv_enum_variant_t {name}_variants[] = {{ {} }};", entries.join(", ")).X();
                    plain(out, 0x42, &format!(".enum_ = {{ .variants = {name}_variants, .num_variants = {} }}", variants.len()));
                }
            }
            TyNode::Table(columns) => {
                if graph.is_closed(id) {
                    self.tables.push(id);
                }
                let out = &mut self.defs;
                if columns.is_empty() {
                    plain(out, 0x55, ".table = { .num_columns = 0, .columns = DANGLING(dtlv_table_column_t) }");
                } else {
                    // TyInfoTableColumn: name, name_len, tydesc.
                    let entries: Vec<String> = columns.iter().enumerate()
                        .map(|(i, (col_name, _))| format!("    {{ .name = \"{col_name}\", .name_len = {}, .tydesc = &{} }}", col_name.len(), part(i)))
                        .collect();
                    writeln!(out, "static const dtlv_table_column_t {name}_cols[] = {{\n{}\n}};", entries.join(",\n")).X();
                    plain(out, 0x55, &format!(".table = {{ .num_columns = {}, .columns = {name}_cols }}", columns.len()));
                }
            }
            TyNode::Rec(_) | TyNode::Var(_) => unreachable!("binders and references are the walk's"),
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CAotCompiler;
    use std::time::{Duration, Instant};

    fn written_in_linear_time(make: fn() -> IrType) {
        std::thread::Builder::new().stack_size(1 << 30).spawn(move || {
            let ty = make();
            let mut compiler = CAotCompiler::new();
            let start = Instant::now();
            compiler.get_tydesc_name(&ty);
            compiler.finish_file(String::new()).expect("writes");
            let took = start.elapsed();
            assert!(took < Duration::from_secs(5), "writing took {took:?}");
        }).expect("a thread").join().expect("no panic");
    }

    // Each part was named by the whole part, ordered by a walk of everything
    // below it, and laid out by another.
    #[test]
    fn a_deep_type_is_written_in_linear_time() {
        written_in_linear_time(|| (0..20_000).fold(IrType::U8, |t, i| {
            if i % 2 == 0 { IrType::Option(Box::new(t)) } else { IrType::List(Box::new(t)) }
        }));
    }

    // Each recursive type was unfolded, copying its body, and the copy walked.
    #[test]
    fn nested_recursive_types_are_written_in_linear_time() {
        written_in_linear_time(|| (0..2_000).rev().fold(IrType::U8, |inner, k| {
            IrType::Rec(Box::new(IrType::List(Box::new(IrType::Tuple(vec![
                IrType::Atom(format!("r{k}")),
                inner,
                IrType::RecVar(0),
            ])))))
        }));
    }
}
