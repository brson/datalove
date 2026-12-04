# Datafun Typing Rules

The type system of datafun, the expression and statement language, as
inference rules. This is a reference: it states what the checker in
`crates/datalove-datafun-tycheck` accepts. Revised October 2026 against that
code. It extends [Datalit Typing Rules](datalit-typing-rules.md), whose
notation, type equivalence and literal rules it assumes; read that first.
The concrete syntax the rules are written over is in
[Datafun Grammar](datafun-ebnf.md), which also maps each production to the
rules that type it.

## Contents

- [Notation](#notation)
- [Types](#types)
- [Expressions](#expressions)
  - [Inherited rules](#inherited-rules)
  - [Variables](#variables)
  - [Arithmetic, comparison and logic](#arithmetic-comparison-and-logic)
  - [Try operators](#try-operators)
  - [Adapt](#adapt)
  - [Calls](#calls)
  - [Fields and indexes](#fields-and-indexes)
  - [Inference](#inference)
  - [Rule selection](#rule-selection)
- [Statements](#statements)
  - [Patterns](#patterns)
  - [Bindings](#bindings)
  - [Assignment](#assignment)
  - [Control flow](#control-flow)
  - [Functions](#functions)
  - [Modules and scripts](#modules-and-scripts)
- [Going on after an error](#going-on-after-an-error)
- [Diagnostics](#diagnostics)
- [Implementation](#implementation)
- [References](#references)

## Notation

Expressions are typed by the two bidirectional judgments of datalit, now
under a context `Γ`; statements by a third judgment that threads the context
through:

```
Γ ⊢ e ⇒ T        e synthesizes T
Γ ⊢ e ⇐ T        e checks against T
Γ ⊢ s ⊣ Γ'       s is well typed under Γ, and the statements after it see Γ'
```

A context is a list of entries; a later entry for a name shadows an earlier
one:

```
Γ ::= ·
    | Γ, x :^q T          variable x of type T, with binding kind q
    | Γ, α :: b           type parameter α with bound b
    | Γ, ret R            the enclosing function returns R
    | Γ, ret void         the enclosing function declares no return type
    | Γ, loop             inside a loop body

q ::= let | var | const
b ::= any | ord | float | fixedint
```

A bound is written `where { α is b, }`; `any` is not written, and is the bound
of a parameter given none.

`Γ(x) = T^q` looks a variable up, `Γ(ret)` is the return entry if there is
one, and `loop ∈ Γ` tests the loop entry. `Γ|const` is `Γ` with every
variable that is not `const` removed. A binding of kind `var` is mutable; the
others are not.

Function signatures live in a global table `Σ`, collected before any body is
checked, so functions may call each other in any order:

```
Σ(f) = ∀α₁::b₁, ..., αₖ::bₖ. (m₁ T₁, ..., mₙ Tₙ) → R
m ::= in | ref | mut | out | const
```

`Σ` is written only where a rule reads it.

Statement sequences and blocks:

```
Γ₀ ⊢ s₁ ⊣ Γ₁    ...    Γₙ₋₁ ⊢ sₙ ⊣ Γₙ
--------------------------------------- (Seq)
Γ₀ ⊢ s₁ ... sₙ ⊣ Γₙ

Γ ⊢ s̄ ⊣ Γ'
------------- (Block)
Γ ⊢ { s̄ }
```

`Γ ⊢ { s̄ }` is a block: the bodies of `if`, `loop` and `match`. What it binds
does not escape it. (Datafun writes no braces; they mark a block here.)

## Types

Datafun's types are datalit's, plus two:

```
T ::= ... datalit types ...
    | α                                type parameter
```

and function types, which appear only in `Σ`. Functions are not values: no
expression has a function type, and a name that is not a variable is not an
expression.

A type alias (`type Point = {x: f32, y: f32}`) is a name for a structural
type and is expanded before types are compared. An unknown name is F064; an
alias defined twice is F066. A script unit sees the aliases earlier units
declared, and one it declares itself shadows them.

Equivalence `T ≡ U` is datalit's, extended by `α ≡ α` and nothing else: a
type parameter is equivalent only to itself.

A recursive type `rec X T` is datalit's (see
[the datalit typing rules](datalit-typing-rules.md)), well formed under the
same conditions, T062 to T065, reported at the name they are about. Datafun
adds one: no type parameter is inside a `rec` body (T066), so a recursive type
is never generic. A `rec` name may not be the name of an alias or type
parameter in scope either (T063). An alias may name a recursive type, and
`type Json = rec J ...` is the usual way to write one.

Several rules test a type against a class:

| Class | Members |
|-------|---------|
| `Fix` | `u8` `u16` `u32` `u64` `i8` `i16` `i32` `i64` `index` `offset` |
| `Float` | `f32` `f64` |
| `Num` | `Fix ∪ Float ∪ {int}` |
| `Time` | `date` `time` `datetime` `timestamp` `duration` |
| `Eq` | `Num`, `bool`, `string`, the temporal types, `atom a`; and `()`, tuples, structs, `?T`, `term a T` and enums whose components are all in `Eq` |

`Eq` excludes lists, sets, maps, tables, tensors, results, `data`, `error`,
type parameters and recursive types, at any depth.

`Time` is the temporal types whose order is by time. It leaves out `span`,
whose order, field by field, is the one its values are kept in as keys and
not their order by length: `P1M` sorts above `P40D`.

A type parameter is in a class only by its bound: `α ∈ Float` when
`α :: float ∈ Γ`, and `α ∈ Fix` when `α :: fixedint ∈ Γ`. Where a rule
below says `Fix` or `Float` without qualification it means the concrete
types only; `Fix⁺` and `Float⁺` include bounded parameters.

## Expressions

### Inherited rules

Every datalit rule holds in datafun, with `Γ` added on the left of each
judgment: annotation (`Syn-TypedExpr`, `Check-Hinted`), subsumption, the
literal rules, tuples, structs, collections, tensors, tables, the option,
result, `data` and `error` constructors, atoms, terms and enums. Their
diagnostics are datalit's T-codes here, since the forms are datalit's: a
literal out of range is T005 to T015 or T061 by its type, or T067 for a
duration, a literal of the
wrong shape T038, T039, T042, T048, T049 or T054 to T056, a form left open
with nothing expected T016, an atom or term not the expected variant T057,
and an enum literal against a type that is not an enum T058. A plain
mismatch is datafun's F016. A hinted expression that does not check is
recorded with its hint's type, as datalit reports it (`Syn-TypedExpr`).

Datafun adds one checking rule for a negated literal, since datafun has a
negation operator and datalit has only signed literals:

```
-n ∈ ⟦I⟧    I ∈ Fix
-------------------- (Check-NegLit)
Γ ⊢ -n ⇐ I
```

And for negation of anything under a float, or a type parameter bounded to
the floats:

```
Γ ⊢ e ⇐ F    F ∈ Float⁺
----------------------- (Check-Neg)
Γ ⊢ -e ⇐ F
```

The operand is in a borrowed position, as it is when the negation is
synthesized. A parameter `T is float` is checked as `f32` and `f64` are, so
that a generic body and its instances take the same rule.

`Check-Roll` holds for the literal forms: a tuple, struct, list, set, map,
tensor, table, `none`, `some`, `ok`, `er`, atom, term or enum literal checked
against `rec X T` is checked against its unfolding, and is of the recursive
type. Anything else, a variable or a call, is checked by subsumption, which
in datafun compares by `≈`, meeting at the head (see
[the datalit typing rules](datalit-typing-rules.md)):

```
Γ ⊢ e ⇒ T'    T' ≈ T
--------------------- (Check-Subsume)
Γ ⊢ e ⇐ T
```

So a value of a recursive type and a value of its unfolding stand for each
other wherever one is checked against an expected type: a `let` or `var`
annotation, a `set`, a `ret`, a hint, and every argument. A `ref`, `mut` or
`out` argument is a place, and `≈` lets the place of one type be borrowed as
the other: the two have one layout, and every value of either is a value of
the other, so a callee writing through the borrow leaves a valid value
behind. `list.push(mut t, x)` with `t : rec T [?T]` pushes onto `t` as the
`[?(rec T [?T])]` it unfolds to.

`n` is a literal with no hint of its own: one with a hint has the hint's
type, and `-(: string / 8)` is checked as any other negation is, so it is no
`i8`. These make `let x: i32 = -5` and `let y: f32 = -1.5` check, and pass a
float expected type through the sign, so with `x : f32`, `let y: f64 = -x@`
widens. There is no such rule for `int`: with `x : u8`, `let y: int = -x@`
synthesizes `-` over a `u8`, which is F026 by `Syn-Neg`.

### Variables

```
Γ(x) = T^q
------------- (Syn-Var)
Γ ⊢ x ⇒ T
```

An unbound name is F001. Inside a `const` initializer the context is
`Γ|const`, so naming a `let`, `var` or parameter there is F058.

### Arithmetic, comparison and logic

Binary operators synthesize through an auxiliary judgment that pairs the two
operands at one type:

```
Γ ⊢ e₁ ~ e₂ ⇒ T        e₁ and e₂ both have type T
```

The operands are typed together, by datalit's inference
([Datalit Typing Rules, Inference](datalit-typing-rules.md#inference))
extended to datafun's expressions as described under
[Inference](#inference) below:

```
Γ ⊢ e₁ ⇝ τ₁    Γ ⊢ e₂ ⇝ τ₂    τ₁ ≐ τ₂    T = default(τ₁) ≡ default(τ₂)    Γ ⊢ e₁ ⇐ T    Γ ⊢ e₂ ⇐ T
--------------------------------------------------------------------------------------------------- (Pair)
Γ ⊢ e₁ ~ e₂ ⇒ T
```

So with `x : u32`, `0 == x` and `x == 0` both compare `u32`s, `x == none`
with `x : ?u32` compares options, `a@ .< b` takes `b`'s type, and
`a@ .< 0` compares at `a`'s type, the literal going along with the `@`.
`1 == 2` has nothing but literals and compares two `int`s. Operands whose
types do not come to the same type, such as `1 == "a"` or `a@ .< b@` with
`a : u32` and `b : u64`, are F090, labelled "operands must have the same
type", reported before the operator is checked against the type. Operands
that come to one type but do not check against it are reported at the
operand: with `x : u8`, `x == 300` is T005.

Each arithmetic operator `⊕` admits a set of operand types, `Arith(⊕)`, and
may require the enclosing function to return an option or a result:

| `⊕` | `Arith(⊕)` | Requires `Γ(ret)` |
|-----|------------|-------------------|
| `+` `-` `*` | `Float⁺ ∪ {int}` | -- |
| `/` | `Float⁺` | -- |
| `+!` `-!` | `Fix⁺ ∪ {duration}` | `!U` |
| `*!` | `Fix⁺` | `!U` |
| `/!` | `Fix⁺ ∪ {int}` | `!U` |
| `+?` `-?` | `Fix⁺ ∪ {duration}` | `?U` |
| `*?` | `Fix⁺` | `?U` |
| `/?` | `Fix⁺ ∪ {int}` | `?U` |
| `+%` `-%` `*%` | `Fix⁺` | -- |
| `+\|` `-\|` `*\|` | `Fix⁺` | -- |

`fits(⊕, Γ)` holds when the third column is `--`, or `Γ(ret)` has the shape
it gives. At script top level `Γ(ret) = !()`, so the `!` forms fit there and
the `?` forms do not.

```
Γ ⊢ e₁ ~ e₂ ⇒ T    T ∈ Arith(⊕)    fits(⊕, Γ)
--------------------------------------------- (Syn-Arith)
Γ ⊢ e₁ ⊕ e₂ ⇒ T

Γ ⊢ e₁ ~ e₂ ⇒ T    T ∈ Num ∪ Time ∪ Float⁺ ∪ Fix⁺
------------------------------------------------- (Syn-Ord)        ⊙ ∈ {.<, .>, <=, >=}
Γ ⊢ e₁ ⊙ e₂ ⇒ bool

Γ ⊢ e₁ ~ e₂ ⇒ T    T ∈ Eq ∪ Float⁺ ∪ Fix⁺
----------------------------------------- (Syn-Eq)          ⊙ ∈ {==, !=}
Γ ⊢ e₁ ⊙ e₂ ⇒ bool

Γ ⊢ e₁ ~ e₂ ⇒ bool
---------------------------- (Syn-Logic)                    ⊙ ∈ {and, or, xor}
Γ ⊢ e₁ ⊙ e₂ ⇒ bool
```

A checked or optional operator yields its operand type, not an option or
result: on failure the function returns early, with an error or `none`. An
operator applied to a type it does not admit is F026; one whose early return
does not fit is F049. Comparisons do not chain: `a == b == c` is a parse
error (P067).

Equality compares floats by IEEE 754 wherever they sit, so
`some nan != some nan`. A bounded parameter has the comparisons; an unbounded
or `ord`-bounded one has none, and orders through `sys/std/ord` instead.

In checking mode, an operator whose result type is its operand type passes
the expected type down to both operands, by unifying each with it before the
operands are paired:

```
⊕ yields its operand type    Γ ⊢ eᵢ ⇝ τᵢ    τᵢ ≐ T    Γ ⊢ e₁ ⊕ e₂ ⇒ T'    T' ≡ T
------------------------------------------------------------------------------ (Check-BinOp)
Γ ⊢ e₁ ⊕ e₂ ⇐ T
```

The operators that yield their operand type are the arithmetic ones, checked
and optional included. The rest yield `bool`, which says nothing about their
operands. Passing the type down is how literals and `@` operands learn their
type from context:

```datalove
fun add(): !u32
    ret ok (1 +! 2)       // 1 and 2 are checked against u32
end fun

let c: int = a@ + b@      // with a, b : u32, both widen to int
```

The premise `Γ ⊢ e₁ ⊕ e₂ ⇒ T'` still checks the operator against the
operand type, so passing a type down never gives an operator a type it does
not have: with `a, b : u32`, `let r: u32 = a@ + b@` leaves the operands
`u32`, and bare `+` on `u32` is F026. A result that is not `T` is F016, with
a note suggesting `@` where `Check-Adapt` would succeed. Nothing is tried and
undone.

Unary operators:

```
Γ ⊢ e ⇒ T    T ∈ Float⁺ ∪ {int}             Γ ⊢ e ⇒ bool
------------------------------ (Syn-Neg)    ------------------ (Syn-Not)
Γ ⊢ -e ⇒ T                                  Γ ⊢ not e ⇒ bool

Γ ⊢ e ⇒ T    T ∈ Fix⁺ ∪ {duration}    Γ(ret) = !U
------------------------------------------------- (Syn-NegChecked)
Γ ⊢ -!e ⇒ T

Γ ⊢ e ⇒ T    T ∈ Fix⁺ ∪ {duration}    Γ(ret) = ?U
------------------------------------------------- (Syn-NegOptional)
Γ ⊢ -?e ⇒ T

Γ ⊢ e ⇒ T    T ∈ Fix⁺                Γ ⊢ e ⇒ T    T ∈ Fix⁺
-------------------- (Syn-NegWrap)   -------------------- (Syn-NegSat)
Γ ⊢ -%e ⇒ T                          Γ ⊢ -|e ⇒ T
```

`-!` and `-?` take every fixed-width integer and `duration`, as the binary
checked and optional operators do. A signed operand fails only at its
minimum; an unsigned one fails for any value but zero. Bare `-` is for floats,
`float`-bounded parameters and `int`: `-x` on an `i32` variable is F026,
though `-5` checks against `i32` by `Check-NegLit`.

`-%` and `-|` take every fixed-width integer too, and never fail. On an
unsigned operand `-%x` is `0 -% x`, and `-|x` is always zero. That is a
wart, kept so that every negation takes every fixed int, as a `fixedint`
parameter's must.

### Try operators

```
Γ ⊢ e ⇒ ?T    Γ(ret) = ?U                     Γ ⊢ e ⇒ !T    Γ(ret) = !U
------------------------- (Syn-TryOption)     ------------------------- (Syn-TryResult)
Γ ⊢ e? ⇒ T                                    Γ ⊢ e! ⇒ T
```

`e?` unwraps an option, returning `none` from the function when it is
empty; `e!` unwraps a result, returning its error. These are the elimination
forms of `?T` and `!T`, and they synthesize, as an elimination form does in
the Pfenning recipe. The operand's shape is checked first (F048), then the
return type (F049). `U` and `T` are unrelated: the early return carries no
payload of type `T`.

### Adapt

The postfix `@` clones, and converts where a type is expected. `T ⇝ U`, "a
`T` adapts to a `U`", is the least relation with:

- `T ⇝ U` when `T ≡ U` (a clone).
- Same-sign integer widening: `u8 ⇝ u16 ⇝ u32 ⇝ u64 ⇝ int` and
  `i8 ⇝ i16 ⇝ i32 ⇝ i64 ⇝ int`, transitively.
- Unsigned to wider signed: `u8 ⇝ i16, i32, i64`; `u16 ⇝ i32, i64`;
  `u32 ⇝ i64`; each also `⇝ int`.
- `index ⇝ int`, `offset ⇝ int`, `f32 ⇝ f64`.
- `atom a ⇝ E` when `atom a ∈ E`, and `term a T ⇝ E` when `term a T' ∈ E`
  with `T ≡ T'`. Each side is read unfolded at the head: `E` may be a
  recursive type whose unfolding is the enum, and the atom or term a
  recursive type that unfolds to one. With `J = rec J enum { atom Null, term
  Arr [J] }`, `atom Null ⇝ J`; with `T = rec X term A [X]`,
  `T ⇝ enum { term A [T] }`.
- `T ⇝ U` when `T ≈ U`, meeting at the head: a clone, as between two values
  of one type.

Nothing else adapts. There is no narrowing, and no enum adapts to another.
On well-formed types `⇝` is reflexive and transitive, so `@` never needs to be
written twice; the Lean model proves it (see
[The Formal Model](formal.md)).

```
Γ ⊢ e ⇒ T    T ⇝ U                Γ ⊢ e ⇒ T
------------------ (Check-Adapt)    -------------- (Syn-Adapt)
Γ ⊢ e@ ⇐ U                         Γ ⊢ e@ ⇒ T
```

With an expected type, `@` converts to it; with none, it clones and keeps
its type. `Check-Adapt` failing is F091, "@ operator cannot convert". An
expected type reaches `@` through any checking rule: an annotated `let`, a
`ret`, a call argument, `Check-BinOp`, or the other operand by `Pair`.

### Calls

A call's arguments carry markers that must repeat the parameter modes:
`ref e`, `mut e` and `out e` for those modes, and nothing for `in` and
`const`. A marker that disagrees is F057. Whether a `mut` or `out` argument
denotes something assignable is checked by the ownership pass (O011, O012),
not here.

For a function with no type parameters:

```
Σ(f) = (m₁ T₁, ..., mₙ Tₙ) → R    Γ ⊢ eᵢ ⇐ Tᵢ    const-arg(mᵢ, eᵢ)
------------------------------------------------------------------ (Syn-Call)
Γ ⊢ f(m₁ e₁, ..., mₙ eₙ) ⇒ R
```

`const-arg(m, e)` holds when `m ≠ const`, or `e` is a variable `x` with
`Γ(x) = T^const`. Any other argument to a const parameter, a literal
included, is F076. An unknown function is F002 and a wrong argument count
F045, which stops checking the call.

A qualified call `M.f(...)` is the same with `Σ(M.f)`, the function `f` of
the module or rider required as `M`. A qualifier no `require` introduced is
F078; a function the module lacks is F002.

**Generic calls.** For `Σ(f) = ∀ᾱ::b̄. (m₁ T₁, ..., mₙ Tₙ) → R`, the type
arguments are not written. Inference gives each `α` a fresh variable `α'`,
and unifies each argument's inferred type with its parameter's, and in
checking mode the return type with the expected one; `θ` is what the
variables come to:

```
Γ ⊢ eᵢ ⇝ τᵢ    [ᾱ'/ᾱ]Tᵢ ≐ τᵢ    θ = default(ᾱ')    θ(αⱼ) ∈ bⱼ    Γ ⊢ eᵢ ⇐ θTᵢ    const-arg(mᵢ, eᵢ)
------------------------------------------------------------------------------------------------ (Syn-GenericCall)
Γ ⊢ f(m₁ e₁, ..., mₙ eₙ) ⇒ θR

Γ ⊢ eᵢ ⇝ τᵢ    [ᾱ'/ᾱ]Tᵢ ≐ τᵢ    [ᾱ'/ᾱ]R ≐ T'    θ = default(ᾱ')    θ(αⱼ) ∈ bⱼ    Γ ⊢ eᵢ ⇐ θTᵢ    θR ≡ T'    const-arg(mᵢ, eᵢ)
------------------------------------------------------------------------------------------------------------------- (Check-GenericCall)
Γ ⊢ f(m₁ e₁, ..., mₙ eₙ) ⇐ T'
```

`θ(α) ∈ b` reads: `any` and `ord` admit every type, `float` admits `Float`,
and `fixedint` admits `Fix`. A bound refused is F092. A parameter nothing
decides is F101: at the argument that left it open, such as `[]` in
`list.len(ref [])`, or, where no argument mentions it, at the call, "nothing
here says what `T` is".

The arguments are unified before the expected result, so where the two
disagree the arguments are what is checked against. Order among the
arguments does not matter: with `pick_first<T>(a: T, b: T)`,
`pick_first(99, : u32 / 1)` and `pick_first(: u32 / 1, 99)` both make `T`
`u32`, and `let y: u32 = id(5)` makes it `u32` from the expected result. A
bound is checked after `θ` is found and does not take part in inference, so
`lerp(0, 1, 0.5)` still makes `T` `int`, and `0.5` is refused against it.

**Intrinsics.** `icall n(e₁, ..., eₙ)` calls a built-in with signature
`(T₁, ..., Tₙ) → R`. Its arguments are checked against the parameters, as a
call's are:

```
icall(n) = (T₁, ..., Tₙ) → R    Γ ⊢ eᵢ ⇐ Tᵢ
-------------------------------------------- (Syn-Intrinsic)
Γ ⊢ icall n(e₁, ..., eₙ) ⇒ R
```

So in `icall bitand_u32(a, 2)` the `2` is a `u32`. Arguments take no
mode markers (F057). An unknown intrinsic is F102, and a wrong argument count
F045, as for a function.

### Fields and indexes

```
Γ ⊢ e ⇒ (T₀, ..., Tₙ₋₁)    i < n             Γ ⊢ e ⇒ {..., ℓ: T, ...}
------------------------------ (Syn-TupleProj)    ------------------------ (Syn-FieldProj)
Γ ⊢ e.i ⇒ Tᵢ                                       Γ ⊢ e.ℓ ⇒ T
```

A projection on a type with no fields, tables included, is F068; a missing
field F067; a tuple index out of range F069.

**Unroll.** Every rule that takes a value apart by its type reads a
recursive type as its unfolding, repeated until the head is not a `rec`:
projection, indexing, `for`, `match`, a destructuring `let`, the binding `if`,
and `?` and `!` on an operand. `n.kids` with `n : rec N {kids: [N]}` is a
`[rec N {kids: [N]}]`, and `n.kids[0]!` a `rec N {kids: [N]}` again. Passing a
value is not taking it apart, but its type meets the parameter's at the head
(`Check-Subsume`), so a `rec X [T]` is passed to a parameter written as the
list it unfolds to.

Indexing is defined over the element of a collection:

| `C` | `key(C)` | `elem(C)` |
|-----|----------|-----------|
| `[T]` | `index` | `T` |
| `%{K -> V}` | `K` | `V` |
| `[|T, 1|]` | `index` | `T` |
| `[|T, k|]`, `k > 1` | `index` | `[|T, k-1|]`, a view |

```
Γ ⊢ e ⇒ C    Γ ⊢ k ⇐ key(C)    Γ(ret) = ?U
----------------------------------------- (Syn-IndexOption)
Γ ⊢ e[k]? ⇒ elem(C)

Γ ⊢ e ⇒ C    Γ ⊢ k ⇐ key(C)    Γ(ret) = !U
----------------------------------------- (Syn-IndexResult)
Γ ⊢ e[k]! ⇒ elem(C)
```

An index is fallible: a missing key or an out-of-range index returns early
from the function, as `?` and `!` do (F049 if the return type does not fit).
An index into something that is not a list, map or tensor is F103, and a
bare `e[k]` outside a `set` target is F104.

**Borrowed positions.** A projection or index that reads a part of a linear
type moves it out of the aggregate that still holds it, which is refused:
F070 for a field, F072 for an element. The read is allowed in a *borrowed
position*, where nothing is moved: an operand of an operator, the operand of
`@`, an argument passed `ref`, `mut` or `out`, the argument of `debuglog`, the
value of a compound `set`, the collection a `for` walks, and the inner steps
of a place. A part of a copy type may be read anywhere. Rules that admit a
read only in a borrowed position carry the side condition
`copy(T) ∨ borrowed`; it is left out of the rules above for brevity. A view
(an element of a tensor of rank above 1) passed `mut` or `out` is F073.

A borrowed position ends at an expression that builds a value of its parts:
a tuple, struct, collection, table, `some`, `ok`, `er`, `data`, `error` or
term. The parts are moved into what is built, so `debuglog (p.name,)` is
F070 for a `string` field as `let t = (p.name,)` is. A part of what is not a
place, `f().name` or `f()[k]?`, is refused as a part of a place is (F070,
F072), though nothing holds a temporary afterwards
([an issue](issues.md#a-non-copy-part-of-a-temporary-can-only-be-borrowed)).
Borrowed, it is read through a reference, and the temporary dropped after.

### Inference

Datafun infers with datalit's inference and unifier, and adds rules for its
own expressions. Each takes what it needs from the types of its parts and
leaves a variable of class `open` where it cannot tell, which checking then
reports:

| Expression | Inferred type |
|---|---|
| a variable `x` | `Γ(x)` |
| `e.i`, `e.ℓ`, `e[k]?`, `e[k]!` | the part of `e`'s inferred type, as the synthesis rules read it |
| `e?`, `e!` | the payload of `e`'s option or result |
| `-e`, `-?e`, `-!e`, `-%e`, `-\|e` | `e`'s inferred type |
| `not e`, a comparison, `and`, `or`, `xor` | `bool`, with the operands unified |
| an arithmetic operator | its operands' type, with the operands unified |
| `e@` | a variable of class `adapt T`, where `e` comes to `T` |
| a call | its return type, with fresh variables for its type parameters, unified as under Generic calls |
| `icall n(...)` | `n`'s return type |

The class `adapt T` admits every type `T` adapts to (`T ⇝ U`) and defaults to
`T`: with nothing to convert to, `@` clones. It merges with a class that
admits `T`, as `adapt T`, so a literal beside `e@` goes along with `T`. Two
`@` meet at the first one's type when the second adapts to it, so with
`a : u32` and `b : u8`, `a@ .< b@` compares `u32`s and `b@ .< a@` is F016.

Where inference cannot read a part at all, an unbound name, a field its
type lacks, `?` on what is not an option, a call of no function, it leaves a
variable no literal stands behind. A literal form whose type comes to one is
synthesized from its parts instead, in order, each of a collection's like
its first, so the fault reported is the part's own (F001, F067, F048, F002)
rather than T016. A literal left open that such a variable meets still is
T016: `(none, x)` with `x` unbound is T016, and `(x, none)` is F001.

Inside a generic, some of what inference decides would come out otherwise
under an instance: whether a literal's class admits `T`, whether a value
adapted from one type adapts to another where either holds `T` and it does
not adapt under the generic (one that does adapts under every instance),
what the parts of a `T` are, read by `.ℓ`, `[k]`, `?` or `!`, or met by a
literal with parts, and whether a hint with `T` inside a `rec`, which is
T066, converts. Each such
decision is F110, reported where the inference is asked for: a literal
form's type, an operator's operands together, or a generic call's type
arguments. So `[x, 1]`, `x == 1`, `g(x, 1)`, `[x.0]` and `[x@, 1]` with
`x : T` are each F110, whatever `T`'s bound. None of them could check
anyway, for a literal is never of a type parameter's type, but F110 says
why. `T` meeting `T` decides nothing by what it stands for: `[x, x]`,
`x == x` and `[x@]` are as they are under any instance. That is what lets a
generic be checked once: on a generic that checks, inference under it steps
with inference under each instance (`formal.md`).

An expression is inferred once, when something first asks for its type, with
everything inside it. The inferred type of each part is kept, and checking
reads it rather than inferring again, so a statement is inferred in one pass
however deeply its calls and operators nest
(`crates/datalove-datafun-tycheck/src/infer.rs`).

### Rule selection

`check_expr` in `check.rs` chooses a rule in this order:

1. A hinted expression `: T₀ / e` compares `T₀` with the expected type by
   `≈` (T040, "the type hint disagrees"), then continues with `e`.
2. A literal form checked against a recursive type is checked against its
   unfolding (`Check-Roll`), and the steps below read that.
3. If a checking rule matches the expression form and the expected type, it
   is used. Its failure is an error.
4. Otherwise `Check-Subsume`: synthesize, then compare by `≈`. A failure is
   F016, with a note suggesting `@` where `Check-Adapt` would have succeeded.

Synthesis is syntax-directed throughout, and nothing is tried and undone:
where expressions must agree, inference unifies them, and checking reads the
result.

There is no implicit conversion anywhere: no numeric widening, no implicit
`data`, and no implicit enum injection of a non-literal. Each is written:
`@`, `data e`, or `@` again.

## Statements

### Patterns

`⊢ p : T ⊣ Δ` says pattern `p` matches type `T` and binds `Δ`, a list of
`x : T`. A pattern is one level deep.

```
---------------- (Pat-Var)
⊢ x : T ⊣ x : T

------------------------------------------------------- (Pat-Tuple)
⊢ (x₁, ..., xₙ) : (T₁, ..., Tₙ) ⊣ x₁ : T₁, ..., xₙ : Tₙ

{ℓ₁, ..., ℓₙ} = {ℓ'₁, ..., ℓ'ₙ}    ℓᵢ = ℓ'_π(i)
--------------------------------------------------------------------- (Pat-Struct)
⊢ {ℓ₁ = x₁, ..., ℓₙ = xₙ} : {ℓ'₁: T₁, ..., ℓ'ₙ: Tₙ} ⊣ x₁ : T_π(1), ..., xₙ : T_π(n)

--------------------------------- (Pat-Term)    ------------------------ (Pat-Atom)
⊢ term a x : term a T ⊣ x : T                   ⊢ atom a : atom a ⊣ ·
```

A one-element tuple pattern is written `(x,)`; `(x)` is P070. A struct
pattern names every field, in any order; `{ℓ}` is short for `{ℓ = ℓ}`. `()`
matches unit and binds nothing. An enum is not taken apart by
a pattern but by `match`. A pattern that does not fit is F071, reported at
the value.

### Bindings

`Δ^q` is `Δ` with every entry given binding kind `q`.

```
Γ ⊢ e ⇒ T    ⊢ p : T ⊣ Δ            Γ ⊢ e ⇐ T    ⊢ p : T ⊣ Δ
---------------------------- (Let)    -------------------------------- (Let-Hinted)
Γ ⊢ let p = e ⊣ Γ, Δ^let             Γ ⊢ let p: T = e ⊣ Γ, Δ^let
```

`var` is the same with `Δ^var`, and adds an uninitialized form, which takes
a plain name and needs a type:

```
--------------------------------- (Var-Uninit)
Γ ⊢ var x: T ⊣ Γ, x :^var T
```

Whether it is written before it is read is the ownership pass's business
(O005), not the type checker's.

```
Γ|const ⊢ e ⇒ T                         Γ|const ⊢ e ⇐ T
------------------------------ (Const)    -------------------------------- (Const-Hinted)
Γ ⊢ const x = e ⊣ Γ, x :^const T        Γ ⊢ const x: T = e ⊣ Γ, x :^const T
```

A const's `T` mentions no type parameter (F088): it is evaluated once, not
once per binding of the type parameters of the function it is in.

`require data p: T` is `const x: T = ⟨file⟩`, where `x` is the last part of
`p`, and the file is checked against `T` by datalit's
`type_check_with_expected`. A missing file is F079, one not of type `T` is
F084, and one with no type of its own and no `T` given is F107; each has
datalit's own errors as its notes.

Shadowing is allowed: a binding of a name already in scope replaces it for
the statements that follow.

### Assignment

`Γ ⊢ p :=: T` says `p` is a place that may be assigned a `T`. Its root must
be mutable: a `var` binding, or a `mut` or `out` parameter (which enter `Γ`
with kind `var`).

```
Γ(x) = T^var
-------------- (Place-Var)
Γ ⊢ x :=: T

Γ ⊢ p :=: {..., ℓ: T, ...}         Γ ⊢ p :=: (T₀, ..., Tₙ₋₁)    i < n
-------------------------- (Place-Field)    -------------------------------- (Place-Tuple)
Γ ⊢ p.ℓ :=: T                      Γ ⊢ p.i :=: Tᵢ

Γ ⊢ p :=: C    Γ ⊢ k ⇐ key(C)                    Γ ⊢ p :=: %{K -> V}    Γ ⊢ k ⇐ K
------------------------------- (Place-Index)    -------------------------------- (Place-Upsert)
Γ ⊢ p[k]? :=: elem(C)                            Γ ⊢ p[k] :=: V
Γ ⊢ p[k]! :=: elem(C)
```

`Place-Upsert`, the bare index that inserts a missing key, applies only to a
map and only as the last step (F074 otherwise). Writing through a view, an
element of a tensor of rank above 1, is F073.

```
Γ ⊢ p :=: T    Γ ⊢ e ⇐ T    fits(p, Γ)
-------------------------------------- (Set)
Γ ⊢ set p = e ⊣ Γ

Γ ⊢ p :=: T    Γ ⊢ e ⇐ T    T ∈ Arith(⊕)    fits(⊕, Γ)    fits(p, Γ)    p not an upsert
---------------------------------------------------------------------------------------- (Set-Compound)
Γ ⊢ set p ⊕= e ⊣ Γ
```

`fits(p, Γ)` holds when `Γ(ret) = ?U` if any step of `p` is `[k]?`, and
`Γ(ret) = !U` if any is `[k]!` (F049): an index partway along the target
returns early as surely as the last one. An undefined
root is F054; an immutable one is F055. A compound operator the place's type
does not admit is F026. The order in which a `set` evaluates its parts is in
[the spec](botspec.md#83-set).

### Control flow

```
Γ ⊢ e ⇐ bool    Γ ⊢ { s̄₁ }    Γ ⊢ { s̄₂ }
---------------------------------------- (If)
Γ ⊢ if e s̄₁ else s̄₂ end if ⊣ Γ

Γ ⊢ e ⇒ ?T    Γ, x :^let T ⊢ { s̄₁ }    Γ ⊢ { s̄₂ }
------------------------------------------------- (If-Some)
Γ ⊢ if e |x| s̄₁ else s̄₂ end if ⊣ Γ

Γ ⊢ e ⇒ !T    Γ, x :^let T ⊢ { s̄₁ }    Γ, y :^let error ⊢ { s̄₂ }
-------------------------------------------------------------- (If-Ok)
Γ ⊢ if e |x| s̄₁ else |y| s̄₂ end if ⊣ Γ
```

A missing `else` is an empty `s̄₂`, except that a result needs its
`else |y|` (F046). A binding `if` whose condition is neither an option nor a
result is F093, and `else |y|` on an option is F094. `else if` is a nested `if`
in the `else` block; a binding `if` cannot take part in such a chain (P073).

```
Γ, loop ⊢ { s̄ }                         Γ ⊢ e ⇐ bool    Γ, loop ⊢ { s̄ }
------------------------- (Loop)        --------------------------------------- (Loop-While)
Γ ⊢ loop s̄ end loop ⊣ Γ                Γ ⊢ loop while e s̄ end loop ⊣ Γ

loop ∈ Γ                                loop ∈ Γ
------------------- (Break)             ---------------------- (Continue)
Γ ⊢ break ⊣ Γ                           Γ ⊢ continue ⊣ Γ
```

`break` or `continue` outside a loop is F050 or F051.

```
p is a place    Γ ⊢ p ⇒ C    walk(C, x̄) = Δ    Γ, loop, Δ ⊢ { s̄ }
-------------------------------------------------------------- (For)
Γ ⊢ for x̄ in ref p s̄ end for ⊣ Γ
```

where `walk` gives the bindings each collection admits, each of kind `let`:

| `C` | `x` | `i, x` |
|---|---|---|
| `[T]` | `x : T` | `i : index`, `x : T` |
| `[\|T, 1\|]` | `x : T` | `i : index`, `x : T` |
| `[\|T, n\|]`, n > 1 | `x : [\|T, n-1\|]` | `i : index`, `x : [\|T, n-1\|]` |
| `#{T}` | `x : T` | -- |
| `%{K -> V}` | -- | `k : K`, `v : V` |

The collection is read in a borrowed position. A collection that is not a
place is F108, one of any other type F087, and one with the wrong number of
names for its type F109. The bindings are references into the collection;
the ownership analysis, not the checker, keeps them from being moved or
written.

```
Γ ⊢ e ⇒ E    E = enum {v₁, ..., vₙ}
each case names a distinct variant of E, of the same kind
for case atom a:     Γ ⊢ { s̄ }
for case term a x:   term a T ∈ E    Γ, x :^let T ⊢ { s̄ }
for case default:    Γ ⊢ { s̄ }
the cases name every vᵢ, or there is a default
---------------------------------------------------------- (Match)
Γ ⊢ match e cases end match ⊣ Γ
```

The input must synthesize an enum; options and results are taken apart by
the binding `if`, not by `match`. An input that is not an enum is F096, a
case naming no variant F099, an atom case for a term variant or the reverse
F098, a duplicate case F097, and a missing variant with no default F100.

```
Γ(ret) = R    Γ ⊢ e ⇐ R           Γ(ret) = void
----------------------- (Ret)      --------------- (Ret-Void)
Γ ⊢ ret e ⊣ Γ                      Γ ⊢ ret ⊣ Γ
```

`ret e` in a void function is F052;
bare `ret` in a function with a return type is F053, `fun f(): ()` included.
A `ret` at the top level of a module is refused by the parser (P077).

```
Γ ⊢ e ⇒ T                         Γ ⊢ f(ā) ⇒ ()
---------------------- (DebugLog)   ------------------------ (Call)
Γ ⊢ debuglog e ⊣ Γ                 Γ ⊢ call f(ā) ⊣ Γ
```

`debuglog` takes any type, in a borrowed position. A `call` statement's
call, after any `?` and `!` on it, must have type `()`: a value computed and
discarded is F095. `call` followed by anything but a call, with or without
`?` and `!`, is P031.

### Functions

For `fun f<ᾱ>(m₁ x₁: T₁, ..., mₙ xₙ: Tₙ): R where {α :: b, ...}`, with
`Σ(f)` as collected:

```
Γ_f = Γ|const, ᾱ :: b̄, x₁ :^q(m₁) T₁, ..., xₙ :^q(mₙ) Tₙ, ret R̂
Γ_f ⊢ s̄ ⊣ Γ'    R̂ ≠ void  ⟹  ¬completes(s̄)    mᵢ = const  ⟹  Tᵢ mentions no α
------------------------------------------------------------------------------- (Fun)
Γ ⊢ fun f ... s̄ end fun ⊣ Γ
```

where `q(in) = q(ref) = let`, `q(mut) = q(out) = var`, `q(const) = const`,
and `R̂` is `R` when a return type is written and `void` when none is. A
`void` function returns `()`. An unwritten bound is `any`. A const parameter
whose type mentions a type parameter is F077.

The body sees the consts in scope but no other enclosing binding, and no
`loop` entry. A function's own parameters are in `Γ_f` under their modes'
kinds, so `set` on an `in` or `ref` parameter is F055.

`completes(s̄)`, "control can reach the end of `s̄`", is the conservative
reachability test that F063 uses: a function with a return type whose body
completes is F063. It is defined by:

- A sequence completes when each statement in it does.
- `ret`, `break` and `continue` do not complete.
- `if` without `else` completes; with one, when either branch completes.
- `loop while` and `for` complete. A bare `loop` completes when its body
  contains a `break` belonging to it, not to a nested loop or `for`.
- `match` completes when any arm, or its default, completes.
- Every other statement completes, including those containing `?`, `!` and
  calls.

`native fun` declares a signature implemented by a rider. In a module or
script it is F062. `inline`, as the first statement of a body, marks the
function for inlining; inline functions that call each other in a cycle are
F085.

A type parameter used as a set element or map key, in a signature or in the
type of a binding in the body, needs a bound that implies `ord` (all of them
do, other than `any`); otherwise F061. Only a binding whose type is written is
checked so far: `let s = #{x@}` over an unbounded `T` is accepted.

A type parameter passed on to another generic function satisfies the callee's
bound only when its own bound is the same one; a `T is float` passed where
`T is ord` is wanted is F092, though `float` implies `ord`.

A name is defined by one function in a module or script: a second `fun` or
`native fun` of the same name is F086, and an `import` of a name a function
there defines is F106. The first definition stays, so the rest of the unit
resolves against it. A `fun`, `native fun` or `type` is only a declaration at
the top level; inside a block it is P074.

### Modules and scripts

**Modules.** A module's top level holds declarations only: `fun`,
`native fun`, `const`, `type`, `require` and `import`. Any other statement
there would never run, and the parser refuses it (P077). `Σ` is collected
from every `fun` and `native fun` first, so the order functions are written
in does not matter. Everything else is checked in source order and is in
scope from where it is written (botspec Section 2.6): a function's signature
and body see the `require`s, `import`s, `type`s and consts above it, and a
name used above its declaration is the error it would be anywhere it is not
in scope. Module top level has no `ret` entry,
so `?`, `!` and the checked and optional operators in a module const are
F105 ("no enclosing function").

**Scripts.** A script's top level is checked under `Γ, ret !()`: it is a
body returning a result, so `!`, `+!` and `ret ok ()` work there and `?`
does not. A script is checked as a sequence of units; a later unit sees the
bindings of earlier ones. A REPL unit may be a lone expression, which is
synthesized at any type; in a `.dfs` file, a line that is only an expression
is P001.

**Requires and imports.** `require module p`, `require rider p` and
`require data p` bind an alias; `import` brings functions into `Σ`
unqualified. Their errors are F059 and F078 to F084 below. A `require`
refused is reported where it is written, and calls through its alias are
not reported again.

## Going on after an error

The checker reports what is wrong and goes on, so that one fault does not
hide the next. Where it goes on from, and what it takes to be bound
afterwards, decides which faults after the first are reported:

- **An expression** reports one fault and stops, the first its rules reach.
  A call is the exception in part: a mode marker that disagrees (F057) is
  reported and the call goes on to the argument's value, and the first
  argument not of its parameter's type stops the call.
- **A `let` or `var`** with a type binds its name at that type, whether or
  not the value checks. One without a type binds its name at what the value
  synthesizes, or, where it does not, at the hint at its head, which is the
  value's type whether or not it checks: `let a = : u32 / "s"` binds `a` as
  a `u32`. With neither, it binds nothing, so a later use of the name is
  F001.
- **An index's key** that is not of the key type is reported, and the index
  goes on to what it reads.
- **A `set` of an immutable binding** (F055) still checks its value against
  the binding's type. A `set` reports F049 for each of `?` and `!` that its
  target's indexes use and the function does not fit, once each, before it
  follows the steps. A field the target's type lacks, a bare index partway
  along, and an index into what has none stop the statement; a key is
  reported and the steps go on. A compound `set` whose value does not check
  still checks its operator (F026, then F049).
- **An `if`** whose condition is not a `bool` still checks both bodies. A
  binding `if` checks neither body when its condition has no type, when it
  is neither an option nor a result (F093), or when it is a result with no
  error bound (F046). On an option with an error bound, F094 is reported
  after the first body and before the second, in which the error is not
  bound.
- **A failed call** binds nothing, as for any value that does not
  synthesize.
- **A `match`** whose input does not synthesize, or is not an enum (F096),
  checks no case. A second case of a variant (F097) is reported and its body
  left unchecked. A case of a variant the enum has not (F099), or of the
  wrong kind (F098), still counts as naming it, so it adds no F100, and its
  body is checked with nothing bound.
- **A pattern** that does not fit (F071) binds none of its names.
- **An alias** whose body does not convert is reported and names nothing, so
  a later alias may take the name; an alias of a name taken (F066) is
  refused without its body being converted, and the first stays.

The Lean model of these rules ([The Formal Model](formal.md)) does the
same, and its tests hold the Rust to it.

## Diagnostics

| Code | Meaning |
|------|---------|
| F001 | Undefined variable |
| F002 | Undefined function; an import or qualified call of a function the module or rider does not have |
| F016 | Type mismatch: a failed `Check-Subsume`, including a collection element that does not unify with the others and an intrinsic argument |
| F026 | An operator applied to a type it does not admit, including a compound `set` |
| F045 | Wrong number of arguments |
| F046 | A binding `if` on a result with no `else`, or with an `else` that binds nothing |
| F048 | `?` on a non-option or `!` on a non-result |
| F049 | An early-return form (`?`, `!`, `[k]?`, `[k]!`, the checked and optional operators, and their compound `set` forms) whose return type does not fit |
| F050 | `break` outside a loop |
| F051 | `continue` outside a loop |
| F052 | `ret e` in a function with no declared return type |
| F053 | Bare `ret` in a function with a return type |
| F054 | `set` on an undefined variable |
| F055 | `set` on an immutable binding |
| F057 | Argument mode marker does not match the parameter's mode |
| F058 | A const initializer names something that is not a const |
| F059 | A name imported twice |
| F061 | A type parameter used as a set element or map key, in a signature or a body binding, without `ord` |
| F062 | `native fun` outside a rider |
| F063 | A function with a return type whose body can complete |
| F064 | Unknown type name |
| F066 | A type alias defined twice |
| F067 | No such field |
| F068 | Projection on a type with no fields |
| F069 | Tuple index out of range |
| F070 | A non-copy field read outside a borrowed position |
| F071 | Destructuring pattern does not fit the value |
| F072 | A non-copy element read outside a borrowed position |
| F073 | A tensor view passed `mut` or `out`, or written by `set` |
| F074 | A bare index in a `set` target that is not the last step, not into a map, or under a compound assignment |
| F076 | An argument to a const parameter that is not a const binding |
| F077 | A const parameter whose type mentions a type parameter |
| F078 | An import from, or qualified call through, a name no `require` introduced |
| F079 | A `require` of a module, rider or data file that does not exist |
| F080 | The same module or rider required twice in one unit |
| F081 | A module required under an alias another required module already has |
| F082 | `require rider` in a script |
| F083 | A `require` that closes a cycle of modules |
| F084 | A `require data` whose file does not have the type it is given |
| F085 | `inline` functions calling each other in a cycle |
| F086 | A function defined twice in one module or script |
| F087 | A `for` over a type it cannot walk |
| F088 | A const whose type mentions a type parameter |
| F089 | A const that depends, through the functions it calls, on itself or on a const declared after it |
| F090 | Operands of a binary operator that do not come to one type |
| F091 | `@` that cannot convert to the expected type |
| F092 | A type argument outside its parameter's bound |
| F093 | A binding `if` on something that is not an option or a result |
| F094 | `else \|y\|` on an option |
| F095 | A `call` of a function that does not return `()` |
| F096 | A `match` on something that is not an enum |
| F097 | Two cases for one variant |
| F098 | `case atom` on a term variant, or `case term` on an atom |
| F099 | A `case` naming no variant of the enum |
| F100 | A variant with no case, in a `match` with no `case default` |
| F101 | A type parameter nothing decides, left unbound at a call |
| F102 | An `icall` of an intrinsic the compiler does not know |
| F103 | An index into something that is not a list, map or tensor, read or `set` |
| F104 | A bare `e[k]` outside a `set` target |
| F105 | An early-return form outside any function |
| F106 | An import of a name a function of the module or script defines |
| F107 | A `require data` given no type, of a file that has none of its own |
| F108 | A `for` over something that is not a place |
| F109 | A `for` binding the wrong number of names for its collection |
| F110 | Inference that depends on what a type parameter stands for |
| F111 | A name an earlier script unit binds, which typechecked and did not compile |
| F112 | A const declared twice in one module, script unit or function body, in any of its blocks |
| T005-T015, T061 | A literal out of range for its type, as in datalit |
| T016 | `none`, `er e`, an enum literal or an empty collection with nothing expected |
| T038, T039, T042 | A tuple or struct literal whose length, fields or field order do not fit its type |
| T040 | A hint that disagrees with the expected type |
| T048, T049 | A tensor literal whose rank or element count does not fit its type |
| T054-T056 | A table literal whose columns or rows do not fit its type |
| T057 | An atom or term that is not the expected variant |
| T058 | An enum literal against a type that is not an enum |
| T062-T066 | A recursive type that is not well formed; as in datalit, and T066 for a type parameter inside one |

A code missing from the table is unassigned; F011, F060, F065, F075 and
T017 are retired. Two parse errors belong to the same rules: P074, a declaration
inside a block, and P077, a statement at the top level of a module that is
not a declaration.
A fault in a literal form, which datafun shares with datalit, has datalit's
T-code, as a fault in shared syntax has its D-code; the T rows above are
those. They appear in data files too: a `.dlt` that does not have the type
its `require data` gives is F084 at the `require`, and the datalit errors are
reported where they are in the file. A table literal whose row disagrees with
its own header, with no type to check it against, is datalit's D030.

## Implementation

The checker is split by judgment: `synthesize.rs` (`⇒`), `check.rs` (`⇐`),
`statement.rs` (`⊣`), with the context in `context.rs` and the entry points
in `api.rs`. Signatures are collected in `crates/datalove-datafun-resolve`.

The context is `TypeContext`. Its variable map is `Γ`'s variables; its
`type_aliases` overlay holds the type parameters as `Type::Var`, with their
bounds in `type_param_bounds`; the expected return type and
`is_void_function` are `Γ(ret)`; `loop_depth` is the `loop` entry;
`in_const_expr` restricts lookups to `Γ|const`; and `ref_context` and
`mut_context` mark borrowed positions.

`TypeFunction` (`crates/datalove-datafun-common`) holds a signature's
parameter types, modes, const flags and return type. Type parameters and
their bounds are read from the callee's `FunHead`
(`crates/datalove-datafun-ast`) at the call, for an ordinary function and a
native alike.

Expression types are stored in a `BodyTable`, a dense vector per function
body indexed by an expression's index within it. Each call stores a
`ResolvedCallTarget`, the callee's `FunHead`, module and type arguments, so
later passes do not look names up again. Qualified calls resolve into
`TypeContext::qualified`, not the name table, so `u8.from_int` and
`i8.from_int` sit side by side; a module's resolve in
`resolve_module_imports`, a script unit's in `typecheck_script_unit`, through
`module_alias_before` for an alias an earlier unit required.

## References

- Jana Dunfield and Neel Krishnaswami, "Bidirectional Typing", ACM
  Computing Surveys 2021. The judgment forms, mode-correctness, and the
  Pfenning recipe: introduction forms check, elimination forms synthesize.
- Benjamin C. Pierce and David N. Turner, "Local Type Inference", TOPLAS
  2000. Synthesizing type arguments from arguments, locally.
- Robert Harper, *Practical Foundations for Programming Languages*, 2nd ed.,
  Cambridge 2016. Contexts, statement judgments and the presentation of
  rules.
