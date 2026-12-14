# String Keys in the Runtime's B-Trees

How a map or set keyed by strings finds a key without reading every key's
bytes on the way: an 8-byte prefix of each key in its node, taken after the
bytes all the node's keys share. Built December 2026, in
`crates/datalove-rt/src/c/impls/btreemap.rs` and `btree_entries.rs`, with the
node layouts in `crates/datalove-rtdt/src/layout.rs`.

## Contents

- [The problem](#the-problem)
- [Prefixes in the node](#prefixes-in-the-node)
- [Skipping what a node's keys share](#skipping-what-a-nodes-keys-share)
- [Keeping skips true](#keeping-skips-true)
- [The search](#the-search)
- [What it costs and gains](#what-it-costs-and-gains)
- [What is not covered](#what-is-not-covered)

## The problem

Maps and sets are B+trees, and a set is a map whose values are `()`
(`MapTy::of_set`). A node holds its keys in an array, so an integer key is
in the node and a search reads one node per level. A `string` key is not: the
node holds its header, pointer, length and capacity, and the bytes are a
block of their own elsewhere on the heap. A search compared the probe with
each key it passed, and each comparison was a likely cache miss. In
`benchvs/maps`' string-keyed phase that came to about one L2 miss per key
compared, and a `string`-keyed map was fastest with nodes of five keys where
a `u32`-keyed one wanted eleven or more (see
[plan-allocator.md](plan-allocator.md#as-built)).

## Prefixes in the node

So a node whose keys are strings (`layout::key_prefixed`) keeps eight bytes
of each beside them, read big-endian and padded with zeros
(`rtdt::string_prefix`), in an array after the node's header. Two prefixes
compare as `u64`s the way their strings do. Where they differ, the strings
differ the same way, which `prefixes_order_as_their_strings` in
`crates/datalove-rtdt/src/lib.rs` proves under Kani. Where they tie, the
strings may still differ, past the eighth byte or in trailing zeros, and the
search reads their bytes.

The layouts say where the prefixes are, `prefixes_offset`, which is 0 in a
node without them. Every producer of descriptors lays nodes out through the
functions in `layout.rs`: the runtime from a descriptor, and the Cranelift and
C backends and compile-time evaluation from the key type
(`TyGraph::key_prefixed`). A prefix is made and moved with its key in one
place, `Entries`, through which every key moved into or within a node goes.

A first prefix of a key's first eight bytes did nothing for keys that share
them, as paths, URLs and generated names do. The divan bench's
`key number 0000001234` tied at every key, and paid for the prefixes it read
besides: 25% to 35% more cycles than with no prefixes at all.

## Skipping what a node's keys share

Every key in a node lies between the separators on either side of it, its
*fences*: the nearest below and above it among its ancestors' keys, the lower
inclusive. Every string between two others shares their common prefix
(`strings_between_two_share_their_common_prefix`, proved under Kani). So a
node takes its prefixes after a *skip*, which is at most the common prefix of
its fences, `rtdt::common_prefix_len`. Every key in it shares those bytes, and
so does every probe a search brings it, since a search routes a key only
between the fences of the node it reaches. A node at the tree's edge, with a
fence missing, skips nothing.

The skip is in the node's header, `MapNode::skip`, a `u16` in the bytes that
were padding between the tag and the length, so no offset moved. Keys that
share their first eight bytes share more of them the deeper the node, and
their prefixes differ again below the top of the tree.

## Keeping skips true

A skip may be smaller than the common prefix of the node's fences, at the
price of prefixes that tie more, but never larger. A node's fences change
only when the tree's shape does, and each change is one of two kinds:

- **A split narrows.** Both halves sit between narrower fences than the node
  did. Each keeps the node's skip while the keys move, then takes the common
  prefix of its new fences (`set_split_skips`). A tree grows by splits, so
  this is where skips grow.
- **A borrow or a merge widens.** The node that takes keys, from a sibling or
  a merge, sits between wider fences after. Its skip is lowered to the common
  prefix of the new fences *before* the keys move in (`fix_underflow`), so
  every key it holds shares the skip throughout. The sibling that gives keys
  narrows, and keeps its skip.

A node whose skip changes makes all its prefixes again (`Entries::set_skip`),
reading each key's bytes. A key moved between nodes of different skips has its
prefix made again; between nodes of the same skip, it is copied.

The fences are pointers at ancestors' keys. An insert records them on its way
down (`NodePath`) and splits a node before touching its parent; a remove
passes them down its recursion and fixes a node before returning to its
parent. Either way the fences in use are above what is changing. A bulk build
makes its leaves before the separators that fence them, and sets every skip
in one walk from the root once the tree is built (`set_skips`). A clone keeps
the skips it copies.

The shape test `test_btreeset_string_prefixes_follow_their_keys` checks every
node's skip against its fences and every prefix against its key through
inserts, removals, a clone and a bulk build, and that the `key number` keys
are skipped past.

## The search

`search_keys` matches the kind of key once. For strings, `scan_prefixed`
takes the probe's prefix after the node's skip, scans the node's prefixes in
order for the run that ties with it, and reads the bytes of only the keys in
that run, bisecting it. Where prefixes differ, the run is a key or none. Two
tied strings with eight bytes or fewer past the skip differ only in trailing
zeros, and order by length without their bytes being read.

## What it costs and gains

Against the B-trees without prefixes (commit `61eecc7cf`), December 2026,
under the JIT, from `perf stat` over three runs of each, taken in turn:

| | Instructions | Cycles | L1 misses |
|---|---|---|---|
| `benchvs/maps` | -31% | -21% to -25% | |
| `benchvs/wordfreq` | -21% | -18% to -20% | |
| divan bench, `#{string}` | -11% | -13% to -17% | -32% |
| divan bench, `%{string -> u32}` | -10% | -2% to -8% | -29% |

`ordered`, `json` and the store demo did not move. Cycles on the shared
machine varied by 10% between runs; instructions did not.

Skipping costs keys that differ early a few instructions a node, for the
fences and the skip: against prefixes without skips, `maps` runs 4% more
instructions and `wordfreq` 3% more, in 3% fewer cycles each.

The prefixes take room. Eleven entries of a `{string: u32}` no longer fit 256
bytes, so its leaves are 496 bytes in a block of 512 and hold seventeen,
where they held twelve in 256: 40% more memory a key in the leaves. A
`#{string}`'s hold twenty in 496 where they held fifteen in 256.

## What is not covered

Only `string` keys keep prefixes. A key that is a tuple or struct beginning
with a string, or an `int`, whose limbs are out of line, is compared whole at
every key passed; see
[issues.md](issues.md#an-int-or-compound-key-a-search-passes-is-a-pointer-chased).
