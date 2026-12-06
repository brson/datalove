# Coverage-Guided Fuzzing

What the fuzz targets in `crates/datalove-fuzz` are, how to run them, and
where they should go next. Written November 2026, when the crate was a
prototype.

## Contents

- [The problem](#the-problem)
- [The targets](#the-targets)
- [Running them](#running-them)
- [Worldgen as a fuzz target](#worldgen-as-a-fuzz-target)
- [Shrinking a failure](#shrinking-a-failure)
- [Regressions](#regressions)
- [What it found](#what-it-found)
- [Choice of engine](#choice-of-engine)
- [Next steps](#next-steps)

## The problem

The workspace already has random testing. `just test-worldgen-engines`,
`test-worldgen-coverage`, `test-generative-reactive`, `test-ownership-fuzz`
and `test-generative-random` all draw seeds from a range, generate programs
from each seed, and check them. These suites are blind: a seed that reaches
code no other seed reached is kept no more than one that reaches nothing new.
A coverage-guided fuzzer keeps the inputs that reach new edges and mutates
them, so it can go deeper than a run of seeds over the same time.

## The targets

Each target is a plain function `fn(&[u8])` in `crates/datalove-fuzz/src/lib.rs`
that panics on a bug. The binaries in `fuzz_targets/` wrap them for
libFuzzer, and `tests/regressions.rs` calls them directly, so no particular
engine is built in.

| Target | Input | Oracle |
|---|---|---|
| `parse` | datafun source, invalid UTF-8 replaced | no panic |
| `compile` | a script, through parsing, resolution, typing, ownership and lowering | no panic; a failure has diagnostics; a success has IR |
| `worldgen` | worldgen's choices | every unit of the generated world compiles |
| `engines` | worldgen's choices | the same, and every in-process engine observes what the IR walker did |
| `reactive` | a script session's units and the changes made to them | after every change, the session is what a fresh run of its code leaves |

`parse` and `compile` mutate text, so most of their inputs are rejected
early, by the parser. Seeding them with every tracked `.dfs` file helps them
start from programs that get further. `worldgen` makes only well-typed
programs, so it reaches the type checker, ownership and lowering on every
input.

`engines` is the fuzzed form of `just test-worldgen-engines`. It includes
datalove-tests' `tests/engines/mod.rs` with `#[path]` and calls its
`check`, so it holds the engines to the same reference and the same list
of engines as `engine_tests` does. `WorldGenConfig::everything()` never writes
a world as one fragment, so the AOT backends never apply. They would need a
C compiler and a process for each input. Each input runs about ten
analyses, so `engines` is much slower than `worldgen`. The recipe starts it
from `worldgen`'s corpus, which has inputs of the same kind and is cheaper
to grow.

`reactive` is the fuzzed form of `generative_reactive_tests`. It includes
that test with `#[path]`, as `engines` includes its harness, and its
`case_of_bytes` makes the case from the input:

- The first byte's low bit picks a dense session or a generated one.
- For a generated session, the next 256 bytes are what the changes draw.
  The rest is what worldgen makes the session from (`gen_session_with`).
- For a dense session, the bytes after the first are all its draws.

The session's bytes come last because session generation draws without
bound. Past the end of its bytes it draws from their hash, and a session
that draws more does not move the changes. The oracle is the test's
`check_bytes`: every step must agree with a fresh run, nothing may panic
or crash, and every unit of a generated session must compile as entered.
The session runs through the chaos JIT, as the test runs it.

The target makes about 3 executions a second. A dense session's
deliberate stack overflow, the `downN` unit, takes about 600 MB of
interpreter frames before the runtime error. That memory is freed when
the case ends, but it is what libFuzzer's `rss:` reports, since that
figure is the peak.

## Running them

```
cargo install cargo-fuzz
just fuzz parse            # 600 seconds
just fuzz compile 3600
just fuzz worldgen 600 -jobs=4
just fuzz reactive 3600 -fork=3 -ignore_crashes=1
```

The recipe calls `cargo +nightly fuzz run --fuzz-dir crates/datalove-fuzz
--features libfuzzer -s none -a`:

- `-s none` turns ASan off. Almost all of the compiler is safe Rust, so ASan
  would cost speed and find little.
- `-a` keeps debug assertions on, because most of the compiler's oracles are
  debug assertions.

The corpus is kept in `crates/datalove-fuzz/corpus/<target>` and crashes are
written to `artifacts/<target>`. Both are ignored by git. Seeds for `parse`
and `compile` are copied to `crates/datalove-fuzz/target/seeds`.

The `libfuzzer` feature is off by default. That way the workspace build and
`just test` never build libFuzzer, and the targets still run in
`just test` through the regression test.

## Worldgen as a fuzz target

Worldgen draws all its choices from a `SeededRng`.
`SeededRng::from_bytes` (in `crates/bcts/src/random.rs`) makes a generator
whose draws are the fuzzer's input, read in order. Because of this, a mutated
byte is a changed choice: the fuzzer steers a generator that was written
against a seed. `gen_worldfile_with` takes such a generator. It is not
tracked by salsa, since the generator is not salsa input.

When the input runs out, the draws come from a Pcg64 seeded with a hash of
the input. At first the draws were zeros instead, and that hung. Worldgen
draws until it gets a name it has not used yet (for example,
`ast_gen.rs`'s variant names), so it drew the same name forever. The
fuzzer reported this as a timeout. Draws after the end must therefore keep
varying. They are still deterministic, so an input reproduces.

The fuzzer cannot steer what comes after its input, so the recipe gives
`worldgen` full-length inputs from the start (`-max_len=2048
-len_control=0`). Without these flags, libFuzzer starts with inputs a few
bytes long, and the hash-seeded generator makes nearly every choice.

## Shrinking a failure

A failing `worldgen` or `engines` input is a few hundred bytes of
generator choices. libFuzzer's `-minimize_crash` shrinks those bytes, but a
shorter input is a different world, not a smaller one. Shrink the world
instead:

```
just fuzz-shrink crates/datalove-fuzz/artifacts/engines/crash-<hash>
```

The `world` binary in `datalove-fuzz` prints the world the input makes,
through `world_of`, the same function both targets call.
`worldgen_engine_tests` with `WORLDGEN_ENGINES_SHRINK` set checks that
world in a process of its own. If the world fails, the test shrinks it
with the shrinker it uses for failing seeds: sections, then blocks, then
lines are dropped while it still fails the same way. The shrunk world is
written under `target/tmp/worldgen-engines/`. Make it an `engine_tests`
fixture with a comment saying what it shows, and fix the bug. The fixture
is what keeps the bug fixed; see [Regressions](#regressions) for why the
input is not saved.

Two things make a shrink faster and smaller. First, set
`DATALOVE_TEST_ENGINES` to the engine that failed, which each candidate's
process inherits: otherwise every candidate runs every engine, the AOT
backends' C builds included. Second, expect a failure that needs `chaos`
to shrink poorly. Its draws are seeded from the program's text, so most
cuts change which functions it compiles and stop the failure, whether or
not the cut code mattered. Finish such a world by hand.

A candidate has to keep compiling. The check fails a world with a unit
that does not compile as soon as the reference has run, before any engine
does, so an engine's crash cannot hide that a cut broke a unit.

The check is the test's, not the target's. It runs every engine,
including the AOT backends where they apply, and requires every unit to
compile. That is at least as strict as either target, so a world that
fails a target also fails here.

The recipe was tried on a planted fault. The bytecode's `CmpI64` was made
to give the wrong answer when its left operand is odd. A corpus input
whose world caught it, as `plain` differing from the reference, shrank
from 195 lines to 14 in 26 seconds:

```
require module sys/std/i64
fun sf0(p0: u64, p1: %{bool -> #{i32}})
  debuglog p0
end fun
call sf0(i64.abs_diff(: i64 / 53, -!(: i64 / 119)), %{})
```

(Section headers are left out here.)

A failing `reactive` input is shrunk by the reactive test's own shrinker,
which drops changes, then units, then lines:

```
just fuzz-shrink-reactive crates/datalove-fuzz/artifacts/reactive/crash-<hash>
```

That sets `GENERATIVE_REACTIVE_INPUT`, for which the test makes the case
of the input's bytes, checks it, shrinks it if it fails, and writes it out
as a session file that `GENERATIVE_REACTIVE_WORLD` runs. The pipeline was
tried on a planted fault, which skipped rerunning the last of the units
an edit rederived. A corpus input failed from its fourth step on, and
shrank in 31 seconds to two units and a move.

## Regressions

`just test` replays every input saved as
`crates/datalove-fuzz/regressions/<target>/<name>` through its target, plus
an empty input for each target.

Save an input there only for `parse` and `compile`, whose input is source
text. For `worldgen`, `engines` and `reactive` the input is the generator's
choices, and it makes the program it made only as long as the generator
draws as it did. Once the generator changes, the same bytes make another
program, which passes, and the regression goes on passing without testing
anything. Keep such a crash as source instead: an `engine_tests` fixture
for `engines`, a session under `datalove-tests/tests/generative_reactive/`
for `reactive`, and a test in the generator or `bcts` for a bug in the
generator itself. The first four regressions were bytes, and were dropped
for this reason when worldgen's configuration was rewritten (December
2026); each of the bugs is kept as below.

## What it found

The first runs, on 4 cores:

- `parse`: 150k executions in 120 seconds, 7.4k coverage counters, no crash.
- `compile`: 129k executions in 180 seconds, coverage from 28.0k to 29.4k
  counters, no crash.
- `worldgen`: the hang described above, in `from_bytes` itself. It is kept
  as `bcts`'s `bytes_run_out_into_varied_draws`.

After the fix, `worldgen` ran 6.5k executions in 600 seconds, starting from
an empty corpus. It found no crash. Coverage rose from 32.0k to 45.9k
counters, and the corpus grew to 3.4k inputs, still adding one on almost
every execution when the time ran out. At 10 executions a second it is
slow: each execution compiles a whole world. It is worth running for hours,
on all cores with `-jobs`.

The first `engines` run started from `worldgen`'s 3.2k inputs and found no
difference between engines. At 3 executions a second, loading those inputs
took the whole run, 820 seconds, and the fuzzer mutated nothing. It still
ran 3.2k coverage-diverse worlds on every in-process engine and reached
70.1k counters.

Most of that time went to libFuzzer's comparison tracing, not the
compiler. A profile of `worldgen` put 40% of the time in
`__sanitizer_cov_trace_*cmp*`. Comparison tracing helps a fuzzer match
constants that a parser looks for, and does little for a random
generator's draws. Built with `--no-trace-compares`, `worldgen` replays
twice as fast, 100 executions a second against 50, and covers the same on
the same 200 inputs. The recipe builds `worldgen` and `engines` that way,
in `target/fuzz-nocmp`. `parse` and `compile` keep comparison tracing. In
a plain release build without instrumentation, a world's reference
analysis takes about 7 ms, and each other engine adds 4 to 7 ms. No engine
stands out.

Built that way, `engines -jobs=3 -workers=3` for 900 seconds ran 6.3k
executions per job, about 3k of them mutations after loading. It found no
failure, and coverage rose from 70.1k to 70.8k. Each job's RSS grew from 300 to 550 MB over the run.

That growth was JIT memory that was never freed, and it has since been
fixed. Running the same 150 worlds four times in a plain release build,
with one engine at a time, `jit` and `chaos` grew by 5 MB a round and 1.2k
memory mappings, about 33 KB and 8 mappings a world. `osr` grew less, and
the engines without a JIT not at all.

cranelift-jit leaks on purpose. Its memory providers leak whatever has been
finalized when they are dropped, so that function pointers stay valid. Only
the unsafe `JITModule::free_memory` frees it, and nothing called it. So
every `JitEngine` leaked its 64 MB arena reservation and all it had
compiled, including the type descriptors `TyDescEmitter` writes there.

It could not be freed when the engine drops. Values made by compiled code
point at those descriptors: `data` constants and `AnyPack`s, for example.
Such values outlive the dispatcher when it is taken out of a session that
goes on: the engines harness does this to read stats, `script-engine`'s
`take_dispatcher` does it, and so does `generative_reactive_tests`. What
does hold is that every such value is gone once the interpreter's runtime
shuts down, as the leak check confirms.

So the compiler now gives its module, when dropped, to a shared
`CodeMemory`. Every interpreter the dispatcher is installed in holds a
share, through `CallDispatcher::code_memory`, in its last field, which is
dropped after the runtime. When the last share goes, the memory is freed.
Compiled code is never entered after that: a call site enters it only
under the dispatcher epoch it was planned in, and taking or replacing the
dispatcher changes the epoch. After the fix, all three engines stay flat,
at 26 MB and 58 mappings. Freed arenas are unmapped, so a stale pointer
into one faults. `just test` passed, as did the extended worldgen-engines
and generative-reactive runs.

Since then the JIT's code points at the interpreter's descriptors, from
its `IrTyDescTable`, rather than emitting its own into the arena
(`InterpTyDescs` in the JIT's `compiler.rs`), so no value points into the
arena any more. What still holds it until the runtime shuts down is the
code: a frame running it, or a call site that could enter it. Between
calls neither is left, and `IrInterpreter::replace_dispatcher` frees it
then; the REPL's `/jit reset` is the one caller.

With `-jobs`, libFuzzer writes
`fuzz-<n>.log` in the current directory.

The first long run, `engines` in fork mode with 3 workers, found a real
bug in 18 minutes, kept as the fixture below.

- **The bug.** A copied value passed twice, as `pair(a, b)` with `a` and
  `b` both copies of one `bool`, is read from its one place in the frame
  for both arguments. When the bytecode made that call into compiled code,
  through a planned call under `chaos`, both parameters got one address.
- **Why it matters.** Compiled code takes its arguments as its own, and
  passed both to `dtlv_rti_btreemap_insert_local`. That function's
  disjointness check aborted: "`key_in` overlaps `value_in`".
- **The fix.** A compiled caller already copies a repeated argument
  (`FunctionCompiler::arg_ptr`), and the bytecode's planned calls now do
  too (`own_repeat`). That includes planned calls to rider functions: the
  std rider takes such an argument as `AnyOwned`, and nothing checks it
  there.
- **Fixture:** `dual_1018_copied_value_twice_into_compiled_code`. It
  depends on the chaos seed its text makes, so an edit can lose the
  failure; see the fixture's comment.
- **How it was found.** The trail went from the abort's backtrace to an
  anonymous JIT frame, then through `DATALOVE_PERF_MAP` to compiled
  `gen0_0`, entered by `call_planned_jit`.

The first long `reactive` run, 6 hours in fork mode with 3 workers, ran
65k executions at 1 to 2 a second. Coverage rose from 56.5k to 82.2k
counters and was still rising, and the corpus grew from 703 inputs to 12k.
It found four crashes in its first 85 minutes and none after, all in dense
sessions. They are two bugs:

- **A delete left a `set` failing.** Units `var y: int = 199`,
  `let y: int = 0`, `let t0: int = y` and `set y = 164`, then delete the
  `let y`. The `set` failed against the `let`, and should compile against
  the `var` once the `let` is gone. But `int` is not a copy type, so
  `let t0` takes `y`, and the delete's seeds stopped at a take between the
  deleted unit and the `set`. The binding taken was the deleted unit's,
  though, so the `set` finds another binding now. It is fixed in
  `departure`, and kept as the session
  `delete-a-shadow-a-take-stood-in-front-of`.
- **The compiler panicked** with "`x` is named at position 5 and bound by no
  unit before it that failed". A unit that took `y` was taken to still take
  it when an edit removed the `y` it took, so a unit after it that failed to
  typecheck for want of `y` was not reached, and its record kept names the
  typechecker no longer provides. The still-taken rule now needs the binding
  to exist. Kept as the session `take-of-a-binding-an-edit-removed-stays-reached`,
  with fault F34.

## Choice of engine

libFuzzer is in maintenance mode, but it is still the shortest path:
`cargo fuzz` builds the binaries and runs them. The targets take `&[u8]` and
do not depend on libFuzzer, so they can move:

- **AFL++ through [ziggy](https://github.com/srlabs/ziggy)** runs AFL++ and
  libFuzzer together on the same targets and merges their corpora. AFL++ is
  where most mutation research lands now. This is the next engine to try.
- **LibAFL** builds custom fuzzers, including grammar-aware mutation
  (Nautilus) for `compile`, so it would not depend on text mutation
  happening to produce something the parser accepts.
- **[bolero](https://github.com/camshaft/bolero)** runs one harness under
  libFuzzer, AFL, honggfuzz and Kani, and as a plain test.

## Next steps

- Run `engines` for hours, with `-jobs`, after `cargo fuzz cmin` has
  minimized the corpus. The leak that limited long runs is fixed.
- Stable choices from bytes. Each `random_range` now takes a 4-byte draw,
  with rejection sampling, so one mutated byte can move every choice after
  it. Drawing small choices from a byte each, as Hypothesis does, would
  keep a mutation local.
- Nearly valid programs for `compile`. Generate a world from the start of
  the input, then make text edits from the rest. That would reach the error
  paths of the type checker, ownership and lowering, which neither text
  mutation nor worldgen reaches.
- Move `tests/engines/mod.rs` into a library crate, instead of including it
  by path.
- Run `worldgen` with fewer features than `WorldGenConfig::everything()`,
  such as the formal tests' config.
- Try ziggy.
