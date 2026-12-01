# Wrapping and Saturating Operators

A plan for built-in wrapping and saturating arithmetic on the fixed-width
integers, with compound assignment forms. Today a fixed int has only the
checked operators, `+?` and `+!` and their siblings, which require the
enclosing function to return an option or a result. Code that has thought
about overflow and wants it to wrap or saturate calls a library function
instead: `benchvs` makes 105 such calls, `demos/store` one, and the stdlib's
loop counters many more. The answer is Zig's two operator families, `+%` for
wrapping and `+|` for saturating, as `mandocs/feature-requests.md` asks.
Written and implemented November 2026, all six phases; what was built differs
from the plan where [What was built](#what-was-built) says.

## Contents

- [The operators](#the-operators)
- [Negation, and a wart](#negation-and-a-wart)
- [What is left out](#what-is-left-out)
- [Lexing](#lexing)
- [Front end](#front-end)
- [In the IR](#in-the-ir)
- [Backends](#backends)
- [The stdlib](#the-stdlib)
- [Tests](#tests)
- [Docs](#docs)
- [Phases](#phases)
- [What was built](#what-was-built)
- [Open questions](#open-questions)

## The operators

|            | Binary          | Unary | Compound           |
|------------|-----------------|-------|--------------------|
| Wrapping   | `+%` `-%` `*%`  | `-%`  | `+%=` `-%=` `*%=`  |
| Saturating | `+\|` `-\|` `*\|` | `-\|` | `+\|=` `-\|=` `*\|=` |

They take exactly the types the checked operators take: `u8` through `u64`,
`i8` through `i64`, `index`, `offset`, and a type parameter bounded by
`fixedint`. They reject `int` and the floats, which have bare operators and
nothing to wrap or saturate. They never fail, so they put no requirement on
the enclosing function's return type. Precedence and spacing are those of
the `?` and `!` forms: `*%` and `*|` are multiplicative, the rest additive,
and unary `-%` and `-|` are prefix by the same spacing rule as `-?`.

A compound form means what its binary form assigned back means, as every
compound operator does, and works on every place `set` can write.

## Negation, and a wart

`-%` is two's complement negation: signed `MIN` negates to itself, and an
unsigned `x` to `0 -% x`.

`-|` negates exactly except where the result is not representable, and there
it takes the nearest value that is: signed `MIN` goes to `MAX`. Its result
is never `MIN`, so it is always in the symmetric range, `-127` through `127`
for an `i8`, and `-|(-|x)` clamps `x` into that range.

On an unsigned type `-|x` is always `0`. That is useless, and written by hand
it is almost certainly a mistake. It is allowed anyway, because every
negation is allowed on every fixed int: `-?` and `-!` accept an unsigned
operand and fail on everything but zero, and a `fixedint` generic negates
without knowing its signedness. Rejecting `-|` on unsigned types alone would
break that, and a `fixedint` bound could not express it without a new
signedness bound. This is a semantic wart, kept for consistency; the spec
says so where it defines `-|`. A lint for `-|` on a concrete unsigned type
would catch the mistake without changing the rule.

## What is left out

Division. A wrapping or saturating division differs from the checked one only
at signed `MIN / -1`, and a zero divisor still has no answer, so `/%` and `/|`
would still need an early return, which is what they exist to avoid. Zig
leaves them out for the same reason, and the stdlib's `div_wrapping` and
`div_saturating` already return an option.

Shifts. The language has no shift operators; `shift_left_wrapping` and its
siblings stay functions.

## Lexing

Commit `87a1f2c29` removed the `+|` and `+%` families from the lexer, since no
parser read them. They come back as `PlusPercent`, `MinusPercent`,
`StarPercent`, `PlusBar`, `MinusBar`, `StarBar` and the six `...Equals`
forms, declared before their prefixes, since the sigil table takes the first
match. `/|` and `/%` stay unlexed.

None of them collides with anything that parses. `a +%{...}` lexes as `+%`
then `{`, but a map literal is not an operand of arithmetic. `|` closes the
earmuff braces and delimits `if x |v|` bindings, and neither follows `+`,
`-` or `*` in valid code.

## Front end

The AST gains `BinOp::{AddWrapping, SubWrapping, MulWrapping, AddSaturating,
SubSaturating, MulSaturating}` and `UnaryOp::{NegWrapping, NegSaturating}`,
in `ast.rs` and the serde mirror, whose names the Lean model reads. The parser
adds them to `binop_precedence`, `peek_binop_ignoring_spacing`, the prefix arm
of `parse_expr_primary` and the `COMPOUND` table of `parse_set`.

The typechecker states them in `arithmetic_admits`, as fixed ints and the
`fixedint` bound, and `arithmetic_early_return` gives them none. The unary arms
of `synthesize_unaryop` follow `NegOptional` without the return-type check.
Ownership needs nothing: `early_return_in` already treats an op it does not
list as one that cannot return early.

The Lean model in `formal/Datalove/` moves with the front end, because
`fun_tests` runs the same programs through both: `BinOp` and `UnOp` in
`Fun.lean`, `arithAdmits`, `needs`, `FunJson.lean` and `FunEval.lean`, and
whatever proofs the new cases open.

## In the IR

New IR `BinOp` variants `AddWrap`, `SubWrap`, `MulWrap`, `AddSat`, `SubSat`,
`MulSat`, and `UnaryOp` variants `NegWrap` and `NegSat`, carried by the plain
`BinOp`, `UnaryOp` and `OpAssign` instructions. `OpAssign` today takes only
`int` and the floats; it takes the fixed ints for these ops.

Reusing `BinOpChecked` and ignoring its overflow flag would get wrapping for
free in most engines, since they compute the wrapped value beside the flag
anyway. But the instruction's contract leaves its destination undefined on
overflow, and `const/inline.rs` relies on that when it inlines one as a
constant. A separate op says what it means.

`lower_binop`, `lower_op_assign`, `lower_unaryop` and the dynamic path of
`lower_set_compound` emit them; `display.rs` prints them as `add.wrap`,
`add.sat`, `add.wrap.assign` and so on.

## Backends

The IR walker uses Rust's `wrapping_*` and `saturating_*`.

The bytecode gets dedicated ops for 32- and 64-bit, `index` and `offset`,
generalizing the existing `AddWrapU32`; the other widths run on the walker
through `Op::Ir`, as the checked ops do.

Cranelift, shared by the JIT and AOT, wraps with plain `iadd`, `isub`, `imul`
and `ineg`. It saturates by computing the result and overflow flag as
`checked_values` does, then selecting a bound: for unsigned, `MAX` for add and
multiply and `0` for subtract and negate; for signed, by the sign of the
right-hand side for add and subtract, by the xor of the signs for multiply,
and `MAX` for negate.

The C backend wraps in the unsigned type of the same width and casts back,
because signed overflow and the promotion of `u16 * u16` to `int` are
undefined in C. The existing wrapping intrinsics have that latent bug, hidden
by `-O0`; they are fixed in the same pass. It saturates with
`__builtin_*_overflow` and a select.

A `fixedint` generic reaches the runtime's dynamic ops, which need new
`DynOp` codes for the six binary and two unary ops. `dyn_ops.rs`'s `pack_*`
helpers already produce the wrapped bits and the flag. The new codes change
the runtime ABI, so the ABI check is updated with them.

## The stdlib

Each type module's `add_wrapping`, `add_saturating` and siblings become one
line over the operator, which gives the signed types a real primitive in place
of their cast through the unsigned intrinsic. Two gaps close for consistency
with the operators: `neg_saturating` on every type module and on `fixedint`,
and `neg_wrapping` on the unsigned modules, which have only `neg_checked`.

The wrapping intrinsics (`icall add_wrapping_u64` and the rest) stay for now.
Then `benchvs` and `demos/store` move to the operators, measured before and
after, since the intrinsics have dedicated bytecode ops today.

## Tests

- The lexer's unit tests, with the one asserting that `a+%b` lexes as
  `a + % b` turned around.
- Parser fixtures for precedence, spacing and the compound forms.
- Typecheck fixtures: `int` and floats rejected, no return-type requirement,
  `-|` accepted on unsigned types.
- Engine fixtures for every type at its edges -- `0`, `MAX`, `MIN`,
  `MIN *% -1`, `-% MIN`, `-| MIN`, `-|` and `-%` on unsigned -- for compound
  assignment including through index projections, for `fixedint` generics,
  and under compile-time evaluation.
- The new ops in worldgen's generator and in `ALL_BINOPS` and `ALL_UNOPS`,
  and in the operator lists of `fun_tests.rs`.

## Docs

`lexical-grammar.md`, `datafun-ebnf.md`, `datafun-typing-rules.md`,
`sigil-assignments.md`, the precedence and arithmetic sections of
`botspec.md` with the wart stated at `-|`, and `ir.md`. In `mandocs/`, by
the user or with their approval: the precedence table in `operators.md`, the
numerics section of `datafun.md`, and the roadmap's punted list.
`datalove-mode.el` highlights the new sigils and loses its stale comment about
the old ones.

## Phases

1. Lexer, with `sigil-assignments.md`.
2. Front end and the Lean model together.
3. IR, lowering and the walker.
4. Bytecode, Cranelift, C, and the dynamic runtime ops.
5. Worldgen and the remaining engine fixtures.
6. The stdlib, `benchvs` and `demos/store`, and the docs.

## What was built

As planned, with these differences.

The bytecode's fast path covers compound assignment too: `set s +%= v` on an
untracked slot of 32 bits, `index` or `offset` is the wrapping op writing the
slot where it is. Without it `set i +%= 1` went to the walker's routine, and
moving `benchvs` from the intrinsics to the operators made `primes` and
`sieve` about 15% slower on the bytecode; with it they are about 30% faster
than they were on the intrinsics. Saturating, and wrapping at 8, 16 and 64
bits, still run on the walker's routine.

A `fixedint` parameter's operators are new codes of the existing `dyn_binop`
and `dyn_unop`, `DynOp` 10 through 15 and `DynUnOp` 10 and 11, not new entry
points.

Worldgen wrote the operators under `WorldGenConfig::engines` only, behind a
`wrap_sat_arithmetic` flag, so that the default config drew what it did, and
wrote no compound assignment of any kind. It now writes both, compound
assignment in every family, as `Feature::WrapSat` and `Feature::CompoundSet`
of the default config.

A literal under a prefix operator other than bare `-` is not checked against
the expected type, so `const N: i8 = -|(-128)` is F026, the `-128` being an
`int`. The same holds of `-?` and `-!`; it was so before, and is left.

The wrapping intrinsics were then retired, every caller moved to the
operators: the stdlib, the test fixtures and the botdocs. Their discriminants
are `RETIRED` in the intrinsics crate, so that none is taken again. The
bytecode's `AddWrapU32` and `AddWrapIndex` families, which were theirs, are
the operators' now.

`mandocs/` is not updated: its operator table, its numerics section and the
roadmap's punted list are the user's.

## Open questions

- Whether `-|` on a concrete unsigned type should warn.
