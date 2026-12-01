//! Configuration for worldfile generation.

use rmx::prelude::*;

use bct::random::SeededRng;
use datalove_datalit::ast_gen::AstGenConfig;

/// Configuration for worldfile generation.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct WorldGenConfig {
    /// Number of modules to generate (min, max).
    pub module_count: (usize, usize),

    /// Number of functions per module (min, max).
    pub functions_per_module: (usize, usize),

    /// Number of statements per function (min, max).
    pub statements_per_function: (usize, usize),

    /// Number of generic functions per module (min, max).
    pub generics_per_module: (usize, usize),

    /// Probability of a statement calling a generic function (0-100 percent).
    pub generic_call_probability: u32,

    /// Number of type aliases per module (min, max).
    pub type_aliases_per_module: (usize, usize),

    /// Number of enums per module (min, max). An enum is what a `match` takes
    /// apart, and it has to be named for the match to name its variants.
    pub enums_per_module: (usize, usize),

    /// Number of consts per module (min, max).
    pub consts_per_module: (usize, usize),

    /// Probability of binding a const in a body, or of naming one where one
    /// has the wanted type.
    pub const_probability: u32,

    /// Probability of writing a `match` where there is something to match on.
    pub match_probability: u32,

    /// Number of statements in script (min, max).
    pub script_statements: (usize, usize),

    /// Probability that a script statement acts on a binding an earlier
    /// statement made: overwrites, updates, takes or revives it, or binds
    /// its name again. In a session the earlier statement is often in
    /// another unit, which is what the engine's reach has to follow. Zero
    /// draws nothing, so it leaves the rest of what a seed makes alone.
    pub binding_access_probability: u32,

    /// Probability that a script item is an expression unit rather than a
    /// statement: a live binding's name, or an expression of a simple type.
    /// Each is a unit of its own; a worldfile written as one fragment leaves
    /// them out. Zero draws nothing.
    pub expression_unit_probability: u32,

    /// Whether generated code shows what it binds: a script statement
    /// `debuglog`s each binding it made, and a function each binding it
    /// still holds before it returns. What is not shown is not compared
    /// between engines. Off draws nothing.
    pub observe_bindings: bool,

    /// Whether the script ends by calling each function it may import that
    /// it has not called yet, where it has the arguments to, so that the
    /// bodies run. Off draws nothing.
    pub call_every_function: bool,

    /// Whether the script's top level may return early with an error, as a
    /// function returning a result may: checked arithmetic, fallible
    /// indexing and unwrapping with `!`. A unit is checked as a function
    /// returning `!()`, so it can. Off draws nothing.
    pub fallible_script: bool,

    /// Whether a module's function that is not imported, most often because
    /// a function of its name already is, may be called qualified by its
    /// module's alias, `util_0.fn1(...)`, from the script and from the
    /// modules that require its module. Every module names its functions
    /// `fn0`, `fn1` and so on, so without this the script reaches only the
    /// first module's. Off draws nothing.
    pub qualified_calls: bool,

    /// Whether expressions read the bindings in scope, a function's
    /// parameters among them, more often than they write literals, so that
    /// what a body computes depends on what it was called with and is not
    /// all folded at compile time. A binding is read twice as often, a copy
    /// one read is not counted as moved, and an operand of float arithmetic
    /// may be one, as an operand of bigint arithmetic already may. Off draws
    /// nothing.
    pub compute_from_variables: bool,

    /// Whether a fixed-width integer may be computed with the wrapping and
    /// saturating operators, `+%` and `+|` and their siblings and prefix `-%`
    /// and `-|`. They cannot fail, so unlike the checked forms they are open
    /// to a body whatever it returns. Off draws nothing.
    pub wrap_sat_arithmetic: bool,

    /// Whether a `set` may update its place with an operator, `set x += v`,
    /// in every family the place's type takes: bare on floats and `int`,
    /// wrapping and saturating on fixed integers, and checked and optional
    /// where the enclosing function returns a result or an option. Off draws
    /// nothing.
    pub compound_set: bool,

    /// Whether a `set` may write through a field or an index of a binding,
    /// `set v.0 = x`, `set l[i]? = x`, `set m[k] = x`, and a `let` may read
    /// an element of a collection in scope, `let x: T = l[i]?`. Off draws
    /// nothing.
    pub place_steps: bool,

    /// The chance a `let` or a `var` takes its value apart: a tuple, a
    /// struct, a term or, for a `let`, an atom. Zero draws nothing.
    pub destructure_probability: u32,

    /// The chance a `let` is written without its type, which is then
    /// inferred from a call or a hinted value. Zero draws nothing.
    pub untyped_let_probability: u32,

    /// The chance a `var` is declared without a value and given one by a
    /// `set` after, sometimes in both branches of an `if`. Zero draws
    /// nothing.
    pub uninit_var_probability: u32,

    /// The chance a function that does not recurse is `inline`.
    /// Zero draws nothing.
    pub inline_probability: u32,

    /// The chance a parameter of a function is a `const` one,
    /// whose argument has to name a const binding. Zero draws nothing.
    pub const_param_probability: u32,

    /// The chance a module's function whose parameters are all `in` recurses.
    ///
    /// It does so by a last parameter, `fuel: int`: the body returns early
    /// unless it is between 1 and [`MAX_FUEL`](crate::gen_function::MAX_FUEL),
    /// and calls itself once, at its top level, with one less. Zero draws
    /// nothing.
    pub recursion_probability: u32,

    /// The chance a literal of `int`, an unsigned fixed-width type or
    /// `index` is written in hex, `0xFF`, of a value small or anywhere in
    /// the type's range. Zero draws nothing.
    pub hex_probability: u32,

    /// How many of the standard library's modules a script calls into, from
    /// `std_modules.0` to `std_modules.1`; where it is more than none, each
    /// generated module calls into one half the time. Their functions are
    /// called qualified; see `std_lib`. `(0, 0)` draws nothing.
    pub std_modules: (u32, u32),

    /// Whether the script and the modules may call intrinsics, `icall
    /// add_wrapping_u32(a, b)`, as any function of the type wanted. Off
    /// draws nothing.
    pub intrinsic_calls: bool,

    /// The chance a type the generator picks is a recursive one, `rec R
    /// ...`, of one of the shapes `gen_rec_type` writes. Zero draws nothing.
    pub rec_probability: u32,

    /// Whether a worldfile's script is one fragment rather than a section
    /// for each unit. The AOT backends take only one fragment. A session is
    /// cut into units either way.
    pub one_fragment: bool,

    /// Maximum nesting depth for control flow.
    pub max_control_flow_depth: usize,

    /// Probability of generating an if statement (0-100 percent).
    pub if_probability: u32,

    /// Probability of generating a loop statement (0-100 percent).
    pub loop_probability: u32,

    /// Probability that a loop body goes back round early, under a guard.
    pub continue_probability: u32,

    /// Probability that a `loop` counts its rounds and breaks after a few,
    /// rather than at the end of its first, which is as far as the osr
    /// engine's threshold has to be passed for it to enter one. Zero draws
    /// nothing.
    pub counted_loop_probability: u32,

    /// Probability that an `if` destructures an option or a result rather than
    /// testing a condition, where there is one in scope to destructure.
    pub if_binding_probability: u32,

    /// Probability that a statement is a `for` over a collection in scope,
    /// where there is one.
    pub for_probability: u32,

    /// Probability that a parameter is passed by something other than `in`
    /// (0-100 percent). Which of the other three is then chosen evenly.
    pub param_mode_probability: u32,

    /// Probability of reaching for a field of something in scope, or an
    /// element of a collection in scope, where one has the wanted type.
    pub projection_probability: u32,

    /// Probability that a function's return type is an option or a result
    /// over what it would otherwise have been. What a function returns is what
    /// says whether its body may write anything that early-returns.
    pub fallible_return_probability: u32,

    /// Probability of using a type alias instead of a structural type (0-100 percent).
    pub type_alias_usage_probability: u32,

    /// Probability of calling another function instead of a literal (0-100 percent).
    pub function_call_probability: u32,

    /// Probability of generating an arithmetic expression for floats/bigints (0-100 percent).
    pub arithmetic_probability: u32,

    /// Probability of generating a debuglog statement (0-100 percent).
    pub debuglog_probability: u32,

    /// Configuration for datalit expression generation.
    pub type_config: AstGenConfig,
}

impl WorldGenConfig {
    /// Check probability as bool using rng.
    pub fn check_probability(&self, rng: &mut SeededRng, pct: u32) -> bool {
        rng.random_range(0..100) < pct
    }

    /// The configuration `worldgen_engine_tests` runs on every engine, which
    /// `coverage_tests` measures: everything the generator can write and
    /// show, with each world's script cut into units.
    pub fn engines() -> WorldGenConfig {
        WorldGenConfig {
            expression_unit_probability: 15,
            counted_loop_probability: 70,
            loop_probability: 20,
            observe_bindings: true,
            call_every_function: true,
            fallible_script: true,
            qualified_calls: true,
            compute_from_variables: true,
            wrap_sat_arithmetic: true,
            compound_set: true,
            place_steps: true,
            destructure_probability: 10,
            untyped_let_probability: 10,
            uninit_var_probability: 15,
            inline_probability: 15,
            const_param_probability: 10,
            recursion_probability: 30,
            binding_access_probability: 25,
            hex_probability: 15,
            std_modules: (1, 3),
            intrinsic_calls: true,
            rec_probability: 8,
            script_statements: (4, 12),
            arithmetic_probability: 50,
            ..WorldGenConfig::default()
        }
    }

    /// How likely an expression is to read a binding where it could.
    pub fn variable_odds(&self) -> f64 {
        match self.compute_from_variables {
            true => 0.8,
            false => 0.4,
        }
    }
}

impl Default for WorldGenConfig {
    fn default() -> Self {
        let mut type_config = AstGenConfig::default();
        // Use small non-negative numbers for predictable behavior.
        type_config.numeric_strategy = datalove_datalit::ast_gen::NumericStrategy::SmallNonNegative;
        // Reduce depth for simpler types.
        type_config.max_depth = 2;
        // Smaller collections.
        type_config.max_collection_size = 3;

        WorldGenConfig {
            module_count: (1, 3),
            functions_per_module: (1, 3),
            statements_per_function: (1, 5),
            generics_per_module: (1, 3),
            generic_call_probability: 35,
            type_aliases_per_module: (0, 2),
            enums_per_module: (1, 2),
            consts_per_module: (0, 2),
            const_probability: 30,
            match_probability: 40,
            script_statements: (1, 5),
            binding_access_probability: 0,
            expression_unit_probability: 0,
            one_fragment: false,
            observe_bindings: false,
            call_every_function: false,
            fallible_script: false,
            qualified_calls: false,
            compute_from_variables: false,
            wrap_sat_arithmetic: false,
            compound_set: false,
            place_steps: false,
            destructure_probability: 0,
            untyped_let_probability: 0,
            uninit_var_probability: 0,
            inline_probability: 0,
            const_param_probability: 0,
            recursion_probability: 0,
            hex_probability: 0,
            std_modules: (0, 0),
            intrinsic_calls: false,
            rec_probability: 0,
            max_control_flow_depth: 2,
            if_probability: 30,
            loop_probability: 20,
            continue_probability: 40,
            counted_loop_probability: 0,
            if_binding_probability: 40,
            for_probability: 15,
            param_mode_probability: 35,
            projection_probability: 40,
            fallible_return_probability: 35,
            type_alias_usage_probability: 30,
            function_call_probability: 30,
            arithmetic_probability: 30,
            debuglog_probability: 20,
            type_config,
        }
    }
}
