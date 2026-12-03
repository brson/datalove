//! Module generation.

use rmx::prelude::*;
use bct::random::SeededRng;
use bct::lookup::LookupSet;
use crate::config::{Feature, WorldGenConfig};
use datalove_datalit::ast::TypeHint;
use crate::context::{GenContext, ModuleInfo, TypeAlias, FunctionSig, Param, ParamMode};
use crate::gen_type::{gen_type_alias, format_type_alias};
use crate::gen_function::{gen_function_signature, gen_function};
use crate::gen_generic::{GenericSig, Shape, WrapSatForm, gen_generic_function};

/// Generate a module name.
fn gen_module_name(rng: &mut SeededRng, index: usize) -> String {
    let prefixes = ["util", "core", "data", "math", "str", "io"];
    let prefix = prefixes[rng.random_range(0..prefixes.len())];
    format!("{}_{}", prefix, index)
}

/// Plan the module graph (DAG of dependencies).
pub fn plan_module_graph<'db>(
    rng: &mut SeededRng,
    config: &WorldGenConfig,
) -> Vec<ModuleInfo<'db>> {
    let module_count = rng.random_range(config.module_count.0..=config.module_count.1);
    let mut modules = Vec::new();

    for i in 0..module_count {
        let module_name = gen_module_name(rng, i);
        modules.push(ModuleInfo {
            library: "local".S(),
            package: "gen".S(),
            module: module_name,
            functions: Vec::new(),
            type_aliases: Vec::new(),
            enums: Vec::new(),
            consts: Vec::new(),
            generics: Vec::new(),
        });
    }

    modules
}

/// Generate type alias definitions for a module.
pub fn gen_module_type_aliases<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
) -> Vec<TypeAlias<'db>> {
    let count = rng.random_range(config.type_aliases_per_module.0..=config.type_aliases_per_module.1);
    let mut aliases = Vec::new();

    for i in 0..count {
        let name = format!("Type{}", i);
        let (_, type_hint) = gen_type_alias(db, rng, &name, config);
        aliases.push(TypeAlias {
            name,
            type_hint,
        });
    }

    aliases
}

/// Generate function signatures for a module (first pass).
pub fn gen_module_function_sigs<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    config: &WorldGenConfig,
) -> Vec<FunctionSig<'db>> {
    let count = rng.random_range(config.functions_per_module.0..=config.functions_per_module.1);
    let mut sigs = Vec::new();

    for i in 0..count {
        let name = format!("fn{}", i);
        let mut sig = gen_function_signature(db, rng, &name, config);
        // Only where every parameter is `in`, which the self-call can always
        // pass; a `ref`, a `mut` or an `out` wants a binding the body may
        // have moved by then.
        if sig.params.iter().all(|p| p.mode == ParamMode::In)
            && config.roll(rng, Feature::Recursion, config.recursion_probability)
        {
            sig.params.push(Param { name: "fuel".S(), type_hint: TypeHint::Int, mode: ParamMode::In });
        }
        sigs.push(sig);
    }

    sigs
}

/// Choose the generic functions a module defines.
///
/// Named apart from the ordinary ones so that a call site can tell them apart
/// without looking at a signature: a generic is called by picking types for
/// its parameters first, which is not how the others are reached.
pub fn gen_module_generic_sigs(
    rng: &mut SeededRng,
    config: &WorldGenConfig,
    module_index: usize,
) -> Vec<GenericSig> {
    let count = rng.random_range(config.generics_per_module.0..=config.generics_per_module.1);
    // The wrapping and saturating shapes take one slot between them, where
    // they are on, so as not to crowd out the rest.
    let slots = Shape::all().len() + usize::from(config.has(Feature::WrapSat));
    (0..count)
        .map(|i| GenericSig {
            // Named by module as well as by index. A module may import one of
            // these and define its own, and two of the same name is an error
            // rather than a shadowing.
            name: format!("gen{}_{}", module_index, i),
            shape: match rng.random_range(0..slots) {
                at if at < Shape::all().len() => Shape::all()[at],
                _ => Shape::WrapSat(WrapSatForm::pick(rng, config.has(Feature::CompoundSet))),
            },
        })
        .collect()
}

/// Generate a complete module.
pub fn gen_module<'db>(
    db: &'db dyn salsa::Database,
    rng: &mut SeededRng,
    info: &ModuleInfo<'db>,
    config: &WorldGenConfig,
    prior_modules: &[ModuleInfo<'db>],
) -> String {
    let mut lines = Vec::new();

    // Generate require/import for prior modules.
    //
    // A name is imported once: two modules may export the same one, and a
    // second import under a name already bound is an error rather than a
    // shadowing. Nor is a name this module defines a function by imported,
    // which is an error too: every module names its functions `fn0`, `fn1`
    // and so on.
    let mut imported_names: LookupSet<String> = info.functions.iter().map(|f| f.name.C())
        .chain(info.generics.iter().map(|g| g.name.C()))
        .collect();
    let mut imported_generics: Vec<GenericSig> = Vec::new();
    for prior in prior_modules {
        if !prior.functions.is_empty() && rng.random_bool(0.5) {
            lines.push(format!("require module {}", prior.path()));

            // Import some functions.
            for func in &prior.functions {
                if rng.random_bool(0.7) && imported_names.insert(func.name.C()) {
                    lines.push(format!("import {}.{}", prior.alias(), func.name));
                }
            }
            for sig in &prior.generics {
                if rng.random_bool(0.7) && imported_names.insert(sig.name.C()) {
                    lines.push(format!("import {}.{}", prior.alias(), sig.name));
                    imported_generics.push(sig.C());
                }
            }
            lines.push(String::new());
        }
    }

    // One of the standard library's modules half the time, whose functions
    // are called qualified.
    let std_modules = crate::std_lib::std_modules(config);
    let mut std_functions = Vec::new();
    if config.has(Feature::StdModules) && rng.random_bool(0.5) {
        for module in crate::gen_script::pick_std_modules(rng, &std_modules, 1) {
            lines.push(format!("require module {}", module.path()));
            lines.push(String::new());
            std_functions.extend(module.functions.iter().map(|f| f.qualified(module.alias())));
        }
    }

    // Build module context.
    let mut ctx = GenContext::new();
    ctx.imported_functions.extend(std_functions);
    if config.has(Feature::Intrinsics) {
        ctx.imported_functions.extend(crate::std_lib::intrinsic_functions());
    }
    ctx.type_aliases = info.type_aliases.C();
    ctx.functions = info.functions.C();

    // Add imported functions from prior modules.
    for prior in prior_modules {
        for func in &prior.functions {
            // Check if we imported it.
            let import_line = format!("import {}.{}", prior.alias(), func.name);
            if lines.contains(&import_line) {
                ctx.imported_functions.push(func.C());
            } else if config.has(Feature::QualifiedCalls) && lines.contains(&format!("require module {}", prior.path())) {
                ctx.imported_functions.push(func.qualified(prior.alias()));
            }
        }
    }

    // Generate type alias statements.
    for alias in &info.type_aliases {
        lines.push(format_type_alias(db, &alias.name, alias.type_hint.C()));
    }
    if !info.type_aliases.is_empty() {
        lines.push(String::new());
    }

    // Const declarations, which every function below may name whether or not
    // it is written above them. Bound to literals, since a const may name only
    // other consts and a call could close a cycle with a function that names
    // one.
    ctx.consts = info.consts.C();
    for def in &info.consts {
        lines.push(crate::gen_const::format_const(db, rng, def, config));
        lines.push(String::new());
    }

    // Enum declarations, which the functions below match over.
    ctx.enums = info.enums.C();
    for def in &info.enums {
        lines.push(crate::gen_enum::format_enum(db, def));
        lines.push(String::new());
    }

    // Generic definitions first, so that the functions below may call them.
    // They call nothing themselves, so there is no recursion to prevent.
    ctx.generic_functions = info.generics.C();
    ctx.generic_functions.extend(imported_generics);
    for sig in &info.generics {
        lines.push(gen_generic_function(&sig.name, sig.shape));
        lines.push(String::new());
    }

    // Generate function definitions.
    // Set max_callable_function_index to prevent mutual recursion:
    // when generating fn2's body, only fn0 and fn1 can be called (not fn2 or fn3+).
    for (idx, sig) in info.functions.iter().enumerate() {
        ctx.max_callable_function_index = Some(idx);
        let func_def = gen_function(db, rng, sig, config, &ctx);
        lines.push(func_def);
        lines.push(String::new());
    }

    // Remove trailing empty line.
    while lines.last().map(|s| s.is_empty()).unwrap_or(false) {
        lines.pop();
    }

    lines.join("\n")
}
