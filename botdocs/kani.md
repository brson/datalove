# Bounded Proofs Under Kani

What the runtime's arithmetic is proved of under Kani, how to run and write
the harnesses, and what they cannot say. Written November 2026, when the
first harnesses went in: the layout functions, the byte copies, the
allocator's size classes and the big integer's limb arithmetic. The value
layouts, shared since with the IR, the tensor views and the temporal values
came after.

## Contents

- [The problem](#the-problem)
- [What Kani checks](#what-kani-checks)
- [What is proved](#what-is-proved)
- [Running it](#running-it)
- [Writing a harness](#writing-a-harness)
- [What is not covered](#what-is-not-covered)

## The problem

The runtime's layout functions are the ABI between compiled code and the
runtime: generated code writes a key at the offset `map_leaf_node_layout`
gives and the runtime reads it back at the same. The unit tests try a few
sizes, the proptests sample a few hundred, Miri checks the paths a test
happens to run, and `layout_conformance_tests` holds the backends to the
runtime over a corpus of types. None of them says anything about a key size
nobody wrote down. A value offset that is misaligned for one key size, or a
copy that moves eight bytes of twelve, passes all four if the size is not in
the corpus.

Kani checks every size. A harness looks like a unit test, but its inputs are
`kani::any()`, which stands for every value of the type at once, and the
verifier either proves every assertion for every input within a bound or
prints the input that breaks one.

## What Kani checks

Kani is a bounded model checker for Rust. It compiles a harness and the code
it calls to a formula through CBMC and asks a SAT solver whether any input
reaches a failing check. The checks are the ones the code already carries:
every `assert!` and `debug_assert!`, arithmetic overflow, an index out of
bounds, and the validity of every dereference in unsafe code, of a null,
dangling, misaligned or out-of-bounds pointer. So a harness that only calls
a function and asserts nothing still proves the function has no overflow or
invalid access on any input it admits.

A loop has to be bounded with `#[kani::unwind(n)]`, one more than the
iterations it can take, so a proof is over inputs up to a size, not over all
sizes. Within the bound it is exhaustive, which is what makes it different
from a proptest.

## What is proved

Each harness, where it lives, what it proves and over what, and how long
it takes in a debug build on four CPUs. Every harness also proves the code
it calls free of overflow and invalid access on those inputs.

| Harness | File | Proves | Bound | Time |
|---------|------|--------|-------|------|
| `align_up_rounds_up` | `crates/datalove-rtdt/src/layout.rs` | `align_up` lands on a multiple of the alignment, at or past the value, less than one alignment past | any power of two to a page; values short of overflow | under a second |
| `payload_offsets_follow_their_tags` | same | the option, enum and result payload offsets follow their tags, aligned, with no spare padding | any alignment to a page | under a second |
| `sequence_pads_minimally` | same | a tuple's or struct's parts each follow the last, aligned to itself, with less than one alignment of padding; the whole is aligned to its most aligned part and padded only to it | up to four parts, sizes to a mebibyte, any alignment to a page | 3 seconds |
| `sequence_fits_exactly_when_its_true_size_does` | same | the checked form lays a sequence out exactly when its true size, worked out in `u64`, fits a `u32`, and then at that size; past it, it returns `None` rather than wrapping | up to three parts of any size | 4 seconds |
| `enum_pads_minimally` | same | the same of an enum's discriminant and largest payload, and every variant's payload, at its own offset, fits | up to three payloads | 2 seconds |
| `option_pads_minimally`, `result_pads_minimally` | same | the same of a tag and its payload; a result holds the ok value and the error both, each aligned | any payload | under a second |
| `map_internal_node_pads_minimally`, `map_leaf_node_pads_minimally`, `set_internal_node_pads_minimally`, `set_leaf_node_pads_minimally` | same | at any capacity a node may be given, each node part follows the last, aligned to itself, with less than one alignment of padding, the keys' prefixes among them where the node keeps them and none where it does not, and keys searched in lanes padded to whole vectors, by less than one; the node's alignment is the largest part's and its size a multiple of it. A leaf's choice of capacity, a loop over capacities, is left to the unit tests | key and value sizes to a mebibyte, any alignment to a page, capacities from `NODE_BASE_CAPACITY` to `NODE_MAX_CAPACITY`, keys of every `NodeKeys` | three to five seconds each |
| `prefixes_order_as_their_strings` | `crates/datalove-rtdt/src/lib.rs` | two strings whose prefixes (`string_prefix`) differ order as the prefixes do, which a B-tree search orders a string key by | every pair of strings to nine bytes, one past a prefix | 4 seconds |
| `prefixes_after_a_skip_order_as_their_strings` | same | the same of the prefixes after a node's skip, of strings that share the bytes skipped | strings to eleven bytes, skips to two | 8 seconds |
| `strings_between_two_share_their_common_prefix` | same | a string between two others (`lo <= x < hi`) shares their common prefix, `common_prefix_len`, which lets a node skip it; see [btree.md](btree.md) | strings to four bytes | 2 seconds |
| `table_columns_follow_one_another` | same | a table's columns follow one another in its data allocation, each aligned, and the allocation holds the last and is a multiple of the table's alignment; a capacity of zero allocates nothing | three columns to a kilobyte each, capacity to a thousand | 12 seconds |
| `table_of_no_columns_needs_no_bytes` | same | a table of no columns asks for no bytes at an alignment of one, so one with rows gets a block of no bytes rather than a null buffer | every capacity | under a second |
| `copy_value_copies_the_value` | `crates/datalove-rtdt/src/bytes.rs` | the copy writes the source's bytes to the destination and changes nothing else, with source and destination overlapping by any amount in either direction | sizes to 32, in a 64-byte buffer | 4 minutes |
| `swap_value_swaps_the_values` | same | the swap exchanges the two values' bytes and leaves the rest | sizes to 40 | 35 seconds |
| `zero_sized_is_aligned` | same | a zero-sized value's address is non-null and aligned, and copies and swaps of no bytes through it are valid accesses | any power of two to a page | under a second |
| `size_class_is_the_smallest_that_fits` | `crates/datalove-rt/src/c/impls/alloc.rs` | every small size goes to the smallest class that holds it | every size to the small limit | under a second |
| `align_up_addr_moves_less_than_the_alignment` | same | aligning an address up lands on a multiple, moving less than the alignment | any power of two to a mebibyte; addresses short of overflow | under a second |
| `align_up_ptr_aligns_the_address` | same | aligning a pointer up gives it the aligned address | any power of two to a mebibyte; addresses below 2^47, since Kani's pointer model keeps 48 bits of offset | under a second |
| `compare_magnitude_orders_values` | `crates/datalove-rt/src/c/impls/int_math.rs` | the magnitude comparison orders as the values do | magnitudes to three limbs | a second |
| `add_magnitude_into_adds`, `sub_magnitude_into_subtracts` | same | the sum and difference of two magnitudes are the `u128` sum and difference, fit the capacity given, and carry no leading zero | magnitudes to three limbs | 3 seconds each |
| `add_assign_magnitude_adds_in_place`, `sub_assign_magnitude_subtracts_in_place` | same | the same for the in-place forms `set a += b` and `set a -= b` run, in either order of magnitude | magnitudes to three limbs | 3 and 10 seconds |
| `mul_magnitude_into_multiplies_limbs` | same | a one-limb product is the `u128` product, with no leading zero | one limb by one | 6 seconds |
| `mul_magnitude_into_stays_in_bounds` | same | a wider product writes in bounds, overflows nothing and panics nowhere | two limbs by two | 6 seconds |
| `mul_magnitude_into_multiplies_at_narrow_limbs` | same | at four-bit limbs, the schoolbook product is the product of the values, with no leading zero | two limbs by two | 14 seconds |
| `div_magnitude_into_divides_at_narrow_limbs` | same | at four-bit limbs, the quotient is the quotient of the values, with no leading zero, and `quotient_capacity` refuses exactly the dividends smaller than the divisor; through the one-limb path and algorithm D, whose estimate is refined and added back on some input | dividends to four limbs, divisors to three | 5 minutes |
| `div_magnitude_into_by_a_limb_stays_in_bounds` | same | division by a limb writes in bounds, overflows nothing, panics nowhere, and leaves no leading zero | dividends to three limbs | 3 seconds |
| `a_slice_picks_out_the_views_elements` | `crates/datalove-rt/src/c/impls/tensor.rs` | a slice is refused exactly when a range is empty or past its axis, and its element at any index is the view's at that index plus the starts | rank to two; extents to 7, strides to 255, offsets to 65535, starts and ends to 255 | 70 seconds |
| `a_transpose_reorders_the_views_axes` | same | a transpose is refused exactly when `perm` names an axis twice or one past the rank, and its element at any index is the view's with the axes put back | rank to three, the same extents and strides, any `perm` | 15 seconds |
| `a_hyperplane_is_the_views_elements_at_its_index` | same | the plane at an index along the first axis exists exactly when the index is in it, and its element at any index is the view's with the plane's index in front | rank two and three | 7 seconds |
| `contiguous_strides_number_the_elements_in_order` | same | row-major strides number a shape's elements in row-major order from 0, below the count, and column-major in column-major order; each is recognized as itself | rank to three, extents to 7 | 22 seconds |
| `a_reshape_keeps_the_order_of_the_elements` | same | a reshape is refused exactly when the view is offset, not contiguous either way, or a different size, and otherwise keeps its order | ranks to three | 18 seconds |
| `timestamp_range_is_the_date_range` | `crates/datalove-rtdt/src/temporal.rs` | the constants the other timestamp harnesses assume are `Timestamp::min` and `max` | -- | 2 seconds |
| `time_order_is_time_of_day` | same | a time's field order, which `<` compares, is its order through the day | every valid time | 2 seconds |
| `duration_sum_and_difference_undo_each_other` | same | a sum or difference of durations is valid and the other undoes it, and one is refused only where no duration is the answer | every pair of valid durations | 4 seconds |
| `duration_negation_undoes_itself` | same | every duration but `(i64::MIN, 0)` negates, validly, to the other side of zero and back | every valid duration | 2 seconds |
| `since_never_panics` | same | the time between two timestamps is a duration, adding it back gives the later, and its sign is their order | every pair of valid timestamps | 3 seconds |
| `span_negation_is_valid` | same | a valid span's negation is valid and negates back | every valid span | 6 seconds |
| `span_to_duration_never_panics` | same | a span has a duration exactly when it has no calendar units, and a valid one | every valid span | 2 seconds |
| `duration_to_span_is_valid` | same | a duration has a span exactly when it is shorter than `i32::MAX + 1` hours either way, and a valid one | every valid duration | 5 seconds |
| `from_epoch_days_never_overflows` | same | no day count overflows the conversion to a date, and a date it gives is valid | every `i64` | 20 seconds |
| `timestamps_read_as_datetimes` | same | every valid timestamp reads as a datetime, which names it | every valid timestamp | 16 minutes |
| `varints_order_as_their_values` | `crates/datalove-datalit-bin/src/kani_proofs.rs` | two varints compare with `memcmp` as their values do | every pair of `u64`s | 5 seconds |
| `a_varint_reads_back`, `only_a_minimal_varint_is_read` | same | the reader undoes the writer, and accepts only the bytes the writer would write for what it reads, so a varint that is not minimal is refused | every `u64`; every input to nine bytes | 5 seconds each |
| `escaped_bytes_order_as_the_bytes` | same | escaped byte strings compare as the strings do, a prefix first, and no escaping begins another | every pair of strings to two bytes, zeros among them | 5 minutes |
| `escaped_bytes_read_back`, `only_canonical_escaped_bytes_are_read` | same | the reader undoes the escaping, and accepts only the escaping of what it reads | every string to two bytes; every input to six | 2 minutes each |
| `f32_keys_order_as_total_cmp`, `f64_keys_order_as_total_cmp` | same | a float's encoded bits compare as `total_cmp` orders the floats, and are read back | every pair of `f32`s, and of `f64`s, NaNs among them | under a second each |

"Pads minimally" is not "packed". Every part is aligned, and a `u8`
followed by a `u64` still has seven bytes between them. What the harnesses
rule out is more padding than alignment needs: each part starts at the first
aligned offset past the last, which is the C rule. The order is the declared
one, never rearranged to save space. With each part following the last by
less than one alignment, the layout is the unique one the order and the
alignments allow, so a second computation of it, a backend's or a writer of
descriptors', has one answer to agree with.

The value layouts are the ones both sides use. `datalove_datafun_ir::layout`
used to carry its own copy of the tuple, struct, enum, option and result
arithmetic, held to the runtime's only by `layout_conformance_tests` over a
corpus. Now it calls the pure functions in `datalove_rtdt::layout`
(`sequence_layout`, `enum_layout_of`, `option_layout_of`,
`result_layout_of`), which take sizes and alignments rather than
descriptors, and the runtime's descriptor walk calls them too. Proving them
covers both, and the conformance tests are left checking the walk from a
type to its parts.

Every addition and multiplication in the runtime's layouts is checked, and a
layout past `u32::MAX` panics. A size or offset is a `u32`, so such a value
or node cannot be laid out at all, and wrapping would lay it out short and
let a write to its last part land past its end. The other harnesses bound
sizes to a mebibyte and so never reach the check; the sequence harness
above takes any size, and proves the check fires exactly when it should.
The frame layout is a sequence too, of values, slots and tracking bytes,
and calls the same function. So does the interpreter's row layout for a
table constant, and the Cranelift backend's constant buffers, of a list's,
a tensor's or a table's elements end to end, are sized by `array_layout`,
a checked product of the element's size and the count. Cranelift's own
`TypeLayout` is gone too: there is one, in `rtdt::layout`, re-exported by
the IR.

The big integer's arithmetic was refactored to make it provable: each
operation now writes into a limb slice the caller allocated and returns how
many limbs it used, with the allocation in one place,
`magnitude_in_runtime`. Before, each allocated from the runtime as it went,
and Kani cannot model `mmap`. The in-place forms gained the same shape, so
the borrow and carry logic that `set a += b` runs is proved too.

The harnesses were held to planted faults before they went in: a 12-byte
swap changed to move 8 bytes, the value alignment dropped from the leaf's
layout, and an in-place subtraction that forgets to borrow. Each failed the
harness that covers it. The value layout harnesses were held to an
aggregate not padded at the end, an enum sized to its last payload rather
than its largest, and a result sized without the error. The first draft of
the result harness passed the last of these: its expected payload was built
the way the code builds it, so it agreed with a wrong one too. It now checks
that each arm fits.

### Tensor views

A tensor is a view of a buffer: the element at `[i0, i1, ...]` is at
position `offset + i0 * strides[0] + i1 * strides[1] + ...`. A slice, a
transpose, a hyperplane (`t[i]` of a tensor of rank above one) and a
reshape each make a new view by arithmetic on the offset, shape and
strides, sharing the buffer, so a mistake there reads or writes the wrong
element rather than crashing. That arithmetic was spread through the
`tensor_*_impl` functions among the pointer reads and allocations; it is
now in pure functions at the top of `tensor.rs` (`element_position`,
`slice_view`, `transpose_view`, `hyperplane_offset`, `row_major_strides`,
`col_major_strides`, `reshape_strides`), which the functions call.

Each harness says the new view's element at any index is the old view's
element at the matching index, so a view of a view of a well-formed tensor
reads only the tensor's own elements. A reshape keeps the buffer and an
offset of 0, and with row-major or column-major strides on both sides
numbers the elements in the same order, which the ordering harness proves
of the strides. The row cursor walks hyperplanes and the stride cursor a
rank-one view, so compiled code's open-coded advance does the arithmetic
these prove.

The element position used to be computed with saturating arithmetic, which
turned an overflow into a position of the largest index, far past any
buffer, rather than a failure. In a well-formed view no position overflows, so it
is plain arithmetic now and an overflow is a panic. The stride computations
stay saturating, because an empty tensor keeps its shape: in `[0, n, n]`
the first stride can be past what an index holds, and is never used.

The planted faults: a slice one element too long, a slice to the end of
its axis refused, strides left unpermuted by a transpose, a permutation
naming the axis one past the rank, a hyperplane stepped by the second
axis's stride, row-major strides laid out column-major, and a reshape of a
view that does not start its buffer. Each failed its harness.

### The binary format's encodings

The binary datalit format (`botdocs/datalit-binary.md`) rests on one claim:
two values' encodings compare with `memcmp` as the values do, and each value
has one encoding, which is all the reader accepts. The harnesses in
`datalove-datalit-bin` prove it of the pieces every encoding is made of. The
varint, written in `rtdt::ordered` and read in `datalit-bin`, is proved over
every `u64`. The escaped bytes a string is written as are proved to two
bytes, which reaches a zero byte before and after another and the empty
string before both: the escape of `00` and the terminator are where the order
could break. A float's encoding is its bits complemented if negative and with
the sign set if not, which `f32_key` and `f64_key` do for both the writer and
the reader, and which is proved against `total_cmp` over every pair.

Each "only" harness hands the reader any bytes and checks that what it
accepts is what writing its result writes. That one statement is the
canonical-form claim: an encoding that is not minimal, a stray byte after an
escape, a long varint for a short value, is refused, because the writer
never writes it.

What is not proved:

- **An `int`'s encoding.** Its header and magnitude ran CBMC out of memory
  on 16 GB at a magnitude of one limb, its order harness, its read-back and
  its canonical-form harness alike, after the writer and reader were
  rewritten to build no temporary vectors and with another SAT solver. They
  are left to the unit tests and the generated round trips.
- **Strings of three bytes.** Every escaped-string harness at three bytes
  ran out of memory. The writer pushes each byte into a `Vec` of symbolic
  length, and the allocator's code comes with it; reserving the output first
  was what brought two bytes within reach.
- **Bisimilarity.** The type encoding folds a recursive type with
  Valmari's partition refinement (`bisim::minimize`), and descriptors are
  compared with Hopcroft and Karp's union-find (`bisim::equivalent`). Both
  are pure functions over node labels and edges, pulled out of the
  descriptor walks for proving, but Kani did not finish symbolic execution of
  the refinement at four nodes or of the union-find at three, past forty
  minutes each: their loops depend on the graph. A graph of a few nodes is a
  small enough space to enumerate, so `bisim::tests` checks both against a
  naive greatest-fixpoint bisimulation on every graph of up to four nodes
  with up to two parts each, some 200,000 graphs, in `just test`. That is
  exhaustive within its bound, as a proof would be.

The planted faults: a negative float left uncomplemented, a one-byte long
varint accepted for a short value, and the terminator of escaped bytes
made the escape of a zero, each failed its harness; the label comparison
dropped from the union-find and the refinement's split of the transitions
dropped from `minimize` each failed the exhaustive test.

### Temporal values

The temporal types (`botdocs/plan-temporal-types.md`) are terms over tuples
of integers, ordered field by field and checked by `is_valid` wherever bytes
become one. Three claims rest on that. The field order is the order in time,
which `<` exposes. Every operation keeps a value valid, so the order keeps
meaning it. And no rider function's `expect` fires on a valid value.

Looking for what to prove found a bug in the second. A span negates field
by field, and `Span::is_valid` admitted a field of `i32::MIN`, which has no
negation. No literal or operation makes one, but the binary decoder checks
a span with `is_valid` and nothing more, so a `.dlb` file could hand
`span.negate` an overflow. `is_valid` now refuses `i32::MIN`, and
`malformed_bytes_are_refused` holds the decoder to it.

The harnesses are on the methods of `rtdt::temporal`. The rider's
duration, span and timestamp arithmetic was moved there to be proved, and
the rider calls it. Dates are not in the table. There are seven million
valid ones, and `every_date_follows_the_one_before` walks all of them in a
second. It checks each is one day after the last and reads back from its day
count, which proves the date order is the day order and the two conversions
inverses, exhaustively.

No specification here multiplies or divides a count of nanoseconds. The
first drafts compared each result with an `i128` count, and none finished in
ten minutes under any solver: a 128-bit multiplier is the worst case
described under [Writing a harness](#writing-a-harness). So the duration
arithmetic was rewritten on its two fields, with the carry made by a
comparison (`Duration::from_parts`), and the specifications are inverses,
validity, and comparisons with constants. Each of those finished in seconds.
Two orders are not proved, because they follow from validity alone: a
`duration` and a `timestamp` are a count of seconds and a nanosecond digit
in `0..1e9`, and such pairs order lexicographically by arithmetic, not by
anything the code does.

What is not proved:

- **That a duration's span has its length.** Holding `to_span`'s division
  by 3600 to `to_duration`'s multiplication back did not finish in half an
  hour. `durations_read_back_as_spans` checks it at the edges.
- **That the runtime orders as the structs do.** The derived `Ord` is what
  is proved; the runtime compares a term by walking its descriptor
  (`cmp.rs`), in the same field order and signedness. The engine fixtures
  `temporal_007` to `temporal_009` hold the two together.
- **The compiled duration arithmetic.** `+?` on durations is lowered to IR
  by `emit_duration_arith`, not run as Rust, and Kani cannot see it. It works
  on the same two fields with a carry of its own, and the engine fixtures
  check it at the edges of an `i64`.
- **ISO reading and printing.** Literals are ten to thirty bytes, beyond
  where the escaped-string harnesses ran out of memory, and printing goes
  through `fmt`. The round-trip unit tests cover them.

The planted faults: `is_valid` without the `i32::MIN` check, the carry
taken at `> 1e9` rather than `>= 1e9`, a negation that ignores the floor
rule, and `since` subtracting the wrong way, each failed its harness.

### Where the arithmetic proofs stop, and the narrow limbs

At the runtime's `u32` limb, a product or quotient wider than one limb is
proved to stay in bounds and panic nowhere, and not to be the right value.
Holding the schoolbook product to a `u128` product asks the solver to show
two multipliers equivalent, which is the problem SAT solvers are worst at:
it ran for two hours at two limbs by two and ten minutes at two by one
without finishing, and the one-limb quotient against `u32` division ran ten
minutes too. Knuth's algorithm D could not be proved even to stay in
bounds at `u32`.

The values are proved at a narrower limb instead. The magnitude functions
are generic over a `Limb` trait, which carries the limb's width and its
double-width arithmetic: `u32` with `u64` and `i64` in the runtime, and
under Kani alone `Nibble`, four bits with `u8` and `i8`. The code proved is
the code that runs, at another width. Narrower is what made it finish:

| Proof | At `u8` limbs | At four-bit limbs |
|-------|---------------|-------------------|
| Product, two limbs by two | past eight minutes | 14 seconds |
| Product, three by three | past ten minutes | 205 seconds, run once and left out of the recipe |
| Quotient, three limbs by two | out of memory | 52 seconds |
| Quotient, four limbs by three | | 310 seconds |

Algorithm D also had to stop allocating: its normalized operands were two
`Vec`s of symbolic length, and Kani's model of the heap was most of what
ran it out of memory. They are now working space the caller passes in.

The division harness is at four limbs by three because that is the
smallest size where the add-back step can happen. With a divisor of two
limbs, the refinement test sees the whole divisor and leaves the estimate
exact, so the step is unreachable; Kani said so, through a `kani::cover!`
in the step that reported it unreachable at three by two and reached at
four by three. That step is the one random tests reach least, about two
quotient digits in a limb's range at `u32`.

What the narrow proofs do not say: anything that depends on the width
itself, such as a double-width intermediate overflowing at `u32` that
cannot at four bits. The `u32` harnesses above prove no overflow for the
operations they reach; for algorithm D at `u32` that rests on the
algorithm's own bounds, which the narrow proof checks at its width, and on
`int_math_tests`.

The planted faults: a product's top carry dropped, an add-back that keeps
the digit it should lower, and a refinement test of `>=` for `>`. Each
failed the narrow harness.

## Running it

Kani installs beside cargo and brings its own pinned nightly:

```
cargo install --locked kani-verifier --version 0.68.0
cargo kani setup
```

The bundle goes under `~/.kani` and the nightly into rustup. Then:

```
just verify-kani
```

runs every harness of both crates, and the table harness again under
`index-64`, where a capacity is a `u64`. One harness alone is

```
cargo kani -p datalove-rtdt --harness copy_value_copies_the_value
```

Kani replaces `assert!`, `panic!` and their relatives with its own, to
report the condition and the message of a failure. A crate whose prelude
glob-imports the standard ones fails to compile under it with E0659, every
macro ambiguous, and `--no-assert-overrides` is the escape hatch, at the
cost of failures reported as plain panics without the condition. rustmax
0.0.13 re-exported std's prelude and needed the flag; 0.0.14 does not, and
the harnesses run with the overrides in every crate.

CI runs the recipe as its own job, since it alone needs Kani.

## Writing a harness

A harness is a `#[kani::proof]` function in a `#[cfg(kani)] mod kani_proofs`
beside the code, as the unit tests are beside it, so that it reaches private
functions. The crate's `Cargo.toml` tells rustc the cfg is expected. The
inputs are `kani::any()` narrowed by `kani::assume`, and the assertions are
plain `assert!`.

What was learned writing the first ones:

- **Masks, not remainders.** `offset % align == 0` with both symbolic is a
  64-bit divider circuit. `offset & (align - 1) == 0` is the same statement
  for a power of two and costs nothing. The first draft of the table harness
  used remainders and the `Vec`-building entry point and ran CBMC out of
  memory on a 16 GB machine; the second uses masks and the slice entry
  point and takes 12 seconds. Which of the two mattered more was not
  separated.
- **Keep multiplications few and narrow.** A symbolic size times a symbolic
  capacity is a multiplier circuit whatever the assumed bounds, because the
  bounds constrain the solution and not the circuit. The table harness has
  six.
- **Bound every loop, and write why.** `#[kani::unwind(n)]` is the loop's
  iteration count plus one. A harness without it that reaches a loop fails
  with an unwinding assertion, which looks like a bug and is not.
- **Prefer the slice entry point.** A function that collects into a `Vec`
  before its loop brings the allocator and `RawVec` into the formula.
  `table_column_offset_of` takes the pairs directly and proves the same.
- **State the bound in the doc comment**, and why it is where it is: the
  largest fixed case of a copy, the page, the small-allocation limit. A
  reader of a passing harness should know what it does not say.
- **Hold a new harness to a planted fault** before trusting it. A harness
  whose assertions are all implied by its assumptions passes everything, and
  so does one whose expected value is computed the way the code computes
  it. State what the result must satisfy, not how to build it.
- **`should_panic` proves that something panics, not that everything
  does.** It passes when any path panics, and a `kani::assert(false)` after
  the call does not help, because Kani counts that failure as a panic too.
  To prove an operation refuses every input past a limit, give it a form
  that returns `None` and prove that one, as `checked_sequence_layout` is.
- **No second multiplier or divider in the spec.** A check of the form
  `value(out) == value(a) * value(b)` is a multiplier equivalence, and the
  solver will not finish it past 32 bits. Prove the value where the operands
  are a limb, and the bounds and absence of panics where they are wider.
- **Draw narrow and widen, rather than draw wide and assume.** `kani::any::<u8>()
  as u32` has 24 high bits that are constant zeros, which the solver folds
  away; `kani::any::<u32>()` with `assume(x <= 255)` has 32 symbolic bits
  and only a constraint on them. Narrowing cut the tensor harnesses by a
  third. It was not enough for the rank-three slice, whose multiplier
  equivalences are still more than the solver finishes.
- **Prove an algorithm at a narrower width when the values are out of
  reach.** Generic over the limb, the big integer's product and division
  proved at four bits in seconds to minutes where `u8` did not finish and
  `u32` never would. Halving the width more than halves the time: a
  multiplier equivalence grows far faster than its width.
- **Cover the rare branch.** A `kani::cover!` in a branch makes Kani say
  whether any input the harness allows reaches it. Without one, a proof
  that never reaches the branch it was written for passes just the same,
  as the division proof at three limbs by two did.
- **Check a counterexample concretely before believing it.** The first
  hyperplane harness copied a prefix with `copy_from_slice` of a symbolic
  length and failed; `--concrete-playback=print -Z concrete-playback`
  printed the values, and the same values run as a plain test agreed. A
  loop in place of the copy proved in 8 seconds. Concrete playback is the
  quick way to tell a model's artefact from a bug.
- **Run a new harness alone under `timeout`** before adding it to the
  recipe, and read the tail of a failure: "Verification failed" with "CBMC
  appears to have run out of memory" above it is the solver giving up, not a
  counterexample. A real failure lists checks with `Status: FAILURE` and
  their lines.

## What is not covered

In rough order of what to do next:

- **The allocator's free lists.** Three or four `alloc` and `free` calls
  with `map` and `unmap` stubbed to Rust's global allocator by
  `#[kani::stub]`, proving blocks aligned and inside their page and the
  list last-in first-out. A proof with the stub says nothing about the real
  mappings.
- **Function contracts.** Kani's `#[kani::requires]` and `#[kani::ensures]`
  put a harness's assumptions on the function itself, where they document
  it and let callers be checked against it. They are behind
  `-Z function-contracts` in 0.68, so the harnesses carry the assumptions
  for now.

Assumed, not proved: that Kani's pointer model matches hardware for the
addresses a harness uses. It holds a pointer's offset in 48 bits, so a
harness that moves a pointer to 2^48 or past fails in the model alone.
`align_up_ptr_moves_less_than_the_alignment` did, once `align_up_ptr`
went through `map_addr`; it is now split into an unbounded proof of the
integer arithmetic and a pointer proof bounded below 2^47.

Out of reach, and not worth a harness: whole B-tree insertions and
removals, anything through `RtLocal::new` and its thread setup, and
anything that reaches salsa. Not worth one either: the node search in
`btreemap.rs`, which is a scan through a comparator the map type supplies,
with nothing in it a proof would say more about than the fixtures do.
