# Specializing Generics

Written October 2026, after generics by reference landed. Implemented as a
proof: instances, and a compile-time pass that points call sites at them one
at a time, tested on every engine and turned on by nothing but the tests and
`--specialize-generics`. A run-time version in the JIT was built, measured
and taken out; see [What a run-time experiment found](#what-a-run-time-experiment-found).
A second round, in December, measured what the compile-time pass is worth to
the tuned JIT and found the cost is somewhere else; see [The ceiling, and
where generic code spends its time](#the-ceiling-and-where-generic-code-spends-its-time).
Then it brought the run-time version back behind `--jit-specialize`, with
the generic's compiled code as the tier that decides; see [Tiering up from
the generic](#tiering-up-from-the-generic). That is now on by default; see
[On by default](#on-by-default).
This replaces an earlier plan written under erasure, which had to lower a
generic again from source to get a concrete copy. Under the current design it
does not.

A generic function is compiled once and run on descriptors ([Generics: how it
works](generics.md)). Every `T` is read through a pointer, every move copies
`desc.size` bytes, every call fills a descriptor table or compares against its
one-entry cache, and every bounded operation is a call into the runtime. That
is the right default for a language with a REPL, but it is what a hot generic
pays on every call, and it is what keeps the AOT backends from producing the
code a concrete function gets. The answer is a pass that makes an **instance**
-- the generic's IR with its type parameters substituted -- as an optional,
additive optimization, chosen per call site.

The pass is small because the IR already keeps type parameters as types.
`IrType::Param(i)` sits inside a function's value, slot and parameter types
and inside each call's `bindings`. No instruction says it is generic; a
backend decides from the operand types. Substitute the parameters and what is
left is a concrete function, which every backend already compiles.
`ir::inline` already does this substitution when it splices a generic callee
into a caller.

## Contents

- [Why the old plan no longer applies](#why-the-old-plan-no-longer-applies)
- [An instance is a substitution](#an-instance-is-a-substitution)
- [Why substitution is sound](#why-substitution-is-sound)
- [Additive: every call site is optional](#additive-every-call-site-is-optional)
- [Ahead of time](#ahead-of-time)
- [Cleaning up after substitution](#cleaning-up-after-substitution)
- [What exists](#what-exists)
- [Testing](#testing)
- [What a run-time experiment found](#what-a-run-time-experiment-found)
- [The ceiling, and where generic code spends its time](#the-ceiling-and-where-generic-code-spends-its-time)
- [A bench where instances pay](#a-bench-where-instances-pay)
- [Tiering up from the generic](#tiering-up-from-the-generic)
- [Comparing in place](#comparing-in-place)
- [On by default](#on-by-default)
- [Open questions](#open-questions)

## Why the old plan no longer applies

The erased design converted at the boundary. A `T` was a `data` in the IR,
containers of `T` were wrapped, and calls had `Erase` and `Reify` around them.
By the time a function was lowered its generic-ness was spread through the
instructions, so the earlier plan argued for lowering again under a
substitution, running ownership analysis again per instance, and adding
per-instance salsa queries. Because a call site lowered as monomorphized had
no erasure shell, the set of instances also had to be planned before lowering.

Generics by reference removed every one of those reasons:

- The IR of a generic is the IR it would have if `T` were a concrete type.
  Only the types differ: `Param(0)` where `u32` would be.
- A dynamic value's calling convention is a pointer, and so is a concrete
  aggregate's. There is no conversion to remove at a boundary, so an instance
  and the generic can be mixed freely at any call site.
- `descriptor_table` is computed from the unit (`ir::descriptor_table`), so a
  rewritten unit has its table worked out again, and for an instance it is
  empty.

So a specialization pass works on IR, beside const-parameter specialization
(`crates/datalove-datafun-compiler/src/specialize.rs`), not inside lowering.

## An instance is a substitution

```rust
/// `generic` with every type parameter bound: a concrete function.
pub fn instantiate(generic: &IrCodeUnit, bindings: &[IrType]) -> IrCodeUnit
```

in `crates/datalove-datafun-ir`, beside `inline`. It clones the unit and
applies `IrType::substitute(bindings)` to:

- `FunctionContext::param_types` and `return_type`;
- `value_types` and `slot_types`;
- each `Call` and `ComptimeCall`'s `bindings`, which are written over this
  function's parameters, so `repeated[bool]`'s call to `push` with
  `T := Param(0)` becomes `push` with `T := bool`.

Then it sets `type_param_count` to 0 and recomputes `descriptor_table`, which
comes out empty. It asserts that no `Param` survives anywhere. Every
`bindings` is concrete, so every call the instance makes has static
descriptors. The name gets the bindings for debugging: `push[bool]`.

These are exactly the places `inline::splice` substitutes, and the reason is
the same: instructions do not carry `IrType`. Those that name a type carry a
`TypeRef`, which is a shape (`Tuple(n)`, `Option`, `List`), not a type over
parameters. If an instruction later gains an `IrType` field, both passes need
it. That is worth a test that substitutes into a unit holding every
instruction kind.

`substitute` panics on a missing argument, so partial instances (some
parameters bound, the rest renumbered) need a variant of it. They are left to
[Open questions](#open-questions).

## Why substitution is sound

A generic body was typechecked with `T` opaque, which allows strictly less
than any type the bounds admit. The concern is the decisions lowering made
on the assumption that a `T` is not a copy type, now that it may be one:

- **Instruction choice.** Lowering picks `Move` over `Copy`, `SlotStoreMove`
  over `SlotStoreCopy`, and schedules `Drop`s and tracked slots for each `T`
  binding. Each of these is still correct for a copy type: a move of a `u32`
  copies it, and the backends treat a drop of a copy type as nothing
  (`compile_drop` returns early on `is_copy`). The IR is redundant, not
  wrong. [Cleaning up](#cleaning-up-after-substitution) removes
  the redundancy.
- **Arithmetic.** A bounded operation on `T` is an ordinary `BinOp` or
  `BinOpChecked`, and lowering picks between them from the operator, not the
  type. Under substitution it is the instruction a concrete function would
  have, and the backend compiles it natively in place of `dyn_ops`.
- **Literals and projections.** `ListNew`, `Pack` and `GetField` take their
  descriptor or offset from the operand type. A static type gets a static
  descriptor and a static offset.
- **`in` arguments.** For a dynamic argument, the caller decides at run time
  from `TyDesc::PLAIN` whether the argument was moved. For a static one, the
  backends decide from the static type. A substituted argument has a static
  type, so the static path applies, and it gives the same answer.

Unlike the old plan, ownership analysis does not run again. It ran on the
generic, and its output is IR that stays correct under any binding.

The interpreter needs nothing new. An instance is a function whose types
mention no parameter, and that is all the walker or the bytecode looks at.

## Additive: every call site is optional

As with const specialization, the generic stays. An instance is an extra
function, and a call to the generic at bindings `B` means the same as a call
to the instance at `B`. Therefore:

- Any call site can be pointed at an instance or left alone, one site at a
  time and in any combination. A caller can hold both kinds of call to one
  callee.
- Refusing is always safe. A site on a growing cycle or over the instance
  cap stays a call to the generic.
- Nothing has to be planned before lowering. Instances can be made after the
  fact, by the module graph, by a script unit, or by anything else holding a
  generic's IR and a binding.

The policy says, for each call site, yes or no:

```rust
pub enum GenericsPolicy {
    /// None: every generic runs on descriptors.
    Off,
    /// Every call whose bindings are concrete.
    All,
    /// A coin per call site, seeded: the same seed makes the same choices.
    Chaos { seed: u64 },
}
```

## Ahead of time

The compile-time pass is phase 5c's twin and runs after it. It is
graph-wide, since it creates functions, and runs only when
`CompilerOptions::generics` is not `Off`.

1. **Seed.** Collect each `Call`, in any function, whose callee is generic
   (`type_param_count > 0`, not `inline`) and whose bindings are concrete,
   and ask the policy about each.
2. **Instantiate.** For each new `(callee, bindings)`, `instantiate` the
   callee into its own module with a fresh `CodeUnitId` after the module's
   others, as const copies get. Repoint the call.
3. **Close.** An instance's own calls to generics now have concrete bindings.
   Treat them as in step 1, and repeat until nothing new appears.

**Termination.** `f<T>` calling `f<[T]>` would instantiate forever. Track the
chain of instances that led to each request. A request for a callee already
on its own chain, at a binding that strictly contains the earlier one, is
refused, and so the site stays generic. Generics by reference handles that
call at run time by building one more descriptor, as it does now. A
per-function cap (`MAX_INSTANTIATIONS`, as for consts) and a total cap are
the backstop.

**Interactions.**

- *Const specialization.* A const copy keeps its type parameters
  ([IR: passes](ir.md#13-passes)), so it can then be
  instantiated like any generic. Running 5c first means instances never see
  a `ComptimeCall` that 5c could have resolved.
- *Inlining.* Inline functions are never instantiated. Inlining runs after
  this pass, so a call that inlining exposes -- an inline generic's body
  calling a non-inline generic, now at the caller's concrete binding -- stays
  a call to the generic.
- *Natives.* A generic native has no IR to instantiate. An instance calls it
  with static descriptors, which is already the cheap path.

**Names.** An instance is a function with an id and a name,
`{generic}__g{id}`, as a const copy is `{function}__ct{id}`; the bindings are
not spelled out.

**Scripts.** A script unit runs the same pass over its own calls and its
functions', putting instances of module functions into its `nested_units`,
the way `specialize_script_unit` does for consts.

## Cleaning up after substitution

An instance carries what the generic needed for a non-copy `T`: tracked slots
and drop flags for bindings that are now `u32`, `Drop`s that do nothing,
`Clone`s that go through `dtlv_rti_clone_local` to copy a word. All of it is
correct, and `ir::instantiate::clean_copy_types`, run on every instance,
takes it out:

- a drop of a value, slot or parameter of a copy type goes;
- a `Clone` or `Move` of a copy type becomes a `Copy`;
- a tracked slot of a copy type is untracked: its tracked stores and loads
  become copies and its tracked drops go.

Inlining had the same leftovers, and there they were a bug. `inline::splice`
substituted a call's binding into a generic callee's types and kept the
body's drops of each `T`; once `simplify` had replaced the copy of a caller's
value that an `in` parameter was bound to by the value itself, that was a
drop of the caller's own, and the interpreter's liveness checks in a debug
build took the value to be gone (`184_inline_generic_reads_after`: a function
passing its own `f64`s to `float.lerp` and reading them after). The splice
now binds the callee with `substitute_types` and cleans it with the same
pass first.

## What exists

- `crates/datalove-datafun-ir/src/instantiate.rs`: `instantiate`,
  `substitute_types`, `clean_copy_types`, with unit tests on hand-built
  units.
- `crates/datalove-datafun-compiler/src/instances.rs`: the pass, the
  `Instantiator` that both compilers drive, and `GenericsPolicy` -- `Off`,
  `All`, and `Chaos { seed }`, which hashes the seed with the call site
  (function name, block, instruction), the callee and the bindings. The
  policy is asked per site before an existing instance is reused, so two
  sites calling one instance can go different ways. Unit tests cover chains,
  recursion at one binding, a growing type, and chaos splitting sites.
- The module graph's phase 5c'' (`tracked_lower.rs`) and the script
  compiler's phase 5' (`ScriptCompiler::set_generics_policy`), with the
  policy on `CompilerOptions` and `AnalysisOptions`.
- `--specialize-generics` on `script`, `script-ir` and `aot-compile`, which
  compiles the modules and the script under `All`, for measuring.
- At run time, on by default; `JitEngine::set_specialize` and
  `script --no-jit-specialize` turn it off:
  `crates/datalove-datafun-cranelift-jit/src/instances.rs` and the
  generic's tier in `crates/datalove-datafun-cranelift/src/codegen/tier_up.rs`;
  see [Tiering up from the generic](#tiering-up-from-the-generic).

The policy is `Off` by default, and so is the JIT's. Instances are ordinary
functions, and every backend runs them.

## Testing

The generic and its instances are each other's oracle: any program means the
same at every policy and at every call site independently. So:

| Where | Engine | Policy |
|---|---|---|
| `engine_tests`, `spec` | IR walker | `All` |
| `engine_tests`, `specjit` | JIT, every function compiled on its first call | `All` |
| `engine_tests`, `specchaos` | bytecode under the chaos dispatcher | `Chaos { seed }`, the fixture's seed |
| `engine_tests`, `specaot` | Cranelift AOT | `All` |
| `std_engine_tests`, `spec`, `specjit`, `specaot` | as above | `All`, the standard library compiled a second time under it |
| `std_engine_tests`, `specosr` | bytecode, every loop entered at its second iteration, nothing compiled by calls | the same |
| `std_engine_tests`, `specchaos` | IR walker | `Chaos { seed }` from the script, for the script's calls |
| `engine_tests`, `jitspec` | chaos dispatcher, specializing at run time | `Off`; the JIT's own instances |
| `std_engine_tests`, `jitspec`, `jitspecosr` | bytecode JIT specializing at run time, with and without OSR | the same |

each compared with the unspecialized reference, with the leak check on.
Since a pass that made nothing would agree with the reference everywhere,
`engine_tests` counts the instances the `spec` run defines, and fails if
there were none over the whole corpus; a fixture can say `// expect-instances:
made` to require one of its own. The
standard library's suite is where most of the coverage is: `sys/std` makes
no call to a generic at a concrete binding inside its own modules -- its
generics forward their `T` -- so the module graph's pass makes nothing
there, and the chains form in script units, which instantiate `push`, `of`,
`unwrap_or` and the like. The engine corpus has few generics.

This tests generics by reference too. Most faults there have been silent,
some identical in all four backends ([Where the tests
are](generics.md#where-the-tests-are)), so comparing backends
did not catch them. An instance computes strides and offsets from static
types without any descriptor, so a descriptor-path fault shows up as a
disagreement.

## What a run-time experiment found

In October 2026 instances were also made at run time, in the JIT, and the
compile-time pass was offered to the AOT backends, then measured on benchvs
and the store demo; commits `59d5a680` to `47f6f611`. All of that was taken
out again, to keep specialization out of the backends until it is better
understood. What it showed:

**Ahead of time it pays.** `aot-compile` with every call at a concrete
binding pointed at an instance: sieve, the case
[AWFY](research/research-awfy-benchmarks.md) points at, 28% faster;
`ordered` and the store demo 5-6%; the other benchvs programs within noise;
executables at most 35 KB larger of 5-10 MB; compile time unchanged.

**In the JIT the mechanics work and the policy is hard.** The JIT read a
call's binding back out of its descriptors, instantiated, and compiled the
instance; compiled callers called instances directly and planned bytecode
sites entered them. Correct on every fixture, and 28% faster on sieve. But
deciding *when* to specialize went wrong in ways that cost more than
specializing saves:

- Counting each instance's calls on its own meant a generic called at four
  bindings warmed up four times as long in the interpreter: `ordered` was
  26% slower than not specializing.
- Compiling an instance as soon as its generic was hot compiled instances
  that were not hot.
- A tier between -- the generic compiled over descriptors once hot, an
  instance compiled once hot itself -- got `ordered` to 2%, at the cost of
  a second compile, a new site policy, and counting machinery in the
  dispatcher, the bytecode and the trampoline.
- And it still threw hotness away along call chains. Counting happens only
  while a callee has no compiled code, so once a generic is compiled, calls
  from generic code passing its own `T` count toward nothing; a chain
  `A<T> -> B<T>` specializes one level per warm-up, each starting from zero
  though the caller already shows the callee is hot at that binding.

So per-function counters are the wrong shape for specialization, which is a
property of call chains: hotness has to flow down from a caller hot at
concrete types to what it calls at them. That is the question to answer
before trying the JIT again.

## The ceiling, and where generic code spends its time

The tuned JIT tiers by call count and enters hot loops by OSR, and neither
specializes. The second round asked how much that leaves on the table before
designing a policy, by compiling everything under `All` ahead of time and
handing the JIT nothing but instances: no warm-up per binding, no dispatch,
the most any run-time policy could get.

On `benchvs` the answer is: almost nothing, and the reason is not the JIT.
Only two programs make an instance at all -- `ordered`, 36, and `wordfreq`,
2 -- and the rest compile to the same code with the flag as without it.
Wall times on a shared machine moved by as much as 10% on programs whose
code did not change, so these are counted with `perf stat` (user space,
median of three; instruction counts repeat to 0.01%):

| `ordered` | instructions | cycles |
|---|---:|---:|
| IR walker | 0.80 | 0.79 |
| JIT, threshold 1 | 0.90 | 0.96 |
| JIT, tiered | 0.91 | 1.00 |
| AOT | 0.87 | 0.91 |

`wordfreq` moves by under 1%. So instances remove a tenth of the JIT's
instructions on the one program that is generic, and almost none of its
time.

`perf record` says why. Under the JIT, with or without instances, close to
half of `ordered`'s cycles are in the runtime's generic comparison:
`dlr_std__ord_compare` 15%, `dtlv_rti_cmp_total_local` 6%, `cmp_value`
20%, and `bisim::same_type` 6%. Every bounded operation in `sys/std/ord`
is an `inline` wrapper around the native `std.ord_compare`, and a native is
not instantiated: `less_at__g49`, `less_at` at `u32`, still calls
`ord_compare` with a descriptor for `u32`, which walks it to compare two
words. AOT is the same. What an instance removes is the descriptor plumbing
in the program's own code; the bounded operations, where the time is, stay
dynamic.

Two things follow:

- **An instance is what makes a bounded operation static.** At a concrete
  binding a call to `ord_compare` can be lowered to the comparison itself:
  an integer or float compare, a call to the string comparison, a tuple's
  fields in order. Without instances there is no concrete binding to lower
  at, except where inlining exposes one. This is the specialization that
  pays, and the run-time policy question is only worth answering once it
  exists. It now does for scalars: see [Comparing in
  place](#comparing-in-place).
- **Some of the cost was not about generics.** Every comparison checks its
  two descriptors are of one type with `bisim::same_type`. On `ordered` they
  were always the same pointer, so the check returned on its first line, but
  the function set up the frame its bisimulation needs -- six registers
  saved, 248 bytes of stack -- before looking. With the pointer check
  inlined and the bisimulation out of line, `ordered` runs 12% fewer
  instructions and about 9% fewer cycles under the JIT and AOT.

## A bench where instances pay

`ordered` is generic, but its generic work bottoms out in a native both ways.
What an instance turns into machine code is everything a bounded `T` does
through operators: `+`, `*`, `.<` and the rest are `BinOp`s, which a compiled
generic hands to the runtime's `dyn_binop` on `(ptr, descriptor)` pairs; a
clone of an element is `clone_impl` and a matching `destroy_value`; a store
into a list is `list_set_impl`. In an instance at `u32` each is an
instruction or two.

`benchvs/generic` is three kernels written that way, each at two types: a dot
product over `T is float` at `f64` and `f32`, an insertion sort over `T is
fixedint` at `u32` and `u64`, and a count over pairs and options at both.
Specialized, they take about a third of the time each. It is datalove's
alone: the other languages would be timing their own generics, not this
choice. `perf stat`, user space:

| | instructions | cycles |
|---|---:|---:|
| JIT, tiered | 75.0 G | 23.1 G |
| JIT, tiered, specialized | 4.44 G | 1.28 G |
| JIT, threshold 1, specialized | 4.34 G | 1.25 G |
| AOT | 76.6 G | 20.8 G |
| AOT, specialized | 3.86 G | 1.22 G |

Specializing is 18 times as fast under the JIT. `perf record` puts 80% of the
generic run in the runtime and 98% of the specialized one in the instances.
Compiling the generic hardly helps it: the tiered JIT runs it about as fast as
AOT does, since what it compiles is calls into the runtime.

## Tiering up from the generic

The October JIT counted calls: every call at a binding counted toward the
generic and toward the instance at that binding, the generic was compiled
over descriptors once hot, and an instance once hot itself. Restored onto
the current JIT, that takes `benchvs/generic` from 75.0 G instructions to
7.96 G, against 4.44 G for instances made ahead of time. Two things are
lost, and both are about where hotness is seen.

**Calls are a poor measure of work.** `insertion_sort` is called 600 times
at each binding and runs a long loop each time, so a sixth of the sorting
happened in the generic before its instance had its hundred calls. With a
threshold of one the gap closes (4.36 G), so it is warm-up, not the cost of
reaching instances.

**Hotness is seen where it does no good.** On `ordered` the time is in the
leaves -- `less_at`, `lower_bound`, `heap_pop` -- and their instances were
compiled, but their callers were generics calling at their own type
parameter, whose code calls the generic. An instance helps only once every
caller above it is one too, and `checksum` at the top is called 200 times.
`ordered` came out 0.7% slower than not specializing.

So the generic's compiled code is the tier that decides
(`codegen::TierUp`):

- **It counts its work.** A counter is counted down at the entry and at
  each loop header. When it runs out -- every `WORK_SAMPLE`, 1000, units --
  the code calls `__jit_generic_hot` with its descriptors, which credits the
  instance at that binding as `WORK_SAMPLE_WEIGHT`, ten, calls. The binding
  running when the count runs out is a sample, so bindings are credited in
  proportion to the work done at them, and an instance is compiled once ten
  thousand units of the generic's work have been at its binding. An
  instance counts nothing.
- **Its entry passes calls on.** Once an instance is compiled, the next
  sample at its binding adds the descriptors and the instance's entry to a
  table of four the generic's entry searches, before setting up its frame;
  a hit calls the instance through its pointer-convention entry and
  returns what it returns. Every way into the generic at that binding --
  the interpreter, a caller compiled before the instance, a generic calling
  at its own type parameter -- reaches the instance, with nothing compiled
  again. The cost to a call that misses is a load and a compare per entry
  filled.

The interpreter's call counting stays: a call at a binding counts toward its
instance too, and compiled callers call instances directly where their
binding is concrete. OSR entries count their loops but pass nothing on.

`perf stat`, user space, instructions under `--jit` with and without
`--jit-specialize`:

| bench | ratio | instances |
|---|---:|---:|
| `generic` | 0.059 | 8 |
| `ordered` | 0.903 | 36 |
| `wordfreq` | 0.996 | 2 |
| the other nine | 1.000 | 0 |

`generic` runs 4.43 G instructions, as against 4.44 G with every instance
made ahead of time, and `ordered` 5.30 G against 5.26 G. Every output is the
same. `ordered` took 620 samples; before its entries passed calls on it took
24,057, generic code still running at bindings whose instances were compiled.

Tested by `jitspec` in `engine_tests` (the chaos dispatcher specializing,
with a sample at every unit of work; a floor of one instance compiled) and
by `jitspec` and `jitspecosr` in `std_engine_tests` (every function compiled
on its first call; and on its third, with loops entered at their second
iteration, so that samples are taken in OSR entries and instances compiled
from inside them).

**The count between samples is random**, from 500 to 1500 units. Counted
down from a fixed 1000, a program whose calls repeat in step with it is
sampled at the same point of every repeat, so at one binding. That only
delays the others while that binding's instance is still to take its calls,
since its calls stop counting once it does. But an instance at `()` of a
generic returning its `T` is never passed calls, as its entry returns
nothing; nor is a fifth binding. A binding like that can take every sample
for as long as the program runs, and an instance at another binding, even
one already compiled from the interpreter's calls, is then never added to
the table, which needs a sample at its binding. `jit_paths/sample_aliasing`
is such a program: a sample per round with the fixed count, 35-40% more
instructions, and half that with the random one.

Making that program also found that an instance at `()` of a generic
returning `T` kept the generic's `return v0`, which the backends had nowhere
to put; `instantiate` now returns nothing there, as lowering does
(`std_tests/190_generic_returning_t_at_unit`).

What is not done:

- **An OSR entry into an instance.** A long call at a binding whose
  instance is compiled during it runs to its end in the generic.
- **More than four hot bindings.** The fifth runs in the generic.
- **A program that does not pay.** The store demo, at 20,000 orders,
  compiles 13 instances, 43 functions where it compiled 30, and runs 4.9%
  more instructions, which is the compiling: the report is the same, and
  its generics' time is in `ord_compare` either way. Ten thousand units of
  work at a binding is a low bar for a program that runs a second.

## Comparing in place

`ord_compare` is declared `intrinsic native fun`, as `list_push` and
`mem_swap` are, so the Cranelift backend may do its work in place of the
call (`open_ord_compare` in `codegen/native_intrinsics.rs`). It does where
the operands are scalars of a static type: two compares and a subtraction
make the -1, 0 or 1. Floats order by `totalOrder`, as the runtime's
`total_cmp` does: a negative float's bits have all but the sign flipped,
and then compare as signed integers. A type parameter, a string or anything
compound still calls the native, and so does every interpreter.

So a compiled generic still compares over descriptors, and an instance
compares in a few instructions: this is what instances were missing on
`ordered`. Instructions, `perf stat`, user space:

| | before | after |
|---|---:|---:|
| `ordered`, `--jit` | 5.87 G | 5.87 G |
| `ordered`, `--jit --jit-specialize` | 5.30 G | 4.54 G |
| `ordered`, AOT | 5.58 G | 5.58 G |
| `ordered`, AOT, specialized | 4.73 G | 3.99 G |

That is 14% off the tiered JIT and 16% off AOT. `generic`, `storage` and
`json` do not move. Neither does code without instances:
`ordered`'s comparisons are all inside generics, so without instances none
of them has a static type. `std_tests/189_ord_compare_scalars` compares
each scalar type at its edges, at a static type and through a generic, on
every engine.

A float constant is serialized by its bits. Written as the float, as it
was, a negative NaN came back from RON as the positive one, which
`ir_replay_tests` caught once `189_ord_compare_scalars` compared one.

## On by default

With scalars compared in place, the store demo's cost from specializing
fell to noise, and no bench lost, so the JIT specializes by default:
`JitEngine` starts with it on, and `script --no-jit-specialize` turns it
off. Measured in December on every benchvs bench and the store demo at
20,000 orders, under `--jit` and `--jit --jit-threshold 1`, with and
without it; instructions are `perf stat`, user space, and every output
was the same:

| bench | `--jit` | with | threshold 1 | with | instances |
|---|---:|---:|---:|---:|---:|
| `generic` | 74.98 G | 0.059 | 74.95 G | 0.058 | 8 |
| `ordered` | 5.87 G | 0.774 | 5.82 G | 0.760 | 36 |
| `wordfreq` | 6.47 G | 0.996 | 6.45 G | 0.996 | 2 |
| store demo | 3.17 G | 1.007 | 3.34 G | 1.000 | 14, 23 |
| the other nine | | 1.000 | | 1.000 | 0 |

Wall time follows the instructions: `ordered` 20% faster, `generic` 17
times, the rest within the noise of a shared machine. The store demo still
compiles 14 instances, 45 functions where it compiled 31, for nothing, as
its generics' time is in comparing strings and compound values, which
instances still call the native for. `botdocs/learn.dfs` is not measured.

The test engines with a JIT -- `jit`, `chaos`, `osr` and the
specialize-ahead-of-time ones in `engine_tests`, and `jit`, `osr` and
`specjit`, `specosr` in `std_engine_tests` -- turn it off, so that generics'
code over descriptors is still what most of them test; `jitspec` and
`jitspecosr` test it on, sampling at every unit of work.

## Open questions

- **Comparing strings and compound values in place.** Scalars are done; see
  [Comparing in place](#comparing-in-place). A string could call the
  runtime's byte comparison without the descriptor walk, and a tuple or
  record compare its fields in order.

- **Exposing it to the backends.** Ahead of time it is a clear win and needs
  nothing of the backends, which already compile instances as ordinary
  functions; what it needs is a decision to turn it on, and tests on each.
- **Inlining order.** Inlining runs after this pass, in `optimize::finish`,
  so a call that inlining exposes stays a call to the generic. Many of the
  standard library's generics are `inline`.
- **Script bodies are not inlined.** A script unit's own body is not
  finished by `optimize::finish` -- only its `nested_units` are -- so its
  calls to `inline` functions are real calls.
- **Partial instances.** Binding some type parameters and renumbering the
  rest is a small change to `substitute`. A generic caller forwarding its `T`
  with a second parameter concrete could use one.

The idea holds: a generic and its instance can stand on either side of any
call site, chosen one site at a time, and the programs mean the same. What is
open is deciding when an instance is worth its compile, which ahead of time
is easy, and at run time is the generic's compiled code's to say.
