//! AOT C code generation backend.
//!
//! Compiles datafun IR to C source code that can be compiled with any
//! C11-compatible compiler and linked with the datalove runtime.
//!
//! # Architecture
//!
//! The C AOT compiler uses a single-pass approach:
//!
//! 1. **Type descriptors**: Emit static TyDesc structures for all types used.
//! 2. **Functions**: Generate C functions for each IR function.
//! 3. **Entry point**: Generate main() that initializes runtime and runs the script.
//!
//! # Generated code structure
//!
//! For a script unit, the compiler generates:
//! - Type descriptor static data
//! - Module functions (prefixed with `__mod_N_`)
//! - Local functions (nested in script)
//! - `__script_body(void* rt)`: The script body taking a runtime handle.
//! - `main()`: Entry point that initializes runtime, runs body, cleans up.

mod codegen;
mod types;
mod tydesc;

use rmx::prelude::*;
use std::collections::BTreeMap;
use bct::lookup::{LookupMap, LookupSet};
use datalove_datafun_ir::tygraph::{self, TyGraph, TyId, TyNode};
use tydesc::FileTydescs;
use std::fmt::Write;

use datalove_datafun_ir::{
    CodeRef, ConstValue, FunctionRegistry, Instruction, IrCodeUnit, IrModuleId, IrType,
};

pub use types::TypeLayout;

/// Errors during C AOT compilation.
#[derive(Debug)]
pub enum CAotError {
    /// Codegen error.
    Codegen(String),
    /// Unsupported feature.
    Unsupported(String),
}

/// Output from compiling a world to C.
///
/// Contains multiple C source files that should be compiled and linked together.
#[derive(Debug, Clone)]
pub struct CompilationOutput {
    /// List of (filename, content) pairs.
    /// Files are:
    /// - `mod_{module_id}_{name}.c` for each module
    /// - `script.c` for the script (contains local functions, script body, main)
    pub files: Vec<(String, String)>,
}

impl std::fmt::Display for CAotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CAotError::Codegen(msg) => write!(f, "codegen error: {}", msg),
            CAotError::Unsupported(msg) => write!(f, "unsupported: {}", msg),
        }
    }
}

impl std::error::Error for CAotError {}

/// C AOT compiler context.
///
/// Generates C source code from IR.
pub struct CAotCompiler {
    /// Next unique number for type descriptors.
    next_tydesc_id: u32,
    /// The types descriptors are named for, as a graph; see `tydesc`.
    ty_graph: TyGraph,
    /// Each whole type named, to its node: one lookup for a type named again.
    ty_ids: LookupMap<IrType, TyId>,
    /// The number each closed node's descriptor is named by.
    tydesc_numbers: Vec<Option<u32>>,
    /// The types the file being written has named a descriptor for, in the
    /// order it named them.
    ///
    /// Each file defines the descriptors it uses, once its functions are
    /// written and so known, ahead of them.
    file_tydescs: Vec<TyId>,
    file_tydesc_set: LookupSet<TyId>,
    /// One `extern` line per rider function the world can reach.
    ///
    /// Every file gets all of them. A declaration for a function the file does
    /// not call costs nothing, and working out which file calls what would
    /// have to walk the same instructions twice.
    native_decls: Vec<String>,
    /// The consts `StaticRef` names, each an array defined in the script's
    /// file and built by `__dtlv_statics_init` before the script runs.
    statics: Vec<(IrType, std::sync::Arc<ConstValue>)>,
    /// Each static's index, by the address of the `Arc` a `StaticRef` holds
    /// its value in.
    static_index: LookupMap<usize, usize>,
}

impl Default for CAotCompiler {
    fn default() -> Self {
        Self::new()
    }
}

impl CAotCompiler {
    /// Create a new C AOT compiler.
    pub fn new() -> Self {
        Self {
            next_tydesc_id: 0,
            ty_graph: TyGraph::new(),
            ty_ids: LookupMap::default(),
            tydesc_numbers: Vec::new(),
            file_tydescs: Vec::new(),
            file_tydesc_set: LookupSet::default(),
            native_decls: Vec::new(),
            statics: Vec::new(),
            static_index: LookupMap::default(),
        }
    }

    /// Number every const a `StaticRef` in the world names, equal ones once.
    fn collect_statics(&mut self, script_unit: &IrCodeUnit, registry: &FunctionRegistry) {
        let mut by_value: LookupMap<(IrType, std::sync::Arc<ConstValue>), usize> = LookupMap::default();
        let mut units: Vec<&IrCodeUnit> = vec![script_unit];
        units.extend(script_unit.nested_units.iter());
        units.extend(registry.iter_module_code_units_with_ids().map(|(_, unit)| unit));
        for unit in units {
            for block in &unit.blocks {
                for instr in &block.instructions {
                    let Instruction::StaticRef { dest, value } = instr else { continue };
                    let IrType::Ref(ty) = &unit.value_types[dest.0 as usize] else {
                        panic!("a static ref's destination is a reference");
                    };
                    let key = ((**ty).C(), std::sync::Arc::clone(value));
                    let next = self.statics.len();
                    let index = *by_value.entry(key.C()).or_insert_with(|| {
                        self.statics.push(key);
                        next
                    });
                    self.static_index.insert(std::sync::Arc::as_ptr(value) as usize, index);
                }
            }
        }
    }

    /// The index of the array a `StaticRef`'s value lives in.
    pub(crate) fn static_index(&self, value: &std::sync::Arc<ConstValue>) -> usize {
        self.static_index[&(std::sync::Arc::as_ptr(value) as usize)]
    }

    /// The consts `StaticRef`s name, in index order.
    pub(crate) fn statics(&self) -> &[(IrType, std::sync::Arc<ConstValue>)] {
        &self.statics
    }

    /// Compile a world (script + modules) to separate C source files.
    ///
    /// Returns a `CompilationOutput` containing:
    /// - One file per module: `mod_{module_id}_{name}.c`
    /// - One file for the script: `script.c`
    pub fn compile_world(
        &mut self,
        script_unit: &IrCodeUnit,
        registry: &FunctionRegistry,
    ) -> Result<CompilationOutput, CAotError> {
        let mut files = Vec::new();

        self.collect_statics(script_unit, registry);

        // Group module functions by module ID. Ordered, because both the file
        // list and the extern declarations below are emitted in this order.
        // A native unit has no body to emit: it is a name the linker resolves
        // to the rider, so it is declared and never defined.
        let mut modules_by_id: BTreeMap<IrModuleId, Vec<&IrCodeUnit>> = BTreeMap::new();
        let mut natives: Vec<&IrCodeUnit> = Vec::new();
        for ((module_id, _func_id), ir_unit) in registry.iter_module_code_units_with_ids() {
            if ir_unit.native_context().is_some() {
                natives.push(ir_unit);
            } else {
                modules_by_id.entry(module_id).or_default().push(ir_unit);
            }
        }
        self.native_decls = natives.iter()
            .filter_map(|unit| unit.native_context())
            .map(native_declaration)
            .collect();

        // Emit one file per module.
        for (module_id, units) in &modules_by_id {
            let module_file = self.compile_module_file(*module_id, units, registry, &modules_by_id)?;
            // Use first function name as module name hint.
            let module_name = units.first().map(|u| u.name.as_str()).unwrap_or("unknown");
            let filename = format!("mod_{}_{}.c", module_id.0, module_name);
            files.push((filename, module_file));
        }

        // Emit script file.
        let script_file = self.compile_script_file(script_unit, registry, &modules_by_id)?;
        files.push(("script.c".S(), script_file));

        Ok(CompilationOutput { files })
    }

    /// Compile a single module to a C source file.
    fn compile_module_file(
        &mut self,
        module_id: IrModuleId,
        units: &[&IrCodeUnit],
        registry: &FunctionRegistry,
        modules_by_id: &BTreeMap<IrModuleId, Vec<&IrCodeUnit>>,
    ) -> Result<String, CAotError> {
        let mut output = String::new();

        // A module calls into the modules it imports, so it declares every
        // module function, its own included, the same as the script does.
        self.emit_module_declarations(&mut output, modules_by_id);
        self.emit_static_declarations(&mut output, false);

        // Emit module functions.
        for unit in units {
            self.emit_module_function(&mut output, module_id, unit, registry)?;
        }

        self.finish_file(output)
    }

    /// Compile the script to a C source file.
    fn compile_script_file(
        &mut self,
        unit: &IrCodeUnit,
        registry: &FunctionRegistry,
        modules_by_id: &BTreeMap<IrModuleId, Vec<&IrCodeUnit>>,
    ) -> Result<String, CAotError> {
        let mut output = String::new();

        self.emit_module_declarations(&mut output, modules_by_id);
        self.emit_static_declarations(&mut output, true);

        // Forward declare local functions.
        if !unit.nested_units.is_empty() {
            writeln!(output, "// Local function declarations").X();
            for nested in &unit.nested_units {
                let func_name = format!("__local_{}", &nested.name);
                let sig = self.build_signature(nested);
                writeln!(output, "static {} {}({});", sig.return_type, func_name, sig.params).X();
            }
            writeln!(output).X();
        }

        // Forward declare script body.
        writeln!(output, "static void __script_body(void* rt);").X();
        writeln!(output).X();

        // Emit local functions.
        for nested in &unit.nested_units {
            self.emit_local_function(&mut output, nested, unit, registry)?;
        }

        // Emit script body.
        self.emit_script_body(&mut output, unit, registry)?;

        if !self.statics.is_empty() {
            codegen::emit_static_lifecycle(&mut output, self, registry)?;
        }

        // Emit main entry point.
        self.emit_main(&mut output)?;

        self.finish_file(output)
    }

    /// Declare the arrays the statics live in: defined in the script's file,
    /// and `extern` in every module's.
    fn emit_static_declarations(&self, out: &mut String, define: bool) {
        for (i, (ty, _)) in self.statics.iter().enumerate() {
            if define {
                let layout = types::ir_type_to_crepr(ty).layout();
                writeln!(out, "_Alignas({}) uint8_t __dtlv_static_{}[{}];",
                    layout.align.max(1), i, layout.size.max(1)).X();
            } else {
                writeln!(out, "extern uint8_t __dtlv_static_{}[];", i).X();
            }
        }
        if !self.statics.is_empty() {
            writeln!(out).X();
        }
    }

    /// Emit an `extern` declaration for every module function in the world.
    fn emit_module_declarations(
        &self,
        out: &mut String,
        modules_by_id: &BTreeMap<IrModuleId, Vec<&IrCodeUnit>>,
    ) {
        if modules_by_id.is_empty() {
            return;
        }
        writeln!(out, "// Extern declarations for module functions").X();
        for (module_id, units) in modules_by_id {
            for ir_unit in units {
                let func_name = format!("__mod_{}_{}", module_id.0, &ir_unit.name);
                let sig = self.build_signature(ir_unit);
                writeln!(out, "extern {} {}({});", sig.return_type, func_name, sig.params).X();
            }
        }
        writeln!(out).X();
    }

    /// Emit C header with includes and type definitions.
    fn emit_header(&self, out: &mut String) -> Result<(), CAotError> {
        writeln!(out, "// Generated by datalove-datafun-c-aot").X();
        writeln!(out, "#include <stdint.h>").X();
        writeln!(out, "#include <stddef.h>").X();
        writeln!(out, "#include <string.h>").X();
        // The float intrinsics lower to the C library's own names, so this is
        // the same header they come from anywhere else.
        writeln!(out, "#include <math.h>").X();
        writeln!(out).X();

        // `min` and `max` ignore a NaN, as `fmin` does, and order -0.0 below
        // 0.0, which `fmin` leaves unspecified; the other engines do the same.
        for (ty, suffix) in [("double", ""), ("float", "f")] {
            writeln!(out, "static inline {ty} dtlv_min{suffix}({ty} a, {ty} b) {{ \
                if (isnan(a)) return b; if (isnan(b)) return a; \
                if (a < b || (a == b && signbit(a))) return a; return b; }}").X();
            writeln!(out, "static inline {ty} dtlv_max{suffix}({ty} a, {ty} b) {{ \
                if (isnan(a)) return b; if (isnan(b)) return a; \
                if (a > b || (a == b && !signbit(a))) return a; return b; }}").X();
        }
        writeln!(out).X();

        // Runtime type definitions (must match datalove-rtdt).
        writeln!(out, "// Runtime type definitions").X();
        writeln!(out, "typedef uint8_t bool_t;").X();

        // Index type depends on index-64 feature.
        #[cfg(not(feature = "index-64"))]
        {
            writeln!(out, "typedef uint32_t index_t;").X();
            writeln!(out, "typedef int32_t offset_t;").X();
            writeln!(out, "#define DTLV_INDEX_BITS 32u").X();
            writeln!(out, "#define DTLV_OFFSET_MIN INT32_MIN").X();
            writeln!(out, "#define DTLV_OFFSET_MAX INT32_MAX").X();
            writeln!(out, "#define DTLV_INDEX_MAX UINT32_MAX").X();
        }
        #[cfg(feature = "index-64")]
        {
            writeln!(out, "typedef uint64_t index_t;").X();
            writeln!(out, "typedef int64_t offset_t;").X();
            writeln!(out, "#define DTLV_INDEX_BITS 64u").X();
            writeln!(out, "#define DTLV_OFFSET_MIN INT64_MIN").X();
            writeln!(out, "#define DTLV_OFFSET_MAX INT64_MAX").X();
            writeln!(out, "#define DTLV_INDEX_MAX UINT64_MAX").X();
        }
        writeln!(out).X();

        // Collection types.
        writeln!(out, "// Collection types (opaque, matching rtdt layout)").X();
        writeln!(out, "typedef struct {{ void* data; index_t size; index_t capacity; }} dtlv_list_t;").X();
        writeln!(out, "typedef struct {{ void* data; index_t size; index_t capacity; }} dtlv_string_t;").X();
        writeln!(out, "typedef struct {{ void* root; index_t len; }} dtlv_map_t;").X();
        writeln!(out, "typedef struct {{ void* root; index_t len; }} dtlv_set_t;").X();
        writeln!(out, "typedef struct {{ void* data; offset_t size_and_sign; index_t capacity; }} dtlv_int_t;").X();
        writeln!(out, "typedef struct {{ void* primary; void* secondary; }} dtlv_data_t;").X();
        writeln!(out, "typedef struct {{ void* primary; void* secondary; }} dtlv_error_t;").X();
        writeln!(out, "typedef struct {{ void* ptr_base; index_t capacity_elems; index_t offset_elems; void* shape; void* strides; uint8_t layout; }} dtlv_tensor_t;").X();
        writeln!(out, "typedef struct {{ index_t len; index_t capacity; void* data; }} dtlv_table_t;").X();
        writeln!(out).X();

        // Type descriptor types.
        writeln!(out, "// Type descriptor types").X();
        writeln!(out, "typedef struct dtlv_tydesc dtlv_tydesc_t;").X();
        writeln!(out, "typedef struct {{ uint32_t offset; const dtlv_tydesc_t* tydesc; }} dtlv_tuple_field_t;").X();
        writeln!(out, "typedef struct {{ const char* name; uint32_t name_len; uint32_t offset; const dtlv_tydesc_t* tydesc; }} dtlv_struct_field_t;").X();
        writeln!(out, "typedef struct {{ const char* name; uint32_t name_len; uint32_t offset; const dtlv_tydesc_t* payload; }} dtlv_enum_variant_t;").X();
        writeln!(out, "typedef struct {{ const char* name; uint32_t name_len; const dtlv_tydesc_t* tydesc; }} dtlv_table_column_t;").X();
        // A map's and a set's node layouts, which their descriptors carry
        // (`rtdt::MapNodeLeafLayout` and the rest). The two internal layouts
        // have the same fields.
        writeln!(out, "typedef struct {{ uint32_t size; uint32_t align; uint32_t next_leaf_offset; uint32_t keys_offset; uint32_t prefixes_offset; uint32_t values_offset; uint32_t capacity; }} dtlv_map_leaf_layout_t;").X();
        writeln!(out, "typedef struct {{ uint32_t size; uint32_t align; uint32_t next_leaf_offset; uint32_t keys_offset; uint32_t prefixes_offset; uint32_t capacity; }} dtlv_set_leaf_layout_t;").X();
        writeln!(out, "typedef struct {{ uint32_t size; uint32_t align; uint32_t keys_offset; uint32_t prefixes_offset; uint32_t child_ptrs_offset; uint32_t capacity; }} dtlv_node_internal_layout_t;").X();
        writeln!(out).X();

        // Dangling pointer macro for empty arrays (Rust expects aligned non-NULL pointer).
        writeln!(out, "// Dangling pointer for empty arrays (must be aligned, not NULL)").X();
        writeln!(out, "#define DANGLING(T) ((const T*)_Alignof(T))").X();
        writeln!(out).X();

        writeln!(out, "typedef union {{").X();
        // One unread byte, matching `rtdt::TyInfoNothing`. A member-less
        // struct is a GNU extension rather than C, and would be a byte in C++
        // rather than nothing, so the arm carries a field it never reads.
        writeln!(out, "    struct {{ uint8_t unused; }} nothing;").X();
        writeln!(out, "    struct {{ uint32_t num_fields; const dtlv_tuple_field_t* fields; }} tuple;").X();
        writeln!(out, "    struct {{ const dtlv_struct_field_t* fields; uint32_t num_fields; }} struct_;").X();
        writeln!(out, "    struct {{ const dtlv_enum_variant_t* variants; uint32_t num_variants; }} enum_;").X();
        writeln!(out, "    struct {{ const dtlv_tydesc_t* element_tydesc; }} list;").X();
        writeln!(out, "    struct {{ const dtlv_tydesc_t* key_tydesc; const dtlv_tydesc_t* value_tydesc; dtlv_map_leaf_layout_t leaf; dtlv_node_internal_layout_t internal; }} map;").X();
        writeln!(out, "    struct {{ const dtlv_tydesc_t* element_tydesc; dtlv_set_leaf_layout_t leaf; dtlv_node_internal_layout_t internal; }} set;").X();
        writeln!(out, "    struct {{ const dtlv_tydesc_t* element_tydesc; uint32_t rank; }} tensor;").X();
        writeln!(out, "    struct {{ uint32_t num_columns; const dtlv_table_column_t* columns; }} table;").X();
        writeln!(out, "    struct {{ const dtlv_tydesc_t* inner_tydesc; }} option;").X();
        writeln!(out, "    struct {{ const dtlv_tydesc_t* ok_tydesc; }} result;").X();
        writeln!(out, "    struct {{ const char* name; uint32_t name_len; }} atom;").X();
        writeln!(out, "    struct {{ const char* name; uint32_t name_len; const dtlv_tydesc_t* payload; }} term;").X();
        writeln!(out, "    struct {{ uint32_t index; }} param;").X();
        writeln!(out, "}} dtlv_tyinfo_t;").X();
        writeln!(out).X();

        writeln!(out, "struct dtlv_tydesc {{").X();
        writeln!(out, "    uint8_t type_tag;").X();
        writeln!(out, "    uint8_t flags;").X();
        writeln!(out, "    uint32_t size;").X();
        writeln!(out, "    uint32_t align;").X();
        writeln!(out, "    dtlv_tyinfo_t type_info;").X();
        writeln!(out, "}};").X();
        writeln!(out).X();

        // Runtime function declarations.
        writeln!(out, "// Runtime function declarations").X();
        writeln!(out, "extern void* dtlv_rti_init(void);").X();
        writeln!(out, "extern void dtlv_rti_shutdown(void* rt);").X();
        writeln!(out, "extern void dtlv_rti_set_debug_mode(void* rt, uint8_t mode);").X();
        writeln!(out, "extern _Noreturn void dtlv_rti_stack_overflow(void* rt);").X();
        writeln!(out, "extern _Noreturn void dtlv_rti_fatal(void* rt);").X();
        writeln!(out).X();
        // What a handle points at starts with this, `datalove_rti::RtHeader`.
        // Each function compares where its frame is with the limit in it, and
        // past it stops with a message rather than overflow the stack.
        writeln!(out, "typedef struct {{ const void* table; uint8_t abandoning; uintptr_t stack_limit; uintptr_t shadow_top; uintptr_t shadow_limit; }} dtlv_rt_header_t;").X();
        writeln!(out, "#define DTLV_CHECK_STACK(rt) do {{ \\").X();
        writeln!(out, "    if ((uintptr_t)__builtin_frame_address(0) < ((dtlv_rt_header_t*)(rt))->stack_limit) \\").X();
        writeln!(out, "        dtlv_rti_stack_overflow(rt); \\").X();
        writeln!(out, "}} while (0)").X();
        writeln!(out).X();
        writeln!(out, "extern uint8_t dtlv_rti_debuglog_local(void* rt, const void* value_ref, const dtlv_tydesc_t* tydesc);").X();
        writeln!(out, "extern void dtlv_rti_any_destroy_local(void* rt, void* value, const dtlv_tydesc_t* tydesc);").X();
        writeln!(out, "extern uint32_t dtlv_rti_field_offset(const dtlv_tydesc_t* tydesc, uint32_t index);").X();
        // For generics: payload offsets, a generic's descriptor
        // table, and the shadow stack its dynamic values live on, bumped here
        // and the runtime asked only when a chunk has no room.
        writeln!(out, "extern uint32_t dtlv_rti_payload_offset(const dtlv_tydesc_t* tydesc, uint32_t index);").X();
        writeln!(out, "extern const dtlv_tydesc_t* dtlv_rti_tydesc_instantiate(void* rt, const dtlv_tydesc_t* template_, const dtlv_tydesc_t* const* params, uint32_t num_params);").X();
        writeln!(out, "extern void* dtlv_rti_shadow_alloc(void* rt, uint32_t size, uint32_t align);").X();
        writeln!(out, "static inline void* dtlv_shadow_bump(void* rt, const dtlv_tydesc_t* td) {{").X();
        writeln!(out, "    dtlv_rt_header_t* h = (dtlv_rt_header_t*)rt;").X();
        writeln!(out, "    uintptr_t start = (h->shadow_top + td->align - 1) & ~((uintptr_t)td->align - 1);").X();
        writeln!(out, "    if (start + td->size <= h->shadow_limit) {{ h->shadow_top = start + td->size; return (void*)start; }}").X();
        writeln!(out, "    return dtlv_rti_shadow_alloc(rt, td->size, td->align);").X();
        writeln!(out, "}}").X();
        writeln!(out, "extern void dtlv_rti_btreemap_contains_key_local(void* rt, const void* map_ref, const dtlv_tydesc_t* map_tydesc, const void* key_ref, const dtlv_tydesc_t* key_tydesc, bool_t* result_out);").X();
        writeln!(out, "extern void dtlv_rti_btreemap_get_value_ref_local(void* rt, const void* map_ref, const dtlv_tydesc_t* map_tydesc, const void* key_ref, const dtlv_tydesc_t* key_tydesc, void** value_ptr_out);").X();
        // The part of a `for` loop's walk the code calls rather than
        // open-codes: starting one.
        for kind in ["list", "tensor", "tensor_row", "btreeset", "btreemap"] {
            writeln!(out, "extern void dtlv_rti_{kind}_cursor_begin_local(void* rt, const void* coll_ref, const dtlv_tydesc_t* coll_tydesc, void* cursor_out);").X();
        }
        writeln!(out, "extern void dtlv_rti_list_set_local(void* rt, void* list_mut, const dtlv_tydesc_t* list_tydesc, index_t index, void* elem_in, const dtlv_tydesc_t* elem_tydesc, bool_t* in_bounds_out);").X();
        writeln!(out, "extern void dtlv_rti_tensor_set_local(void* rt, void* tensor_mut, const dtlv_tydesc_t* tensor_tydesc, const index_t* indices, void* elem_in, const dtlv_tydesc_t* elem_tydesc, bool_t* in_bounds_out);").X();
        writeln!(out, "extern void dtlv_rti_btreemap_set_value_local(void* rt, void* map_mut, const dtlv_tydesc_t* map_tydesc, const void* key_ref, const dtlv_tydesc_t* key_tydesc, void* value_in, const dtlv_tydesc_t* value_tydesc, bool_t* found_out);").X();
        writeln!(out, "extern void* dtlv_rti_mem_alloc_raw_local(void* rt, uint32_t size, uint32_t align, index_t count);").X();
        writeln!(out, "extern void dtlv_rti_mem_free_raw_local(void* rt, uint32_t size, uint32_t align, index_t count, void* ptr);").X();
        writeln!(out, "extern uint8_t dtlv_rti_string_from_bytes(void* rt, const uint8_t* bytes, uint32_t len, void* result_out, const dtlv_tydesc_t* tydesc);").X();
        writeln!(out, "extern void dtlv_rti_list_create_local(void* rt, void* value_out, const dtlv_tydesc_t* tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_list_push_local(void* rt, void* list_mut, const dtlv_tydesc_t* list_tydesc, void* elem_in, const dtlv_tydesc_t* elem_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_list_build_from_slice_local(void* rt, void* list_out, const dtlv_tydesc_t* elem_tydesc, const void* elems_ptr, index_t num_elems);").X();
        writeln!(out, "extern void dtlv_rti_btreeset_create_local(void* rt, void* value_out, const dtlv_tydesc_t* tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_btreeset_insert_local(void* rt, void* set_mut, const dtlv_tydesc_t* set_tydesc, void* elem_in, const dtlv_tydesc_t* elem_tydesc, void* bool_out);").X();
        writeln!(out, "extern void dtlv_rti_btreemap_create_local(void* rt, void* value_out, const dtlv_tydesc_t* tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_btreemap_insert_local(void* rt, void* map_mut, const dtlv_tydesc_t* map_tydesc, void* key_in, const dtlv_tydesc_t* key_tydesc, void* val_in, const dtlv_tydesc_t* val_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_tensor_hyperplane_clone_local(void* rt, const void* tensor_ref, const dtlv_tydesc_t* tensor_tydesc, index_t axis0_index, void* sub_tensor_out);").X();
        writeln!(out, "extern uint8_t dtlv_rti_tensor_init_local(void* rt, void* elem_data_in, index_t elem_count, const dtlv_tydesc_t* elem_tydesc, const uint32_t* shape_ptr, uint32_t rank, void* tensor_out, const dtlv_tydesc_t* tensor_tydesc);").X();
        writeln!(out, "extern void dtlv_rti_table_create_local(void* rt, void* value_out, const dtlv_tydesc_t* tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_table_push_row_local(void* rt, void* table_mut, const dtlv_tydesc_t* table_tydesc, const void* row_ref, const dtlv_tydesc_t* row_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_table_build_from_rows_local(void* rt, void* table_out, const dtlv_tydesc_t* table_tydesc, const void* rows_ptr, const dtlv_tydesc_t* row_tydesc, index_t num_rows);").X();
        writeln!(out, "extern uint8_t dtlv_rti_int_add(void* rt, const void* a_in, const dtlv_tydesc_t* a_tydesc, const void* b_in, const dtlv_tydesc_t* b_tydesc, void* result_out, const dtlv_tydesc_t* result_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_int_sub(void* rt, const void* a_in, const dtlv_tydesc_t* a_tydesc, const void* b_in, const dtlv_tydesc_t* b_tydesc, void* result_out, const dtlv_tydesc_t* result_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_int_mul(void* rt, const void* a_in, const dtlv_tydesc_t* a_tydesc, const void* b_in, const dtlv_tydesc_t* b_tydesc, void* result_out, const dtlv_tydesc_t* result_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_int_div_checked(void* rt, const void* a_in, const dtlv_tydesc_t* a_tydesc, const void* b_in, const dtlv_tydesc_t* b_tydesc, void* result_out, const dtlv_tydesc_t* result_tydesc, bool_t* overflow_out);").X();
        writeln!(out, "extern uint8_t dtlv_rti_int_neg(void* rt, const void* a_in, const dtlv_tydesc_t* a_tydesc, void* result_out, const dtlv_tydesc_t* result_tydesc);").X();
        for name in ["dtlv_rti_int_add_assign", "dtlv_rti_int_sub_assign", "dtlv_rti_int_mul_assign"] {
            writeln!(out, "extern uint8_t {name}(void* rt, void* a_mut, const dtlv_tydesc_t* a_tydesc, const void* b_in, const dtlv_tydesc_t* b_tydesc);").X();
        }
        writeln!(out, "extern uint8_t dtlv_rti_int_div_assign_checked(void* rt, void* a_mut, const dtlv_tydesc_t* a_tydesc, const void* b_in, const dtlv_tydesc_t* b_tydesc, bool_t* overflow_out);").X();
        writeln!(out, "extern uint8_t dtlv_rti_int_from_fixed(void* rt, const void* src_in, const dtlv_tydesc_t* src_tydesc, void* result_out, const dtlv_tydesc_t* result_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_int_from_limbs(void* rt, const uint32_t* limbs_ptr, uint32_t limb_count, uint8_t negative, void* result_out, const dtlv_tydesc_t* result_tydesc);").X();
        writeln!(out, "extern int8_t dtlv_rti_cmp_local(void* rt, const void* a_ref, const dtlv_tydesc_t* a_tydesc, const void* b_ref, const dtlv_tydesc_t* b_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_eq_local(void* rt, const void* a_ref, const dtlv_tydesc_t* a_tydesc, const void* b_ref, const dtlv_tydesc_t* b_tydesc);").X();
        writeln!(out, "extern void dtlv_rti_move_value_local(void* rt, const void* src_ref, const dtlv_tydesc_t* tydesc, void* dst_out);").X();
        writeln!(out, "extern uint8_t dtlv_rti_clone_local(void* rt, const void* src_ref, const dtlv_tydesc_t* src_tydesc, void* dst_out, const dtlv_tydesc_t* dst_tydesc);").X();
        writeln!(out, "extern uint8_t dtlv_rti_error_from_local(void* rt, void* inner_in, const dtlv_tydesc_t* inner_tydesc, void* dest_out);").X();
        writeln!(out, "extern uint8_t dtlv_rti_data_from_local(void* rt, void* inner_in, const dtlv_tydesc_t* inner_tydesc, void* dest_out);").X();
        // An operator on a type parameter bounded to `float`.
        writeln!(out, "extern void dtlv_rti_dyn_binop(void* rt, uint8_t op, const void* lhs, const dtlv_tydesc_t* lhs_td, const void* rhs, const dtlv_tydesc_t* rhs_td, void* out, const dtlv_tydesc_t* out_td);").X();
        writeln!(out, "extern void dtlv_rti_dyn_binop_checked(void* rt, uint8_t op, const void* lhs, const dtlv_tydesc_t* lhs_td, const void* rhs, const dtlv_tydesc_t* rhs_td, void* out, const dtlv_tydesc_t* out_td, bool_t* overflow_out);").X();
        writeln!(out, "extern void dtlv_rti_dyn_neg_checked(void* rt, const void* value, const dtlv_tydesc_t* value_td, void* out, const dtlv_tydesc_t* out_td, bool_t* overflow_out);").X();
        writeln!(out, "extern void dtlv_rti_dyn_unop(void* rt, uint8_t op, const void* value, const dtlv_tydesc_t* value_td, void* out, const dtlv_tydesc_t* out_td);").X();
        writeln!(out).X();

        // Rider functions, which the linker resolves against the native
        // component the way it does the runtime above.
        if !self.native_decls.is_empty() {
            writeln!(out, "// Native rider functions").X();
            for decl in &self.native_decls {
                writeln!(out, "{}", decl).X();
            }
            writeln!(out).X();
        }

        // Tracking byte values.
        writeln!(out, "// Tracking byte values").X();
        writeln!(out, "#define TRACK_UNINIT 0x00").X();
        writeln!(out, "#define TRACK_LIVE   0x01").X();
        writeln!(out, "#define TRACK_MOVED  0x02").X();
        writeln!(out).X();

        // RtOrdering values returned by dtlv_rti_cmp_local. Note these are
        // positive tags, not the C convention of negative/zero/positive.
        writeln!(out, "// RtOrdering values").X();
        writeln!(out, "#define ORD_LESS    1").X();
        writeln!(out, "#define ORD_EQUAL   2").X();
        writeln!(out, "#define ORD_GREATER 3").X();
        writeln!(out, "#define ORD_ERROR   4").X();
        writeln!(out).X();

        // RtEq values returned by dtlv_rti_eq_local.
        writeln!(out, "// RtEq values").X();
        writeln!(out, "#define EQ_EQUALS 1").X();
        writeln!(out, "#define EQ_ERROR  3").X();
        writeln!(out).X();

        // Option/Result tag values.
        writeln!(out, "// Option/Result tag values").X();
        writeln!(out, "#define OPTION_NONE 1").X();
        writeln!(out, "#define OPTION_SOME 2").X();
        writeln!(out, "#define RESULT_OK   1").X();
        writeln!(out, "#define RESULT_ERR  2").X();
        writeln!(out).X();

        Ok(())
    }

    /// Put a file together: the header, then the descriptors for every type
    /// `body` named one for, then `body`.
    fn finish_file(&mut self, body: String) -> Result<String, CAotError> {
        let mut out = String::new();
        self.emit_header(&mut out)?;

        // A descriptor points at those of the types inside its own, which the
        // walk writes first. The roots are in the order the file named them,
        // so the order is the same every run.
        let mut file = FileTydescs {
            numbers: &mut self.tydesc_numbers,
            next_number: &mut self.next_tydesc_id,
            defs: String::new(),
            names: Vec::new(),
            recursive: false,
            tables: Vec::new(),
            results: false,
        };
        let mut memo = Vec::new();
        let roots = std::mem::take(&mut self.file_tydescs);
        self.file_tydesc_set.clear();
        for &root in &roots {
            tygraph::emit(&self.ty_graph, &mut memo, &mut file, root)?;
        }
        // A table is built from rows, each a tuple of its columns, and the
        // build names that tuple's descriptor though no value in the program
        // has the type. A result's error side is an `error`.
        loop {
            let next = match file.tables.pop() {
                Some(table) => {
                    let TyNode::Table(columns) = self.ty_graph.node(table) else { unreachable!("a table") };
                    TyNode::Tuple(columns.iter().map(|(_, c)| *c).collect())
                }
                None if file.results => {
                    file.results = false;
                    TyNode::Leaf(IrType::Error)
                }
                None => break,
            };
            let id = self.ty_graph.intern_node(next);
            tygraph::emit(&self.ty_graph, &mut memo, &mut file, id)?;
        }

        writeln!(out, "// Type descriptors").X();
        // A recursive type's descriptor and its parts' point at each other, so
        // no order puts each after all it names, and they are declared first.
        if file.recursive {
            for n in &file.names {
                writeln!(out, "static const dtlv_tydesc_t {};", tydesc::tydesc_name(*n)).X();
            }
        }
        out.push_str(&file.defs);
        writeln!(out).X();

        out.push_str(&body);
        Ok(out)
    }

    /// The tydesc variable name for a type, which the file being written will
    /// define.
    fn get_tydesc_name(&mut self, ty: &IrType) -> String {
        let id = match self.ty_ids.get(ty) {
            Some(&id) => id,
            None => {
                let id = self.ty_graph.intern(ty);
                self.ty_ids.insert(ty.C(), id);
                id
            }
        };
        if self.file_tydesc_set.insert(id) {
            self.file_tydescs.push(id);
        }
        tydesc::tydesc_name(tydesc::number(&mut self.tydesc_numbers, &mut self.next_tydesc_id, &self.ty_graph, id))
    }

    /// Build the C function signature for an IR code unit.
    fn build_signature(&self, unit: &IrCodeUnit) -> CFunctionSignature {
        let func_ctx = unit.function_context()
            .expect("build_signature requires function context");

        let mut params = String::from("void* rt");

        // Check if we need sret (structure return).
        let uses_sret = types::uses_sret(&func_ctx.return_type);
        if uses_sret {
            params.push_str(", void* __sret");
        }

        // User parameters are passed by pointer.
        for (i, _param_ty) in func_ctx.param_types.iter().enumerate() {
            write!(&mut params, ", void* p{}", i).X();
        }

        // Then a descriptor per type parameter, last.
        for i in 0..func_ctx.type_param_count {
            write!(&mut params, ", const dtlv_tydesc_t* tp{}", i).X();
        }

        let return_type = if func_ctx.return_type == IrType::Unit || uses_sret {
            "void".S()
        } else {
            types::ir_type_to_c(&func_ctx.return_type)
        };

        CFunctionSignature { return_type, params }
    }

    /// Emit a module function.
    fn emit_module_function(
        &mut self,
        out: &mut String,
        module_id: IrModuleId,
        unit: &IrCodeUnit,
        registry: &FunctionRegistry,
    ) -> Result<(), CAotError> {
        let func_name = format!("__mod_{}_{}", module_id.0, &unit.name);
        codegen::emit_function(out, &func_name, unit, Some(module_id), None, self, registry)?;
        Ok(())
    }

    /// Emit a local function.
    fn emit_local_function(
        &mut self,
        out: &mut String,
        unit: &IrCodeUnit,
        parent: &IrCodeUnit,
        registry: &FunctionRegistry,
    ) -> Result<(), CAotError> {
        let func_name = format!("__local_{}", &unit.name);
        // Pass parent so local function calls can be resolved.
        codegen::emit_function(out, &func_name, unit, None, Some(parent), self, registry)?;
        Ok(())
    }

    /// Emit the script body function.
    fn emit_script_body(
        &mut self,
        out: &mut String,
        unit: &IrCodeUnit,
        registry: &FunctionRegistry,
    ) -> Result<(), CAotError> {
        codegen::emit_script_body(out, unit, self, registry)?;
        Ok(())
    }

    /// Emit the main entry point.
    fn emit_main(&self, out: &mut String) -> Result<(), CAotError> {
        writeln!(out, "int main(void) {{").X();
        writeln!(out, "    void* rt = dtlv_rti_init();").X();
        writeln!(out, "    dtlv_rti_set_debug_mode(rt, 0); // Stderr").X();
        if !self.statics.is_empty() {
            writeln!(out, "    __dtlv_statics_init(rt);").X();
        }
        writeln!(out, "    __script_body(rt);").X();
        if !self.statics.is_empty() {
            writeln!(out, "    __dtlv_statics_fini(rt);").X();
        }
        writeln!(out, "    dtlv_rti_shutdown(rt);").X();
        writeln!(out, "    return 0;").X();
        writeln!(out, "}}").X();
        Ok(())
    }

    /// Resolve a code reference to a C function name.
    pub fn resolve_func_name(&self, code_ref: &CodeRef) -> String {
        match code_ref {
            CodeRef::Local(id) => format!("__local_{}", id.0),
            CodeRef::Module { module, id } => format!("__mod_{}_{}", module.0, id.0),
            CodeRef::External { unit, id } => format!("__ext_{}_{}", unit, id.0),
        }
    }

    /// Resolve a code reference to a C function name with the actual function name.
    pub fn resolve_func_name_with_registry(
        &self,
        code_ref: &CodeRef,
        current_unit: &IrCodeUnit,
        registry: &FunctionRegistry,
    ) -> String {
        match code_ref {
            CodeRef::Local(id) => {
                // Find the nested unit by ID.
                for nested in &current_unit.nested_units {
                    if nested.id == *id {
                        return format!("__local_{}", &nested.name);
                    }
                }
                format!("__local_{}", id.0)
            }
            CodeRef::Module { module, id } => {
                if let Some(ir_unit) = registry.get_module_function_as_unit(*module, *id) {
                    format!("__mod_{}_{}", module.0, &ir_unit.name)
                } else {
                    format!("__mod_{}_{}", module.0, id.0)
                }
            }
            CodeRef::External { unit, id } => format!("__ext_{}_{}", unit, id.0),
        }
    }
}

/// C function signature components.
struct CFunctionSignature {
    return_type: String,
    params: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compiler_creation() {
        let compiler = CAotCompiler::new();
        assert_eq!(compiler.next_tydesc_id, 0);
    }
}

/// The `extern` line declaring one rider function.
///
/// Every parameter is a pointer and a descriptor, the result is written
/// through a pair given the same way, and the status says whether it was.
fn native_declaration(ctx: &datalove_datafun_ir::NativeContext) -> String {
    let mut params = String::from("void* rt");
    for i in 0..ctx.param_types.len() {
        params.push_str(&format!(
            ", void* a{i}, const dtlv_tydesc_t* t{i}"));
    }
    params.push_str(", void* result_out, const dtlv_tydesc_t* result_tydesc");
    // Then a descriptor for each type parameter no argument determines. See
    // `NativeContext::undetermined_type_params` and `botdocs/native-abi.md`.
    for i in 0..ctx.undetermined_type_params.len() {
        params.push_str(&format!(", const dtlv_tydesc_t* s{i}"));
    }
    format!("extern uint8_t {}({});", ctx.symbol(), params)
}
