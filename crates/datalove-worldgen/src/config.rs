//! Configuration for worldfile generation.
//!
//! A configuration is sizes, the features the generator may write, and the
//! weights of its choices. The default is everything the generator can write,
//! so that a new feature reaches every suite that generates programs; a suite
//! that cannot take one says so by leaving it out, as the formal tests list
//! what their model takes.
//!
//! What a seed makes is not kept across changes to the generator or to its
//! configuration. A suite that needs a seed to show something, such as a
//! default seed chosen to meet its floors, moves the seed when that changes.

use rmx::prelude::*;
use std::collections::BTreeSet;

use bct::random::SeededRng;
use datalove_datalit::ast_gen::AstGenConfig;

/// Something the generator may write or not, as a configuration says.
///
/// Each is a part of the language, or a way of showing or calling what was
/// generated, that some consumer cannot take. What every consumer takes is
/// always written, and is not here.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    /// A script statement acts on a binding an earlier one made: overwrites,
    /// updates, takes or revives it, or binds its name again. In a session
    /// the earlier statement is often in another unit, which is what the
    /// engine's reach has to follow.
    BindingAccess,
    /// A script item is an expression unit rather than a statement: a live
    /// binding's name, or an expression of a simple type. A worldfile written
    /// as one fragment leaves them out.
    ExpressionUnits,
    /// Generated code shows what it binds: a script statement `debuglog`s each
    /// binding it made, and a function each binding it still holds before it
    /// returns. What is not shown is not compared between engines.
    ObserveBindings,
    /// The script ends by calling each function it may import that it has
    /// not called yet, where it has the arguments to, so that the bodies run.
    CallEveryFunction,
    /// The script's top level may return early with an error, as a function
    /// returning a result may: a unit is checked as a function returning
    /// `!()`.
    FallibleScript,
    /// A module's function that is not imported, most often because one of
    /// its name already is, may be called qualified by its module's alias,
    /// `util_0.fn1(...)`. Every module names its functions `fn0`, `fn1` and so
    /// on, so without this the script reaches only the first module's.
    QualifiedCalls,
    /// The standard library's modules, whose functions are called qualified;
    /// see `std_lib`. How many is [`WorldGenConfig::std_modules`].
    StdModules,
    /// Intrinsics, `icall bitor_u32(a, b)`, called as any function of the
    /// type wanted.
    Intrinsics,
    /// The wrapping and saturating operators on fixed integers, `+%` and `+|`
    /// and their siblings and prefix `-%` and `-|`, in bodies and in generics
    /// over `T is fixedint`.
    WrapSat,
    /// A `set` updating its place with an operator, `set x += v`, in every
    /// family the place's type takes.
    CompoundSet,
    /// A `set` through a field or an index, `set v.0 = x`, `set l[i]? = x`,
    /// `set m[k] = x`, and a `let` reading an element of a collection in
    /// scope, `let x: T = l[i]?`.
    PlaceSteps,
    /// A `let` or a `var` taking its value apart: a tuple, a struct, a term
    /// or an atom.
    Destructure,
    /// A `let` without its type, inferred from a call or a hinted value.
    UntypedLet,
    /// A `var` declared without a value, given one by a `set` after it.
    UninitVar,
    /// `inline` functions.
    Inline,
    /// `const` parameters, whose argument names a const binding.
    ConstParams,
    /// A module's function whose parameters are all `in` recursing on a last
    /// parameter, `fuel: int`.
    Recursion,
    /// Integer literals in hex, `0xFF`.
    Hex,
    /// Recursive types, `rec R ...`.
    RecTypes,
    /// A `loop` counting its rounds and breaking after a few, rather than at
    /// the end of its first, which is as far as the osr engine's threshold
    /// has to be passed for it to enter one.
    CountedLoops,
    /// The temporal types, `date` through `span`, among the types picked, and
    /// their literals among the values. The formal tests leave it out: the
    /// Lean model has no temporal types.
    Temporal,
}

impl Feature {
    /// Every feature.
    pub const ALL: &[Feature] = &[
        Feature::BindingAccess,
        Feature::ExpressionUnits,
        Feature::ObserveBindings,
        Feature::CallEveryFunction,
        Feature::FallibleScript,
        Feature::QualifiedCalls,
        Feature::StdModules,
        Feature::Intrinsics,
        Feature::WrapSat,
        Feature::CompoundSet,
        Feature::PlaceSteps,
        Feature::Destructure,
        Feature::UntypedLet,
        Feature::UninitVar,
        Feature::Inline,
        Feature::ConstParams,
        Feature::Recursion,
        Feature::Hex,
        Feature::RecTypes,
        Feature::CountedLoops,
        Feature::Temporal,
    ];
}

/// Configuration for worldfile generation.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct WorldGenConfig {
    /// What the generator may write beyond what it always does.
    pub features: BTreeSet<Feature>,

    /// Whether a worldfile's script is one fragment rather than a section
    /// for each unit. The AOT backends take only one fragment. A session is
    /// cut into units either way.
    pub one_fragment: bool,

    /// Number of modules to generate (min, max).
    pub module_count: (usize, usize),

    /// Number of functions per module (min, max).
    pub functions_per_module: (usize, usize),

    /// Number of statements per function (min, max).
    pub statements_per_function: (usize, usize),

    /// Number of generic functions per module (min, max).
    pub generics_per_module: (usize, usize),

    /// Number of type aliases per module (min, max).
    pub type_aliases_per_module: (usize, usize),

    /// Number of enums per module (min, max). An enum is what a `match` takes
    /// apart, and it has to be named for the match to name its variants.
    pub enums_per_module: (usize, usize),

    /// Number of consts per module (min, max).
    pub consts_per_module: (usize, usize),

    /// Number of statements in script (min, max).
    pub script_statements: (usize, usize),

    /// How many of the standard library's modules a script calls into, with
    /// [`Feature::StdModules`]; each generated module calls into one half the
    /// time.
    pub std_modules: (u32, u32),

    /// Maximum nesting depth for control flow.
    pub max_control_flow_depth: usize,

    /// Probability of a statement calling a generic function (0-100 percent).
    pub generic_call_probability: u32,

    /// Probability of binding a const in a body, or of naming one where one
    /// has the wanted type.
    pub const_probability: u32,

    /// Probability of writing a `match` where there is something to match on.
    pub match_probability: u32,

    /// Probability of [`Feature::BindingAccess`] for a script statement.
    pub binding_access_probability: u32,

    /// Probability of [`Feature::ExpressionUnits`] for a script item.
    pub expression_unit_probability: u32,

    /// Probability of [`Feature::Destructure`] for a `let` or a `var`.
    pub destructure_probability: u32,

    /// Probability of [`Feature::UntypedLet`] for a `let`.
    pub untyped_let_probability: u32,

    /// Probability of [`Feature::UninitVar`] for a `var`.
    pub uninit_var_probability: u32,

    /// Probability of [`Feature::Inline`] for a function that does not
    /// recurse.
    pub inline_probability: u32,

    /// Probability of [`Feature::ConstParams`] for a parameter.
    pub const_param_probability: u32,

    /// Probability of [`Feature::Recursion`] for a module's function whose
    /// parameters are all `in`. It returns early unless its fuel is between
    /// 1 and [`MAX_FUEL`](crate::gen_function::MAX_FUEL), and calls itself
    /// once, at its top level, with one less.
    pub recursion_probability: u32,

    /// Probability of [`Feature::Hex`] for a literal of `int`, an unsigned
    /// fixed-width type or `index`, of a value small or anywhere in the
    /// type's range.
    pub hex_probability: u32,

    /// Probability of [`Feature::RecTypes`] for a type the generator picks.
    pub rec_probability: u32,

    /// Probability of generating an if statement (0-100 percent).
    pub if_probability: u32,

    /// Probability of generating a loop statement (0-100 percent).
    pub loop_probability: u32,

    /// Probability that a loop body goes back round early, under a guard.
    pub continue_probability: u32,

    /// Probability of [`Feature::CountedLoops`] for a `loop`.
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

    /// Probability of generating an arithmetic expression (0-100 percent).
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

    /// Whether the generator may write `feature`.
    pub fn has(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }

    /// Whether the generator may write `feature`, and a roll of `pct` says
    /// to, here.
    ///
    /// The roll is made only where the feature is on.
    pub fn roll(&self, rng: &mut SeededRng, feature: Feature, pct: u32) -> bool {
        self.has(feature) && self.check_probability(rng, pct)
    }

    /// Everything the generator can write and show, with each world's script
    /// cut into units. The default.
    pub fn everything() -> WorldGenConfig {
        WorldGenConfig::with_features(Feature::ALL)
    }

    /// The default sizes and weights, with only `features`.
    pub fn with_features(features: &[Feature]) -> WorldGenConfig {
        let mut type_config = AstGenConfig::default();
        // Use small non-negative numbers for predictable behavior.
        type_config.numeric_strategy = datalove_datalit::ast_gen::NumericStrategy::SmallNonNegative;
        // Reduce depth for simpler types.
        type_config.max_depth = 2;
        // Smaller collections.
        type_config.max_collection_size = 3;
        if !features.contains(&Feature::Temporal) {
            type_config.type_weights.temporal_type = 0;
        }

        WorldGenConfig {
            features: features.iter().copied().collect(),
            one_fragment: false,
            module_count: (1, 3),
            functions_per_module: (1, 3),
            statements_per_function: (1, 5),
            generics_per_module: (1, 3),
            type_aliases_per_module: (0, 2),
            enums_per_module: (1, 2),
            consts_per_module: (0, 2),
            script_statements: (4, 12),
            std_modules: (1, 3),
            max_control_flow_depth: 2,
            generic_call_probability: 35,
            const_probability: 30,
            match_probability: 40,
            binding_access_probability: 25,
            expression_unit_probability: 15,
            destructure_probability: 10,
            untyped_let_probability: 10,
            uninit_var_probability: 15,
            inline_probability: 15,
            const_param_probability: 10,
            recursion_probability: 30,
            hex_probability: 15,
            rec_probability: 8,
            if_probability: 30,
            loop_probability: 20,
            continue_probability: 40,
            counted_loop_probability: 70,
            if_binding_probability: 40,
            for_probability: 15,
            param_mode_probability: 35,
            projection_probability: 40,
            fallible_return_probability: 35,
            type_alias_usage_probability: 30,
            function_call_probability: 30,
            arithmetic_probability: 50,
            debuglog_probability: 20,
            type_config,
        }
    }

    /// The same, without `features`.
    pub fn without(mut self, features: &[Feature]) -> WorldGenConfig {
        for feature in features {
            self.features.remove(feature);
        }
        if !self.has(Feature::Temporal) {
            self.type_config.type_weights.temporal_type = 0;
        }
        self
    }
}

impl Default for WorldGenConfig {
    fn default() -> Self {
        WorldGenConfig::everything()
    }
}
