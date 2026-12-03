//! Type checking context.
//!
//! Provides TypeContext for tracking bindings and errors during typechecking,
//! and ScriptTypeContext for tracking accumulated bindings across script units.

use datalove_diagnostic_codes::{Code, FCode, TCode};
use rmx::prelude::*;
use bct::text::{InternedText, TextSpan};

use datalove_datafun_ast::ast::*;

pub use datalove_datafun_ast::spans::DatafunSpans;
use crate::{CallTargets, ExprTypes, ErrorSite};
pub use bct::module_graph::ModuleId;

pub use crate::{
    PendingDiagnostic,
    RecoveryHint,
    Type,
    TypeFunction,
    TypeError,
    ResolvedCallTarget,
    ModuleNameResolution,
    CollectedNames,
};

use datalove_datafun_common::{can_clone_coerce_to, convert_type_hint_inheriting};
use std::cell::RefCell;
use bct::lookup::LookupSet;

/// Where a script unit reads the bindings the units before it left behind.
///
/// Held as an `Option` on [`TypeContext`] because the context is shared with
/// module typechecking and a module has no units before it.
///
/// **A lookup miss is the read, and the read is the dependency.** A unit used to
/// be seeded with every earlier unit's bindings, which put the whole prefix's
/// outputs into a per-unit memo key; asking for one name at a time means a unit
/// depends on the names it actually used. See
/// `botdocs/plan-script-reactivity.md`.
#[derive(Clone, Copy)]
pub struct InheritedBindings<'db> {
    /// The unit being checked, whose earlier units are read.
    pub unit: crate::ScriptUnit,
    /// The modules the script is checked against.
    pub env: crate::ScriptEnv<'db>,
}

/// What a name in scope is bound to.
#[derive(Clone)]
pub(crate) struct VarBinding<'db> {
    pub(crate) ty: Type<'db>,
    pub(crate) is_mutable: bool,
    /// Whether it is a const, which a const expression and a const argument
    /// may name.
    pub(crate) is_const: bool,
    /// Its place among the scope's top-level consts, if it is one.
    pub(crate) top_const: Option<u32>,
}

/// What an early-return operator unwraps, and returns early with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrapper {
    /// `?` and the optional operators, which return `none`.
    Option,
    /// `!` and the checked operators, which return an `er`.
    Result,
}

impl Wrapper {
    /// The wrapper as a phrase naming it with its syntax: "an option `?T`".
    pub fn phrase(self) -> &'static str {
        match self {
            Wrapper::Option => "an option `?T`",
            Wrapper::Result => "a result `!T`",
        }
    }
}

/// Context for typechecking.
pub struct TypeContext<'db> {
    pub(crate) db: &'db dyn crate::Db,
    /// The earlier script units' bindings, reached on a lookup miss.
    pub(crate) inherited: Option<InheritedBindings<'db>>,
    /// Whether a function body is being checked.
    ///
    /// **A function body is not a closure.** It sees its parameters, the consts
    /// in scope and the functions, and nothing else, so an inherited `let` or
    /// `var` is refused here. Entering a body drops those from `variables`,
    /// which was enough while the enclosing units' bindings were seeded into it;
    /// now that a miss falls through to the earlier units, the body has to say
    /// so.
    pub(crate) in_function_body: bool,
    /// The `inline` function whose body is being checked, if it is one.
    pub(crate) checking_inline: Option<FunKey<'db>>,
    /// The function whose body is being checked, if any.
    pub(crate) enclosing_fun: Option<FunKey<'db>>,
    /// The consts the function body being checked has declared, in any of
    /// its blocks, or outside any function those the module or script unit
    /// has; see F112.
    pub(crate) fun_consts: bct::lookup::LookupSet<InternedText<'db>>,
    /// Each call from an `inline` function to an `inline` function, caller
    /// first, in the order they were checked; see `report_inline_cycles`.
    pub(crate) inline_calls: Vec<(FunKey<'db>, FunKey<'db>)>,
    /// Pre-computed spans for error reporting.
    pub(crate) spans: DatafunSpans<'db>,
    /// Current module being typechecked (for pending diagnostics).
    pub(crate) current_module_id: Option<ModuleId<'db>>,
    /// Variable bindings, by name.
    pub(crate) variables: bct::lookup::LookupMap<InternedText<'db>, VarBinding<'db>>,
    /// What each binding made replaced in `variables`, newest last, so that
    /// leaving a scope can put back what it found rather than copying the
    /// whole map on the way in. See `with_scope`.
    scope_undo: Vec<(InternedText<'db>, Option<VarBinding<'db>>)>,
    /// Function signatures (name -> function type).
    pub(crate) functions: bct::lookup::LookupMap<InternedText<'db>, TypeFunction<'db>>,
    /// Function ASTs for resolving call targets (name -> (AST, module_id)).
    pub(crate) function_asts: bct::lookup::LookupMap<InternedText<'db>, (FunHead<'db>, Option<ModuleId<'db>>)>,
    /// Type aliases (name -> resolved type).
    pub(crate) type_aliases: bct::lookup::LookupMap<InternedText<'db>, Type<'db>>,
    /// Every name this unit asked the environment about.
    ///
    /// A script unit is typechecked against the bindings the units before it
    /// left behind, and what it *asked for* is what it depends on -- which is
    /// the graph script reactivity needs, and the thing nothing recorded.
    ///
    /// **A name that was not found is in here too, and has to be.** A unit that
    /// asks for `x` and does not find it depends on `x` not being there: edit an
    /// earlier unit to define one and this unit's answer changes.
    ///
    /// It is an over-approximation in the other direction, deliberately. A name
    /// the unit binds itself is recorded as well, because the alternative is
    /// tracking which binding a lookup found through every site that writes one
    /// -- and `statement.rs` writes pattern bindings straight into `variables`,
    /// and scopes undo bindings wholesale. Over-reporting costs a dependency
    /// that resolves to no provider; under-reporting would keep a stale type.
    /// See `botdocs/plan-script-reactivity.md`.
    ///
    /// None outside a script unit, which is the only reader: recording every
    /// lookup of a module's typecheck cost a percent of a compile.
    uses: Option<RefCell<bct::lookup::LookupSet<InternedText<'db>>>>,
    /// The bound each of the enclosing function's type parameters carries.
    ///
    /// A bare parameter is absent here and nothing may be done to a value of
    /// it. A bound one says which types it may be, and the operators those
    /// types have in common are allowed on it.
    pub(crate) type_param_bounds:
        bct::lookup::LookupMap<InternedText<'db>, datalove_datafun_ast::ast::TypeBound>,
    /// Expected return type for current function (if inside a function).
    pub(crate) expected_return_type: Option<Type<'db>>,
    /// Whether current function has no declared return type (void function).
    pub(crate) is_void_function: bool,
    pub(crate) errors: Vec<TypeError>,
    /// Pending diagnostics for post-hoc span enrichment.
    pub(crate) pending_diagnostics: Vec<PendingDiagnostic<'db>>,
    /// Expression types, keyed by `ExprKey`.
    pub(crate) expr_types: ExprTypes<'db>,
    /// Resolved call targets, keyed by `ExprKey::of_call`.
    pub(crate) call_targets: CallTargets<'db>,
    /// What this unit's qualified calls name.
    pub(crate) qualified: crate::QualifiedScope<'db>,
    /// Aliases whose `require` was refused, and reported there.
    ///
    /// A call through one would otherwise say again, less helpfully, that
    /// nothing was required under it.
    pub(crate) failed_aliases: LookupSet<String>,
    /// The data files `require data` may name, by path.
    pub(crate) data_files: crate::DataFiles,
    /// The data files a `require data` const named, which lowering reads.
    pub(crate) resolved_data: crate::DataFiles,
    /// Stack of loop depth (for validating break/continue are inside a loop).
    pub(crate) loop_depth: usize,
    /// Whether we're in a reference context (ref/mut/out param or binop operand).
    /// Move-type field projections are allowed in ref context.
    pub(crate) ref_context: bool,
    /// Whether we're in a mutable binding context (mut/out param).
    /// View types (e.g. tensor sub-views) are not allowed in mut context.
    pub(crate) mut_context: bool,
    /// Whether we are checking the value of a const binding.
    ///
    /// A const expression may only name other consts, since it is evaluated
    /// before anything a parameter or a let could be bound to exists.
    pub(crate) in_const_expr: bool,
    /// The expressions of the body being checked: a function's, or the code
    /// outside any function.
    pub(crate) arena: Option<&'db ExprArena<'db>>,
    /// What inference has found of the expressions checked so far.
    pub(crate) inference: crate::infer::Inference<'db>,
    /// What the scope being walked declares below the statement being checked.
    pub(crate) below: DeclaredBelow<'db>,
    /// What the scope's top-level consts depend on.
    pub(crate) const_deps: RefCell<ConstDeps<'db>>,
}

/// What a scope's top-level consts depend on, through the functions they call.
///
/// A const may depend only on what is declared above it, and functions are
/// the one way around that, being in scope throughout. So the walk records
/// which functions each const's initializer calls, and which consts and
/// functions each function's body names and calls; `check_const_deps` follows
/// them. See "Const Evaluation" in `botdocs/compiler-guide.md`.
#[derive(Default)]
pub(crate) struct ConstDeps<'db> {
    /// The top-level consts in source order.
    consts: Vec<TopConst<'db>>,
    /// The const whose initializer the walk is in, by its place in `consts`.
    current: Option<u32>,
    /// The consts each function names, by their places in `consts`.
    fun_consts: bct::lookup::LookupMap<FunKey<'db>, Vec<u32>>,
    /// The functions each function calls.
    fun_calls: bct::lookup::LookupMap<FunKey<'db>, Vec<FunKey<'db>>>,
}

/// A top-level const, for `ConstDeps`.
struct TopConst<'db> {
    name: InternedText<'db>,
    /// Whether it is a `require data`, whose value needs no evaluating.
    is_data: bool,
    value: ExprId,
    /// The functions its initializer calls.
    calls: Vec<FunKey<'db>>,
}

/// What a scope declares below the statement its walk has reached.
///
/// At the top level a name is in scope from where it is declared, and a
/// function throughout. Name and import resolution find every declaration
/// before the walk starts; these hold the ones it has not reached yet, so that
/// a use above one is refused, and the refusal can say why. See
/// botspec 2.6.
#[derive(Default)]
pub(crate) struct DeclaredBelow<'db> {
    /// `const`, `let` and `var` names.
    values: LookupSet<InternedText<'db>>,
    /// Type aliases, resolved, until their `type` is reached.
    type_aliases: bct::lookup::LookupMap<InternedText<'db>, Type<'db>>,
    /// Imported functions, until the `import` that brings them is reached.
    imports: Vec<ImportBelow<'db>>,
    /// The aliases `require`s give.
    requires: LookupSet<InternedText<'db>>,
}

/// A function an `import` brings into scope, once the walk reaches it.
struct ImportBelow<'db> {
    /// The import's span index.
    local_index: u32,
    name: InternedText<'db>,
    func: TypeFunction<'db>,
    ast: Option<FunHead<'db>>,
    module_id: Option<ModuleId<'db>>,
}

impl<'db> TypeContext<'db> {
    pub fn new(
        db: &'db dyn crate::Db,
        spans: DatafunSpans<'db>,
    ) -> Self {
        Self::with_module_id(db, spans, None)
    }

    /// Create a TypeContext for a specific module.
    pub fn with_module_id(
        db: &'db dyn crate::Db,
        spans: DatafunSpans<'db>,
        module_id: Option<ModuleId<'db>>,
    ) -> Self {
        TypeContext {
            db,
            inherited: None,
            in_function_body: false,
            checking_inline: None,
            enclosing_fun: None,
            fun_consts: Default::default(),
            inline_calls: Vec::new(),
            spans,
            current_module_id: module_id,
            variables: Default::default(),
            scope_undo: Vec::new(),
            functions: Default::default(),
            uses: None,
            function_asts: Default::default(),
            type_aliases: bct::lookup::LookupMap::new(),
            type_param_bounds: bct::lookup::LookupMap::new(),
            expected_return_type: None,
            is_void_function: false,
            errors: Vec::new(),
            pending_diagnostics: Vec::new(),
            expr_types: ExprTypes::new(),
            call_targets: CallTargets::new(),
            qualified: crate::QualifiedScope::default(),
            failed_aliases: LookupSet::default(),
            data_files: crate::DataFiles::new(),
            resolved_data: crate::DataFiles::new(),
            loop_depth: 0,
            ref_context: false,
            mut_context: false,
            in_const_expr: false,
            arena: None,
            inference: crate::infer::Inference::new(db),
            below: DeclaredBelow::default(),
            const_deps: RefCell::default(),
        }
    }

    /// The expression at `id` in the body being checked.
    pub(crate) fn expr(&self, id: ExprId) -> ExprFun<'db> {
        self.arena.expect("an expression is checked inside a body").get(id)
    }

    /// Get the pending diagnostics.
    pub fn pending_diagnostics(&self) -> &[PendingDiagnostic<'db>] {
        &self.pending_diagnostics
    }

    /// Get the type errors.
    pub fn errors(&self) -> &[TypeError] {
        &self.errors
    }

    pub fn add_error(&mut self, error: TypeError) {
        self.errors.push(error);
    }

    /// Check that a check that failed says why.
    ///
    /// A `TypeError` is how checking stops, and a pending diagnostic is how
    /// it is reported. Every error is reported where it is made, through the
    /// `error_*` methods, so a check with errors and no diagnostic is a site
    /// that skipped them, and its failure would reach nobody. A parse error
    /// is the exception, the parser having reported it.
    pub fn assert_errors_reported(&self) {
        let unreported = self.errors.iter().any(|e| *e != TypeError::ParseError);
        assert!(
            !unreported || !self.pending_diagnostics.is_empty(),
            "type errors with no diagnostic: {:?}",
            self.errors.iter().map(|e| e.S()).collect::<Vec<_>>(),
        );
    }

    /// F085: Each cycle of `inline` functions calling each other, at the
    /// first of them to be checked.
    ///
    /// Called once every function of a module or script unit is checked. A
    /// cycle cannot leave one: modules do not require each other in a cycle,
    /// and a script unit's functions are not called by anything before it. So
    /// a call to a function checked elsewhere has no calls recorded here and
    /// closes nothing. Inlining expands each call it is given, so this is what
    /// makes it finish; refused here, a cycle is refused before any lowering.
    pub fn report_inline_cycles(&mut self) {
        let mut reported: bct::lookup::LookupSet<FunKey<'db>> = bct::lookup::LookupSet::new();
        let callers: Vec<FunKey<'db>> = self.inline_calls.iter()
            .map(|(caller, _)| *caller)
            .fold(Vec::new(), |mut seen, caller| {
                if !seen.contains(&caller) {
                    seen.push(caller);
                }
                seen
            });
        for start in callers {
            if reported.contains(&start) {
                continue;
            }
            let Some(cycle) = self.inline_cycle_from(start) else { continue };
            reported.extend(cycle.iter().copied());
            let names: Vec<String> = cycle.iter()
                .chain(std::iter::once(&start))
                .map(|f| f.name.as_str(self.db).S())
                .collect();
            let error = TypeError::InlineCycle { names };
            self.push_coded(
                crate::ErrorSite::Fun(start.local_index),
                FCode::InlineCycle,
                error.S(),
                S("an inline function cannot be"),
                Some(S("every call to an inline function is replaced by its body, so a cycle of them \
would be replaced for ever. Drop `inline` from one function of the cycle.")),
            );
            self.add_error(error);
        }
    }

    /// A path of inline calls from `start` back to it, `start` first, by depth
    /// first search in the order the calls were checked.
    fn inline_cycle_from(&self, start: FunKey<'db>) -> Option<Vec<FunKey<'db>>> {
        let mut path = vec![start];
        let mut visited: bct::lookup::LookupSet<FunKey<'db>> = [start].into_iter().collect();
        let mut next: Vec<usize> = vec![0];
        while let Some(&at) = path.last() {
            let from = next.last_mut().expect("one cursor per path entry");
            let edge = self.inline_calls[*from..].iter()
                .position(|(caller, _)| *caller == at)
                .map(|i| *from + i);
            let Some(edge) = edge else {
                path.pop();
                next.pop();
                continue;
            };
            *from = edge + 1;
            let callee = self.inline_calls[edge].1;
            if callee == start {
                return Some(path);
            }
            if visited.insert(callee) {
                path.push(callee);
                next.push(0);
            }
        }
        None
    }

    /// Report a function that can reach the end of its body owing a value.
    pub fn report_missing_return(
        &mut self,
        local_index: u32,
        name: InternedText<'db>,
    ) {
        self.pending_diagnostics.push(PendingDiagnostic::MissingReturn {
            local_index,
            module_id: self.current_module_id,
            name,
        });
        self.add_error(TypeError::MissingReturn {
            name: name.as_str(self.db).S(),
            fun_local_index: local_index,
        });
    }

    /// Report a `native fun` declared where nothing can implement it.
    pub fn report_native_fun_outside_rider(
        &mut self,
        local_index: u32,
        name: InternedText<'db>,
    ) {
        self.pending_diagnostics.push(PendingDiagnostic::NativeFunOutsideRider {
            local_index,
            module_id: self.current_module_id,
            name,
        });
        self.add_error(TypeError::NativeFunOutsideRider {
            name: name.as_str(self.db).S(),
            fun_local_index: local_index,
        });
    }


    // Error collection helpers that collect pending diagnostics and return TypeError.
    // Diagnostics are emitted at the end of typechecking via emit_pending_diagnostics().

    /// F001: Undefined variable.
    pub fn error_undefined_variable(&mut self, expr: ExprFun<'db>, name: InternedText<'db>) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::UndefinedVariable {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            name,
            below: self.below.values.contains(&name),
        });
        TypeError::UnresolvedName(name.as_str(self.db).S())
    }

    /// F059: A name imported twice.
    ///
    /// Filed against the second import, which is the one that would have
    /// taken over a name the first had already bound.
    pub fn error_duplicate_import(
        &mut self,
        local_index: u32,
        name: InternedText<'db>,
        first: &str,
        second: &str,
    ) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::DuplicateImport {
            local_index,
            module_id: self.current_module_id,
            name,
            first: InternedText::new(self.db, first.S()),
        });
        TypeError::DuplicateImport {
            name: name.as_str(self.db).S(),
            first: first.S(),
            second: second.S(),
        }
    }

    /// F106: An import of a name a function here is defined by.
    ///
    /// Filed against the import, which is refused; the function stays.
    pub fn error_import_shadows_function(
        &mut self,
        local_index: u32,
        name: InternedText<'db>,
    ) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::ImportShadowsFunction {
            local_index,
            module_id: self.current_module_id,
            name,
        });
        TypeError::ImportShadowsFunction { name: name.as_str(self.db).S() }
    }

    /// F002: Undefined function.
    pub fn error_undefined_function(&mut self, expr: ExprFun<'db>, name: InternedText<'db>) -> TypeError {
        let below = self.below.imports.iter().any(|import| import.name == name);
        self.pending_diagnostics.push(PendingDiagnostic::UndefinedFunction {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            name,
            below,
        });
        TypeError::UnresolvedName(name.as_str(self.db).S())
    }

    /// Convert a type hint under the aliases in scope, reporting a name that
    /// resolves to nothing.
    ///
    /// The one thing in a hint that cannot be worked out from the hint alone
    /// is a bare name, and an unresolved one carried no span, so it rendered
    /// nothing and was dropped whenever any other diagnostic was present.
    pub fn convert_hint(
        &mut self,
        type_hint: datalove_datalit::ast::TypeHint<'db>,
    ) -> Result<Type<'db>, TypeError> {
        let result = convert_type_hint_inheriting(
            self.db, type_hint, &self.type_aliases, &|name| self.inherited_type_alias(name));
        if let Err(TypeError::UnresolvedTypeAlias { name, local_index: Some(local_index) }) = &result {
            let name = InternedText::new(self.db, name.C());
            self.pending_diagnostics.push(PendingDiagnostic::UnresolvedTypeAlias {
                local_index: *local_index,
                module_id: self.current_module_id,
                name,
                below: self.below.type_aliases.contains_key(&name),
            });
        }
        if let Err(TypeError::Rec(error)) = &result {
            if let Some(local_index) = error.local_index {
                self.pending_diagnostics.push(PendingDiagnostic::Rec {
                    local_index,
                    module_id: self.current_module_id,
                    error: error.C(),
                });
            }
        }
        result
    }

    /// A type that cannot be synthesized, for the reason `code` names.
    pub fn error_cannot_synthesize(&mut self, expr: ExprFun<'db>, code: impl Code, message: &str) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::CannotSynthesize {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            code: InternedText::new(self.db, code.as_str().S()),
            message: InternedText::new(self.db, message.S()),
        });
        TypeError::CannotSynthesize
    }

    /// An expression of one type where another is expected, as the check
    /// `code` names found it, without a recovery hint.
    pub fn error_type_mismatch(
        &mut self,
        expr: ExprFun<'db>,
        code: impl Code,
        expected: &str,
        actual: &str,
        label: &str,
    ) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::TypeMismatch {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            code: InternedText::new(self.db, code.as_str().S()),
            expected: InternedText::new(self.db, expected.S()),
            actual: InternedText::new(self.db, actual.S()),
            label: InternedText::new(self.db, label.S()),
            recovery_hint: RecoveryHint::None,
        });
        TypeError::TypeMismatch {
            expected: expected.S(),
            actual: actual.S(),
        }
    }

    /// An expression of one type where another is expected, with a recovery
    /// hint.
    ///
    /// This version takes Type references and checks if the error is recoverable
    /// via the @ (adapt) operator using can_clone_coerce_to.
    pub fn error_type_mismatch_with_types(
        &mut self,
        expr: ExprFun<'db>,
        code: impl Code,
        expected: &Type<'db>,
        actual: &Type<'db>,
        label: &str,
    ) -> TypeError {
        use datalove_datafun_common::type_to_string;

        let expected_str = type_to_string(self.db, expected);
        let actual_str = type_to_string(self.db, actual);

        // Compute recovery hint: can @ fix this mismatch?
        let recovery_hint = if can_clone_coerce_to(actual, expected, self.db) {
            let description = format_adapt_description(self.db, actual, expected);
            RecoveryHint::InsertAdapt { description }
        } else {
            RecoveryHint::None
        };

        self.pending_diagnostics.push(PendingDiagnostic::TypeMismatch {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            code: InternedText::new(self.db, code.as_str().S()),
            expected: InternedText::new(self.db, expected_str.C()),
            actual: InternedText::new(self.db, actual_str.C()),
            label: InternedText::new(self.db, label.S()),
            recovery_hint,
        });
        TypeError::TypeMismatch {
            expected: expected_str,
            actual: actual_str,
        }
    }

    /// F045: Function arity mismatch.
    pub fn error_arity_mismatch(
        &mut self,
        expr: ExprFun<'db>,
        func_name: InternedText<'db>,
        func_ast: Option<(FunHead<'db>, Option<ModuleId<'db>>)>,
        expected: usize,
        actual: usize,
    ) -> TypeError {
        let (func_local_index, func_module_id) = func_ast
            .map(|(func_ast, mod_id)| (func_ast.local_index, mod_id))
            .unwrap_or((0, None));

        self.pending_diagnostics.push(PendingDiagnostic::ArityMismatch {
            call_expr_key: expr.key(),
            call_module_id: self.current_module_id,
            func_name,
            func_local_index,
            func_module_id,
            expected,
            actual,
        });
        TypeError::ArityMismatch { expected, actual }
    }

    /// F071: A destructuring pattern that does not fit the value it takes apart.
    ///
    /// Reported at the value, since a pattern has no span of its own.
    pub fn error_pattern_mismatch(&mut self, value: ExprFun<'db>, message: String, label: &str) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::PatternMismatch {
            expr_key: value.key(),
            module_id: self.current_module_id,
            message: InternedText::new(self.db, message.C()),
            label: InternedText::new(self.db, label.S()),
        });
        TypeError::PatternMismatch { message }
    }

    /// F046: Result destructuring requires error binding.
    pub fn error_result_requires_binding(&mut self, expr: ExprFun<'db>) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::ResultRequiresBinding {
            expr_key: expr.key(),
            module_id: self.current_module_id,
        });
        TypeError::ResultRequiresErrorBinding
    }

    /// Report a field or index projection that failed, and pass its error on.
    pub fn report_place_error(&mut self, site: crate::ErrorSite<'db>, error: TypeError) -> TypeError {
        // The message is the error's own; see `TypeError`'s `Display`.
        let (code, message, label, note) = match &error {
            TypeError::FieldNotFound { .. } => (
                FCode::NoSuchField,
                error.S(),
                S("no such field"),
                None,
            ),
            TypeError::ProjectionOnNonAggregate { .. } => (
                FCode::NoFields,
                error.S(),
                S("only a struct or a tuple has fields"),
                None,
            ),
            TypeError::FieldIndexOutOfBounds { .. } => (
                FCode::TupleIndexOutOfRange,
                error.S(),
                S("no such element"),
                None,
            ),
            TypeError::NonCopyFieldProjection { .. } => (
                FCode::NonCopyFieldRead,
                error.S(),
                S("this would move the field out"),
                Some(S("the field's type is not a copy type, so reading it would move it while the \
aggregate still holds it. Borrow it with `ref`, or clone it out with `@`.")),
            ),
            TypeError::NonCopyIndexProjection { .. } => (
                FCode::NonCopyElementRead,
                error.S(),
                S("this would move the element out"),
                Some(S("the element's type is not a copy type, so reading it would move it while the \
collection still holds it. Borrow it with `ref`, or clone it out with `@`.")),
            ),
            TypeError::ViewTypeMutBinding { .. } => (
                FCode::TensorViewMutated,
                error.S(),
                S("indexing a tensor of rank above one gives a view into it"),
                Some(S("a view shows part of the tensor it indexes, and writing it whole would \
replace the view rather than the elements it shows. Index down to single elements and write those.")),
            ),
            _ => unreachable!("not a projection error: {error:?}"),
        };
        self.push_coded(site, code, message, label, note);
        error
    }

    /// Report an error about a `set` statement's target, and pass it on.
    ///
    /// For the faults only a write has, which have no `TypeError` of their own
    /// to word them from.
    pub fn report_set_error(
        &mut self,
        stmt: &StmtSet<'db>,
        code: impl Code,
        message: String,
        label: &str,
        note: Option<&str>,
    ) -> TypeError {
        self.push_coded(ErrorSite::Set(stmt.local_index), code, message.C(), S(label), note.map(S));
        TypeError::DatalitError(message)
    }

    /// Report an import that names nothing. F002 for a missing function, F078
    /// for a missing module or rider.
    pub fn report_unresolved_import(&mut self, unresolved: &crate::UnresolvedImport) {
        let site = ErrorSite::Import(unresolved.local_index);
        let module = &unresolved.module;
        let error = match &unresolved.item {
            Some(item) => {
                self.push_coded(site, FCode::UndefinedFunction, fmt!("`{module}` has no function `{item}`"), S("no such function"), None);
                TypeError::UnresolvedName(fmt!("{module}.{item}"))
            }
            None => self.error_worded(
                site,
                FCode::NotRequired,
                fmt!("nothing named `{module}` is required to import from"),
                "no such module or rider",
                Some(S("an import names a module or rider required first, with `require module` or `require rider`")),
            ),
        };
        self.add_error(error);
    }

    /// Report a `require` refused where it is written.
    pub fn report_require_error(&mut self, error: &crate::RequireError) {
        use crate::RequireErrorKind as Kind;
        self.failed_aliases.insert(error.alias.C());
        let site = ErrorSite::Require(error.local_index);
        let (code, message, label, note) = match &error.kind {
            Kind::ModuleNotFound { path } => (
                FCode::RequireNotFound,
                fmt!("no module `{path}` to require"),
                S("no such module"),
                None,
            ),
            Kind::RiderNotFound { name } => (
                FCode::RequireNotFound,
                fmt!("no rider `{name}` to require"),
                S("no such rider"),
                None,
            ),
            Kind::Duplicate { what } => (
                FCode::RequiredTwice,
                fmt!("`{what}` is required twice"),
                S("required already, above"),
                None,
            ),
            Kind::AliasTaken { alias, first, path } => (
                FCode::AliasTaken,
                fmt!("`{alias}` already names `{first}`"),
                fmt!("`{path}` would be called through `{alias}` too"),
                Some(S("a module is called through the last part of its path, so two modules of one name cannot be required together")),
            ),
            Kind::RiderInScript { name } => (
                FCode::RiderInScript,
                fmt!("a script cannot require a rider, here `{name}`"),
                S("riders are required by modules"),
                Some(S("a rider's functions reach a script through a module of its package, which requires the rider")),
            ),
            Kind::Cycle { cycle } => {
                let target = &cycle[1];
                let path = cycle.iter().map(|p| fmt!("`{p}`")).collect::<Vec<_>>().join(" -> ");
                (
                    FCode::RequireCycle,
                    fmt!("requiring `{target}` makes a cycle"),
                    fmt!("{path}"),
                    Some(S("modules cannot require each other in a cycle; move what they share into a module each of them requires")),
                )
            }
        };
        self.push_coded(site, code, message.C(), label, note);
        self.add_error(TypeError::DatalitError(message));
    }

    /// The function a qualified call names, reporting the call if it names none.
    ///
    /// F078 when nothing is required under the alias, as for an import, with a
    /// word for the reader who wrote a value there expecting a method; F002 when
    /// the module or rider has no such function.
    pub fn lookup_qualified(
        &mut self,
        expr: ExprFun<'db>,
        alias: InternedText<'db>,
        name: InternedText<'db>,
    ) -> Result<crate::QualifiedFunction<'db>, TypeError> {
        let site = ErrorSite::Callee(expr.key());
        let module = alias.as_str(self.db);
        let item = name.as_str(self.db);
        if self.below.requires.contains(&alias) {
            return Err(self.error_worded(
                site,
                FCode::NotRequired,
                fmt!("nothing named `{module}` is required to call into"),
                "no such module or rider, yet",
                Some(declared_below_note(module)),
            ));
        }
        if let Some(found) = self.qualified.functions.iter().find(|f| f.alias == alias && f.name == name) {
            return Ok(found.C());
        }
        if self.qualified.aliases.contains(&alias) {
            self.push_coded(site, FCode::UndefinedFunction, fmt!("`{module}` has no function `{item}`"), S("no such function"), None);
            return Err(TypeError::UnresolvedName(fmt!("{module}.{item}")));
        }
        if self.failed_aliases.contains(module) {
            // Its `require` failed, and said so.
            return Err(TypeError::Worded { code: S(FCode::NotRequired.as_str()), message: fmt!("the `require` of `{module}` failed") });
        }
        let note = if self.variables.contains_key(&alias) {
            fmt!("`{module}` is a value here, and a value has no functions to call: pass it as an argument instead")
        } else {
            S("a qualified call names a module or rider required first, with `require module` or `require rider`")
        };
        Err(self.error_worded(
            site,
            FCode::NotRequired,
            fmt!("nothing named `{module}` is required to call into"),
            "no such module or rider",
            Some(note),
        ))
    }

    /// Report a diagnostic worded by the caller at `site`, and give the error
    /// that says the same.
    pub fn error_worded(
        &mut self,
        site: ErrorSite<'db>,
        code: impl Code,
        message: String,
        label: &str,
        note: Option<String>,
    ) -> TypeError {
        self.push_coded(site, code, message.C(), label.S(), note);
        TypeError::Worded { code: code.as_str().S(), message }
    }

    /// Report a diagnostic worded by the caller, at `site`.
    pub fn push_coded(
        &mut self,
        site: ErrorSite<'db>,
        code: impl Code,
        message: String,
        label: String,
        note: Option<String>,
    ) {
        self.pending_diagnostics.push(PendingDiagnostic::Coded {
            site,
            module_id: self.current_module_id,
            code: InternedText::new(self.db, code.as_str().S()),
            message: InternedText::new(self.db, message),
            label: InternedText::new(self.db, label),
            note: note.map(|n| InternedText::new(self.db, n)),
        });
    }

    /// A literal out of range for the type it is checked against.
    ///
    /// Coded and worded as datalit does it, with the range the type has.
    pub fn error_literal_out_of_range(
        &mut self,
        expr: ExprFun<'db>,
        hex: bool,
        ty: &datalove_datalit::tycheck::Type<'db>,
    ) -> TypeError {
        use datalove_datalit::tycheck::{hex_type_range_info, int_type_range_info, type_to_string};
        let ty_str = type_to_string(self.db, ty);
        let (message, (code, note)) = if hex {
            (fmt!("hex literal out of range for type {ty_str}"), hex_type_range_info(ty))
        } else {
            (fmt!("integer literal out of range for type {ty_str}"), int_type_range_info(ty))
        };
        self.pending_diagnostics.push(PendingDiagnostic::LiteralOutOfRange {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            code: InternedText::new(self.db, code.as_str().S()),
            message: InternedText::new(self.db, message),
            note: InternedText::new(self.db, note.S()),
        });
        TypeError::IntOutOfRange
    }

    /// T067: a duration literal too large for `duration` or `span`.
    pub fn error_temporal_out_of_range(
        &mut self,
        expr: ExprFun<'db>,
        ty: &datalove_datalit::tycheck::Type<'db>,
    ) -> TypeError {
        let ty_str = datalove_datalit::tycheck::type_to_string(self.db, ty);
        self.pending_diagnostics.push(PendingDiagnostic::LiteralOutOfRange {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            code: InternedText::new(self.db, TCode::TemporalOutOfRange.as_str().S()),
            message: InternedText::new(self.db, fmt!("duration literal out of range for type {ty_str}")),
            note: InternedText::new(self.db, fmt!("a `{ty_str}` holds no duration this long")),
        });
        TypeError::TemporalOutOfRange
    }

    pub fn error_invalid_operand_type(&mut self, expr: ExprFun<'db>, op: &str, ty: &str) -> TypeError {
        self.error_invalid_operand_type_because(expr, op, ty, None)
    }

    /// F026, with a note saying which part of the type is at fault.
    pub fn error_invalid_operand_type_because(
        &mut self,
        expr: ExprFun<'db>,
        op: &str,
        ty: &str,
        note: Option<&str>,
    ) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::InvalidOperandType {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            op: InternedText::new(self.db, op.S()),
            ty: InternedText::new(self.db, ty.S()),
            note: note.map(|n| InternedText::new(self.db, n.S())),
        });
        TypeError::InvalidOperandType {
            op: op.S(),
            ty: ty.S(),
        }
    }

    /// F048: Try operator type mismatch.
    pub fn error_try_type_mismatch(&mut self, expr: ExprFun<'db>, operator: &str, expected: Wrapper, actual: &str) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::TryTypeMismatch {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            operator: InternedText::new(self.db, operator.S()),
            expected: InternedText::new(self.db, expected.phrase().S()),
            actual: InternedText::new(self.db, actual.S()),
        });
        TypeError::TryTypeMismatch {
            operator: operator.S(),
            actual_type: actual.S(),
        }
    }

    /// F049: Try operator return type mismatch.
    ///
    /// `actual` is what the enclosing function returns, `None` where there is
    /// no function to return from.
    pub fn error_try_return_type_mismatch(&mut self, expr: ExprFun<'db>, operator: &str, expected: Wrapper, actual: Option<&str>) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::TryReturnTypeMismatch {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            operator: InternedText::new(self.db, operator.S()),
            expected: InternedText::new(self.db, expected.phrase().S()),
            actual: actual.map(|actual| InternedText::new(self.db, actual.S())),
        });
        TypeError::TryReturnTypeMismatch {
            operator: operator.S(),
            return_type: actual.map(S),
        }
    }

    /// Look up span for a datafun expression.
    pub fn get_span(&self, expr: ExprFun<'db>) -> Option<TextSpan> {
        self.spans.lookup(expr)
    }

    /// Emit all pending diagnostics using local spans.
    ///
    /// Called at the end of typechecking for non-module-graph paths.
    pub fn emit_pending_diagnostics(&self) {
        let span_lookup = crate::emit::LocalSpanLookup::new(&self.spans);
        crate::emit::emit_pending_diagnostics(self.db, &self.pending_diagnostics, &span_lookup);
    }

    /// F050: Break outside loop.
    pub fn error_break_outside_loop(&mut self, stmt: &StmtBreak) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::BreakOutsideLoop {
            local_index: stmt.local_index,
            module_id: self.current_module_id,
        });
        TypeError::BreakOutsideLoop
    }

    /// F051: Continue outside loop.
    pub fn error_continue_outside_loop(&mut self, stmt: &StmtContinue) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::ContinueOutsideLoop {
            local_index: stmt.local_index,
            module_id: self.current_module_id,
        });
        TypeError::ContinueOutsideLoop
    }

    /// F052: Void function cannot return a value.
    pub fn error_void_function_returns_value(&mut self, stmt: &StmtRet) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::VoidFunctionReturnsValue {
            local_index: stmt.local_index,
            module_id: self.current_module_id,
        });
        TypeError::VoidFunctionReturnsValue
    }

    /// F053: Non-void function requires return value.
    pub fn error_function_requires_return_value(&mut self, stmt: &StmtRet) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::FunctionRequiresReturnValue {
            local_index: stmt.local_index,
            module_id: self.current_module_id,
        });
        TypeError::FunctionRequiresReturnValue
    }

    /// F054: Undefined variable in set statement.
    pub fn error_undefined_variable_set(&mut self, stmt: &StmtSet, name: &str) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::UndefinedVariableSet {
            local_index: stmt.local_index,
            module_id: self.current_module_id,
            name: InternedText::new(self.db, name.S()),
        });
        TypeError::UndefinedVariable
    }

    /// F055: Cannot assign to immutable variable.
    pub fn error_variable_not_mutable(&mut self, stmt: &StmtSet, name: &str) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::VariableNotMutable {
            local_index: stmt.local_index,
            module_id: self.current_module_id,
            name: InternedText::new(self.db, name.S()),
        });
        TypeError::VariableNotMutable
    }

    /// F058: A const expression referenced a binding that is not itself const.
    pub fn error_non_const_in_const_expr(
        &mut self,
        expr: ExprFun<'db>,
        name: InternedText<'db>,
    ) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::NonConstInConstExpr {
            expr_key: expr.key(),
            module_id: self.current_module_id,
            name,
        });
        TypeError::NonConstInConstExpr(name.as_str(self.db).S())
    }

    /// F057: Call-site mode marker disagrees with the declared parameter mode.
    pub fn error_argument_mode_mismatch(
        &mut self,
        arg: ExprFun<'db>,
        param_idx: usize,
        expected: &str,
        found: &str,
    ) -> TypeError {
        self.pending_diagnostics.push(PendingDiagnostic::ArgumentModeMismatch {
            expr_key: arg.key(),
            module_id: self.current_module_id,
            expected: InternedText::new(self.db, expected.S()),
            found: InternedText::new(self.db, found.S()),
        });
        TypeError::ArgumentModeMismatch {
            param_idx,
            expected: expected.S(),
            found: found.S(),
        }
    }

    /// Check if we're at module top level (not inside a function).
    pub fn is_module_top_level(&self) -> bool {
        self.current_module_id.is_some() && self.expected_return_type.is_none()
    }

    /// Bind a name, replacing whatever it named, a const included.
    pub fn add_variable(&mut self, name: InternedText<'db>, ty: Type<'db>, is_mutable: bool) {
        let replaced = self.variables.insert(name, VarBinding { ty, is_mutable, is_const: false, top_const: None });
        self.scope_undo.push((name, replaced));
    }

    /// Add a function signature only (for imports where AST comes from another module).
    pub fn add_function(&mut self, name: InternedText<'db>, func_type: TypeFunction<'db>) {
        self.functions.insert(name, func_type);
    }

    /// Add a function with its AST (for local function definitions).
    pub fn add_function_with_ast(
        &mut self,
        name: InternedText<'db>,
        func_type: TypeFunction<'db>,
        func_ast: FunHead<'db>,
        module_id: Option<ModuleId<'db>>,
    ) {
        self.functions.insert(name, func_type);
        self.function_asts.insert(name, (func_ast, module_id));
    }

    /// Add an imported function with its resolved AST.
    pub fn add_imported_function(
        &mut self,
        name: InternedText<'db>,
        func_type: TypeFunction<'db>,
        func_ast: FunHead<'db>,
        source_module_id: ModuleId<'db>,
    ) {
        self.functions.insert(name, func_type);
        self.function_asts.insert(name, (func_ast, Some(source_module_id)));
    }

    /// Execute a closure in a new variable scope.
    ///
    /// Any variable added inside is not visible outside: leaving the scope
    /// undoes, newest first, every binding made since it was entered.
    pub fn with_scope<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let mark = self.scope_undo.len();
        let result = f(self);
        self.undo_bindings_to(mark);
        result
    }

    pub(crate) fn scope_undo_len(&self) -> usize {
        self.scope_undo.len()
    }

    /// Forget the bindings made since `mark` without undoing them, for a
    /// caller that restores `variables` wholesale.
    pub(crate) fn truncate_scope_undo(&mut self, mark: usize) {
        self.scope_undo.truncate(mark);
    }

    /// Put back what the bindings made since `mark` replaced.
    fn undo_bindings_to(&mut self, mark: usize) {
        while self.scope_undo.len() > mark {
            let (name, replaced) = self.scope_undo.pop().expect("longer than the mark");
            match replaced {
                Some(binding) => self.variables.insert(name, binding),
                None => self.variables.remove(&name),
            };
        }
    }

    pub fn lookup_variable(&self, name: InternedText<'db>) -> Option<Type<'db>> {
        self.note_asked(name);
        match self.variables.get(&name) {
            Some(binding) => {
                if let (Some(index), Some(fun)) = (binding.top_const, self.enclosing_fun) {
                    self.const_deps.borrow_mut().fun_consts.entry(fun).or_default().push(index);
                }
                Some(binding.ty.C())
            }
            None => self.inherited_variable(name).map(|(ty, _)| ty),
        }
    }

    pub fn lookup_variable_mutability(&self, name: InternedText<'db>) -> Option<bool> {
        self.note_asked(name);
        match self.variables.get(&name) {
            Some(binding) => Some(binding.is_mutable),
            None => self.inherited_variable(name).map(|(_, is_mutable)| is_mutable),
        }
    }

    pub fn lookup_function(&self, name: InternedText<'db>) -> Option<TypeFunction<'db>> {
        self.note_asked(name);
        match self.functions.get(&name) {
            Some(func_ty) => Some(*func_ty),
            None => self.inherited(name).and_then(|binding| binding.func),
        }
    }

    /// Record that something asked about `name`, found or not.
    pub(crate) fn note_asked(&self, name: InternedText<'db>) {
        if let Some(asked) = &self.uses {
            asked.borrow_mut().insert(name);
        }
    }

    /// Record every name asked about, for a script unit; see `uses`.
    pub(crate) fn record_uses(&mut self) {
        self.uses = Some(RefCell::default());
    }

    /// What the earlier script units left behind under `name`.
    fn inherited(&self, name: InternedText<'db>) -> Option<crate::ScriptBinding<'db>> {
        let inherited = self.inherited?;
        crate::api::binding_before(self.db, inherited.unit, inherited.env, name)
    }

    /// The type alias an earlier unit declared under `name`.
    pub(crate) fn inherited_type_alias(&self, name: InternedText<'db>) -> Option<Type<'db>> {
        let inherited = self.inherited?;
        self.note_asked(name);
        crate::api::type_alias_before(self.db, inherited.unit, inherited.env, name)
    }

    /// The variable an earlier unit left behind under `name`, if a body may see it.
    ///
    /// Inside a function body only a const may be named, for the reason
    /// [`TypeContext::in_function_body`] gives.
    fn inherited_variable(&self, name: InternedText<'db>) -> Option<(Type<'db>, bool)> {
        let binding = self.inherited(name)?;
        if self.in_function_body && !binding.is_const {
            return None;
        }
        binding.var
    }

    /// Every name asked of the environment, in order.
    ///
    /// Ordered because it is part of a memoized value and a `BTreeSet` of
    /// `InternedText` iterates by salsa id; sorting by text is what keeps it the
    /// same between runs. See the determinism section of salsa-patterns.md.
    pub fn uses(&self) -> Vec<InternedText<'db>> {
        let asked = self.uses.as_ref().expect("a script unit records what it asks");
        let mut names: Vec<InternedText<'db>> = asked.borrow().iter_unordered().copied().collect();
        names.sort_by(|a, b| a.as_str(self.db).cmp(b.as_str(self.db)));
        names
    }

    /// Add a type alias to the context.
    pub fn add_type_alias(&mut self, name: InternedText<'db>, ty: Type<'db>) {
        self.type_aliases.insert(name, ty);
    }

    /// Look up a type alias by name.
    pub fn lookup_type_alias(&self, name: InternedText<'db>) -> Option<Type<'db>> {
        self.type_aliases.get(&name).cloned()
    }

    /// Look up the resolved function AST by name.
    pub fn lookup_function_ast(&self, name: InternedText<'db>) -> Option<(FunHead<'db>, Option<ModuleId<'db>>)> {
        self.note_asked(name);
        match self.function_asts.get(&name) {
            Some(found) => Some(found.C()),
            None => self.inherited(name).and_then(|binding| binding.func_ast),
        }
    }

    /// Store resolved call target for a function call expression.
    pub fn store_call_target(
        &mut self,
        expr: ExprFun<'db>,
        call: &ExprFunctionCall<'db>,
        func: FunHead<'db>,
        module_id: Option<ModuleId<'db>>,
        type_args: Vec<datalove_datalit::tycheck::Type<'db>>,
    ) {
        if let Some(caller) = self.checking_inline
            && func.inline()
        {
            self.inline_calls.push((caller, func.key()));
        }
        {
            let deps = self.const_deps.get_mut();
            match (self.enclosing_fun, deps.current) {
                (Some(fun), _) => deps.fun_calls.entry(fun).or_default().push(func.key()),
                (None, Some(index)) => deps.consts[index as usize].calls.push(func.key()),
                (None, None) => {}
            }
        }
        self.call_targets.insert_call(
            expr,
            call,
            ResolvedCallTarget { func, module_id, type_args },
        );
    }

    /// Store the type for an expression.
    pub fn store_expr_type(&mut self, expr: ExprFun<'db>, ty: &Type<'db>) {
        self.expr_types.insert(expr, ty.C());
    }

    /// Synthesize the type of an expression.
    pub fn synthesize_expr(&mut self, expr: ExprFun<'db>) -> Result<Type<'db>, TypeError> {
        let ty = crate::synthesize::synthesize_expr(self, expr)?;
        self.store_expr_type(expr, &ty);
        Ok(ty)
    }

    /// Synthesize an expression's type leaving aside the hint written on it.
    ///
    /// See [`crate::synthesize::synthesize_unhinted`].
    pub fn synthesize_unhinted(&mut self, expr: ExprFun<'db>) -> Result<Type<'db>, TypeError> {
        let ty = crate::synthesize::synthesize_unhinted(self, expr)?;
        self.store_expr_type(expr, &ty);
        Ok(ty)
    }

    // ========================================================================
    // Comptime Support
    // ========================================================================

    /// Mark the name just bound as a const.
    ///
    /// A const whose value did not typecheck bound nothing, and there is
    /// nothing to mark.
    pub fn add_const_binding(&mut self, name: InternedText<'db>) {
        if let Some(binding) = self.variables.get_mut(&name) {
            binding.is_const = true;
        }
    }

    /// Check if a name is a const binding.
    ///
    /// Asked of what the name means here, so a `let` or a parameter that
    /// shadows a const is not one. A const declared by an earlier script unit
    /// counts, which is what lets a function body and a const expression name
    /// one across a unit boundary.
    pub fn is_const_binding(&self, name: InternedText<'db>) -> bool {
        match self.variables.get(&name) {
            Some(binding) => binding.is_const,
            None => self.inherited(name).is_some_and(|binding| binding.is_const),
        }
    }

    /// Seed context from a pre-computed name resolution.
    ///
    /// Populates type aliases, function signatures, and function ASTs from
    /// the memoized name resolution pass. This replaces the inline Pass 0/1
    /// collection in typecheck_module.
    pub fn seed_from_name_resolution(
        &mut self,
        name_resolution: &ModuleNameResolution<'db>,
        module_id: Option<ModuleId<'db>>,
    ) {
        for (name, ty) in name_resolution.type_aliases(self.db) {
            self.type_aliases.insert(*name, ty.C());
        }
        self.record_resolution_errors(name_resolution.errors(self.db), module_id);

        // Add function signatures with ASTs.
        // First build a map of ASTs for lookup.
        let ast_map: bct::lookup::LookupMap<bct::text::InternedText<'db>, FunHead<'db>> = name_resolution.function_asts(self.db)
            .iter()
            .map(|(name, ast)| (*name, ast.C()))
            .collect();

        for (name, func_type) in name_resolution.functions(self.db) {
            if let Some(func_ast) = ast_map.get(name).cloned() {
                self.add_function_with_ast(*name, *func_type, func_ast, module_id);
            } else {
                self.add_function(*name, *func_type);
            }
        }
    }

    /// Seed context from collected names (used by scripts).
    ///
    /// Take the errors name resolution found, and give a span to the ones
    /// that have somewhere to point.
    ///
    /// A signature that does not resolve leaves its function unregistered, so
    /// every call to it reports F002 as well. That one names a real symptom
    /// and no cause, which is why the cause is not left as a line in a list.
    fn record_resolution_errors(
        &mut self,
        errors: &[TypeError],
        module_id: Option<ModuleId<'db>>,
    ) {
        for error in errors {
            if let TypeError::CollectionKeyNotOrdered { param, position, fun_local_index } = error {
                self.pending_diagnostics.push(PendingDiagnostic::CollectionKeyNotOrdered {
                    local_index: *fun_local_index,
                    module_id,
                    param: InternedText::new(self.db, param.S()),
                    position: InternedText::new(self.db, position.S()),
                });
            }
            if let TypeError::DuplicateTypeAlias { name, local_index } = error {
                self.pending_diagnostics.push(PendingDiagnostic::DuplicateTypeAlias {
                    local_index: *local_index,
                    module_id,
                    name: InternedText::new(self.db, name.C()),
                });
            }
            if let TypeError::DuplicateFunction { name, fun_local_index } = error {
                self.pending_diagnostics.push(PendingDiagnostic::DuplicateFunction {
                    local_index: *fun_local_index,
                    module_id,
                    name: InternedText::new(self.db, name.C()),
                });
            }
            // Name resolution converts the type hints in signatures and in
            // alias definitions, so a name that resolves to nothing in one of
            // those is found here rather than while checking a body.
            if let TypeError::UnresolvedTypeAlias { name, local_index: Some(local_index) } = error {
                let name = InternedText::new(self.db, name.C());
                self.pending_diagnostics.push(PendingDiagnostic::UnresolvedTypeAlias {
                    local_index: *local_index,
                    module_id,
                    name,
                    below: self.type_aliases.contains_key(&name),
                });
            }
            if let TypeError::Rec(rec) = error {
                if let Some(local_index) = rec.local_index {
                    self.pending_diagnostics.push(PendingDiagnostic::Rec {
                        local_index,
                        module_id,
                        error: rec.C(),
                    });
                }
            }
            self.add_error(error.C());
        }
    }

    /// Like `seed_from_name_resolution` but takes `CollectedNames` directly
    /// instead of the tracked `ModuleNameResolution` struct.
    pub fn seed_from_collected_names(
        &mut self,
        collected: &CollectedNames<'db>,
        module_id: Option<ModuleId<'db>>,
    ) {
        for (name, ty) in &collected.type_aliases {
            self.type_aliases.insert(*name, ty.C());
        }
        self.record_resolution_errors(&collected.errors, module_id);

        // Add function signatures with ASTs.
        let ast_map: bct::lookup::LookupMap<bct::text::InternedText<'db>, FunHead<'db>> = collected.function_asts
            .iter()
            .map(|(name, ast)| (*name, ast.C()))
            .collect();

        for (name, func_type) in &collected.functions {
            if let Some(func_ast) = ast_map.get(name).cloned() {
                self.add_function_with_ast(*name, *func_type, func_ast, module_id);
            } else {
                self.add_function(*name, *func_type);
            }
        }
    }
}

impl<'db> TypeContext<'db> {
    /// Hold back what a scope's top level declares, before walking it.
    ///
    /// Called once the scope's names are seeded. Its type aliases move out of
    /// scope until their `type` is reached; its functions stay, being in scope
    /// throughout.
    pub fn declare_scope(&mut self, statements: &[Statement<'db>]) {
        for statement in statements {
            match statement {
                Statement::Const(stmt) => {
                    self.below.values.insert(stmt.name);
                }
                Statement::Let(stmt) => self.below.values.extend(stmt.binding.names()),
                Statement::Var(stmt) => self.below.values.extend(stmt.binding.names()),
                Statement::TypeAlias(stmt) => {
                    if let Some(ty) = self.type_aliases.remove(&stmt.name) {
                        self.below.type_aliases.insert(stmt.name, ty);
                    }
                }
                Statement::Require(StmtRequire::Module(req)) => {
                    self.below.requires.insert(req.module_alias);
                }
                Statement::Require(StmtRequire::Rider(req)) => {
                    self.below.requires.insert(req.name);
                }
                _ => {}
            }
        }
    }

    /// Bring an imported function into scope at the `import` that names it.
    pub fn import_below(
        &mut self,
        local_index: u32,
        name: InternedText<'db>,
        func: TypeFunction<'db>,
        ast: Option<FunHead<'db>>,
        module_id: Option<ModuleId<'db>>,
    ) {
        self.below.imports.push(ImportBelow { local_index, name, func, ast, module_id });
    }

    /// Bring what a top-level statement declares into scope, as the walk
    /// reaches it.
    ///
    /// A `const`, `let` or `var` is bound by checking it; here it only stops
    /// being below.
    pub fn reach(&mut self, statement: &Statement<'db>) {
        let deps = self.const_deps.get_mut();
        deps.current = None;
        match statement {
            Statement::Const(stmt) => {
                self.below.values.remove(&stmt.name);
                let is_data = matches!(self.expr(stmt.value).kind(), ExprFunKind::DataFile(_));
                let deps = self.const_deps.get_mut();
                deps.current = Some(deps.consts.len() as u32);
                deps.consts.push(TopConst { name: stmt.name, is_data, value: stmt.value, calls: Vec::new() });
            }
            Statement::Let(stmt) => {
                for name in stmt.binding.names() {
                    self.below.values.remove(&name);
                }
            }
            Statement::Var(stmt) => {
                for name in stmt.binding.names() {
                    self.below.values.remove(&name);
                }
            }
            Statement::TypeAlias(stmt) => {
                if let Some(ty) = self.below.type_aliases.remove(&stmt.name) {
                    self.type_aliases.insert(stmt.name, ty);
                }
            }
            Statement::Require(StmtRequire::Module(req)) => {
                self.below.requires.remove(&req.module_alias);
            }
            Statement::Require(StmtRequire::Rider(req)) => {
                self.below.requires.remove(&req.name);
            }
            Statement::Import(stmt) => self.reach_import(stmt),
            _ => {}
        }
    }

    /// F112: a second const of a name in one function body, module or
    /// script unit, in whichever of its blocks.
    pub(crate) fn report_const_declared_twice(&mut self, stmt: &StmtConst<'db>) {
        let name = stmt.name.as_str(self.db);
        let (label, note) = match self.enclosing_fun {
            Some(_) => (
                "a const is declared once in a function",
                fmt!("this holds across the function's blocks, so give each `{name}` a name of its own"),
            ),
            None => (
                "a const is declared once in a module or script unit",
                fmt!("this holds across its blocks; in a session a later unit may declare `{name}` again"),
            ),
        };
        let error = self.error_worded(
            ErrorSite::Expr(self.expr(stmt.value).key()),
            FCode::ConstDeclaredTwice,
            fmt!("const `{name}` is declared twice"),
            label,
            Some(note),
        );
        self.add_error(error);
    }

    fn reach_import(&mut self, stmt: &StmtImport<'db>) {
        let (reached, below): (Vec<_>, Vec<_>) = std::mem::take(&mut self.below.imports)
            .into_iter()
            .partition(|import| import.local_index == stmt.local_index);
        self.below.imports = below;
        if self.below.requires.contains(&stmt.module_name) {
            let module = stmt.module_name.as_str(self.db);
            let error = self.error_worded(
                ErrorSite::Import(stmt.local_index),
                FCode::NotRequired,
                fmt!("nothing named `{module}` is required to import from"),
                "no such module or rider, yet",
                Some(declared_below_note(module)),
            );
            self.add_error(error);
            return;
        }
        for import in reached {
            if let Some(ast) = import.ast {
                self.function_asts.insert(import.name, (ast, import.module_id));
            }
            self.functions.insert(import.name, import.func);
        }
    }
}

impl<'db> TypeContext<'db> {
    /// Mark the binding a top-level const just made with its place among them.
    ///
    /// Only the const the walk is at is top-level: one in a function body is
    /// checked with no current const.
    pub fn mark_top_const(&mut self, name: InternedText<'db>) {
        if self.enclosing_fun.is_some() {
            return;
        }
        let Some(index) = self.const_deps.get_mut().current else { return };
        if let Some(binding) = self.variables.get_mut(&name) {
            binding.top_const = Some(index);
        }
    }

    /// F089: a const that depends, through the functions it calls, on a const
    /// declared at or after it. And for each function a const reaches that
    /// names one of the scope's evaluated consts, the last of them: lowering
    /// has to lower it once that const has a value and before any const after
    /// it is evaluated. A function no const reaches can wait for them all.
    ///
    /// One search over the call graph for all the consts together, in source
    /// order. A function already searched from an earlier const named only
    /// consts above that one, so it is fine for every const after it too.
    pub fn check_const_deps(&mut self, statements: &[Statement<'db>]) -> Vec<(InternedText<'db>, u32)> {
        let local: bct::lookup::LookupSet<FunKey<'db>> = statements.iter()
            .filter_map(|statement| match statement {
                Statement::Fun(fun) => Some(fun.head().key()),
                _ => None,
            })
            .collect();
        let deps = std::mem::take(self.const_deps.get_mut());
        let mut searched: bct::lookup::LookupSet<FunKey<'db>> = bct::lookup::LookupSet::new();
        for (index, top) in deps.consts.iter().enumerate() {
            let index = index as u32;
            // How the search reached each function, to say so.
            let mut from: bct::lookup::LookupMap<FunKey<'db>, Option<FunKey<'db>>> = bct::lookup::LookupMap::new();
            let mut stack = Vec::new();
            for callee in &top.calls {
                if local.contains(callee) && !searched.contains(callee) && !from.contains_key(callee) {
                    from.insert(*callee, None);
                    stack.push(*callee);
                }
            }
            while let Some(fun) = stack.pop() {
                if !searched.insert(fun) {
                    continue;
                }
                let late = deps.fun_consts.get(&fun)
                    .and_then(|named| named.iter().copied().find(|named| *named >= index));
                if let Some(late) = late {
                    self.report_late_const(&deps, index, late, fun, &from);
                    break;
                }
                for callee in deps.fun_calls.get(&fun).into_iter().flatten() {
                    if local.contains(callee) && !searched.contains(callee) && !from.contains_key(callee) {
                        from.insert(*callee, Some(fun));
                        stack.push(*callee);
                    }
                }
            }
        }
        let mut needs: Vec<(InternedText<'db>, u32)> = deps.fun_consts.iter_unordered()
            .filter(|(fun, _)| searched.contains(*fun))
            .filter_map(|(fun, named)| {
                let last = named.iter().copied()
                    .filter(|index| !deps.consts[*index as usize].is_data)
                    .max()?;
                Some((fun.name, last))
            })
            .collect();
        needs.sort_by(|a, b| a.0.as_str(self.db).cmp(b.0.as_str(self.db)));
        needs
    }

    fn report_late_const(
        &mut self,
        deps: &ConstDeps<'db>,
        index: u32,
        late: u32,
        fun: FunKey<'db>,
        from: &bct::lookup::LookupMap<FunKey<'db>, Option<FunKey<'db>>>,
    ) {
        let db = self.db;
        let top = &deps.consts[index as usize];
        let name = top.name.as_str(db);
        let late_name = deps.consts[late as usize].name.as_str(db);
        let mut chain = vec![fun];
        while let Some(Some(caller)) = from.get(chain.last().expect("the chain starts at a function")) {
            chain.push(*caller);
        }
        chain.reverse();
        let mut path = fmt!("`{name}` calls `{}`", chain[0].name.as_str(db));
        for fun in &chain[1..] {
            path.push_str(&fmt!(", which calls `{}`", fun.name.as_str(db)));
        }
        path.push_str(&fmt!(", which names `{late_name}`"));
        let message = match late == index {
            true => fmt!("const `{name}` depends on itself"),
            false => fmt!("const `{name}` depends on `{late_name}`, which is declared after it"),
        };
        let error = self.error_worded(
            ErrorSite::Expr(self.expr(top.value).key()),
            FCode::ConstCycle,
            message,
            "evaluating this needs a const that has no value yet",
            Some(fmt!("{path}. A const may depend only on what is declared above it, \
including through the functions it calls.")),
        );
        self.add_error(error);
    }
}

/// Why a name declared at the top level is not in scope above its declaration.
pub(crate) fn declared_below_note(name: &str) -> String {
    fmt!("`{name}` is declared below. At the top level a name is in scope from where it \
is declared, and only a function is in scope throughout.")
}

/// Format a description of what the @ operator does for this conversion.
fn format_adapt_description<'db>(
    db: &'db dyn salsa::Database,
    from: &Type<'db>,
    to: &Type<'db>,
) -> String {
    use datalove_datafun_common::{type_to_string, types_equivalent_at_head};

    if types_equivalent_at_head(db, from, to) {
        "clone the value".S()
    } else {
        format!("convert from `{}` to `{}`", type_to_string(db, from), type_to_string(db, to))
    }
}
