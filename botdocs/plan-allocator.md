# Allocation Directed by Types and Scopes

Written December 2026 from a read of the runtime allocator and the
collections. Phase 1, leaves fitted to their blocks, is done; see
[As built](#as-built). A census of what the benchmarks allocate reordered the
rest; see [What the programs allocate](#what-the-programs-allocate).

The runtime allocator (`crates/datalove-rt/src/c/impls/alloc.rs`) is
told the type of everything it allocates, and the compiler knows where every
value dies, but neither fact shapes how memory is laid out or reused. The
allocator is a single-threaded segregated free list of power-of-two classes,
and the collections ask it for whatever size their layout happens to come to.
The result was that a `#{string}` spent a quarter of every leaf on padding
to the next class, and a loop that builds a scratch list regrows it
from four elements every iteration. Therefore: first make the collections
ask for sizes that fill their classes, which needs no analysis at all; then
use the ownership analysis, which already knows where values die, to reuse
memory a value is about to give up.

## Contents

- [What the allocator knows](#what-the-allocator-knows)
- [Type-directed changes](#type-directed-changes)
- [The collections, one by one](#the-collections-one-by-one)
- [Scope-directed changes](#scope-directed-changes)
- [As built](#as-built)
- [What the programs allocate](#what-the-programs-allocate)
- [What strings cost](#what-strings-cost)
- [Phases](#phases)
- [Open questions](#open-questions)

## What the allocator knows

Sizes up to 128 KiB are served from 15 power-of-two classes, popped and pushed
inline; larger requests are each their own mapping, the last four freed kept
for reuse. Freed blocks are never returned to the system
([issues.md](issues.md#the-allocator-keeps-every-block-it-has-ever-handed-out)).

Every `free` is told the size, alignment and count the block was allocated
with, so blocks carry no headers. Beyond that, Datalove gives an allocator
more than most get:

- **Ownership is unique and there are no first-class references.** A value
  leaves its scope only by being moved: `ret`, an `out` argument, an `in`
  argument, or a store into another value. A `ref` argument cannot be kept.
  Escape analysis is close to syntactic.
- **Drops are decided statically.** `DropSchedule` names the point at which
  every binding dies, including `loop_body_end`
  ([compiler-guide.md](compiler-guide.md#drop-schedule)).
- **Many sizes are fixed per type.** A map's or set's nodes, a box, a tensor's
  header: each is one size for the type, known when its descriptor is built.
- **There is already a per-frame bump allocator.** The shadow stack
  (`crates/datalove-rt/src/c/impls/shadow.rs`) holds dynamically sized values,
  and compiled code bumps it inline through `RtHeader`.

## Type-directed changes

### Nodes that fill their class

Map and set nodes held eleven entries whatever the key and value were, so
their size landed wherever it landed within its class:

| Map | Leaf | Internal |
|---|---|---|
| `{u32: u32}` | 104 B in 128 (18% waste) | 152 B in 256 (40%) |
| `{u64: u64}` | 192 B in 256 (25%) | 192 B in 256 (25%) |
| `{string: u32}` | 240 B in 256 (6%) | 280 B in 512 (45%) |
| `{string: string}` | 368 B in 512 (28%) | 280 B in 512 (45%) |
| `{u32: <24-byte struct>}` | 328 B in 512 (35%) | 152 B in 256 (40%) |

The fix is a capacity per type and per node kind: the largest that fits in the
block the eleven-entry node would have taken anyway. A node never grows into a
larger class, so no tree uses more memory than before, and most get wider,
shallower trees for free. The capacity goes into the node layouts the
descriptors already carry (`MapNodeLeafLayout` and the rest), which every
producer of descriptors builds with the same functions in
`crates/datalove-rtdt/src/layout.rs`. Measured, it paid only for leaves; see
[As built](#as-built).

### Capacities rounded up to the class

The same holds for lists and strings: a list of 24-byte elements at capacity 4
asks for 96 bytes and gets a 128-byte block. Rounding the capacity up to what
the block holds is free, and the capacity is already in the header, so `free`
is still told the right count. This is jemalloc's `nallocx`.

### Finer classes, chosen at compile time

Power-of-two classes waste a quarter on average. mimalloc and jemalloc use
about four classes per doubling, at the price of a slower size-to-class
lookup. For the fixed sizes, the class index can be computed once into the
descriptor, or into compiled code as a constant, and the lookup disappears;
only variable-length buffers would compute it at run time. This is worth
doing after the rounding above, which captures much of the same waste for
the collections that matter.

### Remapping large buffers

Above 128 KiB each allocation is its own mapping, so growing a large list,
string or table could `mremap` in place instead of copying.

## The collections, one by one

- **List and string**: contiguous, grown by doubling. Rounding and remapping
  apply, and so do the reuse changes below. A small-string representation,
  bytes inline in the 16-byte header, would avoid most allocations of map
  keys, but it is a change of representation rather than of the allocator.
- **Map and set**: fixed-size nodes, churned by splits and merges. Node
  capacity is the change. A slab per node layout would add locality on walks,
  but nothing measured asks for it.
- **Table**: one buffer holding every column at the table's capacity, so
  growing moves every column, and `table_grow` copies one element at a time
  (`crates/datalove-rt/src/c/impls/table.rs`). One copy per column is the
  first fix. Fixed-size row chunks, as Arrow and DuckDB batch, would end the
  large reallocations and give each chunk a fixed class.
- **Box**: fixed size, allocated in whole trees. The best candidate for a
  slab per type, and later for freeing a region at once.
- **Tensor**: three allocations, data, shape and strides, always freed
  together. They could be one.
- **Int**: a value small enough to sit in the header would need no limbs. Like
  small strings, this is representation.

## Scope-directed changes

These need the ownership analysis, from least to most work.

### Buffers reused across iterations

A collection created in a loop body, dropped at `loop_body_end` and never
moved out can be cleared and reused rather than dropped and rebuilt. The free
list already makes the allocation cheap. What reuse saves is regrowing
through 4, 8, 16 and on every iteration. The drop schedule already says what
dies at the end of the body.

### Reusing a dropped value in place

When a value is consumed and a value of compatible layout is built from it,
`let ys = map(xs, f)`, the new value can be written into the old one's memory.
Koka (Perceus) and Lean 4 (reset/reuse) do this behind a check that the
reference count is one. Datalove's ownership is unique statically, so the
reuse needs no check. This is likely the largest win available to a language
with value semantics, and the most work.

### Containers on the shadow stack

A container that never escapes its frame could take its buffer from the
shadow stack. The difficulty is that a callee handed it `mut` can grow it or
replace it, freeing a buffer the frame will also reclaim. Three ways out:

1. Only containers touched by nothing but runtime intrinsics and `ref`
   arguments. Safe, simple, and rarely applicable.
2. A bit in the header saying the buffer is not the heap's, the high bit of
   the capacity for instance. Growing copies to the heap and clears it;
   destroying skips the free. This is how SmallVec and Swift's stack-promoted
   arrays work, and it lets a callee do anything. It changes the list ABI that
   riders see.
3. Summaries of which `mut` parameters a function may reallocate, computed
   bottom-up. Precise, but recursion and generics make it hard.

The second is the one to try first. A region freed at once only saves the
walk when the elements' own allocations are in it too, so the win is confined
to containers of plain values and to trees of boxes. The zipper heaps in
`mandocs/zipper-heaps.md` are the general form of this idea, and the header
bit is a first step toward them.

### Skipping drops at exit

Destroying a large map just before the process exits walks every node for
nothing: `discard_all` unmaps everything after. This conflicts with the leak
check, so it would be a runtime decision in `Ignore` mode, not a compiler one.

## As built

Every node layout carries a `capacity` (`crates/datalove-rtdt/src/lib.rs`),
which `btreemap.rs` reads in place of the old constant (for sets too, since
December 2026 a map whose values are `()`), along with
a minimum of `node_min_len(capacity)`. A leaf has room for as many entries as
fit in the block eleven take (`fill_block` in
`crates/datalove-rtdt/src/layout.rs`), up to 32. The layouts learn the blocks
from `alloc_block_size`, and the allocator takes its largest class and page
size from the same place, so the two cannot drift. Some capacities:

| Leaf | Was | Now |
|---|---|---|
| `{u32: u32}` | 11, 104 B in 128 | 14, 128 B; 12, 112 B with its keys padded to whole vectors |
| `{string: u32}` | 11, 240 B in 256 | 12, 256 B; 17, 496 B in 512 with prefixes |
| `#{string}` | 11, 192 B in 256 | 15, 256 B; 20, 496 B in 512 with prefixes |

A node of `string` keys has since kept an 8-byte prefix of each beside it,
which puts eleven of them past 256 bytes; see
[btree.md](btree.md).

Internal nodes keep eleven keys. Fitting them as well widened a `string`
map's internal nodes to twenty keys, and since a lookup scans the keys of
every internal node on its way down, `benchvs/wordfreq` under the JIT ran
8.7% more instructions and 4% more cycles. Internal nodes are a tenth of a
tree's nodes or fewer, so they hold little of the waste.

Eleven was never tuned: it came with the first B-tree, from Rust's
`BTreeMap`, and the in-order search of `search_keys` was tuned at that width.
A scratch benchmark of shuffled inserts, rounds of lookups and removals, with
only the internal capacity varied, found eleven about right. In billions of
cycles:

| Internal capacity | `u32`, 1k keys | `u32`, 1M | `string`, 1k | `string`, 1M |
|---|---|---|---|---|
| 5 | 0.617 | 13.07 | 1.001 | 21.9 |
| 7 | 0.610 | 12.71 | 1.021 | 22.3 |
| 11 | 0.604 | 9.73 | 1.084 | 22.7 |
| 13 | 0.601 | 9.72 | 1.119 | 24.4 |
| 20 | 0.602 | 10.11 | 1.167 | 23.5 |
| 32 | 0.676 | 10.07 | 1.317 | 26.2 |

Integer keys pay for depth and want eleven or more. String keys pay for every
key passed, each a pointer to chase, and want fewer, but the gain at seven,
1% to 2.5% of `wordfreq`'s instructions and no cycles beyond the noise, did
not justify a width per key type. The cost behind it is in
[btree.md](btree.md).

Widening paid once integer keys stopped mispredicting where a scan stops.
Counted without branches, `u32` keys ran 10% to 21% fewer cycles in nodes of
eleven and 21% to 33% fewer in nodes of thirty-two, so integer keys now take
a width of their own: as many as fit 512 bytes, up to thirty-two; see
[btree.md](btree.md#integer-keys-counting-not-scanning).

Measured with `perf stat` against the parent commit, since wall time on a
shared machine varied by more than the change. The divan bench
(`crates/datalove-bench/benches/btree.rs`, string keys, shuffled inserts then
removals):

| | Instructions | Branch misses | Page faults | Cycles |
|---|---|---|---|---|
| `#{string}` | -1% | -7% | -9.5% | -3% to -12% |
| `%{string -> u32}` | -0.5% | -1% | -3% | within noise |

`wordfreq` ran 0.2% to 0.7% fewer instructions and the same cycles; its map is
too small for page faults to move.

The ABI hash (`datalove-rti/src/lib.rs`) takes in the new fields, the classes
and the capacity bounds, but not the fitting rule itself: a change to
`fill_block` that keeps the constants has to change something the hash sees.

A bulk build from a sorted slice used to fill every node but the last to the
same size and leave the last what remained, as little as one entry: of 111,
ten leaves of eleven and a leaf of one. It now shares the entries evenly
(`split_evenly`), and `test_btreeset_built_set_is_balanced` builds every size
to 1500 and checks the minimum holds.

## What the programs allocate

The ideas above were ranked by guesswork about which allocations matter. A
census says. Built with the `alloc-census` feature of `datalove-rt`
(`crates/datalove-rt/src/c/impls/census.rs`), the runtime records every
allocation against the line of the runtime that asked for it, and with
`DATALOVE_ALLOC_CENSUS` set reports at shutdown: counts, bytes asked for and
lost to rounding, and how many allocations each block lived through. The
CLI does not depend on `datalove-rt` directly, so the feature is named with
the package beside it:

```
CARGO_TARGET_DIR=target/census cargo build --release -p datalove-cli -p datalove-rt --features datalove-rt/alloc-census
DATALOVE_ALLOC_CENSUS=1 target/census/release/datalove script benchvs/json.dfs
```

Over `benchvs` and the store demo, December 2026:

| Program | Allocations | What dominates |
|---|---|---|
| storage | 43.7M | each tree node's list buffer (`list.rs` `reserve`), 133 B, 24% rounding |
| sum | 30.0M | a limb for every addition: `int_from_fixed` widens the `u32` addend to an `int`, freed at once |
| json | 7.9M | 5.3M strings from `string_from_bytes` of 6 B on average; 2.6M list buffers |
| wordfreq | 6.3M | 6.2M strings of 4 B, two thirds freed within 16 allocations |
| ordered | 0.8M | strings of 8 B from `string_push_bytes` |
| towers | 135K | list buffers of 94 B |
| store demo | 38K | 20K small strings, and 11.7K string clones 98% freed within 16 allocations |
| the rest | 10K or fewer | |

Four things follow, and they reorder the phases:

- **Most allocations are short strings,** 4 to 8 bytes, each in a block of 8
  or 16. A string of up to 15 bytes kept in its own 16-byte header would need
  no allocation at all. That is a change of representation, which compiled
  code and riders see, but nothing in this plan saves as many.
- **`sum` allocates to add.** Adding a fixed-width integer to an `int` first
  makes an `int` of it. Adding the fixed-width value directly saves all 30M.
- **Rounding wastes a quarter of list bytes** in `storage`, `towers` and
  `json`, which is what rounding capacities up to the class recovers.
- **Scratch collections in loops are rare.** `sieve` makes one 5 KB list an
  iteration, 10K in all. Buffer reuse across iterations has nothing here to
  win.

Maps and sets do not show: no program made more than 2.5K nodes. Phase 1 was
measured on the divan bench alone; it needs a `benchvs` program, or a store
demo of more orders, whose maps or sets are large and hot.

## What strings cost

Before changing how strings are laid out, a profile of what they cost, by
source file, from a release build with line tables
(`CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`), since the allocator is
inlined into its callers and a profile by function hides it. Under the JIT,
December 2026:

| Program | `alloc.rs` | `cmp.rs` | libc (mostly `memcmp`) |
|---|---|---|---|
| wordfreq | 1.8% | 14.4% | 12.0% |
| json | 1.5% | 1.7% | 2.3% |
| ordered | under 0.5% | 15.7% | 6.6% |
| maps | under 0.5% | 29.8% | 13.5% |

The allocator is cheap. Allocating and freeing 6M short strings is under 2%
of wordfreq and json, so not allocating them would save little in itself.

Comparing them is not. `maps`' string-keyed phase alone runs at 0.78
instructions a cycle, with 55M L2 misses in 2.1M map operations: about 26 an
operation, which is about one for every key a search compares, since a
string key's bytes are in a block of their own, away from the node. 70K
keys of 16-byte blocks and their nodes do not fit the 1 MiB L2. In
wordfreq, whose 4096 keys do, comparison is work rather than waiting.

So short strings held in their header would pay through the B-trees more
than through the allocator: a node's keys would carry their bytes, and a
search would read only the node. Prefixes of the keys kept in the node get
the same for maps without changing the string type, and are built: `maps`
runs 31% fewer instructions and over 20% fewer cycles for them; see
[btree.md](btree.md).

## Phases

1. **Leaf capacity per type.** Done; see [As built](#as-built).
2. **Adding a fixed-width integer to an `int` without making one of it.**
   Done. `OpAssign`'s `rhs` may be fixed-width where its place is an `int`
   (add, subtract, multiply); the runtime reads the fixed-width value as a
   one- or two-limb `int` on its stack (`with_int_operand`). An IR pass in
   `optimize::finish`, `fuse_widened_operands`, removes the `Widen` before
   such an update and the `Drop` after it. On `sum`, by `perf stat`: the
   interpreter from 15.2G instructions to 9.6G and 3.5G cycles to 2.7G; the
   JIT from 7.3G to 4.6G and 1.5G cycles to 0.9G. Only the shape `set x += y@`
   lowers to is caught; `x + y@` as an expression still widens.
3. **List capacity rounded to the class** (strings already double from 8
   bytes), and one copy per column in `table_grow`. Done, with nothing to
   show in `benchvs`. A list's growth (`grown_capacity`) now takes what its
   block holds, but its first buffer does not: rounding there cost Storage a
   sixth of its run, about 25 cycles on each of 44M lists that are each
   filled once and never grow. The quarter of bytes the census found lost
   to rounding is in those first buffers, and is lost still; it costs memory
   that no benchmark is short of, and nothing else. `json`'s 566K grows were
   as many after as before. `table_grow` copied a row at a time and found
   each row's place by building a `Vec` of the columns' sizes, twice a row;
   it now copies each column once.
4. **Short strings kept in their header.** Worth it for what it saves
   searches rather than allocations; see
   [What strings cost](#what-strings-cost). Prefixes in the B-tree nodes,
   which touch less, took much of what it would have saved searches.
5. **Reuse of dropped values in place.**
6. **One allocation per tensor**; chunked tables if a benchmark asks.
7. **Buffer reuse across loop iterations**, if a program turns up that
   wants it.
8. **Finer classes with indexes in the descriptors; the header bit for
   containers on the shadow stack.**

## Open questions

- Which benchmark measures maps and sets? `benchvs/maps`, written for it:
  a `{u32 -> u32}`, a `{string -> u32}` and a `#{u32}` of about 70K entries
  each, probed 400K times a round. It makes 109K nodes, and under the JIT
  spent about 70% of its time in `find_leaf_for_key`, `KeyOrd::cmp` and
  the lookup entry points. December 2026, JIT 2.2 s, AOT 2.2 s, interpreter
  3.2 s, against V8 0.6 s, Java 0.7 s, Julia 1.4 s and Python 3.2 s, whose
  maps hash. After string prefixes and counting integer keys, the JIT takes
  1.1 s to 1.5 s, as busy as the machine is. Node tuning should be measured
  on it from here on, beside the divan bench
  (`crates/datalove-bench/benches/btree.rs`), which times `u32`, `i32`,
  `u64` and `string` keys, by lookups and by inserts and removals.
- The store demo's 11.5K short-lived string clones are the program's own
  `Clone` instructions, not the runtime's. `db.dfm`'s accessors return
  owned strings (`ret ok products[...]!.category@`), since a function cannot
  return a borrow, and callers use the result only by `ref`, as a map key,
  before dropping it: `sales.by_category` and `sales.returns_by_category`
  call `db.product_category` for every order line, `people.by_country`
  `db.customer_country` for every sale. Three ways out: short strings held
  in their header (phase 4) make these copies free, since categories and
  countries are under 16 bytes; inlining the accessor would let a pass see
  the clone of constant data only borrowed, and borrow it instead; or the
  demo could total by product id and name the categories at the end. The
  first helps every program; the second is the general fix and the most
  work.

- Would bisecting the keys of a wide internal node let it be fitted too? The
  scan was kept over bisection for its branch prediction at eleven keys
  (`search_keys`); at twenty the balance may differ. Integer keys answered
  it another way, by counting without branches; strings still scan.
- Should node capacity aim at a cache-line count rather than a size class,
  when the two disagree?
- Where should in-place reuse be found: in the ownership pass, which knows the
  moves, or in an IR pass, which sees the allocations?
- Does the header bit's cost in `grow` and `destroy` show up anywhere, and is
  the list ABI change acceptable to riders?
