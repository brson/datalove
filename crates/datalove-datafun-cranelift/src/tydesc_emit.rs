//! TyDesc emission as static object data.
//!
//! Emits type descriptors as static data in the object file,
//! using layout from `rtdt::TyDesc` directly.
//!
//! A descriptor is emitted the first time codegen asks for one, along with the
//! descriptors it points to, and the emitter is shared by every function
//! compiled into a module so that each is emitted once.
//!
//! A type is interned into a [`TyGraph`] and emitted by walking that, each
//! node once with its layout worked out from its parts', so emitting a type
//! costs time linear in it however deep it is. A recursive type's data is
//! declared first and its body defined into it; see `tygraph`.

use rmx::prelude::*;
use bct::lookup::LookupMap;
use std::mem::{align_of, offset_of, size_of};

use cranelift_module::{DataDescription, DataId, Linkage, Module};
use datalove_datafun_ir::IrType;
use datalove_datafun_ir::layout::TypeLayout;
use datalove_datafun_ir::tygraph::{self, Facts, TyGraph, TyId, TyNode};
use datalove_rtdt::{
    TyDesc, TyInfoAtom, TyInfoEnum, TyInfoEnumVariant, TyInfoList, TyInfoMap, TyInfoOption,
    TyInfoParam, TyInfoResult, TyInfoSet, TyInfoStruct, TyInfoStructField, TyInfoTable,
    TyInfoTableColumn, TyInfoTensor, TyInfoTerm, TyInfoTuple, TyInfoTupleField, TyTag,
};

use crate::CraneliftError;

/// What gives codegen the descriptor of each type it asks for, as a data
/// symbol of the module code reaches it by.
///
/// In an object file the symbol is the descriptor, emitted there. A JIT can
/// instead import one, resolved to a descriptor that is already somewhere.
/// Shared by every function compiled into a module, so that a type asked for
/// again is the same descriptor.
pub trait TyDescs<M: Module> {
    /// The descriptor of `ty`, declared in `module` the first time anything
    /// asks.
    fn tydesc(&mut self, module: &mut M, ty: &IrType) -> Result<DataId, CraneliftError>;
}

impl<M: Module> TyDescs<M> for TyDescEmitter {
    fn tydesc(&mut self, module: &mut M, ty: &IrType) -> Result<DataId, CraneliftError> {
        self.emit(module, ty)
    }
}

// Offsets within TyInfo union for collection types.
// TyInfoList: element_tydesc at offset 0
// TyInfoSet: element_tydesc at offset 0
// TyInfoMap: key_tydesc at offset 0, value_tydesc at offset 8 (pointer size)
const TYINFO_LIST_ELEMENT_OFFSET: usize = std::mem::offset_of!(TyInfoList, element_tydesc);
const TYINFO_SET_ELEMENT_OFFSET: usize = std::mem::offset_of!(TyInfoSet, element_tydesc);
const TYINFO_MAP_KEY_OFFSET: usize = std::mem::offset_of!(TyInfoMap, key_tydesc);
const TYINFO_MAP_VALUE_OFFSET: usize = std::mem::offset_of!(TyInfoMap, value_tydesc);

// Offsets within TyInfo union for Tensor type.
const TYINFO_TENSOR_ELEMENT_OFFSET: usize = std::mem::offset_of!(TyInfoTensor, element_tydesc);
const TYINFO_TENSOR_RANK_OFFSET: usize = std::mem::offset_of!(TyInfoTensor, rank);

// Offsets within TyInfo union for Option/Result types.
const TYINFO_OPTION_INNER_OFFSET: usize = std::mem::offset_of!(TyInfoOption, inner_tydesc);
const TYINFO_RESULT_OK_OFFSET: usize = std::mem::offset_of!(TyInfoResult, ok_tydesc);

// Offsets within TyInfo union for Tuple type.
const TYINFO_TUPLE_NUM_FIELDS_OFFSET: usize = std::mem::offset_of!(TyInfoTuple, num_fields);
const TYINFO_TUPLE_FIELDS_OFFSET: usize = std::mem::offset_of!(TyInfoTuple, fields);

// TyInfoTupleField layout.
const TYINFO_TUPLE_FIELD_SIZE: usize = size_of::<TyInfoTupleField>();
const TYINFO_TUPLE_FIELD_OFFSET_OFFSET: usize = std::mem::offset_of!(TyInfoTupleField, offset);
const TYINFO_TUPLE_FIELD_TYDESC_OFFSET: usize = std::mem::offset_of!(TyInfoTupleField, tydesc);

// Offsets within TyInfo union for Struct type.
const TYINFO_STRUCT_FIELDS_OFFSET: usize = std::mem::offset_of!(TyInfoStruct, fields);
const TYINFO_STRUCT_NUM_FIELDS_OFFSET: usize = std::mem::offset_of!(TyInfoStruct, num_fields);

// TyInfoStructField layout.
const TYINFO_STRUCT_FIELD_SIZE: usize = size_of::<TyInfoStructField>();
const TYINFO_STRUCT_FIELD_NAME_OFFSET: usize = std::mem::offset_of!(TyInfoStructField, name);
const TYINFO_STRUCT_FIELD_NAME_LEN_OFFSET: usize = std::mem::offset_of!(TyInfoStructField, name_len);
const TYINFO_STRUCT_FIELD_OFFSET_OFFSET: usize = std::mem::offset_of!(TyInfoStructField, offset);
const TYINFO_STRUCT_FIELD_TYDESC_OFFSET: usize = std::mem::offset_of!(TyInfoStructField, tydesc);

// Offsets within TyInfo union for Enum type.
const TYINFO_ENUM_VARIANTS_OFFSET: usize = std::mem::offset_of!(TyInfoEnum, variants);
const TYINFO_ENUM_NUM_VARIANTS_OFFSET: usize = std::mem::offset_of!(TyInfoEnum, num_variants);

// TyInfoEnumVariant layout.
const TYINFO_ENUM_VARIANT_SIZE: usize = size_of::<TyInfoEnumVariant>();
const TYINFO_ENUM_VARIANT_NAME_OFFSET: usize = std::mem::offset_of!(TyInfoEnumVariant, name);
const TYINFO_ENUM_VARIANT_NAME_LEN_OFFSET: usize = std::mem::offset_of!(TyInfoEnumVariant, name_len);
const TYINFO_ENUM_VARIANT_OFFSET_OFFSET: usize = std::mem::offset_of!(TyInfoEnumVariant, offset);
const TYINFO_ENUM_VARIANT_PAYLOAD_OFFSET: usize = std::mem::offset_of!(TyInfoEnumVariant, payload);

// Offsets within TyInfo union for Table type.
const TYINFO_TABLE_NUM_COLUMNS_OFFSET: usize = std::mem::offset_of!(TyInfoTable, num_columns);
const TYINFO_TABLE_COLUMNS_OFFSET: usize = std::mem::offset_of!(TyInfoTable, columns);

// TyInfoTableColumn layout.
const TYINFO_TABLE_COLUMN_SIZE: usize = size_of::<TyInfoTableColumn>();
const TYINFO_TABLE_COLUMN_NAME_OFFSET: usize = std::mem::offset_of!(TyInfoTableColumn, name);
const TYINFO_TABLE_COLUMN_NAME_LEN_OFFSET: usize = std::mem::offset_of!(TyInfoTableColumn, name_len);
const TYINFO_TABLE_COLUMN_TYDESC_OFFSET: usize = std::mem::offset_of!(TyInfoTableColumn, tydesc);

// TyDesc layout computed from runtime types.
const TYDESC_SIZE: usize = size_of::<TyDesc>();
const TYDESC_ALIGN: usize = align_of::<TyDesc>();
const OFFSET_TYPE_TAG: usize = offset_of!(TyDesc, type_tag);
const OFFSET_FLAGS: usize = offset_of!(TyDesc, flags);
const OFFSET_SIZE: usize = offset_of!(TyDesc, size);
const OFFSET_ALIGN: usize = offset_of!(TyDesc, align);
const OFFSET_TYPE_INFO: usize = offset_of!(TyDesc, type_info);

/// The flags of a type's descriptor, which the runtime's own descriptors
/// work out from their structure and these from the type.
fn flags_of(copy: bool) -> u8 {
    if copy { TyDesc::PLAIN } else { 0 }
}

/// Write a `u32` into descriptor bytes.
fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Write a map's node layouts into its descriptor bytes.
fn put_map_layouts(bytes: &mut [u8], key: TypeLayout, keys: datalove_rtdt::layout::NodeKeys, val: TypeLayout) {
    use datalove_rtdt::{MapNodeInternalLayout as I, MapNodeLeafLayout as L};
    let (key_size, key_align) = (key.size, key.align);
    let (val_size, val_align) = (val.size, val.align);
    let leaf = datalove_rtdt::layout::map_leaf_node_layout(key_size, key_align, keys, val_size, val_align);
    let at = OFFSET_TYPE_INFO + offset_of!(TyInfoMap, leaf);
    put_u32(bytes, at + offset_of!(L, size), leaf.size);
    put_u32(bytes, at + offset_of!(L, align), leaf.align);
    put_u32(bytes, at + offset_of!(L, next_leaf_offset), leaf.next_leaf_offset);
    put_u32(bytes, at + offset_of!(L, keys_offset), leaf.keys_offset);
    put_u32(bytes, at + offset_of!(L, prefixes_offset), leaf.prefixes_offset);
    put_u32(bytes, at + offset_of!(L, values_offset), leaf.values_offset);
    put_u32(bytes, at + offset_of!(L, capacity), leaf.capacity);
    let internal = datalove_rtdt::layout::map_internal_node_layout(key_size, key_align, keys);
    let at = OFFSET_TYPE_INFO + offset_of!(TyInfoMap, internal);
    put_u32(bytes, at + offset_of!(I, size), internal.size);
    put_u32(bytes, at + offset_of!(I, align), internal.align);
    put_u32(bytes, at + offset_of!(I, keys_offset), internal.keys_offset);
    put_u32(bytes, at + offset_of!(I, prefixes_offset), internal.prefixes_offset);
    put_u32(bytes, at + offset_of!(I, child_ptrs_offset), internal.child_ptrs_offset);
    put_u32(bytes, at + offset_of!(I, capacity), internal.capacity);
}

/// Write a set's node layouts into its descriptor bytes.
fn put_set_layouts(bytes: &mut [u8], elem: TypeLayout, keys: datalove_rtdt::layout::NodeKeys) {
    use datalove_rtdt::{SetNodeInternalLayout as I, SetNodeLeafLayout as L};
    let (size, align) = (elem.size, elem.align);
    let leaf = datalove_rtdt::layout::set_leaf_node_layout(size, align, keys);
    let at = OFFSET_TYPE_INFO + offset_of!(TyInfoSet, leaf);
    put_u32(bytes, at + offset_of!(L, size), leaf.size);
    put_u32(bytes, at + offset_of!(L, align), leaf.align);
    put_u32(bytes, at + offset_of!(L, next_leaf_offset), leaf.next_leaf_offset);
    put_u32(bytes, at + offset_of!(L, keys_offset), leaf.keys_offset);
    put_u32(bytes, at + offset_of!(L, prefixes_offset), leaf.prefixes_offset);
    put_u32(bytes, at + offset_of!(L, capacity), leaf.capacity);
    let internal = datalove_rtdt::layout::set_internal_node_layout(size, align, keys);
    let at = OFFSET_TYPE_INFO + offset_of!(TyInfoSet, internal);
    put_u32(bytes, at + offset_of!(I, size), internal.size);
    put_u32(bytes, at + offset_of!(I, align), internal.align);
    put_u32(bytes, at + offset_of!(I, keys_offset), internal.keys_offset);
    put_u32(bytes, at + offset_of!(I, prefixes_offset), internal.prefixes_offset);
    put_u32(bytes, at + offset_of!(I, child_ptrs_offset), internal.child_ptrs_offset);
    put_u32(bytes, at + offset_of!(I, capacity), internal.capacity);
}

/// Emitter for TyDesc static data.
#[derive(Clone, Default)]
pub struct TyDescEmitter {
    graph: TyGraph,
    /// The data emitted for each closed node of `graph`.
    memo: Vec<Option<DataId>>,
    /// Each whole type asked for, to its data: one lookup for a type asked
    /// for again.
    by_type: LookupMap<IrType, DataId>,
    /// Counter for unique names.
    counter: u32,
}

impl TyDescEmitter {
    /// Create a new TyDesc emitter.
    pub fn new() -> Self {
        Self::default()
    }

    /// Emit a TyDesc for the given type, returning its DataId.
    ///
    /// Returns cached DataId if already emitted.
    pub fn emit<M: Module>(&mut self, module: &mut M, ty: &IrType) -> Result<DataId, CraneliftError> {
        if let Some(&id) = self.by_type.get(ty) {
            return Ok(id);
        }
        let root = self.graph.intern(ty);
        let mut writer = Writer { module, counter: &mut self.counter, tables: Vec::new() };
        let id = tygraph::emit(&self.graph, &mut self.memo, &mut writer, root)?;
        // And the descriptor for each table's row, which is a tuple of its
        // columns: the runtime is handed one every time a row is pushed or a
        // table is built from rows. A table whose rows are written out has
        // one already, from the row values themselves, but an empty table
        // mentions the tuple nowhere else and could not be built at all
        // without this.
        while let Some(table) = writer.tables.pop() {
            let TyNode::Table(columns) = self.graph.node(table) else { unreachable!("a table") };
            let row = TyNode::Tuple(columns.iter().map(|(_, c)| *c).collect());
            let row = self.graph.intern_node(row);
            tygraph::emit(&self.graph, &mut self.memo, &mut writer, row)?;
        }
        self.by_type.insert(ty.C(), id);
        Ok(id)
    }
}

/// What a descriptor's data holds besides its bytes: a pointer to other data
/// at an offset.
type Reloc = (usize, DataId);

/// The writer of descriptors into a module, for [`tygraph::emit`] to drive.
struct Writer<'a, M: Module> {
    module: &'a mut M,
    counter: &'a mut u32,
    /// The closed tables emitted, whose rows are emitted after.
    tables: Vec<TyId>,
}

impl<M: Module> Writer<'_, M> {
    fn fresh(&mut self, prefix: &str) -> String {
        let name = format!("{prefix}_{}", self.counter);
        *self.counter += 1;
        name
    }

    fn declare(&mut self, prefix: &str) -> Result<DataId, CraneliftError> {
        let name = self.fresh(prefix);
        self.module
            .declare_data(&name, Linkage::Local, false, false)
            .map_err(|e| CraneliftError::Module(format!("declare {name}: {e}")))
    }

    fn define(&mut self, id: DataId, bytes: Vec<u8>, align: usize, relocs: &[Reloc]) -> Result<(), CraneliftError> {
        let mut desc = DataDescription::new();
        desc.define(bytes.into_boxed_slice());
        desc.set_align(align as u64);
        for &(offset, target) in relocs {
            let gv = self.module.declare_data_in_data(target, &mut desc);
            desc.write_data_addr(offset as u32, gv, 0);
        }
        self.module
            .define_data(id, &desc)
            .map_err(|e| CraneliftError::Module(format!("define tydesc data: {e}")))
    }

    fn data(&mut self, prefix: &str, bytes: Vec<u8>, align: usize, relocs: &[Reloc]) -> Result<DataId, CraneliftError> {
        let id = self.declare(prefix)?;
        self.define(id, bytes, align, relocs)?;
        Ok(id)
    }

    /// A name's bytes as data, for a descriptor to point at.
    fn name(&mut self, name: &str) -> Result<DataId, CraneliftError> {
        self.data("__tydesc_name", name.as_bytes().to_vec(), 1, &[])
    }

    /// An array of entries, `size` bytes each, each filled by `fill` with
    /// its relocations, or none for an empty array.
    fn array(
        &mut self,
        prefix: &str,
        count: usize,
        size: usize,
        align: usize,
        mut fill: impl FnMut(&mut Self, usize, &mut [u8], &mut Vec<Reloc>) -> Result<(), CraneliftError>,
    ) -> Result<Option<DataId>, CraneliftError> {
        if count == 0 {
            return Ok(None);
        }
        let mut bytes = vec![0u8; size * count];
        let mut relocs = Vec::new();
        for i in 0..count {
            let mut entry = Vec::new();
            fill(self, i, &mut bytes[i * size..(i + 1) * size], &mut entry)?;
            relocs.extend(entry.into_iter().map(|(offset, id)| (i * size + offset, id)));
        }
        Ok(Some(self.data(prefix, bytes, align, &relocs)?))
    }
}

/// A descriptor's bytes with its tag, flags, size and alignment written.
fn header(tag: TyTag, flags: u8, layout: TypeLayout) -> Vec<u8> {
    let mut bytes = vec![0u8; TYDESC_SIZE];
    bytes[OFFSET_TYPE_TAG] = tag as u8;
    bytes[OFFSET_FLAGS] = flags;
    put_u32(&mut bytes, OFFSET_SIZE, layout.size);
    put_u32(&mut bytes, OFFSET_ALIGN, layout.align);
    bytes
}

/// Point an array field at its array, or, for an empty one, at a non-null
/// dangling address: the runtime makes a slice of it, which may not be null.
fn put_array(bytes: &mut [u8], relocs: &mut Vec<Reloc>, at: usize, array: Option<DataId>, align: usize) {
    match array {
        Some(id) => relocs.push((at, id)),
        None => bytes[at..at + 8].copy_from_slice(&(align as u64).to_le_bytes()),
    }
}

/// The bytes of a scalar's or a template parameter's descriptor.
fn scalar_bytes(ty: &IrType, copy: bool, layout: TypeLayout) -> Vec<u8> {
    let tag = match ty {
        IrType::Bool => TyTag::Bool,
        IrType::U8 => TyTag::U8,
        IrType::I8 => TyTag::I8,
        IrType::U16 => TyTag::U16,
        IrType::I16 => TyTag::I16,
        IrType::U32 => TyTag::U32,
        IrType::I32 => TyTag::I32,
        IrType::U64 => TyTag::U64,
        IrType::I64 => TyTag::I64,
        IrType::Index => TyTag::Index,
        IrType::Offset => TyTag::Offset,
        IrType::F32 => TyTag::F32,
        IrType::F64 => TyTag::F64,
        IrType::Int => TyTag::Int,
        IrType::String => TyTag::String,
        IrType::Data => TyTag::Data,
        IrType::Error => TyTag::Error,
        // In a template; its size and alignment are meaningless.
        IrType::Param(index) => {
            let mut bytes = header(TyTag::Param, 0, TypeLayout { size: 0, align: 1 });
            put_u32(&mut bytes, OFFSET_TYPE_INFO + offset_of!(TyInfoParam, index), *index);
            return bytes;
        }
        _ => panic!("scalar tydesc bytes for {:?}, which is not a scalar", ty),
    };
    header(tag, flags_of(copy), layout)
}

impl<M: Module> tygraph::Emit for Writer<'_, M> {
    type Out = DataId;
    type Error = CraneliftError;

    fn reserve(&mut self, _: &TyGraph, _: TyId) -> Result<DataId, CraneliftError> {
        self.declare("__tydesc")
    }

    fn node(
        &mut self,
        graph: &TyGraph,
        id: TyId,
        facts: &Facts<'_>,
        parts: &[DataId],
        into: Option<DataId>,
    ) -> Result<DataId, CraneliftError> {
        let flags = flags_of(facts.copy);
        let info = OFFSET_TYPE_INFO;
        let mut relocs: Vec<Reloc> = Vec::new();
        let bytes = match graph.node(id) {
            TyNode::Leaf(IrType::Unit) => {
                let mut bytes = header(TyTag::Tuple, flags, facts.layout);
                put_array(&mut bytes, &mut relocs, info + TYINFO_TUPLE_FIELDS_OFFSET, None, align_of::<TyInfoTupleField>());
                bytes
            }
            TyNode::Leaf(IrType::Atom(name)) => {
                let name_id = self.name(name)?;
                let mut bytes = header(TyTag::Atom, flags, TypeLayout { size: 0, align: 1 });
                put_u32(&mut bytes, info + offset_of!(TyInfoAtom, name_len), name.len() as u32);
                relocs.push((info + offset_of!(TyInfoAtom, name), name_id));
                bytes
            }
            TyNode::Leaf(ty) => scalar_bytes(ty, facts.copy, facts.layout),
            TyNode::List(_) => {
                relocs.push((info + TYINFO_LIST_ELEMENT_OFFSET, parts[0]));
                header(TyTag::List, flags, facts.layout)
            }
            TyNode::Set(elem) => {
                let mut bytes = header(TyTag::Set, flags, facts.layout);
                put_set_layouts(&mut bytes, facts.parts[0], graph.node_keys(*elem));
                relocs.push((info + TYINFO_SET_ELEMENT_OFFSET, parts[0]));
                bytes
            }
            TyNode::Map(key, _) => {
                let mut bytes = header(TyTag::Map, flags, facts.layout);
                put_map_layouts(&mut bytes, facts.parts[0], graph.node_keys(*key), facts.parts[1]);
                relocs.push((info + TYINFO_MAP_KEY_OFFSET, parts[0]));
                relocs.push((info + TYINFO_MAP_VALUE_OFFSET, parts[1]));
                bytes
            }
            TyNode::Tensor(_, rank) => {
                let mut bytes = header(TyTag::Tensor, flags, facts.layout);
                put_u32(&mut bytes, info + TYINFO_TENSOR_RANK_OFFSET, *rank);
                relocs.push((info + TYINFO_TENSOR_ELEMENT_OFFSET, parts[0]));
                bytes
            }
            TyNode::Option(_) => {
                relocs.push((info + TYINFO_OPTION_INNER_OFFSET, parts[0]));
                header(TyTag::Option, flags, facts.layout)
            }
            TyNode::Result(_) => {
                relocs.push((info + TYINFO_RESULT_OK_OFFSET, parts[0]));
                header(TyTag::Result, flags, facts.layout)
            }
            TyNode::Term(name, _) => {
                let name_id = self.name(name)?;
                let mut bytes = header(TyTag::Term, flags, facts.layout);
                put_u32(&mut bytes, info + offset_of!(TyInfoTerm, name_len), name.len() as u32);
                relocs.push((info + offset_of!(TyInfoTerm, name), name_id));
                relocs.push((info + offset_of!(TyInfoTerm, payload), parts[0]));
                bytes
            }
            // A reference is opaque bytes, as a cursor is: a tuple of no
            // fields at its size, which copies as bytes and drops as nothing.
            // An instruction that reads through one is given the descriptor
            // of what it points at.
            TyNode::Ref(_) => {
                let mut bytes = header(TyTag::Tuple, flags, facts.layout);
                put_array(&mut bytes, &mut relocs, info + TYINFO_TUPLE_FIELDS_OFFSET, None, align_of::<TyInfoTupleField>());
                bytes
            }
            TyNode::Tuple(fields) => {
                let offsets = facts.field_offsets();
                let array = self.array("__tydesc_tuple_fields", fields.len(), TYINFO_TUPLE_FIELD_SIZE, align_of::<TyInfoTupleField>(), |_, i, b, r| {
                    put_u32(b, TYINFO_TUPLE_FIELD_OFFSET_OFFSET, offsets[i]);
                    r.push((TYINFO_TUPLE_FIELD_TYDESC_OFFSET, parts[i]));
                    Ok(())
                })?;
                let mut bytes = header(TyTag::Tuple, flags, facts.layout);
                put_u32(&mut bytes, info + TYINFO_TUPLE_NUM_FIELDS_OFFSET, fields.len() as u32);
                put_array(&mut bytes, &mut relocs, info + TYINFO_TUPLE_FIELDS_OFFSET, array, align_of::<TyInfoTupleField>());
                bytes
            }
            TyNode::Struct(fields) => {
                let offsets = facts.field_offsets();
                let array = self.array("__tydesc_struct_fields", fields.len(), TYINFO_STRUCT_FIELD_SIZE, align_of::<TyInfoStructField>(), |w, i, b, r| {
                    let name = &fields[i].0;
                    put_u32(b, TYINFO_STRUCT_FIELD_NAME_LEN_OFFSET, name.len() as u32);
                    put_u32(b, TYINFO_STRUCT_FIELD_OFFSET_OFFSET, offsets[i]);
                    r.push((TYINFO_STRUCT_FIELD_NAME_OFFSET, w.name(name)?));
                    r.push((TYINFO_STRUCT_FIELD_TYDESC_OFFSET, parts[i]));
                    Ok(())
                })?;
                let mut bytes = header(TyTag::Struct, flags, facts.layout);
                put_u32(&mut bytes, info + TYINFO_STRUCT_NUM_FIELDS_OFFSET, fields.len() as u32);
                put_array(&mut bytes, &mut relocs, info + TYINFO_STRUCT_FIELDS_OFFSET, array, align_of::<TyInfoStructField>());
                bytes
            }
            TyNode::Enum(variants) => {
                let offsets = facts.variant_offsets(variants);
                // Each variant's payload, among the parts, which skip those
                // with none.
                let mut next = 0;
                let payloads: Vec<Option<DataId>> = variants.iter()
                    .map(|(_, p)| p.map(|_| {
                        next += 1;
                        parts[next - 1]
                    }))
                    .collect();
                let array = self.array("__tydesc_enum_variants", variants.len(), TYINFO_ENUM_VARIANT_SIZE, align_of::<TyInfoEnumVariant>(), |w, i, b, r| {
                    let name = &variants[i].0;
                    put_u32(b, TYINFO_ENUM_VARIANT_NAME_LEN_OFFSET, name.len() as u32);
                    put_u32(b, TYINFO_ENUM_VARIANT_OFFSET_OFFSET, offsets[i]);
                    r.push((TYINFO_ENUM_VARIANT_NAME_OFFSET, w.name(name)?));
                    // A variant with no payload keeps a null pointer.
                    if let Some(payload) = payloads[i] {
                        r.push((TYINFO_ENUM_VARIANT_PAYLOAD_OFFSET, payload));
                    }
                    Ok(())
                })?;
                let mut bytes = header(TyTag::Enum, flags, facts.layout);
                put_u32(&mut bytes, info + TYINFO_ENUM_NUM_VARIANTS_OFFSET, variants.len() as u32);
                put_array(&mut bytes, &mut relocs, info + TYINFO_ENUM_VARIANTS_OFFSET, array, align_of::<TyInfoEnumVariant>());
                bytes
            }
            TyNode::Table(columns) => {
                if graph.is_closed(id) {
                    self.tables.push(id);
                }
                let array = self.array("__tydesc_table_columns", columns.len(), TYINFO_TABLE_COLUMN_SIZE, align_of::<TyInfoTableColumn>(), |w, i, b, r| {
                    let name = &columns[i].0;
                    put_u32(b, TYINFO_TABLE_COLUMN_NAME_LEN_OFFSET, name.len() as u32);
                    r.push((TYINFO_TABLE_COLUMN_NAME_OFFSET, w.name(name)?));
                    r.push((TYINFO_TABLE_COLUMN_TYDESC_OFFSET, parts[i]));
                    Ok(())
                })?;
                let mut bytes = header(TyTag::Table, flags, facts.layout);
                put_u32(&mut bytes, info + TYINFO_TABLE_NUM_COLUMNS_OFFSET, columns.len() as u32);
                put_array(&mut bytes, &mut relocs, info + TYINFO_TABLE_COLUMNS_OFFSET, array, align_of::<TyInfoTableColumn>());
                bytes
            }
            TyNode::Rec(_) | TyNode::Var(_) => unreachable!("binders and references are the walk's"),
        };
        let data_id = match into {
            Some(id) => id,
            None => self.declare("__tydesc")?,
        };
        self.define(data_id, bytes, TYDESC_ALIGN, &relocs)?;
        Ok(data_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cranelift_codegen::isa;
    use cranelift_codegen::settings::{self, Configurable};
    use cranelift_object::{ObjectBuilder, ObjectModule};
    use target_lexicon::Triple;

    fn create_test_module() -> ObjectModule {
        let mut settings_builder = settings::builder();
        settings_builder.set("opt_level", "speed").X();
        let flags = settings::Flags::new(settings_builder);

        let isa = isa::lookup(Triple::host())
            .X()
            .finish(flags)
            .X();

        let obj_builder = ObjectBuilder::new(
            isa,
            "test",
            cranelift_module::default_libcall_names(),
        ).X();

        ObjectModule::new(obj_builder)
    }

    #[test]
    fn test_emit_scalar_tydescs() {
        let mut module = create_test_module();
        let mut emitter = TyDescEmitter::new();

        // Emit various scalar types.
        let types = vec![
            IrType::Bool,
            IrType::U8,
            IrType::I32,
            IrType::U64,
            IrType::F32,
        ];

        for ty in types {
            let result = emitter.emit(&mut module, &ty);
            assert!(result.is_ok(), "failed to emit tydesc for {:?}: {:?}", ty, result.err());
        }
    }

    #[test]
    fn test_tydesc_caching() {
        let mut module = create_test_module();
        let mut emitter = TyDescEmitter::new();

        // Emit same type twice.
        let id1 = emitter.emit(&mut module, &IrType::I32).X();
        let id2 = emitter.emit(&mut module, &IrType::I32).X();

        // Should return same DataId.
        assert_eq!(id1, id2);
    }

    #[test]
    fn test_tydesc_bytes_layout() {
        // Check I32 layout.
        let layout = datalove_datafun_ir::layout::layout_of(&IrType::I32);
        let bytes = scalar_bytes(&IrType::I32, true, layout);
        assert_eq!(bytes.len(), TYDESC_SIZE);
        assert_eq!(bytes[OFFSET_TYPE_TAG], TyTag::I32 as u8);

        // Check size field (little-endian u32).
        let size = u32::from_le_bytes([
            bytes[OFFSET_SIZE],
            bytes[OFFSET_SIZE + 1],
            bytes[OFFSET_SIZE + 2],
            bytes[OFFSET_SIZE + 3],
        ]);
        assert_eq!(size, size_of::<i32>() as u32);

        // Check align field.
        let align = u32::from_le_bytes([
            bytes[OFFSET_ALIGN],
            bytes[OFFSET_ALIGN + 1],
            bytes[OFFSET_ALIGN + 2],
            bytes[OFFSET_ALIGN + 3],
        ]);
        assert_eq!(align, align_of::<i32>() as u32);
    }
}
