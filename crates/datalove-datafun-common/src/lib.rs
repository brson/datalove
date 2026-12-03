//! Shared type definitions for datafun.
//!
//! Contains types used by both name resolution and typechecking phases:
//! Type, TypeFunction, TypeError, ParsedModuleGraph, and related utilities.

use rmx::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

use bct::lookup::LookupMap;
use bct::text::InternedText;
use bct::module_graph::ModuleId;
use datalove_datalit as datalit;

pub mod generics;
use datalit::ast::TypeHint;

use salsa::Database as Db;

use datalove_datafun_ast::ast::{FunHead, ParamMode, TypeBound};

// ============================================================================
// Parallel Execution Infrastructure
// ============================================================================

/// Extension trait for database cloning in parallel execution.
///
/// This trait provides a `dyn_clone` method that enables cloning the database
/// through a trait object. When a database is cloned, salsa creates a new
/// ZalsaLocal (thread-local state) while sharing the Arc<Zalsa> (global state).
/// This allows safe parallel query execution across threads.
///
/// Implement this trait for your concrete Database types to enable parallel
/// query execution with rayon.
pub trait DbClone: salsa::Database {
    /// Clone the database for use on another thread.
    ///
    /// Returns a boxed clone that can be sent to another thread. Each clone
    /// has its own ZalsaLocal but shares the underlying Zalsa state.
    fn dyn_clone(&self) -> Box<dyn DbClone + Send>;

    /// Get a reference to self as a salsa::Database trait object.
    ///
    /// This allows passing the cloned database to salsa tracked functions
    /// that expect `&dyn salsa::Database`.
    fn as_salsa_db(&self) -> &dyn salsa::Database;
}

/// Controls whether compilation runs sequentially or in parallel.
///
/// Parallel is the default; see `parallel_mode_from_env`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParallelMode {
    /// Sequential compilation: each step computes its own queries.
    Sequential,
    /// Parallel compilation with rayon (warms cache, then delegates to sequential).
    Parallel,
}

/// Compute `query` for each of `items` on rayon's pool, under
/// `ParallelMode::Parallel`, for the memos it leaves behind.
///
/// This is all the compiler's parallelism is: a query that a sequential step
/// would go on to ask once per module, or per chunk, asked ahead of it on
/// database clones, so that the step finds every answer in its memo. Nothing
/// computed here is used except through salsa, and so the parallel compile is
/// the sequential one, run sooner. What the items are is the step's to say,
/// from the same function the step uses to make its own calls, so that the two
/// cannot key the query differently; a warm-up keyed otherwise is not wrong,
/// only work done twice.
///
/// Called outside any query: work run in parallel inside one would not be
/// tracked as the query's dependency, and on a target without threads rayon
/// runs it inline, nested in the query. Under `ParallelMode::Sequential`, or
/// with nothing to do, it does nothing; where rayon's pool has only the calling
/// thread, as on wasm, it runs the queries there, ahead of the step as ever.
/// `items` is a closure so that a sequential compile does not even list them.
pub fn warm<'db, T: Send, I: IntoIterator<Item = T>>(
    db: &'db dyn DbClone,
    mode: ParallelMode,
    items: impl FnOnce() -> I,
    query: impl Fn(&dyn salsa::Database, T) + Sync,
) {
    use rmx::rayon::prelude::*;

    if mode != ParallelMode::Parallel {
        return;
    }
    // Cloned here because `&dyn DbClone` is not `Sync`.
    let work: Vec<_> = items().into_iter().map(|item| (db.dyn_clone(), item)).collect();
    if work.is_empty() {
        return;
    }
    work.into_par_iter().for_each(|(db_clone, item)| query(db_clone.as_salsa_db(), item));
}

/// The parallelism mode a compile uses unless its caller chose one.
///
/// Parallel, unless `DATALOVE_PARALLEL` is `0`, or rayon's pool has only the
/// calling thread, as on wasm: there the warm-ups would run inline ahead of
/// their steps, which is the sequential compile plus a database clone per item.
/// `DATALOVE_PARALLEL=1` asks for parallel even then. Any other value is a
/// mistake and panics.
pub fn parallel_mode_from_env() -> ParallelMode {
    match std::env::var("DATALOVE_PARALLEL").as_deref() {
        Ok("0") => ParallelMode::Sequential,
        Ok("1") => ParallelMode::Parallel,
        Ok(other) => panic!("DATALOVE_PARALLEL is {other:?}; it takes 0 or 1"),
        Err(std::env::VarError::NotUnicode(value)) => panic!("DATALOVE_PARALLEL is {value:?}; it takes 0 or 1"),
        Err(std::env::VarError::NotPresent) if rmx::rayon::current_num_threads() == 1 => ParallelMode::Sequential,
        Err(std::env::VarError::NotPresent) => ParallelMode::Parallel,
    }
}

// ============================================================================
// Rider Interface
// ============================================================================

/// A parsed rider interface from a `.dli` file.
///
/// Contains native function signatures and type aliases exported by a rider.
/// Plain data, not salsa::tracked. Flows through the compiler as part of
/// `ParsedModuleGraph`.
#[derive(Clone, PartialEq, Eq, Hash)]
#[derive(salsa::SalsaValue)]
pub struct RiderInterface<'db> {
    pub name: InternedText<'db>,
    /// Synthetic ModuleId for this rider (e.g. `@rider/testlib`).
    pub module_id: ModuleId<'db>,
    pub functions: Vec<(InternedText<'db>, TypeFunction<'db>)>,
    /// What a caller knows of each native, by the same name.
    ///
    /// A rider declares signatures and no bodies, and the ownership checker
    /// reads a callee's parameter modes from its `FunHead`, so one is made per
    /// native. It is a plain value, so it is equal however often it is made.
    pub function_stubs: Vec<(InternedText<'db>, FunHead<'db>)>,
    pub type_aliases: Vec<(InternedText<'db>, Type<'db>)>,
    /// The generic natives, by name. A native with no type parameters is left
    /// out, which is nearly all of them.
    pub generic_functions: Vec<(InternedText<'db>, NativeGenerics<'db>)>,
    /// The natives declared `intrinsic native fun`, by name.
    pub intrinsic_functions: Vec<InternedText<'db>>,
}

/// What a call site needs to know about a generic native.
///
/// A native has no body to read, so all of this comes from its declaration.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct NativeGenerics<'db> {
    /// The type parameters as declared, in the order a call site's type
    /// arguments are written.
    pub type_params: Vec<InternedText<'db>>,

    /// The bound on each, if it has one.
    pub type_bounds: Vec<Option<TypeBound>>,

    /// Which of the type parameters no argument determines.
    ///
    /// A native reads a type off a descriptor that came with a value, and a
    /// descriptor is structural, so any parameter mentioned anywhere in the
    /// arguments is already known -- `[T]` names its element type, `?T` names
    /// its payload. One that appears only in the return type is not known, and
    /// the call site has to hand a descriptor over for it.
    ///
    /// Held as indices into `type_params`.
    pub undetermined: Vec<u32>,
}

// ============================================================================
// Parsed Module Graph
// ============================================================================

/// A module graph paired with pre-parsed statements and spans for each module.
#[salsa::tracked]
pub struct ParsedModuleGraph<'db> {
    /// The underlying module graph (identity key).
    #[returns(copy)]
    pub graph: bct::module_graph::ModuleGraph<'db>,

    /// Resolved module requires from package resolution.
    ///
    /// Maps each module to its resolved require aliases: (alias, target_module_id).
    /// This is populated by the package resolver and used by the typechecker for
    /// import resolution instead of re-parsing require statements.
    #[tracked]
    #[returns(ref)]
    pub resolved_requires: LookupMap<ModuleId<'db>, Vec<(InternedText<'db>, ModuleId<'db>)>>,

    /// Resolved rider interfaces per module.
    ///
    /// Maps each module to its resolved rider aliases: (alias, rider_interface).
    /// Populated by the compiler driver from `require rider` statements.
    #[tracked]
    #[returns(ref)]
    pub resolved_riders: LookupMap<ModuleId<'db>, Vec<(InternedText<'db>, RiderInterface<'db>)>>,

    /// The number each module's IR is known by; see [`ModuleIdTable`].
    #[tracked]
    pub module_ids: ModuleIdTable<'db>,
}

/// The number each module's IR is known by, by its path.
///
/// **A number, once given, is never given to another module or taken back.**
/// A lowered script unit calls into a module by its number, and nothing
/// re-lowers that unit when the module set around it changes, so a numbering
/// that moved with the graph sent the call to whichever module had the number
/// now -- a different module's function, or memory that was none. A module compiler
/// keeps one table for its life and only adds to it; a one-off compile gets a
/// table of its own from [`ModuleIdTable::numbering`].
///
/// The numbers are `IrModuleId`s, which this crate does not know about.
#[salsa::interned]
pub struct ModuleIdTable<'db> {
    #[returns(ref)]
    pub ids: BTreeMap<String, u32>,
}

impl<'db> ModuleIdTable<'db> {
    /// The table a compile of these riders and this graph starts from.
    pub fn numbering(
        db: &'db dyn Db,
        rider_names: impl IntoIterator<Item = impl AsRef<str>>,
        graph: bct::module_graph::ModuleGraph<'db>,
    ) -> ModuleIdTable<'db> {
        let mut ids = BTreeMap::new();
        number_modules(db, &mut ids, rider_names, graph);
        ModuleIdTable::new(db, ids)
    }
}

/// The path a rider's module is known by.
pub fn rider_module_path(name: &str) -> String {
    format!("@rider/{name}")
}

/// Give a number to each of these modules that does not have one yet.
///
/// **The riders come first, ordered by path.** The set of riders is the
/// workspace's and does not move with the graph, so numbered first, their
/// numbers are the same whatever modules a compile reaches. The graph's
/// modules follow in dependency order.
pub fn number_modules<'db>(
    db: &'db dyn Db,
    ids: &mut BTreeMap<String, u32>,
    rider_names: impl IntoIterator<Item = impl AsRef<str>>,
    graph: bct::module_graph::ModuleGraph<'db>,
) {
    let riders: BTreeSet<String> =
        rider_names.into_iter().map(|name| rider_module_path(name.as_ref())).collect();
    let modules = graph.iter_modules(db).map(|module| module.id(db).path(db).C());
    for path in riders.into_iter().chain(modules) {
        let next = u32::try_from(ids.len()).expect("fewer than 2^32 modules");
        ids.entry(path).or_insert(next);
    }
}

impl<'db> ParsedModuleGraph<'db> {
    /// The module in the graph with this id.
    ///
    /// Spans used to be materialized for every module whether or not anything
    /// looked at them; they are a query keyed on the module now, so a caller
    /// that wants them needs the module rather than its id.
    pub fn get_module(&self, db: &'db dyn Db, module_id: ModuleId<'db>) -> Option<bct::module_graph::Module<'db>> {
        self.graph(db).iter_modules(db).find(|m| m.id(db) == module_id)
    }

    /// Get the resolved require aliases for a module.
    ///
    /// Returns a slice of (alias, target_module_id) pairs representing what
    /// `require module` statements in this module resolved to.
    pub fn get_requires(&self, db: &'db dyn Db, module_id: ModuleId<'db>) -> &[(InternedText<'db>, ModuleId<'db>)] {
        self.resolved_requires(db)
            .get(&module_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Get the resolved rider interfaces for a module.
    ///
    /// Returns a slice of (alias, rider_interface) pairs representing what
    /// `require rider` statements in this module resolved to.
    pub fn get_riders(&self, db: &'db dyn Db, module_id: ModuleId<'db>) -> &[(InternedText<'db>, RiderInterface<'db>)] {
        self.resolved_riders(db)
            .get(&module_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

// ============================================================================
// Name Resolution Result Types
// ============================================================================

/// Result of name resolution for a single module.
///
/// Contains type aliases, function signatures, and function ASTs collected
/// from a module's parsed statements. This is computed before typechecking
/// and is memoized per-module via Salsa.
#[salsa::tracked]
pub struct ModuleNameResolution<'db> {
    /// Module this is for.
    #[returns(copy)]
    pub module_id: ModuleId<'db>,

    /// Type aliases defined in this module: (name, resolved_type).
    #[returns(ref)]
    pub type_aliases: Vec<(InternedText<'db>, Type<'db>)>,

    /// Function signatures: (name, function_type).
    #[returns(ref)]
    pub functions: Vec<(InternedText<'db>, TypeFunction<'db>)>,

    /// Function ASTs for inlining: (name, ast).
    #[returns(ref)]
    pub function_asts: Vec<(InternedText<'db>, FunHead<'db>)>,

    /// Errors encountered during name resolution.
    #[returns(ref)]
    pub errors: Vec<TypeError>,
}

/// Aggregated name resolutions for all modules in a graph.
#[salsa::tracked]
pub struct AllModuleNameResolutions<'db> {
    /// Per-module name resolutions.
    #[returns(ref)]
    pub resolutions: LookupMap<ModuleId<'db>, ModuleNameResolution<'db>>,
}

/// Collected names from statements (type aliases and optionally functions).
///
/// This is the core name resolution result used by both modules and scripts.
#[derive(Clone, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub struct CollectedNames<'db> {
    /// Type aliases: (name, resolved_type).
    pub type_aliases: Vec<(InternedText<'db>, Type<'db>)>,
    /// Function signatures: (name, function_type). Empty if `collect_functions` was false.
    pub functions: Vec<(InternedText<'db>, TypeFunction<'db>)>,
    /// Function ASTs for inlining: (name, ast). Empty if `collect_functions` was false.
    pub function_asts: Vec<(InternedText<'db>, FunHead<'db>)>,
    /// Errors encountered during name resolution.
    pub errors: Vec<TypeError>,
}

/// Type representation for datafun (extends datalit types with function types).
#[derive(Clone, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum Type<'db> {
    /// Datalit type (primitives, collections, etc.).
    Datalit(datalove_datalit::tycheck::Type<'db>),
    /// Function type: (param_types) -> return_type.
    Function(TypeFunction<'db>),
}

/// Function type with parameter types and return type.
///
/// No `#[tracked]` field, so the whole signature is the identity. Two of these
/// were tracked, which is two dependency edges per signature for salsa to walk
/// when it validates a memo, and every consumer reads all four fields together
/// -- `synthesize`'s call check reads them in four consecutive lines. Two edges
/// doing no edge's work.
///
/// It also gives the struct an identity worth having. The identity was
/// `hash(param_modes, param_comptime)` before, so every function taking two
/// `in` parameters hashed alike and they were told apart by the order the
/// typechecker happened to create them in.
#[salsa::tracked]
pub struct TypeFunction<'db> {
    #[returns(ref)]
    pub param_types: Vec<Type<'db>>,
    #[returns(clone)]
    pub param_modes: Vec<ParamMode>,
    #[returns(ref)]
    pub param_comptime: Vec<bool>,
    #[returns(clone)]
    pub return_type: Type<'db>,
}

// ============================================================================
// Const Parameter Specialization Registry
// ============================================================================

/// Type error representation.
///
/// A field type that is `'static` needs no `SalsaValue`; these live in maps
/// keyed by `ModuleId`, which borrows the database, so they do.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[derive(salsa::SalsaValue)]
pub enum TypeError {
    TypeMismatch { expected: String, actual: String },
    UnresolvedName(String),
    CannotSynthesize,
    /// An expression the parser reported, at which checking stops without a
    /// word of its own.
    ParseError,
    InvalidOperandType { op: String, ty: String },
    ArityMismatch { expected: usize, actual: usize },
    NotAFunction(String),
    DatalitError(String),
    ResultRequiresErrorBinding,
    TryTypeMismatch { operator: String, actual_type: String },
    /// `return_type` is what the enclosing function returns, `None` where
    /// there is no function to return from.
    TryReturnTypeMismatch { operator: String, return_type: Option<String> },
    IntOutOfRange,
    TemporalOutOfRange,
    MissingField(String),
    ExtraField(String),
    FieldOrderMismatch,
    VariantNotFound(String),
    BreakOutsideLoop,
    ContinueOutsideLoop,
    /// Field index out of bounds for tuple.
    FieldIndexOutOfBounds { index: u32, tuple_size: usize },
    /// Named field not found in struct.
    FieldNotFound { field_name: String, ty: String },
    /// Projection on non-aggregate type.
    ProjectionOnNonAggregate { ty: String },
    /// A destructuring pattern that does not fit the value it takes apart.
    PatternMismatch { message: String },
    /// Field projection on move-type field (not allowed outside ref context).
    NonCopyFieldProjection { field_ty: String },
    /// Index projection on move-type element (not allowed outside ref context).
    NonCopyIndexProjection { elem_ty: String },
    /// View type cannot be bound to mut/out parameter.
    /// Views alias parent data; whole-value replacement would leak or corrupt.
    ViewTypeMutBinding { view_ty: String },
    /// Void function returning a value.
    VoidFunctionReturnsValue,
    /// Non-void function with bare return (missing return value).
    FunctionRequiresReturnValue,
    /// Undefined variable reference.
    UndefinedVariable,
    /// Cannot assign to immutable variable.
    VariableNotMutable,
    /// A bare name in type position that names no alias or type parameter.
    ///
    /// `local_index` is the alias's key into the span table, so that whoever
    /// reports this can point at the name rather than at whatever encloses it.
    UnresolvedTypeAlias { name: String, local_index: Option<u32> },
    /// T062 to T066: A recursive type that is not well formed.
    ///
    /// The error's `local_index` is the name's key into the alias span table,
    /// which is where the parser files a binder as well as a use.
    Rec(datalit::tycheck::RecError),
    /// F061: A set or map was written over a type parameter with no order.
    CollectionKeyNotOrdered { param: String, position: String, fun_local_index: u32 },
    /// F063: A function with a return type can reach the end of its body.
    ///
    /// The end of a body is a return, and for a function that owes a value it
    /// is one with nothing to give. Lowering adds the return regardless, which
    /// handed back a zeroed value of the return type: an integer 0, or a string
    /// with a null buffer that prints empty.
    MissingReturn { name: String, fun_local_index: u32 },
    /// F062: A `native fun` was written somewhere that has no rider.
    ///
    /// The declaration names a Rust function, and the only thing that supplies
    /// one is a package's rider interface. A script or a module has no rider of
    /// its own, so a native declared there resolves to nothing and every call
    /// to it goes unresolved.
    NativeFunOutsideRider { name: String, fun_local_index: u32 },
    /// A type alias defined twice; the index is the second definition's.
    DuplicateTypeAlias { name: String, local_index: u32 },
    /// F086: A function defined twice in one module or script; the index is
    /// the second definition's.
    ///
    /// The second used to replace the first's signature without a word, and
    /// both bodies were then checked against it.
    DuplicateFunction { name: String, fun_local_index: u32 },
    /// F106: An import of a name the module or script defines a function by.
    ///
    /// Which of the two a call reached used to depend on the order the
    /// checker happened to bind them in, which differed between modules and
    /// scripts.
    ImportShadowsFunction { name: String },
    /// Two imports bound the same name.
    ///
    /// The second used to overwrite the first without a word, which made a
    /// call resolve to whichever import came last.
    DuplicateImport { name: String, first: String, second: String },
    /// A const expression referenced a binding that is not itself const.
    NonConstInConstExpr(String),
    /// Call-site mode marker disagrees with the parameter's declared mode.
    ArgumentModeMismatch {
        param_idx: usize,
        expected: String,
        found: String,
    },
    /// Comptime argument must be a const binding name or a literal.
    ComptimeArgNotConstBinding {
        param_idx: usize,
        reason: String,
    },
    /// A const parameter's type is, or holds, a type parameter.
    ComptimeParamOfGenericType {
        func_name: String,
        param_name: String,
    },
    /// F085: Inline functions calling each other in a cycle, by name, from
    /// the first back to it again.
    InlineCycle { names: Vec<String> },
    /// F087, F108 or F109: a `for` that cannot walk what it names, or binds the
    /// wrong number of names for it.
    ForWalk { message: String },
    /// An error its reporter worded whole, under `code`, where no other
    /// variant says what went wrong.
    Worded { code: String, message: String },
}

/// The error as a reader is told it, types written as datalove writes them.
///
/// Where a diagnostic reports an error worded from the error alone -- a
/// projection, a cycle of inline functions -- this is its message. The rest
/// are worded where they are reported, with what only the report site knows,
/// and this says the same in as many words as the error holds, for wherever
/// the error travels without its diagnostic: the REPL's report of a unit that
/// did not compile, and a type error with no span to render.
impl std::fmt::Display for TypeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        // What an early-return operator unwraps: `?` and the optional
        // operators an option, `!` and the checked ones a result.
        let wrapper = |operator: &str| match operator.ends_with('?') {
            true => "an option `?T`",
            false => "a result `!T`",
        };
        match self {
            TypeError::TypeMismatch { expected, actual } => {
                write!(f, "mismatched types: expected `{expected}`, found `{actual}`")
            }
            TypeError::UnresolvedName(name) => write!(f, "cannot find `{name}` in this scope"),
            TypeError::CannotSynthesize => write!(f, "cannot infer a type here"),
            TypeError::ParseError => write!(f, "an expression that did not parse"),
            TypeError::InvalidOperandType { op, ty } => write!(f, "invalid operand type `{ty}` for operator `{op}`"),
            TypeError::ArityMismatch { expected, actual } => write!(
                f, "this function takes {expected} argument{} but {actual} {} supplied",
                plural(*expected), if *actual == 1 { "was" } else { "were" },
            ),
            TypeError::NotAFunction(name) => write!(f, "`{name}` is not a function"),
            TypeError::DatalitError(message) => write!(f, "{message}"),
            TypeError::ResultRequiresErrorBinding => write!(f, "a result taken apart needs an `else` binding for its error"),
            TypeError::TryTypeMismatch { operator, actual_type } => {
                write!(f, "`{operator}` unwraps {}, and this is `{actual_type}`", wrapper(operator))
            }
            TypeError::TryReturnTypeMismatch { operator, return_type: Some(returns) } => write!(
                f, "`{operator}` can return early, so the function has to return {}, and it returns `{returns}`",
                wrapper(operator),
            ),
            TypeError::TryReturnTypeMismatch { operator, return_type: None } => {
                write!(f, "`{operator}` can return early, and there is no function here to return from")
            }
            TypeError::IntOutOfRange => write!(f, "integer literal out of range for its type"),
            TypeError::TemporalOutOfRange => write!(f, "duration literal out of range for its type"),
            TypeError::MissingField(name) => write!(f, "missing field `{name}`"),
            TypeError::ExtraField(name) => write!(f, "unexpected field `{name}`"),
            TypeError::FieldOrderMismatch => write!(f, "the fields are not in the order the type has them"),
            TypeError::VariantNotFound(name) => write!(f, "no variant `{name}`"),
            TypeError::BreakOutsideLoop => write!(f, "`break` outside of a loop"),
            TypeError::ContinueOutsideLoop => write!(f, "`continue` outside of a loop"),
            TypeError::FieldIndexOutOfBounds { index, tuple_size } => write!(f, "a tuple of {tuple_size} has no element {index}"),
            TypeError::FieldNotFound { field_name, ty } => write!(f, "`{ty}` has no field `{field_name}`"),
            TypeError::ProjectionOnNonAggregate { ty } => write!(f, "`{ty}` has no fields"),
            TypeError::PatternMismatch { message } => write!(f, "{message}"),
            TypeError::NonCopyFieldProjection { field_ty } => {
                write!(f, "a field of type `{field_ty}` cannot be read out of what holds it")
            }
            TypeError::NonCopyIndexProjection { elem_ty } => {
                write!(f, "an element of type `{elem_ty}` cannot be read out of what holds it")
            }
            TypeError::ViewTypeMutBinding { view_ty } => write!(f, "a view of type `{view_ty}` cannot be written through"),
            TypeError::VoidFunctionReturnsValue => write!(f, "void function cannot return a value"),
            TypeError::FunctionRequiresReturnValue => write!(f, "function requires return value"),
            TypeError::UndefinedVariable => write!(f, "cannot find variable in this scope"),
            TypeError::VariableNotMutable => write!(f, "cannot assign to an immutable variable"),
            TypeError::UnresolvedTypeAlias { name, .. } => write!(f, "unknown type `{name}`"),
            TypeError::Rec(error) => write!(f, "{error}"),
            TypeError::CollectionKeyNotOrdered { param, position, .. } => {
                write!(f, "`{param}` has not said it can be ordered, and {position} puts it in a set or a map")
            }
            TypeError::MissingReturn { name, .. } => write!(f, "`{name}` can reach the end of its body without returning a value"),
            TypeError::NativeFunOutsideRider { name, .. } => {
                write!(f, "`{name}` is a native function declared where there is no rider to implement it")
            }
            TypeError::DuplicateTypeAlias { name, .. } => write!(f, "`{name}` is defined twice"),
            TypeError::DuplicateFunction { name, .. } => write!(f, "function `{name}` is defined twice"),
            TypeError::ImportShadowsFunction { name } => write!(f, "`{name}` is imported, and also defined here as a function"),
            TypeError::DuplicateImport { name, first, .. } => write!(f, "`{name}` is imported already, from `{first}`"),
            TypeError::NonConstInConstExpr(name) => write!(f, "`{name}` is not a const binding"),
            TypeError::ArgumentModeMismatch { expected, found, .. } => {
                write!(f, "argument mode mismatch: expected `{expected}`, found `{found}`")
            }
            TypeError::ComptimeArgNotConstBinding { reason, .. } => write!(f, "{reason}"),
            TypeError::ComptimeParamOfGenericType { param_name, .. } => {
                write!(f, "const parameter `{param_name}` has a type that depends on a type parameter")
            }
            TypeError::InlineCycle { names } => {
                let path: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
                write!(f, "inline function `{}` is recursive ({})", names[0], path.join(" calls "))
            }
            TypeError::ForWalk { message } => write!(f, "{message}"),
            TypeError::Worded { message, .. } => write!(f, "{message}"),
        }
    }
}

impl From<datalove_datalit::tycheck::TypeError> for TypeError {
    fn from(err: datalove_datalit::tycheck::TypeError) -> Self {
        match err {
            datalove_datalit::tycheck::TypeError::TypeMismatch { expected, actual } => {
                TypeError::TypeMismatch { expected, actual }
            }
            datalove_datalit::tycheck::TypeError::CannotSynthesize => TypeError::CannotSynthesize,
            datalove_datalit::tycheck::TypeError::ParseError => TypeError::ParseError,
            datalove_datalit::tycheck::TypeError::MissingField(name) => TypeError::MissingField(name),
            datalove_datalit::tycheck::TypeError::ExtraField(name) => TypeError::ExtraField(name),
            datalove_datalit::tycheck::TypeError::FieldOrderMismatch => TypeError::FieldOrderMismatch,
            datalove_datalit::tycheck::TypeError::IntOutOfRange => TypeError::IntOutOfRange,
            datalove_datalit::tycheck::TypeError::TemporalOutOfRange => TypeError::TemporalOutOfRange,
            datalove_datalit::tycheck::TypeError::VariantNotFound(name) => TypeError::VariantNotFound(name),
            datalove_datalit::tycheck::TypeError::ArityMismatch { expected, actual } => {
                TypeError::ArityMismatch { expected, actual }
            }
            datalove_datalit::tycheck::TypeError::Rec(error) => TypeError::Rec(error),
        }
    }
}

// ============================================================================
// Re-exports from datalit
// ============================================================================

pub use datalit::tycheck::{
    TypeAnonTuple,
    TypeAnonStruct,
    TypeNamedField,

    TypeList,
    TypeMap,
    TypeSet,
    TypeOption,
    TypeResult,
    TypeTensor,
    TypeTable,

    TypeAtom,
    TypeTerm,
    TypeEnum,
    TypeEnumVariant,
};

// ============================================================================
// Type Predicates
// ============================================================================

/// Check if a type is numeric.
pub fn is_numeric_type(ty: &Type<'_>) -> bool {
    match ty {
        Type::Datalit(dt) => datalit::tycheck::is_numeric_type(dt),
        _ => false,
    }
}

/// Check if a type is a floating-point type.
pub fn is_float_type(ty: &Type<'_>) -> bool {
    match ty {
        Type::Datalit(dt) => datalit::tycheck::is_float_type(dt),
        _ => false,
    }
}

/// Check if a type is the arbitrary-precision integer type.
pub fn is_bigint_type(ty: &Type<'_>) -> bool {
    match ty {
        Type::Datalit(dt) => datalit::tycheck::is_bigint_type(dt),
        _ => false,
    }
}

/// Check if a type is a fixed-size integer type.
pub fn is_fixed_int_type(ty: &Type<'_>) -> bool {
    match ty {
        Type::Datalit(dt) => datalit::tycheck::is_fixed_int_type(dt),
        _ => false,
    }
}

/// Check if a type is an unsigned integer type.
pub fn is_unsigned_int_type(ty: &Type<'_>) -> bool {
    match ty {
        Type::Datalit(dt) => datalit::tycheck::is_unsigned_int_type(dt),
        _ => false,
    }
}

/// Check if a type is a signed fixed-size integer type (i8, i16, i32, i64).
pub fn is_signed_fixed_int_type(ty: &Type<'_>) -> bool {
    is_fixed_int_type(ty) && !is_unsigned_int_type(ty)
}

/// Check if the `@` operator can convert from one type to another.
///
/// The `@` operator performs lossless clone/coerce operations:
/// - Clone: for linear types where source and target are the same
/// - Widen: for fixed integers along signedness chains
/// - Cross-sign widen: for unsigned to larger signed (u8 -> i16, u16 -> i32, etc.)
/// - Float widen: f32 -> f64, which is exact
/// - Both: when widening produces a linear type (e.g., to `int`)
///
/// This function returns true if the conversion is valid.
pub fn can_clone_coerce_to<'db>(from: &Type<'db>, to: &Type<'db>, db: &'db dyn Db) -> bool {
    match (from, to) {
        (Type::Datalit(from_dt), Type::Datalit(to_dt)) => datalit::tycheck::can_adapt_to(db, from_dt, to_dt),
        _ => types_equivalent(db, from, to),
    }
}

/// Check if a type is boolean.
pub fn is_bool_type(ty: &Type<'_>) -> bool {
    match ty {
        Type::Datalit(dt) => datalit::tycheck::is_bool_type(dt),
        _ => false,
    }
}

// ============================================================================
// Type Equivalence
// ============================================================================

/// Whether a value of `actual` may stand where `expected` is wanted; see
/// `datalit::tycheck::types_equivalent_at_head`.
pub fn types_equivalent_at_head<'db>(db: &'db dyn Db, actual: &Type<'db>, expected: &Type<'db>) -> bool {
    match (actual, expected) {
        (Type::Datalit(a), Type::Datalit(e)) => datalit::tycheck::types_equivalent_at_head(db, a, e),
        _ => types_equivalent(db, actual, expected),
    }
}

/// Check if two types are equivalent.
pub fn types_equivalent<'db>(db: &'db dyn Db, t1: &Type<'db>, t2: &Type<'db>) -> bool {
    match (t1, t2) {
        (Type::Datalit(dt1), Type::Datalit(dt2)) => datalit::tycheck::types_equivalent(db, dt1, dt2),
        (Type::Function(f1), Type::Function(f2)) => {
            f1.param_types(db).len() == f2.param_types(db).len()
                && f1.param_types(db).iter().zip(f2.param_types(db).iter())
                    .all(|(a, b)| types_equivalent(db, a, b))
                && types_equivalent(db, &f1.return_type(db), &f2.return_type(db))
        }
        _ => false,
    }
}

// ============================================================================
// Type Hint Conversion
// ============================================================================

/// Convert a type hint to a type, with no aliases in scope.
pub fn convert_type_hint<'db>(
    db: &'db dyn Db,
    type_hint: TypeHint<'db>,
) -> Result<Type<'db>, TypeError> {
    let aliases = bct::lookup::LookupMap::new();
    convert_type_hint_with_aliases(db, type_hint, &aliases)
}

/// Convert a type hint to a type, resolving type aliases.
pub fn convert_type_hint_with_aliases<'db>(
    db: &'db dyn Db,
    type_hint: TypeHint<'db>,
    aliases: &bct::lookup::LookupMap<InternedText<'db>, Type<'db>>,
) -> Result<Type<'db>, TypeError> {
    convert_type_hint_inheriting(db, type_hint, aliases, &|_| None)
}

/// Convert a type hint to a type, resolving a type alias not in `aliases`
/// with `inherited`.
///
/// A script unit sees the aliases the units before it declared, and asks for
/// them one name at a time, as it does for bindings.
pub fn convert_type_hint_inheriting<'db>(
    db: &'db dyn Db,
    type_hint: TypeHint<'db>,
    aliases: &bct::lookup::LookupMap<InternedText<'db>, Type<'db>>,
    inherited: &dyn Fn(InternedText<'db>) -> Option<Type<'db>>,
) -> Result<Type<'db>, TypeError> {
    let names = AliasNames { db, aliases, inherited };
    datalit::tycheck::convert_type_hint_with(db, &type_hint, &names).map(Type::Datalit)
}

/// The aliases and type parameters in scope where a hint is written.
struct AliasNames<'a, 'db> {
    db: &'db dyn Db,
    aliases: &'a bct::lookup::LookupMap<InternedText<'db>, Type<'db>>,
    inherited: &'a dyn Fn(InternedText<'db>) -> Option<Type<'db>>,
}

impl<'db> AliasNames<'_, 'db> {
    fn lookup(&self, name: InternedText<'db>) -> Option<Type<'db>> {
        self.aliases.get(&name).cloned().or_else(|| (self.inherited)(name))
    }
}

impl<'db> datalit::tycheck::TypeNames<'db, TypeError> for AliasNames<'_, 'db> {
    fn resolve(&self, alias: &datalit::ast::TypeHintAlias<'db>) -> Result<datalit::tycheck::Type<'db>, TypeError> {
        match self.lookup(alias.name) {
            Some(Type::Datalit(ty)) => Ok(ty),
            Some(Type::Function(_)) => unreachable!("an alias names no function type"),
            None => Err(TypeError::UnresolvedTypeAlias {
                name: alias.name.as_str(self.db).S(),
                local_index: alias.local_index,
            }),
        }
    }

    fn is_named(&self, name: InternedText<'db>) -> bool {
        self.lookup(name).is_some()
    }
}

// ============================================================================
// Type to String
// ============================================================================

/// A type as datalove writes it, for error messages and anything else a
/// reader sees.
pub fn type_to_string<'db>(db: &'db dyn Db, ty: &Type<'db>) -> String {
    ty.syntax(db).S()
}

impl<'db> Type<'db> {
    /// This type with any `rec` at its head unfolded; see
    /// [`datalit::tycheck::expose`]. What takes a value apart looks through
    /// this, and so finds the parts a value of a recursive type has.
    pub fn exposed(&self) -> std::borrow::Cow<'_, Type<'db>> {
        match self {
            Type::Datalit(dt @ datalit::tycheck::Type::Rec(_)) => {
                std::borrow::Cow::Owned(Type::Datalit(datalit::tycheck::expose(dt).into_owned()))
            }
            _ => std::borrow::Cow::Borrowed(self),
        }
    }

    /// This type, shaped as datalove writes it; see
    /// [`datalit::type_syntax`].
    pub fn syntax(&self, db: &'db dyn Db) -> datalit::type_syntax::TypeSyntax<'db> {
        match self {
            Type::Datalit(dt) => dt.syntax(db),
            Type::Function(f) => datalit::type_syntax::TypeSyntax::Function(
                f.param_types(db).iter().map(|p| p.syntax(db)).collect(),
                Box::new(f.return_type(db).syntax(db)),
            ),
        }
    }
}

// ============================================================================
// Unit Type Helper
// ============================================================================

/// Create the unit type `()`.
pub fn unit_type<'db>(_db: &'db dyn Db) -> Type<'db> {
    let datalit_unit = datalit::tycheck::unit_type();
    Type::Datalit(datalit_unit)
}

// ============================================================================
// Element Compatibility
// ============================================================================

/// Check that an element type is compatible with the expected element type.
pub fn check_element_compatible<'db>(
    db: &'db dyn Db,
    expected: &Type<'db>,
    actual: &Type<'db>,
) -> Result<(), TypeError> {
    if !types_equivalent_at_head(db, actual, expected) {
        return Err(TypeError::TypeMismatch {
            expected: type_to_string(db, expected),
            actual: type_to_string(db, actual),
        });
    }
    Ok(())
}

// ============================================================================
// Integer Range Checking
// ============================================================================

/// Check if an integer value fits within a type (delegated to datalit).
pub fn check_int_fits_type(
    value_str: &str,
    ty: &datalit::tycheck::Type<'_>,
) -> Result<(), TypeError> {
    datalit::tycheck::check_int_fits_type(value_str, ty)
        .map_err(TypeError::from)
}

/// Check if a hex value fits within a type (delegated to datalit).
pub fn check_hex_fits_type(
    value_str: &str,
    ty: &datalit::tycheck::Type<'_>,
) -> Result<(), TypeError> {
    datalit::tycheck::check_hex_fits_type(value_str, ty)
        .map_err(TypeError::from)
}

// ============================================================================
// Wrapper Unwrapping
// ============================================================================

/// Unwrap Option/Result wrappers to get the innermost type.
pub fn unwrap_wrapper_types<'db>(
    _db: &'db dyn Db,
    ty: &Type<'db>,
) -> Type<'db> {
    match ty {
        Type::Datalit(datalit::tycheck::Type::Option(opt)) => {
            Type::Datalit(*opt.inner_type.C())
        }
        Type::Datalit(datalit::tycheck::Type::Result(res)) => {
            Type::Datalit(*res.inner_type.C())
        }
        _ => ty.C(),
    }
}

// ============================================================================
// Type Conversion Helpers
// ============================================================================

/// Convert datafun Type to datalit Type.
pub fn to_datalit_type<'db>(
    _db: &'db dyn Db,
    ty: Type<'db>,
) -> Result<Type<'db>, TypeError> {
    match ty {
        Type::Datalit(dt) => Ok(Type::Datalit(dt.C())),
        Type::Function(_) => Err(TypeError::CannotSynthesize),
    }
}
