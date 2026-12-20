# Testing Under Miri

What runs under Miri, what it costs, and where more coverage would come from.
Written October 2026, after the recipes had rotted and were brought back.

## Contents

- [The problem](#the-problem)
- [What runs](#what-runs)
- [Making it affordable](#making-it-affordable)
- [Compiling natively, running under Miri](#compiling-natively-running-under-miri)
- [Strict provenance](#strict-provenance)
- [What it found](#what-it-found)
- [Where coverage is missing](#where-coverage-is-missing)
- [Next steps](#next-steps)

## The problem

The unsafe code is concentrated: about 1300 `unsafe` in `datalove-rt`, 400
each in the interpreter, `datalove-rti` and the std rider, 150 in
`datalove-datalit`. The native suites exercise all of it, but a misaligned
write or an aliasing violation passes them silently: glibc's allocator returns
16-aligned memory whatever a `Vec<u8>` promises, and x86 does not trap on an
unaligned load. Miri checks those rules as it runs. But nobody ran the `just
test-miri-*` recipes, so they broke: every runtime test stopped at its first
`RtLocal::new`, which asks `pthread_getattr_np` for the stack bounds, and Miri
does not implement that call.

## What runs

| Recipe | What | Time |
| --- | --- | --- |
| `just test-miri-rt` | `datalove-rt` unit tests, proptests at 8 cases | 1 min |
| `just test-miri-rt-tests` | all 21 rt-tests binaries | ~30 min |
| `just test-miri-libs` | rtdt, datalit and interpreter unit tests | 3 min |
| `just test-miri-interp FILTER` | engine fixtures, walker and bytecode | see below |
| `just test-miri-replay` | all 182 std fixtures, walker and bytecode | ~2 h |

Stacked borrows is the default model and the stricter one for most code. Two
places need tree borrows instead: anything that reaches salsa or rayon, whose
crossbeam-epoch stacked borrows rejects. That is `roundtrip_tests` and every
fixture suite. Tree borrows is not uniformly weaker, though: it rejected
`debuglog_local` reading a local after lending a `*mut` to it, which stacked
borrows allows.

Under Miri, `RtLocal` has no native stack limit (`thread_stack` returns
`None`, as on non-Linux targets), so the interpreter's stack check never fires.

## Making it affordable

Miri runs code a few hundred to a few thousand times slower than native,
unevenly. Three things dominated, none of them the code under test.

**Proptests.** At the default 256 cases the rt-tests proptests run for hours.
The recipes set `PROPTEST_CASES=8`: what Miri checks is the code path, which a
few cases cover.

**Large collections.** A few B-tree tests build trees of 1000 to 5000 keys,
and some check the whole tree's shape after each removal. One of them ran 45
minutes without finishing. Under Miri, `datalove_rt_tests::sizes` and `size`
cap them at 300. The node capacities are 11 and 12, so 300 still reaches
three levels, past the 133/144/145 depth boundaries the tests are built
around.

**Exhaustive tests.** Two `datalove-rtdt` tests added in November and
December walk whole spaces, and each ran over an hour under Miri: the
bisimilarity check over every graph of four nodes (194,481 of them), which
stops at three under Miri, and the walk over all seven million dates, which
is ignored under Miri since it has no unsafe code in it. A test that takes
seconds natively is a likely suspect; `cargo +nightly test -- -Zunstable-options
--report-time` finds them.

**The fixture harness.** A profile of one engine fixture under Miri (run
with `-Zmiri-report-progress=N`, which prints the interpreted stack every N
basic blocks and works as a sampling profiler) put 18 of 23 samples in
`ExampleTestRunner` before any fixture ran: `Path` parsing and comparison of
the 2059 directory entries. `find_test_fixtures` now matches and sorts on the
file name as a string. One fixture went from 5m10s to 2m09s; most of what is
left is a fixed cost per run.

That still leaves about three CPU-minutes per fixture, across the seven
configurations Miri runs (walker, bytecode, plain bytecode, and the four
const and specialization variants), almost all of it compiling. The whole
corpus is two days of CPU. A sample is the practical unit: every 8th fixture
plus the bigint ones, 137 in all, ran as three concurrent `cargo miri test`
processes over one build (a running test holds no cargo lock) in 2h20m each.
After the fixes below, all 137 pass.

## Compiling natively, running under Miri

The compiler has no `unsafe` and is nearly all of a fixture's cost under
Miri. For the standard library it is worse than that: `std_engine_tests`
compiles `sys/std` before its first fixture, and under Miri that ran 360
million basic blocks without finishing. So the std rider, with 380 `unsafe`,
was out of reach.

`tests/ir_replay_tests.rs` in `datalove-datafun` splits the two. Run
natively, it compiles each fixture in `fixtures/std_tests` and writes its two
script units (the body, and `output`) to `target/ir-replay/std`, then replays
them natively as a check. Run under Miri, it only replays: it reads the units
back into a `ScriptExecutor::new`, which needs no compiler, registers the std
rider's natives from `datalove_rider_sys_std::symbols()` (linked in, since
Miri cannot load a library), and runs the walker, the bytecode and the plain
bytecode against the expected file. `just test-miri-replay` does both.

Two things made it fast.

- **Each fixture carries only the library functions it can reach.** The
  whole registry is 875 KB of RON, and parsing it under Miri took longer than
  any fixture. Walking `Call` and `ComptimeCall` targets from the two units
  leaves 1 to 58 KB per fixture. That the native replay passes with the
  pruned registry is the check that nothing is reached another way.
- **RON, not JSON.** JSON writes NaN and the infinities as `null`.

A fixture costs seconds to a minute under Miri this way, against hours.

Miri adds a few ULPs of random error to `exp`, `ln`, `pow` and the like,
since platforms are not held to exact results there, which changes
`96_f64_transcendental`'s output. The recipe passes
`-Zmiri-deterministic-floats`.

The same split would make the whole engine corpus affordable: its fixtures
are worldfiles of several sections rather than one script, so it needs a
little more than this test does.

## Strict provenance

Every recipe passes `-Zmiri-strict-provenance`, added December 2026. Without
it Miri runs the permissive model: a pointer cast from an integer gets the
provenance of some earlier exposed pointer at that address, so code that
round-trips pointers through `usize` passes whether or not it would be
sound to optimize. With it, an integer-to-pointer cast is an error.

The exceptions are `roundtrip_tests` and `test-miri-interp`, the two that
reach crossbeam-epoch through salsa or rayon and already run under tree
borrows for it. crossbeam-epoch 0.9.18 makes pointers from integers in
`Pointable::deref`, on the first use of its thread-local handle, so those
runs stop there under strict provenance before reaching our code.
`test-miri-replay` does not reach it and keeps the flag.

Making the runtime pass took these changes:

- **The allocator's `align_up_ptr`** rounded a large allocation's address
  as a `usize` and cast it back. It uses `map_addr`.
- **The shadow stack's top and limit were `usize`** in `RtHeader`, so every
  bump, in the runtime and in the interpreter's copy of it, made a pointer
  from an integer. They are `*mut u8` and bumped with `map_addr` and
  `wrapping_add`, so each allocation keeps its chunk's provenance. Compiled
  code reads and writes the same words, so the ABI is unchanged; the C
  backend's header still declares them `uintptr_t`.
- **The words compiled code is entered with were `usize`.** `call_words`
  and `CallDispatcher::call_compiled` take `*mut u8`, as the native
  call path's `CWord` already did.
- **Values were moved as integers.** `rtdt::bytes::copy_value` copied a
  value of 8 to 32 bytes as `u64` words, and the bytecode's `Copy8` as one
  `u64`. An integer load drops the provenance of a pointer in the value, so
  a string moved into a `data` box had a buffer the program could no longer
  free; and reading padding as an integer is undefined besides. Both copy
  `MaybeUninit` words, which carry provenance and uninitialized bytes and
  compile to the same moves.

The first strict run of `test-miri-libs` also caught an aliasing bug that
the flag had nothing to do with, in code newer than the last run: the
descriptor builders `rtdt::build::{tuple, struct_, enum_}` stored
`parts.as_ptr()` in the descriptor, then wrote the offsets through
`parts.iter_mut()`, which invalidates that pointer under stacked borrows.
They take one `as_mut_ptr()` and do both through it.

Pointer-to-integer casts are allowed under the flag, but their intent is
spelled out. An address used as an identity, a hash input or for arithmetic
is `.addr()`. One baked into generated code or published in a cell that
generated code reads, which the JIT's code dereferences without Rust
seeing it, is `.expose_provenance()`, and the one address the JIT gets back
from outside Rust, a native symbol, is `with_exposed_provenance`.

Miri does not run JIT code, so it cannot check those exposures. To find new
implicit casts anywhere in the workspace, ask nightly rustc:

```
RUSTFLAGS="-Zcrate-attr=feature(strict_provenance_lints) -Wimplicit_provenance_casts" \
    CARGO_TARGET_DIR=target/provenance cargo +nightly check --workspace --tests
```

Zero-sized values follow two rules, one for a value standing alone and one
for a collection's buffer:

- **A zero-sized value's address is its alignment, with no provenance**,
  from `rtdt::bytes::zero_sized`: `AlignedBuffer`'s empty buffers and a
  set's values. That is sound: accesses of zero bytes need no provenance,
  only a non-null, aligned pointer, and nothing offsets such a pointer by
  more than zero. The Kani harness `zero_sized_is_aligned` proves it aligned
  for every alignment. `NonNull::dangling` is not a substitute: its address
  is 1 whatever the alignment. Descriptors point their empty runs the same
  way, and Cranelift's emitter writes the same address.
- **A collection's data pointer is null exactly when it has no capacity.**
  A list or table of zero-sized elements with any rows holds a block of no
  bytes from the runtime's allocator, which hands those out and takes them
  back like any other. Readers take a null buffer for the empty collection,
  so a table that kept rows with a null buffer lost them through a clone or
  a print. That happened twice. Tables whose columns were all zero-sized
  were fixed in September. Tables of no columns, `{||}`, were fixed in
  December: pushing rows left a null buffer, building from rows dropped
  them, and the binary decoder had worked around the second by writing the
  null-buffer shape itself. The Kani harness
  `table_of_no_columns_needs_no_bytes` proves the size and alignment such a
  table asks the allocator for.

## What it found

Each of these passed the native suites, including under the leak checker.

- **`set a += a` was UB in the runtime.** `int_add_assign_impl` evaluated
  `&mut *a` before reading `b.data` through the shared `b`, and `b` may be
  `a`. The function's own docs say it supports that alias.
- **`data_borrow` scratch was under-aligned.** It writes a `u64` into the
  scratch it is lent; the interpreter's CTFE and a test lent `[u8; 16]`.
  `dyn_ops::place_bits` had the same mistake on its own stack.
- **CTFE's buffers were `Vec<u8>`.** The result and early-return buffers,
  the copy of a packed `data`, and the element and row buffers that
  constants are built in, all hold typed values. Miri placed one at a 2-byte
  address and the interpreter wrote an `Int` there. They are
  `AlignedBuffer`s now; `rider_helpers::write_string_list` had the same
  problem and uses a `Vec<MaybeUninit<String>>`.
- **CTFE destroyed a buffer it never wrote.** It destroyed both the result
  and the early-return buffer, though a unit writes one. The other held
  zeroes, which is no valid `ResultTag`.
- **`debuglog_local` read its temp string around the pointer it lent.**
  Rejected by tree borrows, on every `debuglog` of every fixture.
- **Every native call passed its words as integers.** `call_c` transmuted
  each rider function to `fn(usize, ...) -> u8`, and the riders take
  pointers; integers and pointers are not ABI-compatible, and the cast
  dropped the pointers' provenance. The words are `CWord = *mut u8` now.
- **`clone_impl` held a `&mut RtLocal` across its own recursion.** Each
  recursive call borrows the runtime mutably from the raw handle, which ends
  the outer borrow, and the list, tensor and boxed arms used it afterwards.
  They borrow afresh through `local(rt)`.
- **`debuglog_local` held a `&mut RtLocal` across the pretty-print**, which
  reallocates through the handle, and read the debug mode through it
  afterwards. The replay never logged into the buffer, so a unit test now
  does. It was one of a class: most of the runtime's internal functions
  took the handle and made their own `&mut RtLocal` of it, and several
  carried comments about taking it again "to satisfy Stacked Borrows".
  Now an entry point of the C API makes the one `&mut RtLocal`, in
  `rt_local::from_handle`, and everything inside is handed that reference
  and reborrows it; nothing casts it back to a handle. That is sound
  because the runtime calls out to nothing that could call back in.
- **The interpreter's static const pool moved a `Box` after lending a
  pointer into it.** Moving a `Box` asserts it is the only way in. The
  storage is a `Vec`.
- **A stale cached layout was caught only in debug builds.** Not Miri's
  find, but the leak's neighbour. The layout cache is keyed by function
  identity, and a replaced body is told apart only by its callers calling
  `forget_*`; the check that the cached layout still fits the body was a
  `debug_assert!`, so a missed `forget` was memory corruption in a release
  build. It is an `assert!`, and so is the check that no frame runs when
  bodies are forgotten.
- **A recursive function's bytecode and layout leaked.** A layout keeps the
  body lowered against it, and the body's call sites keep their callees'
  layouts and bodies, so recursion is a reference cycle. The native leak
  check watches the runtime's allocator, not the Rust heap, and missed it.
  The cycles are broken wherever layouts are let go: when the interpreter
  drops, and in `forget_compiled_bodies` and `forget_bodies`, which an
  edit, a truncation, a module swap and every CTFE evaluation go through.
  The replay reruns each fixture's body in place so that Miri sees the
  second of those.
- **The std rider's `string_remove` and both inserts** passed
  `bytes.as_ptr()` and `bytes.as_mut_ptr()` to one `ptr::copy`; the second
  borrow ends the first.
- **Test bugs:** a destroy through a pointer from `&string`, `element_ptr`
  given the address 0x1000, a test arena moving a `Box` after lending a
  pointer into it, tydescs leaked by `table_tests`.

## Where coverage is missing

**Most of the engine fixture corpus**, for cost, until it is replayed the way
the std fixtures are.

**The std rider's natives that no fixture calls.**

**`datalove-rti`'s call wrappers** have no tests of their own; they run when a
rider calls them.

**The JIT and the AOT backends** are out of reach by construction: Miri does
not run generated code.

## Next steps

In order of payoff per effort.

1. **Replay the engine corpus** as the std fixtures are: a worldfile's
   script sections compiled natively and run under Miri, with the
   specialization variants compiled natively too.
2. **Direct tests of the std rider's natives.** They are `extern "C"`
   functions over an `RtLocal` handle; calling them from a unit test needs
   no compiler, and runs under Miri in seconds.
3. **Tree borrows for the rt-tests as a second pass.** The two models
   catch different things; the debuglog bug is one stacked borrows passed.
4. **A scheduled sweep** of the fixture sample, since it is too slow for CI
   but finds real bugs; a `just` recipe that shards it would do.
