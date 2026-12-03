//! Datafun typechecker.
//!
//! Provides type checking for datafun scripts and expressions.

use bct::text::InternedText;
use datalove_datafun_ast::ast::*;
use datalove_datalit;

use salsa::Database as Db;
use bct::lookup::LookupMap;
use bct::module_graph::ModuleId;
use datalove_datafun_ast::spans::DatafunSpans;

pub use datalove_datafun_sema::{CallTargets, ExprTypes};

// Re-export shared types from common crate.
pub use datalove_datafun_common::{
    Type,
    TypeFunction,
    TypeError,
    DbClone,
    ParallelMode,
    parallel_mode_from_env,
    ParsedModuleGraph,
    ModuleNameResolution,
    AllModuleNameResolutions,
    CollectedNames,
};

// Re-export ResolvedCallTarget from sema.
pub use datalove_datafun_sema::ResolvedCallTarget;

// Implementation modules.
mod api;
mod check;
mod datafile;
mod infer;
mod context;
mod emit;
pub mod statement;
pub mod synthesize;
pub mod types;

// Re-export emit infrastructure.
pub use datafile::{DataFileQuery, DataFiles, data_file_type};
pub use emit::{SpanLookup, LocalSpanLookup, ModuleGraphSpanLookup, emit_pending_diagnostics, stored_pending_diagnostics};

/// Hint for how to recover from an @-recoverable error.
///
/// When a type error can be fixed by inserting the `@` (adapt) operator,
/// a recovery hint is attached to the diagnostic. This enables:
/// - Displaying helpful suggestions to the user
#[derive(Clone, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum RecoveryHint {
    /// Insert @ after the expression to clone and/or coerce.
    InsertAdapt {
        /// Human-readable description of what @ does here (e.g., "widen u8 to int").
        description: String,
    },
    /// No automatic recovery available.
    None,
}

impl Default for RecoveryHint {
    fn default() -> Self {
        RecoveryHint::None
    }
}

/// Where a coded diagnostic points.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum ErrorSite<'db> {
    /// An expression.
    Expr(ExprKey<'db>),
    /// A call's callee, `f` or `m.f`: the call's expression up to its `(`,
    /// for a fault in the name rather than the call.
    Callee(ExprKey<'db>),
    /// A `set` statement's target, by its span index.
    Set(u32),
    /// A function's signature, by its span index.
    Fun(u32),
    /// An `import` statement, by its span index.
    Import(u32),
    /// A `require` statement, by its span index.
    Require(u32),
}

/// Pending diagnostic for unified diagnostic emission.
///
/// All type errors are collected as pending diagnostics during typechecking,
/// then emitted at the end with span information. For module graph typechecking,
/// module_id is Some and spans are looked up from ParsedModuleGraph. For
/// non-module-graph paths, module_id is None and spans are looked up from
/// TypeContext.spans.
#[derive(Clone, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum PendingDiagnostic<'db> {
    /// F001: Undefined variable.
    UndefinedVariable {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
        /// Whether the scope declares it below the use.
        below: bool,
    },
    /// F002: Undefined function.
    UndefinedFunction {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
        /// Whether the scope imports it below the use.
        below: bool,
    },
    /// F059: A name imported twice.
    ///
    /// Filed against the second import, which is the one that would have
    /// taken the name over.
    DuplicateImport {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
        first: InternedText<'db>,
    },
    /// F061: A set or map was written over a type parameter with no order.
    CollectionKeyNotOrdered {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        param: InternedText<'db>,
        position: InternedText<'db>,
    },
    /// F063: A function with a return type can reach the end of its body.
    MissingReturn {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// F064: A bare name in type position that names no alias or type parameter.
    UnresolvedTypeAlias {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
        /// Whether the scope declares it below the use.
        below: bool,
    },
    /// T062 to T066: A recursive type that is not well formed, at the name
    /// it is wrong about.
    Rec {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        error: datalove_datalit::tycheck::RecError,
    },
    /// F062: A `native fun` was written somewhere that has no rider.
    NativeFunOutsideRider {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// A type that cannot be synthesized, with the code saying why.
    CannotSynthesize {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        code: InternedText<'db>,
        message: InternedText<'db>,
    },
    /// An expression of one type where another is expected, with the code
    /// saying which check found it.
    ///
    /// If recovery_hint is `InsertAdapt`, the error can be fixed by inserting `@`.
    TypeMismatch {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        code: InternedText<'db>,
        expected: InternedText<'db>,
        actual: InternedText<'db>,
        label: InternedText<'db>,
        /// Recovery hint suggesting an `@`.
        recovery_hint: RecoveryHint,
    },
    /// A literal out of range for the type it is checked against, T005 to
    /// T015 or T061 by the type.
    LiteralOutOfRange {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        code: InternedText<'db>,
        message: InternedText<'db>,
        note: InternedText<'db>,
    },
    /// A diagnostic worded where it was found, with its code.
    ///
    /// For errors that need nothing at emission time but a span: the place
    /// errors F067..F070 and F072..F074, and F002 and F076..F078.
    Coded {
        site: ErrorSite<'db>,
        module_id: Option<ModuleId<'db>>,
        code: InternedText<'db>,
        message: InternedText<'db>,
        label: InternedText<'db>,
        note: Option<InternedText<'db>>,
    },
    /// F071: A destructuring pattern that does not fit the value it takes apart.
    PatternMismatch {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        message: InternedText<'db>,
        label: InternedText<'db>,
    },
    /// F066: A type alias defined twice.
    DuplicateTypeAlias {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// F086: A function defined twice.
    DuplicateFunction {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// F106: An import of a name a function here is defined by.
    ImportShadowsFunction {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// F026: Invalid operand type.
    InvalidOperandType {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        op: InternedText<'db>,
        ty: InternedText<'db>,
        /// Why, when the type alone does not say.
        note: Option<InternedText<'db>>,
    },
    /// F045: Function arity mismatch.
    ArityMismatch {
        /// Salsa ID of the call expression (for primary span lookup).
        call_expr_key: ExprKey<'db>,
        /// Module where the call occurs (None for non-module-graph paths).
        call_module_id: Option<ModuleId<'db>>,
        /// Name of the function being called.
        func_name: InternedText<'db>,
        /// local_index of the function definition (for secondary span lookup).
        func_local_index: u32,
        /// Module where the function is defined (None for script-local functions).
        func_module_id: Option<ModuleId<'db>>,
        /// Expected number of arguments.
        expected: usize,
        /// Actual number of arguments supplied.
        actual: usize,
    },
    /// F046: Result destructuring requires error binding.
    ResultRequiresBinding {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
    },
    /// F048: Try operator type mismatch.
    TryTypeMismatch {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        operator: InternedText<'db>,
        /// What the operator unwraps, as a phrase: "an option `?T`".
        expected: InternedText<'db>,
        actual: InternedText<'db>,
    },
    /// F049: Try operator return type mismatch.
    TryReturnTypeMismatch {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        operator: InternedText<'db>,
        /// What the function has to return, as a phrase: "an option `?T`".
        expected: InternedText<'db>,
        /// What it returns, or `None` outside any function.
        actual: Option<InternedText<'db>>,
    },
    /// F050: Break outside loop.
    BreakOutsideLoop {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
    },
    /// F051: Continue outside loop.
    ContinueOutsideLoop {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
    },
    /// F052: Void function returns value.
    VoidFunctionReturnsValue {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
    },
    /// F053: Non-void function requires return value.
    FunctionRequiresReturnValue {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
    },
    /// F054: Undefined variable in set statement.
    UndefinedVariableSet {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// F055: Cannot assign to immutable variable.
    VariableNotMutable {
        local_index: u32,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// F058: A const expression referenced a binding that is not itself const.
    NonConstInConstExpr {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        name: InternedText<'db>,
    },
    /// F057: Call-site mode marker disagrees with the declared parameter mode.
    ArgumentModeMismatch {
        expr_key: ExprKey<'db>,
        module_id: Option<ModuleId<'db>>,
        /// Declared mode of the parameter.
        expected: InternedText<'db>,
        /// Marker written at the call site, or `in` when none was written.
        found: InternedText<'db>,
    },
}

/// Check if a datalit type is a copy type (can be safely copied without cloning).
///
/// Copy types are:
/// - All fixed-size numeric types (bool, u8, i8, u16, i16, u32, i32, u64, i64, f32, f64)
/// - Tuples/structs where all fields are copy types
///
/// Move types (require ownership transfer):
/// - Int (bigint with heap-allocated limbs)
/// - String, List, Map, Set, Tensor (heap-allocated collections)
/// - Option containing a move type
/// - Result, whose error is an `error`
/// - Data, Error
pub fn is_copy_type<'db>(db: &'db dyn salsa::Database, ty: &datalove_datalit::tycheck::Type<'db>) -> bool {
    use datalove_datalit::tycheck::Type as DatalitType;
    match ty {
        // A type parameter is unconstrained, so it has to be treated as move:
        // it stands for a type the caller picks, which may well be linear.
        DatalitType::Var(_) => false,

        // Fixed-size scalars are copy.
        DatalitType::Bool
        | DatalitType::U8 | DatalitType::I8
        | DatalitType::U16 | DatalitType::I16
        | DatalitType::U32 | DatalitType::I32
        | DatalitType::U64 | DatalitType::I64
        | DatalitType::Index | DatalitType::Offset
        | DatalitType::F32 | DatalitType::F64
        | DatalitType::Temporal(_) => true,

        // Bigint is move (heap-allocated).
        DatalitType::Int => false,

        // Collections are move (heap-allocated).
        DatalitType::String
        | DatalitType::List(_)
        | DatalitType::Map(_)
        | DatalitType::Set(_)
        | DatalitType::Tensor(_) => false,

        // Data and Error are move.
        DatalitType::Data | DatalitType::Error => false,

        // Aggregates are copy if all fields are copy.
        DatalitType::AnonTuple(tuple) => {
            tuple.fields.iter().all(|f| is_copy_type(db, f))
        }
        DatalitType::AnonStruct(struct_ty) => {
            struct_ty.fields.iter().all(|f| is_copy_type(db, &f.ty))
        }

        // Option is copy if its inner type is. Result never is: its error
        // case holds an `error`, which owns a message.
        DatalitType::Option(opt) => is_copy_type(db, &opt.inner_type),
        DatalitType::Result(_) => false,

        // Tables are not copy (they contain heap-allocated data).
        DatalitType::Table(_) => false,

        // A recursive type recurs inside a collection, so it holds one.
        DatalitType::Rec(_) | DatalitType::RecVar(_) => false,

        // Atom is always copy (no payload).
        DatalitType::Atom(_) => true,

        // Term is copy if payload is copy.
        DatalitType::Term(t) => is_copy_type(db, &t.payload),

        // Enum is copy if all variant payloads are copy.
        DatalitType::Enum(e) => {
            e.variants.iter().all(|v| {
                match &v.payload {
                    Some(p) => is_copy_type(db, p),
                    None => true,
                }
            })
        }
    }
}

/// Type error entry with location info.
#[salsa::tracked]
pub struct TypeErrorEntry<'db> {
    #[returns(clone)]
    pub error: TypeError,
}

/// Result of typechecking a single expression.
#[salsa::tracked]
pub struct ExprTypecheckResult<'db> {
    /// Type errors encountered.
    #[returns(clone)]
    pub errors: Vec<TypeErrorEntry<'db>>,
    /// Expression types, keyed by `ExprKey`.
    #[returns(ref)]
    pub expr_types: ExprTypes<'db>,
}

/// Kind of script unit for batch typechecking (with parsed content).
#[derive(Clone, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum ScriptUnitKind<'db> {
    /// A fragment containing statements.
    ///
    /// Its names are resolved where it is typechecked, since a type alias it
    /// names may be declared by an earlier unit.
    Fragment(ParsedStatements<'db>),
    /// A single expression, with the qualified calls it makes.
    Expr(datalove_datafun_ast::ast::ParsedExpr<'db>),
}

/// Spec for a single script unit (with pre-parsed content).
#[derive(Clone, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct ScriptUnitSpec<'db> {
    pub source: bct::input::Source,
    pub spans: DatafunSpans<'db>,
    pub kind: ScriptUnitKind<'db>,
}

impl<'db> ScriptUnitSpec<'db> {
    /// Create new ScriptUnitSpec.
    pub fn new(source: bct::input::Source, spans: DatafunSpans<'db>, kind: ScriptUnitKind<'db>) -> Self {
        Self { source, spans, kind }
    }
}


/// What a script is checked against, as a handle to key a query on.
///
/// Interned rather than passed by value, and this is not a micro-optimization:
/// a script unit asks [`api::binding_before`] once per name it uses, so this is
/// hashed once per name.
///
/// **The modules are handles, not their contents.** A `Module` is interned over
/// a `ModuleId` and a `Source`, and editing a module is `set_text`, which
/// changes a source's text and not its handle -- so this env survives a module
/// edit. That matters because every per-unit query is keyed on `(unit, env)`:
/// when the env held each module's parse, spans and name resolution, editing one
/// module's body gave every unit a different question to answer, whether or not
/// it imported from that module. A unit reaches a module's declarations through
/// [`api::script_module_names`], for the one module its import names.
///
/// The env still moves when the module *set* changes, which is right: that is a
/// different world, and an import may resolve differently in it.
#[salsa::interned]
pub struct ScriptEnv<'db> {
    /// The modules the script may require and import from.
    #[returns(ref)]
    pub modules: Vec<bct::module_graph::Module<'db>>,
    /// The data files the script may require, by path.
    #[returns(ref)]
    pub data: std::collections::BTreeMap<String, bct::input::Source>,
}

/// Result of typechecking one script unit.
#[salsa::tracked]
pub struct UnitTypecheckResultTracked<'db> {
    /// Type errors encountered.
    #[returns(clone)]
    pub errors: Vec<TypeErrorEntry<'db>>,
    /// Expression types, keyed by `ExprKey`.
    #[returns(ref)]
    pub expr_types: ExprTypes<'db>,
    /// Resolved call targets, keyed by `ExprKey::of_call`.
    #[returns(ref)]
    pub call_targets: CallTargets<'db>,
    /// Function signatures defined in this script unit.
    ///
    /// Contains resolved function types needed for lowering when type aliases
    /// are used in function parameters.
    #[returns(ref)]
    pub function_types: Vec<(InternedText<'db>, TypeFunction<'db>)>,
    /// The data files this unit's `require data` consts name, by path.
    #[returns(ref)]
    pub data_files: crate::DataFiles,
    /// For each function a top-level const reaches that names one of those
    /// consts, the place among them of the last it names. Lowering the
    /// function waits on that const's value; see `check_const_deps`.
    #[returns(ref)]
    pub const_needs: Vec<(InternedText<'db>, u32)>,
}

/// Result of typechecking multiple script units together.
#[salsa::tracked]
pub struct ScriptUnitsTypecheckResultTracked<'db> {
    /// Per-unit results.
    #[returns(clone)]
    pub results: Vec<UnitTypecheckResultTracked<'db>>,
    /// Each unit's whole output, which is what carries the dependency graph.
    ///
    /// `results` is the part the compiler's phases consume. This keeps what a
    /// unit provided and what it asked for as well, so the graph script
    /// reactivity is built on can be read off a compiled batch rather than
    /// recomputed. Handles, so it costs a word per unit.
    #[returns(clone)]
    pub unit_outputs: Vec<ScriptUnitTypecheckOutput<'db>>,
}

// ============================================================================
// Module Graph Typecheck Result Types
// ============================================================================

/// A resolved import for a module.
///
/// Contains all information needed to add an imported function to the type context.
#[salsa::tracked]
pub struct ResolvedImport<'db> {
    /// Local name for the imported function.
    #[returns(copy)]
    pub local_name: InternedText<'db>,
    /// Type of the imported function.
    #[returns(copy)]
    pub func_type: TypeFunction<'db>,
    /// What the importer knows of the imported function.
    #[returns(ref)]
    pub func_ast: Option<FunHead<'db>>,
    /// Module the function was imported from.
    #[returns(copy)]
    pub source_module: ModuleId<'db>,
    /// Original name in the source module.
    #[returns(copy)]
    pub source_name: InternedText<'db>,
}

/// Result of resolving imports for a single module (memoized per module).
#[salsa::tracked]
pub struct ModuleImportResolution<'db> {
    /// Module this is for.
    #[returns(copy)]
    pub module_id: ModuleId<'db>,

    /// Resolved imports: (local_name, func_type, func_ast, source_module_id,
    /// local_index), the last being where the import's span is filed.
    #[returns(ref)]
    pub imports: Vec<(InternedText<'db>, TypeFunction<'db>, Option<FunHead<'db>>, ModuleId<'db>, u32)>,

    /// Imports that name nothing.
    #[returns(ref)]
    pub errors: Vec<UnresolvedImport>,

    /// Requires refused where they are written.
    #[returns(ref)]
    pub require_errors: Vec<RequireError>,

    /// What the module's qualified calls name.
    #[returns(ref)]
    pub qualified: QualifiedScope<'db>,
}

/// What the qualified calls in one unit of source resolve to.
///
/// Only the `alias.function` pairs the source writes are looked up, so a unit
/// depends on the functions it names and no others, as with imports. A pair
/// absent here is reported at each call that writes it.
#[derive(Clone, Default, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct QualifiedScope<'db> {
    /// Each pair written that names a function.
    pub functions: Vec<QualifiedFunction<'db>>,
    /// Each alias written that names a module or rider.
    pub aliases: Vec<InternedText<'db>>,
}

/// A function a qualified call names, through the alias it was written with.
#[derive(Clone, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct QualifiedFunction<'db> {
    pub alias: InternedText<'db>,
    pub name: InternedText<'db>,
    pub func: TypeFunction<'db>,
    pub ast: FunHead<'db>,
    pub module_id: ModuleId<'db>,
}

/// An import that names nothing, found before there is a context to report it
/// in.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct UnresolvedImport {
    /// Where the import's span is filed.
    pub local_index: u32,
    /// The module or rider the import names, as the import has it.
    pub module: String,
    /// The function asked for, or `None` when nothing by `module` is there to
    /// ask.
    pub item: Option<String>,
}

/// A `require` refused where it is written, found before there is a context
/// to report it in.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct RequireError {
    /// Where the require's span is filed.
    pub local_index: u32,
    /// The alias the require would have given, which calls through it should
    /// not report again.
    pub alias: String,
    pub kind: RequireErrorKind,
}

/// Why a `require` is refused.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum RequireErrorKind {
    /// F079: No module has the path.
    ModuleNotFound { path: String },
    /// F079: The package has no rider of the name.
    RiderNotFound { name: String },
    /// F080: The same module or rider required twice in one module or unit.
    Duplicate { what: String },
    /// F081: The alias is taken by another module required before.
    AliasTaken { alias: String, first: String, path: String },
    /// F082: A script required a rider.
    RiderInScript { name: String },
    /// F083: The require closes a cycle, written out from the requiring module
    /// back to itself.
    Cycle { cycle: Vec<String> },
}

/// Result of typechecking a single module.
#[salsa::tracked]
pub struct SingleModuleTypecheckResult<'db> {
    /// Module that was typechecked.
    #[returns(copy)]
    pub module_id: ModuleId<'db>,

    /// Type errors encountered.
    #[returns(ref)]
    pub errors: Vec<TypeError>,

    /// Pending diagnostics for post-hoc span enrichment.
    ///
    /// These are collected when spans are not available during typechecking
    /// (module graph path) and can be emitted later with full span information.
    #[returns(ref)]
    pub pending_diagnostics: Vec<PendingDiagnostic<'db>>,

    /// Exported function signatures.
    #[returns(ref)]
    pub exports: Vec<(InternedText<'db>, TypeFunction<'db>)>,

    /// Exported type aliases.
    #[returns(ref)]
    pub exported_type_aliases: Vec<(InternedText<'db>, Type<'db>)>,

    /// Imported functions: (local_name, source_module_id, source_name).
    #[returns(ref)]
    pub imports: Vec<(InternedText<'db>, ModuleId<'db>, InternedText<'db>)>,

    /// Expression types for this module.
    #[returns(ref)]
    pub expr_types: ExprTypes<'db>,

    /// Resolved call targets for this module.
    #[returns(ref)]
    pub call_targets: CallTargets<'db>,

    /// The data files this module's `require data` consts name, by path.
    #[returns(ref)]
    pub data_files: crate::DataFiles,

    /// For each function a top-level const reaches that names one of those
    /// consts, the place among them of the last it names. Lowering the
    /// function waits on that const's value; see `check_const_deps`.
    #[returns(ref)]
    pub const_needs: Vec<(InternedText<'db>, u32)>,
}

/// Exported function signatures from a module.
#[salsa::tracked]
pub struct ModuleExports<'db> {
    /// Module this is for.
    #[returns(copy)]
    pub module_id: ModuleId<'db>,

    /// Function signatures as a vector of (name, type) pairs.
    #[returns(ref)]
    pub functions: Vec<(InternedText<'db>, TypeFunction<'db>)>,

    /// Type aliases as a vector of (name, type) pairs.
    #[returns(ref)]
    pub type_aliases: Vec<(InternedText<'db>, Type<'db>)>,
}

/// Imported functions for a module.
#[salsa::tracked]
pub struct ModuleImports<'db> {
    /// Module this is for.
    #[returns(copy)]
    pub module_id: ModuleId<'db>,

    /// Imported functions: (local_name, source_module_id, source_name).
    #[returns(ref)]
    pub functions: Vec<(InternedText<'db>, ModuleId<'db>, InternedText<'db>)>,
}

/// Result of typechecking a module graph.
#[salsa::tracked]
pub struct ModuleGraphTypecheckResult<'db> {
    /// The module graph that was typechecked.
    #[returns(copy)]
    pub graph: bct::module_graph::ModuleGraph<'db>,

    /// Type errors encountered, per module.
    #[returns(ref)]
    pub module_errors: LookupMap<ModuleId<'db>, Vec<TypeError>>,

    /// Module exports, per module.
    #[returns(ref)]
    pub module_exports: LookupMap<ModuleId<'db>, ModuleExports<'db>>,

    /// Module imports, per module.
    #[returns(ref)]
    pub module_imports: LookupMap<ModuleId<'db>, ModuleImports<'db>>,

    /// Per-module typecheck results (tracked structs with stable salsa IDs).
    ///
    /// Used by downstream phases (e.g., IR lowering) to get per-module type
    /// information while preserving memoization.
    #[returns(ref)]
    pub module_results: LookupMap<ModuleId<'db>, SingleModuleTypecheckResult<'db>>,
}

impl<'db> ModuleGraphTypecheckResult<'db> {
    /// Check if typechecking succeeded (no errors).
    pub fn is_ok(&self, db: &'db dyn Db) -> bool {
        self.module_errors(db).values_unordered().all(|errors| errors.is_empty())
    }

    /// Get all errors across all modules, in the graph's order.
    pub fn all_errors(&self, db: &'db dyn Db) -> Vec<&'db TypeError> {
        let module_errors = self.module_errors(db);
        self.graph(db).iter_modules(db)
            .filter_map(|module| module_errors.get(&module.id(db)))
            .flatten()
            .collect()
    }
}

// ============================================================================
// Public API Re-exports
// ============================================================================

// Re-export public API functions.
pub use api::{
    type_check_script_units,
    type_check_single_script,
    typecheck_module_graph,
    typecheck_graph_module,
    resolve_module_imports,
    // Per-unit memoization.
    ScriptBinding,
    ScriptUnitTypecheckOutput,
    UnitProvides,
    binding_before,
    single_fragment_script,
    typecheck_script_unit,
    unit_ast,
    unit_parses,
    unit_provides,
    report_interface_resolution_errors,
};

// The script itself, which the per-unit queries are keyed on.
pub use datalove_datafun_ast::script::ScriptUnit;

// Re-export context types.
pub use context::{InheritedBindings, TypeContext};

// Re-export type utilities.
pub use types::{
    convert_type_hint,
    convert_type_hint_with_aliases,
    type_to_string,
    unit_type,
};
