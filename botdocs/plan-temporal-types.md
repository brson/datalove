# Temporal Types

A design for six date and time types in datalit and Datafun, and the cheapest
way to carry them through the compiler. Written December 2026 in response to
`mandocs/drafts/temporal-types.md`, building on
[the research survey](research/research-temporal-types.md). Phases 1 to 5
were implemented the same month, as an experiment; see
[As built](#as-built). Phase 6, coverage, is not done.

## Contents

- [The problem](#the-problem)
- [The design in brief](#the-design-in-brief)
- [What a primitive type costs](#what-a-primitive-type-costs)
- [A term over a tuple](#a-term-over-a-tuple)
- [Layouts and the order they sort in](#layouts-and-the-order-they-sort-in)
- [Literals](#literals)
- [Duration and span literals](#duration-and-span-literals)
- [Equality](#equality)
- [Operations in the rider](#operations-in-the-rider)
- [What must change, and what can wait](#what-must-change-and-what-can-wait)
- [Phases](#phases)
- [Open questions](#open-questions)
- [As built](#as-built)

## The problem

The draft asks for `date`, `time`, `datetime`, `timestamp`, `duration` and
`span`: copy, fixed size, no heap, nanosecond precision. Literals take a `#`
sigil so that the six names are not taken from expressions, and every
operation is a function in `sys/std`.

The research doc settles what the types mean but not what they cost. A new
primitive type reaches every layer: the datalit type, the IR type, a runtime
type tag, and an arm in clone, destroy, compare and print, in the interpreter,
the Cranelift backends, the C backend, the binary encoding and the generators.
Six of them at once would be the largest change the type system has had.

## The design in brief

- The six are real types to the type checker, and only there. Lowering turns
  each into an `IrType::Term` over a plain tuple, under a name the lexer
  cannot produce. The IR, the runtime and every backend already handle that
  shape, so the types cost almost nothing below the type checker.
- `span` is seven signed `i32` fields sharing one sign, with no sign byte.
  That is what makes the order the runtime already has the right one.
- Literals are ISO 8601 after `#`, read from glued tokens the way numbers are.
  A duration literal with a day-or-larger field is a `span`; one with time
  fields only is a `duration`, and checks against `span` where one is
  expected.
- `==` and `!=` are allowed, since terms already compare. The ordering
  operators were not at first; they, and `duration`'s checked arithmetic,
  came after (see [As built](#as-built)).
- Parsing, validating and printing live in one dependency-free crate the
  compiler, runtime and rider share. Calendar arithmetic is in the std rider,
  on jiff.

## What a primitive type costs

Adding the six as primitives means a new `TyTag` each in
`crates/datalove-rtdt/src/lib.rs`, a new `IrType` variant each, and a
`ConstValue` variant (or a general byte-blob one) for their constants. A
survey of the match sites, taking `F32` and `Offset` as the model, found:

- About 30 to 35 arms across about 20 files in the runtime and backends.
- About 60% of them in exhaustive matches, which the compiler forces.
- The rest behind wildcard arms, which fail only when run: the scalar tag maps
  in `datalove-datafun-cranelift/src/tydesc_emit.rs` and
  `datalove-datafun-c-aot/src/tydesc.rs`, `rtdt::build::scalar`, and the
  structural-equality type lists in the three engines.
- `ConstValue` matched exhaustively in about seven files, and CTFE's read-back
  of a value into a constant.
- New tag bytes in `rtdt/src/tyenc.rs`, which is a change to the binary
  datalit format.
- `datalove-rti::ABI_VERSION` hashes the shapes of `TyDesc` and `TyInfo` but
  not the set of tags, so a rider built before a new tag would not be
  refused. It would match on a tag it has never heard of.

None of this is hard. All of it is in places where a missed case is a wrong
answer at run time rather than a compile error.

## A term over a tuple

But the IR already has a named type that is laid out, copied and compared as
its payload: `IrType::Term(name, payload)`.

- `layout.rs` lays a term out as its payload
  (`crates/datalove-datafun-ir/src/layout.rs:123`).
- `cmp.rs` compares terms for equality and order through the payload
  (`crates/datalove-rt/src/c/impls/cmp.rs:351` and `:891`). For a tuple it
  walks fields at the descriptor's offsets, each by its own type, so padding
  is never read and a signed field compares as signed.
- Clone and destroy go through the payload, and a tuple of numbers is plain.
- Term constants are `ConstValue::Enum` with a payload in every engine and in
  CTFE.
- The type encoding includes the name, so a `date` stays a different runtime
  type from an `(i16, u8, u8)`. A set of dates and a set of tuples do not
  collide, and the binary format carries the identity.
- `pretty_term` (`crates/datalove-rt/src/c/impls/pretty.rs:447`) is where
  printing a term starts.

Therefore the six are distinct types in `datalove_datalit::tycheck::Type` and
lower to terms. What is left below the type checker is small:

- `pretty_term` recognizes the reserved names and prints ISO 8601 instead of a
  term. A spare `TyDesc.flags` bit could mark them instead of comparing the
  name; only `PLAIN` is taken.
- The binary decoder checks what it reads. A decoded `date` with month 13 is a
  well-formed term and an invalid date. A primitive design needs the same
  check, so this is no extra cost.

The reserved name must be one no user can write. If it were a valid name,
`term date (1, 13, 1)` under the right hints would be the same type as `date`
with an invalid month in it. A name with a character the lexer never puts in
a word, `#date` say, cannot be written.

The other cheap design, reusing a bare layout such as `i32` days for `date`
and keeping the distinction only in the type checker, saves the same work and
loses too much. `debuglog` would print `19723`, a value boxed in `data` or
decoded from binary would come back as an `i32`, and `#{date}` and `#{i32}`
would be one runtime type.

## Layouts and the order they sort in

The runtime's order is not optional. Sets and maps keep their keys in it, and
`sys/std/ord.dfm` exposes it with the promise that every type has one. A term
over a tuple gets that order for free, field by field. So each layout must be
written with its most significant field first, and with a sign convention
under which field-by-field order is the order wanted.

| Type | Payload | Size / align |
|------|---------|--------------|
| `date` | `(i16 year, u8 month, u8 day)` | 4 / 2 |
| `time` | `(u8 hour, u8 minute, u8 second, u32 nanos)` | 8 / 4 |
| `datetime` | `(date, time)` | 12 / 4 |
| `timestamp` | `(i64 secs, i32 nanos)` | 16 / 8 |
| `duration` | `(i64 secs, i32 nanos)` | 16 / 8 |
| `span` | `(i32 years, months, days, hours, minutes, seconds, nanos)` | 28 / 4 |

`date`, `time` and `datetime` sort chronologically as written. `time`'s pad
byte disappears: tuple layout aligns the `u32` without it.

`timestamp` and `duration` sort chronologically under either sign rule for
the nanoseconds, but the research doc states both. It says the layout matches
jiff's `SignedDuration`, whose seconds and nanoseconds share a sign, so -0.5s
is `(0, -500_000_000)`. It then describes the floor rule, under which -0.5s is
`(-1, 500_000_000)`. One has to be chosen; the floor rule keeps `nanos`
non-negative and so the same as `timestamp`'s, and jiff's rule converts to
jiff without arithmetic.

`span` is the one the research layout gets wrong. It stores seven magnitudes
and a sign byte last, and field-by-field comparison reaches the magnitudes
first:

| Pair | Compared | Result |
|------|----------|--------|
| `-P1Y`, `P1M` | `(1, 0, ..., -1)`, `(0, 1, ..., +1)` | `-P1Y` is greater |
| `-P2Y`, `P1Y` | years 2 against 1 | `-P2Y` is greater |

Moving the sign byte first puts the negatives below the positives but keeps
them backwards among themselves, so `-P2Y > -P1Y`. Therefore `span` has no
sign byte. Its fields are signed and normalized to one sign, the research
doc's option C, and `-P2Y < -P1Y < P1M < P1Y`.

That is an order for keys, not by length. Larger units always win, so `P1M`
sorts above `P40D`; and spans are not balanced between units, so `PT90M` and
`PT1H30M` are different values and `PT90M` sorts lower. That is the same
contract `ord.dfm` states: its order is the one keys are kept in, not what any
operator means. Which of two spans is longer depends on a date to measure
from, and is a rider function taking one, as in jiff.

The research doc's question of whether `span` is orderable is therefore
settled by the language: it is, structurally.

## Literals

The lexer already emits `#` as a token of its own, which neither parser reads
(`Sigil::Hash` in `crates/bcts/src/lexer.rs`). `#{` is a separate, longer
sigil, so set syntax is unaffected.

A literal arrives in pieces, because words break at character-class
boundaries: `#2024-06-19T14:30:00Z` is `#`, `2024`, `-`, `06`, `-`, `19T14`,
`:`, `30`, `:`, `00Z`. The reader works like `eat_number` in
`crates/bcts/src/parser_util.rs`: it takes the run of glued tokens after `#`
and parses the source text they span. Putting it in bcts gives datalit and
Datafun one reader, as numbers have.

The reader must not take everything glued. It takes `-`, `+`, `:` and `.` only
between digits, so that a map's arrow written against a key is still an
arrow:

```datalove
%{ #2024-01-01->5 }
```

The `-` of a negative duration, `#-PT5S`, belongs to the literal. Datafun's
prefix `-` cannot claim it, since the `#` comes first.

The six names become type words in `PRIMITIVE_TYPE_NAMES`
(`crates/datalove-datalit/src/parser_util.rs`), which reserves them as type
alias, type parameter and `rec` names (botspec 2.1) and nowhere else. A value,
function, field or module may still be called `time` or `span`, and
`sys/std/date.dfm` may exist beside `date`, as `sys/std/u8.dfm` does beside
`u8`.

The literal forms are the research doc's, with two things left to decide:
whether `#14:30` without seconds is accepted, and whether a leap second `:60`
is refused or clamped as jiff clamps it. The ranges should be jiff's, years
-9999 to 9999, even though an `i16` year and `i64` seconds hold more. A value
outside them is one no rider function could take.

## Duration and span literals

ISO 8601 has one duration syntax, `PnYnMnWnDTnHnMnS`, and no notion of exact
against calendar durations. So `#PT1H30M` could be either type.

Prior art separates the two by which fields a value has, not by syntax. SQL
has `YEAR TO MONTH` and `DAY TO SECOND` intervals. Java's `Period.parse` takes
date fields and `Duration.parse` time fields, both written in ISO. jiff reads
and writes ISO for both, and its `SignedDuration` refuses a duration with
"non-zero units of days or greater" (`jiff-0.2.15/src/signed_duration.rs`).

A syntax of its own for `duration`, Go's `1h30m`, would end the ambiguity at
the cost of a second syntax, and of printing a duration in a form JSON, SQL
and Temporal do not exchange. Therefore both stay ISO, under a rule by field:

- A literal with a year, month, week or day field is a `span`. Checking one
  against `duration` is a type error.
- A literal with time fields only synthesizes as `duration`, and checks
  against `span` where one is expected, as `5` checks against `u32`.

That is the research doc's option A for the boundary, strict separation.
Option B, letting `duration` take days at 24 hours each, brings the ambiguity
back for `#P3D`. Weeks convert to days on parsing, as the research doc says.

The default is a choice rather than a consequence of the rule that a literal
takes the widest type of its family. Neither type is wider: a `span`'s `i32`
seconds cannot hold every `duration`, and a `duration` cannot hold a month.
`duration` is the exact type, and the one meant by "five seconds".

## Equality

The draft has no operators. `==` and `!=` are nearly free all the same: the
three engines compare a term through `dtlv_rti_eq`, and the only change is
letting the type checker's equality check (`equality_blocker`, in
`crates/datalove-datafun-tycheck/src/synthesize.rs`) admit the six. They
compare field by field, which for `span` means `PT90M != PT1H30M`. jiff keeps
plain `==` off `Span` for that reason and offers it only through
`Span::fieldwise`; ours should either do the same or document it.

The ordering operators stay off. `<` is for numbers only, as it is for
strings, and the order is had from `sys/std/ord`. (This was reversed once
built; see [As built](#as-built).)

## Operations in the rider

Every operation is a native function in `sys/std/rider`, reached from a
module per type. A rider function takes each argument as a pointer and a
descriptor, so the size of a value does not matter at the call. The rider's
`build.rs` maps type names to Rust types and needs the six.

jiff would be the rider's first third-party dependency. It is already in the
workspace lockfile through rustmax. The rider is linked into the wasm smoke
build, and jiff 0.2.15 builds for `wasm32-unknown-unknown` with `std` and
`alloc` and no default features; its `js` feature, which is what pulls in
`wasm-bindgen`, is only for reading the clock.

jiff belongs in the rider and nowhere else. The compiler needs to parse and
validate literals and the runtime needs to print values, and neither should
depend on a date library to do it. Gregorian validation and ISO parsing and
printing are a few hundred lines. Therefore one small crate with no
dependencies holds the layouts as `#[repr(C)]` structs, the validation, the
parser and the printer, and datalit, `datalove-rt` and the rider all use it.
The rider converts to jiff's types for arithmetic.

There is no `now()`. Functions are pure and may run at compile time
(`mandocs/principles.md`); a clock belongs to the planned virtual I/O layer
([A Virtual I/O Layer](plan-vio.md)), which is also the only place the `js`
feature would ever be needed.

## What must change, and what can wait

| Area | Must change | Can wait |
|------|-------------|----------|
| datalit | `Type` and `TypeHint` variants, type words, the literal kind, checking and inference, `instantiate2`, pretty printing, serde | |
| Datafun | A literal kind beside `ExprFunKind::String`, checking, lowering to a term constant, `funlit_equiv` and the literal equivalence tests | |
| IR | Lowering the six to terms | |
| Runtime | `pretty_term`'s special case | |
| Binary format | Validating decoded values; the tag table in `datalit-binary.md` gains nothing | |
| Doc fixtures | `datalit-ebnf.md` and `datafun-ebnf.md`, which `datalit_grammar_tests` and `datafun_grammar_tests` hold to the parsers | `lexical-grammar.md`, since the lexer does not change |
| Diagnostics | New D and T codes, each with its row in the doc `codes_tests` checks | |
| Formal | Arms in `crates/datalove-formal-tests/src/lib.rs` that refuse the six | The Lean model, if no generator emits them |
| Worldgen, fuzz | Arms the compiler asks for; the six kept out of `ast_gen`'s random pick and `mutation_gen`'s type names | Generating them |
| sys/std | The shared crate, rider functions, a module per type | |
| Editors | | `datalove-mode.el`, `datalove-prism.js` (four copies) |

Leaving the Lean model out means the formal model stops covering the whole
language until it catches up. Its primitive types and literal forms are closed
lists that many proofs match over, so catching up touches every proof file.

## Phases

1. **The shared crate.** Layouts, validation, ISO parsing and printing, and
   round-trip tests. Small to medium.
2. **Datalit.** Types, type words, the literal reader, checking,
   instantiation, printing, the grammar docs, diagnostic codes, botspec, and
   the arms in formal-tests and the generators. Large; most of the work.
3. **Lowering and the runtime.** The six as terms, printing, decoder
   validation. Medium.
4. **Datafun.** The literal kind, its checking and lowering, the equivalence
   tests, `==`. Medium.
5. **sys/std.** A module per type and the rider functions behind it:
   construction, fields, conversions between the six, arithmetic, printing to
   a string and parsing from one. Medium to large, mostly breadth.
6. **Coverage.** Worldgen and fuzzing, the Lean model, editors. Medium, and
   independent of the rest.

## Open questions

The first three this section asked were settled by building it; see
[As built](#as-built). What is left:

- **When does the Lean model gain the six?** The oracle tests cannot see them
  until it does, and every proof file matches over the closed lists they
  would join.
- **Should a `span` keep plain `==`?** It is allowed, field by field, which
  is what the runtime gives. jiff keeps it off the plain operator for the
  `PT90M`/`PT1H30M` surprise; nothing here has been written with spans yet to
  say whether the surprise bites.

The draft's six types are feasible because five of the six need nothing the
runtime cannot already do, and the sixth needs only its sign moved. What
remains is the type checker and the literal reader, which is where a new
literal belongs anyway, and the rider, which is where the draft wanted the
operations to begin with.

## As built

Everything in [the design in brief](#the-design-in-brief) holds, and runs
on the IR walker, the bytecode, the JIT, the Cranelift AOT backend and the C
backend, which agree on every program in
`crates/datalove-tests/tests/fixtures/engines/temporal_*.world`. Below the
type checker no backend gained a line for them: the term over a tuple was
enough.

Where it went, and what was decided on the way:

- **The shared code is a module, not a crate.** `datalove_rtdt::temporal`
  holds the layouts, validation, ISO reading and printing, and the term names.
  `rtdt` already had no dependencies and was already depended on by datalit,
  the runtime and the rider, so a new crate bought nothing.
- **One variant each, not six.** `Type::Temporal(TemporalKind)`,
  `TypeHint::Temporal` and `Expr::Temporal`/`ExprFunKind::Temporal`, so every
  match the compiler forces is one arm. `IrType::temporal` makes the term.
- **The reader takes everything glued.** Words, `-`, `+`, `:` and `.`, with no
  look at what follows: `->` is a token of its own, so a map's arrow was never
  at risk, and the simpler rule is what lets the grammar's end condition say
  exactly what the parser does (`temporal_lit` in
  [the datalit grammar](datalit-ebnf.md)).
- **Duration nanoseconds take the floor rule**, as `timestamp`'s do: -0.5s is
  `(-1, 500_000_000)`.
- **A time needs its seconds**, and `:60` is refused, both D062.
- **Printing checks the term's name** in `pretty_term`; no flag bit was
  spent.
- **`==` is allowed on all six**, `span` included, field by field, and the
  spec says `#PT90M != #PT1H30M`.
- **Diagnostics.** D062 for a literal that does not read, T067 for a
  duration too large for its type. A literal of the wrong type is T022 in
  datalit and F016 in Datafun, as for any literal.
- **`sys/std`** has a module per type over 55 rider functions
  (`sys/std/rider/src/temporal.rs`). jiff is used for `date.add_span`,
  `date.until` and the datetime pair, and nothing else; it builds into the AOT
  component through cargo like the rest of the rider.
- **Operators beyond `==`.** The ordering operators take the five types
  whose order is by time, and `duration` has `+!`, `-!`, `+?`, `-?` and the
  negations `-!` and `-?`. The reason `<` was kept off strings, that byte
  order is a poor stand-in for the order a reader means, does not hold for
  these five: their layouts were chosen so that the runtime's order is
  chronological. `span` stays off, its order being for keys and not by
  length. Ordering is the runtime's comparison by descriptor in the IR
  walker, Cranelift and C, the path `int` already takes. Duration arithmetic
  is lowered in `datafun-lower` to its fields, with the fixed integers'
  wrapping and checked instructions, so no backend gained a line for it
  (`emit_duration_arith`); fixtures `temporal_007` to `temporal_009`.
- **The binary decoder** admits a temporal term's name only over the type's
  own tuple, which an identifier check would otherwise have refused, and holds
  each value to the calendar on its checking pass (`BadTemporal`).
- **Generated everywhere but the formal tests.** `ast_gen` picks them by
  default (`TypeWeights::temporal_type`), and worldgen under
  `Feature::Temporal`: literals of every form, `==` and `!=`, and calls into
  the six `sys/std` modules. The formal tests turn both off, the Lean model
  having none, and `formal-tests` refuses the six with `todo!` should one
  get through. Generated testing found that a data file's temporal literal
  had no reading in `datafun-lower/src/datafile.rs`; fixture
  `temporal_006_data_file`.

The engine fixtures turned up one bug that was not about temporal types:
Cranelift compiled a `copy` of an aggregate from a place as the place's
address, so `let c = a` of a `mut` parameter changed when `a` was set after.
`compile_copy_value` in `datalove-datafun-cranelift` now copies the bytes;
`1059_copy_of_a_mut_parameter` is the fixture.

Then `worldgen_engine_tests` found that lowering duration arithmetic to its
fields broke where a function also called an inline one, as every function
of `sys/std/duration` is. `duration_parts` reads a duration's seconds and
nanoseconds by a `copy` of the term to the tuple it carries; inlining runs
`simplify`, whose copy forwarding put the term in the tuple's place, and the
fields were taken from a term. The IR walker and the C backend's runtime
panicked, and Cranelift. Copy forwarding now keeps a copy that changes the
type; `1060_duration_arithmetic_in_a_function_with_an_inline_call` is the
fixture.
