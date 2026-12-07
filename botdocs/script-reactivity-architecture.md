# The responsive scripting environment

How editing a script unit, or inserting, deleting or moving one, compiles
again and reruns the units that depend on it, and no others. Explanation;
describes the engine as of November 2026.

A REPL session is a list of script units, and an edit to one of them changes
what the units after it would compute. Rerunning the whole session is
correct, but it costs every unit for a change most of them cannot see. Rerunning
only the edited unit is cheap, but its readers then hold stale values. **So
the engine re-derives the edit's reach**: the units that use, transitively,
what the edited unit provides. Its unit keys and lowering are built so that
nothing else moves. Linear ownership complicates this: a unit can take or
write an earlier unit's binding. So the reach also goes backward, to rebuild
such a binding before anything reads it again.

[script-reactivity-cases.md](script-reactivity-cases.md) is what the engine
should do, as rules and worked cases it is tested against.
[repl-architecture.md](repl-architecture.md) has the crates, the UI and the
request/response shape around it.
[plan-script-reactivity.md](plan-script-reactivity.md) is the plan that built
it, with the designs that were tried and rejected.
[script-glossary.md](script-glossary.md) defines the terms.

## Contents

- [The claim](#the-claim)
- [The shape of it](#the-shape-of-it)
- [1. A unit's key is the unit, not its place or its history](#1-a-units-key-is-the-unit-not-its-place-or-its-history)
- [2. The environment is read, not seeded](#2-the-environment-is-read-not-seeded)
- [3. Lowering folds records, rather than mutating one](#3-lowering-folds-records-rather-than-mutating-one)
- [4. Re-derivation is a walk, and the runtime is already per-unit](#4-re-derivation-is-a-walk-and-the-runtime-is-already-per-unit)
- [5. The reach goes backward](#5-the-reach-goes-backward)
- [Splices](#splices)
- [Crossing a database change](#crossing-a-database-change)
- [Units that did not run to their end](#units-that-did-not-run-to-their-end)
- [What a step reports](#what-a-step-reports)
- [How it is validated](#how-it-is-validated)
- [What is not covered, and what is known wrong](#what-is-not-covered-and-what-is-known-wrong)

## The claim

Units A B C D, where C uses nothing B provides. Editing B compiles and reruns
**B and D**. A is upstream and untouched. **C is untouched even
though it sits between them.**

Inserting or deleting a unit is the same claim: inserting X between B and C
reruns X and the units that use what X provides, and deleting B reruns the
units that used what B provided. Every other unit keeps its frame.

Editing a module reruns the units that import from it, and the units those
reach; an edit that breaks or fixes the module also reaches the units that
require it. A module edit that changes only a function body re-typechecks no
unit.

**Unless a unit took or wrote what it reads.** A unit moves out of an earlier
unit's binding as it would out of its own, and `set` writes into an earlier
unit's `var`. Then the binding is no longer as the units that read it found
it, and rerunning one of them means building the binding again first. So if
D moved `a` out of A, editing B reruns A, B and D. See
[5. The reach goes backward](#5-the-reach-goes-backward).

## The shape of it

```
ScriptUnit (input)                   the identity everything is keyed on
  source: Source                     <- the unit's text; set_text edits it
  is_expr
  prev: Option<ScriptUnit>           <- the unit before; set_prev splices

unit id (u32, from 1)                what IR and the runtime name a unit by

ScriptEnv (interned)                 what the script is checked against
  modules: Vec<Module>               <- handles; a Module survives set_text
          script_module_names(module) -> what it declares, per module, tracked
  data: BTreeMap<String, Source>

per unit, from typechecking:         ScriptUnitTypecheckOutput
  new_vars / new_fns / new_fn_asts   what it provides
  new_module_aliases / new_consts
  uses                               every name it asks for
  imported_modules                   which modules it reaches

per unit, from lowering:             UnitLowerRecord
  exports, value_types, slot_types   what later units can name
  consts, dead_exports, functions
  provides, uses, imports            its edges, as owned text
  takes, writes, overwrites,         what it did to earlier units' bindings
  revives

runtime, per unit id:                FrameStore, UnitFunctionRegistry
  frames[id], unit_end_values[id], unit_end_slots[id], unit_functions(id)
```

`ScriptUnit` is in `crates/datalove-datafun-ast/src/script.rs`,
the typecheck queries in `crates/datalove-datafun-tycheck/src/api.rs`,
`UnitLowerRecord` in
`crates/datalove-datafun-compiler/src/tracked_script_lower.rs`, and the
compiler that drives them in
`crates/datalove-datafun/src/driver/script_compiler.rs`.

Five things carry the design, and each is worth understanding on its own.

### 1. A unit's key is the unit, not its place or its history

`typecheck_script_unit(db, unit, env)` is keyed on two handles. A `ScriptUnit`
is a `#[salsa::input]`, so its handle is independent of every field it holds.
Editing a unit is `set_text` on its `Source`, which changes the source's *text*
and not its *handle*. Splicing a unit in or out is `set_prev` on the unit after
it, which changes that unit's *link* and not its handle. So neither moves a
key.

The design turns on that property. A key holding anything about the earlier
units -- their outputs, or even which units they are -- would move whenever
they did, re-keying C whether or not C mentioned them. That is a whole-prefix
value in a per-unit key; see [salsa-patterns.md](salsa-patterns.md). The
first version of this engine keyed each unit on an interned cons list of
itself and the units before it. That survived edits, since a source's handle
does not move, but any insertion or deletion made a new list for every unit
after it, and each was typechecked again under its new key.

**A unit's own typecheck must not read `prev`.** Only the lookups of section 2
read it, and they come out the same after a splice unless the unit spliced in
or out binds the name looked up. So the typecheck that asked them is a memo
hit. A typecheck that read `prev` itself would run again on every splice
before its unit.

**`ScriptEnv` is the other half of the same key, and it holds handles for the
same reason.** A `Module` is interned over a `ModuleId` and a `Source`, so a
module edit leaves it where it was. A unit reaches a module through
`script_module_names(db, module)`, for the module its import named, and that
query returns only the module's declarations. A body edit leaves them equal,
so the query backdates and no importing unit re-typechecks.

The env does move when the module *set* changes, which is a different world
and so a different question: an import may resolve differently in it. So a unit
that requires a module re-keys every unit before it, and each of those is
typechecked again under the new env when a later unit looks a name up through
it.

### 2. The environment is read, not seeded

`TypeContext` is not given the earlier units' bindings. On a lookup miss it asks:

```
binding_before(db, unit, env, name)     -> the nearest earlier unit providing it
module_alias_before(db, unit, env, name)
type_alias_before(db, unit, env, name)  -> the nearest earlier `type`
unit_provides(db, unit, env)            -> the projection those walk
unit_ast(db, unit)                      -> parse, spans
```

Each walks back from the unit along the `prev` links.

A fragment's names -- its aliases and function signatures -- are resolved in
`typecheck_script_unit` and not in `unit_ast`, because a signature or an
alias may name a type an earlier unit declared.

**Salsa records the dependency because the dependency is the read.** There is
no key to compute in advance and nothing to keep in step. Editing B reruns
`binding_before` for the units after it, and it backdates unless B provides that
name, so C is a memo hit and D is not. Inserting X before C reruns the lookups
that walk through C's link, and they backdate unless X provides the name.

The alternative, keying on the resolved uses, is circular: a unit's uses are
only known after typechecking it.

`is_const_binding` is among the lazy lookups, because const-ness across a unit
boundary decides whether a function body may name a binding. Entering a
function body sets `TypeContext::in_function_body`, which gates the inherited
lookup to consts only. **A function body is not a closure**, and since nothing
is seeded, the rule lives in the fallback.

### 3. Lowering folds records, rather than mutating one

`UnitLowerRecord` holds what one unit produced. Unit *i*'s context is built from
the records before it, and names each binding by its unit's id:

```
lower_context_over(&ids[..i], &records[..i])
script_consts_over(&records[..i])
dead_externals_over(&records[..i])
```

The phases after typechecking -- ownership, lowering, const evaluation,
instantiation, IR assembly -- take an index and build their context from a
*position*. `compile_unit_at(index)` is the one driver, used by appending and
by re-deriving alike. Re-lowering a unit replaces its record and leaves the
others alone, and a splice inserts or removes one record and leaves the others
alone too.

**A position is the compiler's to work with, and an id is what it hands
out.** The compiler's methods take and return positions, since the folds and
the reach are over the order. The unit's IR is stamped with its id
(`ScriptContext::unit`), and the engine and the executor name units by id.

### 4. Re-derivation is a walk, and the runtime is already per-unit

```
relower_reach(edited)            -> seeds = {edited}
relower_module_reach(paths, b)   -> seeds = module_importers(paths) + module_requirers(b)
relower_inserted(at)             -> seeds = {at}
relower_deleted(at, removed)     -> seeds = its readers; restore = its setters
relower_moved(from, to)          -> a deletion's seeds and restore, and {to}
truncate_units(n)                -> restore = the setters of what went
   all -> rederive_reach(seeds, restore) -> reach_from, compile, repeat -> rerun
```

`reach_from` takes the transitive closure over the name edges -- a unit is
reached if it asks for a name a reached unit provides -- and returns it in index
order. **The reach is taken over the union of the pre- and post-edit graphs**,
because either alone is unsound. A binding the edit *removes* is absent from
the new graph, though its reader must be told. One it *introduces* is absent
from the old. The alias edge, from a `require` to an `import` that uses its
alias, is added by hand: aliases resolve through `module_alias_before`, which
`uses` does not record.

The post-edit graph is the typecheck's, with two corrections. **A unit that
failed to compile when it last compiled provides nothing**, though it may
typecheck: it fails in ownership or lowering, and holds no binding at run
time. A later unit naming one of its bindings once read an earlier unit's
past it, and providing them would have cut that unit off from the one it
read; lowering now hides the failed unit's names, so the later unit fails to
lower instead, and the typecheck edge below is what reaches it. One about to
compile again is reached anyway, and the reach is taken
again with its new record. And **an import uses the name it binds**: an
earlier unit's function under that name decides whether the import binds it
or is a duplicate, so when the earlier unit drops it, this unit is reached and
its record comes to provide the name.

That makes two providers of a name, which are usually one unit: the unit the
binding comes from at run time, by the records, and the unit the typechecker
resolved the name to, which may have typechecked and failed later. A unit that
resolved a name, an imported function's say, in a unit of the second kind is
reached when that unit is: it typechecks differently once that unit does. So
each record keeps what its typecheck provided, `typechecked`, whether or not
the compile went on, and the forward rule follows that edge as well, where it
leads somewhere other than the binding's provider. The edge is looked up in
the order the units ran in as well as where they sit now: a reorder can move
such a unit out from in front of the reader without changing how it
compiles, and the reader then resolves the name to another unit.

A module edit reaches the edited module, the modules that require it directly
or not, and any module the edit broke or fixed. The last is what the import
edges alone would miss: a module that leaves the compile because one it
requires broke is in no graph to be found from. The seeds are the units whose
imports resolve into the modules reached. When the edit breaks a module or
fixes one, the units that
require it are seeds too, imports or not, since a `require` of a module that
does not compile fails. A body edit leaves a unit that only requires the
module alone.

`FrameStore` is partitioned by unit id, so rerunning one is
`ScriptExecutor::rerun_unit`. That runs the unit, then puts the new frame under
its id and destroys the old frame's `unit_end_values` and `unit_end_slots`.
The unit's functions in the `UnitFunctionRegistry` are swapped at the same
time (`ScriptEnvironment::set_unit`). The order is safe because a unit's IR
holds no reference to itself.

**Why leaving C alone is sound.** A script value is identified by
`(unit id, ValueId)`, so a unit's IR names the units it reads from. A unit
that uses nothing of B's holds no `(B, *)` reference, so rebuilding B's values
cannot reach it. Neither an edit nor a splice moves an id, which keeps the
identification good. `c_holds_no_reference_to_b` checks this by walking a
unit's serialized IR.

That holds for C's *references*. It does not by itself hold for the state C
reads. A value C took is in C's own frame. But a later unit may have since
taken or written a binding C reads, and the same goes for a binding a rerun
unit reads. That is what section 5 is for.

A module edit needs one more thing. A unit names a module function by
`CodeRef::Module`, resolved against the `ModuleFunctionRegistry` the executor
holds, so re-lowering alone changes nothing that *runs*. `set_module_registry`
swaps it, down through `FunctionRegistry`, `ScriptEnvironment` and
`ScriptExecutor`. It also forgets what was compiled from the bodies the swap
replaced, through `forget_bodies`, which tells a `CallDispatcher` too:
`ModuleFunctionRegistry::replaced_by` says which module functions those are,
the ones whose body changed and every one that calls one, and every unit's
functions go with them. A rerun, removed, moved or truncated unit forgets that
unit's functions and those of every unit after it, which are the only ones
that can call them. Module functions keep their compiled code across unit
edits, and across module edits that do not reach them.

### 5. The reach goes backward

A unit's record says which earlier units' bindings it **took** (moved out of)
and which it **wrote** (by `set`, or through a `mut` or `out` argument). Both
are things the unit did to state that is not its own. Both break the
assumption that rerunning a unit sees what it saw the first time: a taken
binding holds nothing, and a written one holds what the write left.

So `reach_from` is two rules, repeated until nothing is added:

- **Forward**, with one more kind of edge than section 4: a unit that took or
  wrote a name counts as providing it, since the units after it see the binding
  as it left it.
- **Backward.** Take a reached unit that uses a binding which it, or a unit
  after it, took or wrote. It would read the binding changed, so the unit that
  rebuilds the binding, where the rerun starts, is reached too. A unit between
  that start and the reader that changed the binding is left alone, since what
  it left is what the reader read.

A unit reached by the backward rule is **rerun**, not re-derived. Its code
and its inputs are the same, so it builds the values it built before. A unit
that only reads them would compute what it already holds, so the forward rule
does not reach it from a rerun unit. What does have to run again is every
unit that took or wrote what the rerun unit builds, in index order, and
those rerun in turn. A unit reached both ways is re-derived.

Leaving a reader's frame alone while its provider's is replaced is sound for
the reason in section 4. It also needs a borrow to never outlive the expression
it is in, which holds, so a frame has no pointer into another unit's frame.
Tensor views alias their parent, but one cannot be bound with `let`, only by a
`for` over the rows, inside the loop.

The backward rule is taken over what the units did *before* the edit, the records
as `held_graph` finds them, because that is what the running session went
through. The forward rule needs what they do *after* it as well. An edit that
makes B take `a` reaches the later units that use `a`, but that is only known
once B is compiled. So `rederive_reach` takes the reach, compiles it, and takes
it again with the new records, until it stops growing.

**But a record holds names, and a binding is a provider's.** A name finds the
nearest unit that provides it, and an edit that makes a unit between the
provider and a writer provide the name too -- a shadow -- leaves the writer
writing the new binding, and the old one as the writer left it. Nothing on the
graph as it is now points at the old binding. So the backward rule also looks
up each name a reached unit took or wrote on the held graph, and where that
finds another provider than the name finds now, reruns the nearest unit that
sets the old binding without reading it, among the units that still find it.
Inserting a unit that shadows a name is the same edit, and goes the same way.
So is reordering one to between a provider and a writer, but a reorder has put
the records in their new order before the reach is taken, so the held graph
also keeps the order the units ran in, `HeldGraph::ran`, and the held provider
is looked up in that.

**Overwrites and revivals narrow it.** `UnitLowerRecord::overwrites` is the
part of `writes` the unit writes on every way through it, early returns
included, before reading what the binding held. Ownership analysis decides it
with the machinery that checks an `out` parameter is written, treating an
earlier unit's `var` as starting out "not yet replaced". A revival, a write to
a binding that was given away, cannot read what it held either, so it counts
the same. The reach uses them three ways:

- A reached unit that writes a binding without reading it needs nothing of
  what the binding held, so it does not reach back for it.
- Nor is it re-derived because an earlier unit changed the binding, since only
  what the binding is matters to it, and its provider says that. So when its
  provider is re-derived it is only rerun, to write the binding again, and the
  units after it that read the binding are left alone. That holds while the
  same provider provides the binding as it did, as a slot or a value and of
  the same type (`BindingShape`, compared against the held records).
  Otherwise the write itself compiles to something else -- a literal of
  another type, no write at all, or a write to another binding, a shadow put
  in between -- and the unit is re-derived. If its write was
  retracted, it reruns.
- The unit a rerun starts from, to rebuild a binding as a reader finds it, is
  the nearest unit before the reader that sets it without reading it: its
  provider, or an overwrite or revival after that. So a rerun starts from the
  last overwrite rather than from where the `var` was made.

Nor is a unit re-derived because a unit before it that takes a binding was. If
the take is there before the edit and after it, the binding holds nothing after
the edit either way. Unless the unit did not find the binding as the take left
it when it last ran: a reorder put the take before it, or put it before a unit
that revives or writes the binding, which the unit found as that one left it.
Or the binding is another one, or provided another way, by the comparison of
providers above: a `set` after the take that failed against a `let` compiles
against a `var` put in its place, and revives it.

**What a later unit changed is the binding it found when it ran.** The
backward rule asks whether a unit after the reader changed the binding the
reader finds since it last ran. It asks it of each later unit whose held
provider is the reader's: a unit between them that provides the name now and
did not then -- one that failed to compile then -- does not stand in front of
a write made then.

The records the reach reads are the units' current ones, so an edit that makes
a unit overwrite what it used to update shrinks the reach once the unit is
compiled. `rederive_reach` iterates until it settles, either way.

**But a unit that compiles differently is a modification of its own.** A unit
that did not compile and does now is a Fix, and one that did and does not is a
Break, and either has to run. The shrinking above could drop one: an overwrite
that compiles for the first time is reached while it has no record, and could
be left out once its record says it overwrites, with the units after it that
use what it provides. It is not, since the provider it overwrites is another
one than before -- it had none -- which keeps it in. `rederive_reach` used to
make each such unit a seed; no session needed it once the provider was
compared, so now it asserts that a unit compiled on the way and left out
compiled as it did, by the `compiled` flag of its record against the held one.

These are reruns, and they are what make the reach sound without copying
anything. The cost is running the rerun's start again, which may be the
expensive unit of a session: a chain of units that each take the previous
unit's value reruns from its head when its tail is edited.

It rests on a unit's record saying what it took and wrote. A unit that compiled
and did not run to its end -- returned early, or was blocked -- keeps its
record, so it is assumed to have taken what it would take. The cost of that is
rerunning its provider for nothing; see
[issues.md](issues.md#a-unit-that-did-not-run-still-gives-away-what-it-would-have-taken).
Retracting a revival restores the binding like any other retract, by
rerunning its provider and the take after it. Since the binding held nothing
before the revival, emptying it would do as well without running anything;
that is an optimization not taken.

## Splices

`truncate_units`, `delete_unit`, `insert_unit` and `move_unit` change the list
rather than a unit. **They move no id, so their reach is an edit's.** An insertion is an
edit from nothing and a deletion an edit to nothing:

- **Insert.** `ScriptSession::insert_unit` makes the new unit, linked to the
  one before it, and sets the link of the one after it to the new unit. The
  new unit is the seed, and the forward rule reaches the units that now find
  one of its bindings, a binding it shadows included. The backward rule
  reaches back for a binding it reads that a later unit took or wrote, since
  the new unit runs before them.
- **Delete.** `ScriptSession::delete_unit` links the unit after it to the
  unit before it. The seeds are the units after it that found a binding it
  provided, with no unit between providing the name, and those that found a
  binding of an earlier unit's as it left it, with no unit between
  providing, taking or writing the name. A unit between that took or wrote
  the deleted unit's binding does not stand in front of it: the binding is
  gone, and the units after find another one however it was left. The held
  graph has no record of the deleted unit, so no comparison of providers
  would find that. What it provided is read from its typecheck as well as its record,
  since a unit that typechecked and failed later provides its names to the
  typechecker and not to lowering. And a binding of an earlier unit that it
  took or wrote is left as it left it, so the nearest unit before it that
  sets the binding without reading it -- its provider, or an overwrite or
  revival after that -- is a *restore* seed: rerun, as section 5's backward
  rule reruns one. That unit is found by the records, not the typecheck: a
  unit that typechecks and fails later holds no binding for the deleted one
  to have taken or written.
- **Truncate** is a delete of every unit from `n` on, with nothing after them
  to reach, so only restore seeds.
- **Move.** `ScriptSession::move_unit` splices the unit out and back in,
  relinking three units, and its record goes with it. It is a delete and an
  insert taken as one step, so the session between them is never compiled or
  run: a runtime error there would empty it. The other units keep their order,
  so the units that were before and after it are a split of the rest, and the
  delete's seeds and restore seeds are worked out over the list as it is
  after the move, by the helper both share, `departure`. The insert's seed is
  the unit in its new place. The backward rule does the rest: a unit moved up
  past a reader of a binding it changes finds its own held change, and
  restores the binding's setter, and one moved down leaves its readers to
  the delete's seeds.

`ScriptCompiler::{relower_inserted, relower_deleted, relower_moved, truncate_units}` are the
compiler's verbs. The links are input fields, so setting one needs `&mut db`,
which is why the session splices the list and the compiler, built afterwards,
re-derives; see [Crossing a database change](#crossing-a-database-change).

The executor runs the reach in place, as for an edit.
`ScriptExecutor::insert_unit` puts an inserted unit in its place with no
frame, and `rerun_unit` runs it there. `remove_unit` and `truncate_units`
destroy what the frames that go owned and drop their functions with them,
since an id can be given again, to a unit put back. `move_unit` only changes
the order; the moved unit's frame stays until it reruns in its new place,
which a move always does. Frames and functions are kept by id, so nothing
else moves.

**A unit that stops compiling stays**, as an appended unit that fails does
(see [Units that did not run to their end](#units-that-did-not-run-to-their-end)).
Removing a unit that a later unit reads leaves the reader failing, and putting
the binding back makes it compile and run again.

`Engine::{truncate_units, delete_unit, insert_unit, restore_unit, move_unit}` are the
shipped verbs. `restore_unit` puts a unit back under the id it had, which is
what undoing a delete is. An id is otherwise given once: the next unit made
takes the next, and `Engine::set_next_id` gives the ids of units dropped from
the REPL's history again.

## Crossing a database change

Editing is `set_text` on a unit's `Source`, and splicing is `set_prev` on a
`ScriptUnit`, and both need `&mut db`, so nothing holding `'db` data can be
alive across them. `ScriptSession` is the plain-data half: the units' inputs
and ids, the per-unit records and the flags.
`CompiledModules::script_compiler_resumed` rebuilds a compiler over it
afterwards. The inputs are the very handles the memos are keyed on, so the
memos survive the round trip. That is also why `UnitLowerRecord` holds its
edges as owned strings: the reach is walked after the change.

`Engine` owns its `Database` rather than borrowing one, which makes the setters
reachable, and builds a compiler per operation. The entry points name a unit
by its id, and a place by its position: `Engine::edit_unit(id, source)`,
`Engine::edit_module(library, package, module, source)`,
`Engine::edit_data(library, package, name, text)`,
`Engine::truncate_units(n)`, `Engine::delete_unit(id)`,
`Engine::insert_unit(at, source, is_expr)`,
`Engine::restore_unit(at, id, source, is_expr)` and
`Engine::move_unit(id, to)`, where `to` is counted after the move.

## Units that did not run to their end

An edit can break a unit, and the edit that fixes it can be anywhere upstream.
So **a unit that fails stays in the session**, holding its place and its id,
and is re-derived like any other when an edit reaches it. A unit fails in one of three
ways, and `ScriptExecutor::unit_status` says which:

- `NotCompiled` -- it did not parse, or did not typecheck, or failed in
  ownership analysis or lowering. A unit that did not parse is never
  typechecked: `unit_provides` answers for it from `unit_parses` alone, and the
  script compiler does not ask for its typecheck, so it provides nothing and
  asks for nothing. `typecheck_script_unit` itself still checks a broken parse,
  which the typechecker's own recovery tests rely on.
- `ReturnedEarly` -- it ran and left its top level through `!` or `?`.
- `Blocked { on }` -- it compiled, and was not run because it reads from units
  that did not run to their end.

**Only a unit that ran offers its bindings.** Each layer enforces the rule for
the failures it can see:

- A unit that failed to typecheck provides nothing to `binding_before`, so later
  units resolve past it to an older binding of the name, or to nothing.
- A unit that typechecked and failed later leaves an empty `UnitLowerRecord`,
  so the typechecker sees its names and lowering does not. The later unit fails
  to lower, and `lowering_failure` reports it as "`x` is bound by unit N, which
  did not compile". Its names still shadow: `lower_context_over` takes out of
  the context what each unit typechecked before adding what it exports, so
  lowering does not find an earlier binding of the name in place of the one
  the typechecker found, a `let` for a `var` that a `set` assigns, or a value
  of another type.
- A unit that failed at run time keeps its full record, because typecheck and
  lowering cannot see run-time outcomes. The later units compile against it
  and the executor refuses to run them. `IrCodeUnit::script_units_read` lists
  every unit a unit's code names -- external operands, external slot stores,
  cross-unit calls, its functions' bodies included -- and a unit that reads
  one whose status is not `Ran` is `Blocked`. A bare-name expression unit reads
  its binding outside its code, so its provider counts too. So does a unit
  between that is not `Ran` and would have written a slot the unit reads
  (`IrCodeUnit::script_slots_written` against `script_slots_read`, a bare
  name's slot included), when the slot holds nothing: the unit would have
  revived a binding given away, and the code after it was compiled as if it
  had. One that holds a value is read as it is, the write undone. A unit that
  writes the slot without reading it is not held back by it -- the drop of
  what a slot held before a store does not count as a read -- since it does
  not care what the slot held, and the reach runs such a unit again without
  rebuilding the binding first, after which a later unit's take may have left
  it empty.
  The lowering half has the same shape: a `set` of a name a unit that did not
  compile binds, or a call of a function it declares, fails to lower as a
  read of one does.

Blocking rather than hiding the names keeps the static view honest: the later
unit keeps its types, and it is in the reach of the failed unit because it uses
names that unit provides. When the failed unit goes green, its dependents are
re-derived with it and run.

**But the reach is taken before anything runs**, so it cannot know which
units will be blocked, and a blocked unit does nothing. One that overwrites a
binding would be taken to write it, which shields the units after it that
read the binding and leaves what it wrote last time in place. So `reach_from`
works out which units *may* be blocked: those that read a binding whose
provider may return early, by `UnitLowerRecord::may_return_early`, which is
whether its IR has a `UnitEarlyReturn`, or whose provider may be blocked
itself; and those that read a binding a unit between the provider and them
writes, where that unit may return early or be blocked, since the executor
blocks them if its write would have revived the binding. Which units provide
what is taken from the graph as it is now, not the union with the held one: a
provider an edit took away does not count.

An overwrite by one of those is a write that may not happen, which counts as
an update, as a conditional write does: the reach goes back to rebuild the
binding first, and shields nothing after it. So does a take by one, which the
forward rule otherwise counts on to leave the binding empty after it, as it
was. The same is asked of the session as it was before the edit, in the order
the units ran in: an overwrite by a unit that may have been blocked last time
may not have happened, and the unit has to run now, which a provider that
stopped returning early does not otherwise make it do. The step stays one
pass, each unit run at most once and in order; the cost is rerunning a
provider for an overwrite that did happen. A unit that returns early needs
none of this for an overwrite, which is on every way through it, early returns
included. A revival need not be, and one by a unit that may return early
counts as an update too.

**A unit that did not run has no frame.** `FrameStore::frames` is
`Vec<Option<ScriptFrame>>`, by id. `ScriptExecutor::skip_unit` appends a unit
with none, and `clear_unit` empties one an edit broke, destroying what it
owned. An early-returned unit keeps its frame, which holds whatever it bound
before the return, until it runs again or the session ends. The executor folds
every unit's exports, in the session's order, so a name a failed unit binds
still shadows an earlier one, as it does in the compiler. `get_binding` and
`get_environment` leave out names whose nearest binding did not run.

**The compiler and the executor have to agree on the units.** Every caller
that drives the two side by side has to hand the executor every unit the
compiler keeps, a failed one through `skip_unit`, and splice the executor's
order as it splices the session. The script compiler stamps each unit's id in
`ScriptContext::unit`; the executor refuses to append a unit under an id it
already holds, and checks a rerun is of the unit it names. A caller that
dropped a failure would otherwise run the next unit against an order that is
not the compiler's.

A runtime error is not one of these. The runtime discards all of its memory
(`IrInterpreter::discard_runtime_state`), so the session starts again.

## What a step reports

Every operation on the units -- an append, an edit, a splice, a module edit --
says what it did to each unit it touched, in a `UnitStep` per unit, which names
the unit by its id:
`compiled`, which compile passes salsa ran for the unit, and `eval`, what
re-deriving it came to, or `None` if it was not re-derived. The edits return
these, and `Engine::last_step` holds them for any operation, the append
included. The two halves are independent. A unit can be compiled again and not
run again: its typecheck runs again because what it is checked against moved,
and comes out the same. And one can run again and not be compiled again: a
rerun to restore a binding for another unit, or one whose input values changed
and whose types did not. So a step leaves each unit unchanged, compiled again
and not run, compiled again and ran again, or ran again.

**Compiled means the parse, the typecheck or the ownership analysis ran.**
Lowering is re-derivation and not counted. An ownership analysis can run with
no typecheck before it, since it is keyed on what earlier units left behind as
well as on the unit's types: edit a unit so that it no longer gives a binding
away, and a later unit that writes the binding is compiled again while its
typecheck is memoized.

**The engine hears it from the queries themselves.** The entry query of each
pass records itself at the top of its body, through
`datalove-ct/src/unit_analysis.rs`, which salsa only runs when it executes the
query: the parser's `parse` and `parse_expr`, `typecheck_script_unit`, and the
two ownership queries. Each names its unit by `Source`: the parse by its key,
the typecheck by its `ScriptUnit` argument, and the ownership analysis by the
`Source` it is also keyed on, which it needs for the spans its diagnostics point
at. The engine collects them around each
operation and maps the sources to the units after it. The log is a
thread-local and no salsa event callback is installed, so a query nothing
records costs nothing, and a recorded one a thread-local read. It sees only
the engine's thread, which is where script units are compiled.

The parse is recorded in the parser and not in the typechecker's
`unit_parses`, because salsa runs `unit_parses` again for every unit on every
edit -- it reads the parse's accumulated diagnostics -- while the parse itself
runs only for the unit whose text changed.

## How it is validated

**The technique.** Ask how far downstream a change travelled and compare it
against the dependency graph. `QueryRecorder`
(`crates/datalove-ct/src/query_events.rs`) records what salsa executed.
Expectations are **derived from the graph** -- `uses` intersected with
what the edited unit provides, transitively -- rather than written down. A
separate test pins that the fixture has the shape the claim is about.

| suite | what it holds |
|---|---|
| `datalove-datafun/tests/script_graph_tests` | provides and uses per unit: the graph itself |
| `datalove-datafun/tests/script_reactivity_tests` | compile reach, at the typecheck layer, for edits and for splices |
| `datalove-datafun/tests/script_exec_reactivity_tests` | lowering and execution reach, values through an executor |
| `datalove-datafun/tests/script_scenario_tests` | the edit-kind matrix, the module cases, a twelve-unit session, blanking, ownership and reruns |
| `datalove-datafun/tests/script_const_tests` | consts across units and into function bodies |
| `datalove-datafun/tests/script_splice_tests` | truncate, remove and insert: the reach, the values, a unit that stops compiling |
| `datalove-script-engine/tests/engine_edit_tests` | the shipped entry points end to end, failed units going green, modules joining and breaking, reruns |
| `datalove-doc-fixtures/tests/reactive_tests` | the step tables in `reactive/`, and that [script-reactivity-cases.md](script-reactivity-cases.md) shows them as rendered |
| `datalove-doc-fixtures/tests/replay_tests` | the step tables in the replays the docs embed, against a session with modules and data |
| `datalove-tests/tests/generative_reactive_tests` | generated sessions, modified at random, against a fresh run only |

The step tables state, per step, what each unit should do, and check it
against what salsa actually ran and against a fresh run of the session's
current code, which is the definition of a correct step; see [Step
tables](doc-fixtures.md#step-tables). Removing the engine's
ownership hook fails every step where a unit's ownership analysis runs and its
typecheck does not.

**Falsification is what makes it evidence.** Each piece was checked by
injecting a fault into the shipped code and confirming the tests reported the
wrong answer: a reach of one step, a reach widened to every later unit, one
narrowed to the edited unit, a `replace_frame` that does not destroy, a splice
that re-derives only the reach, a dropped backward rule, and so on. Several faults
failed only one or two tests apiece.

**Two faults found holes in the tests rather than in the code.** Making the
unit function registry's truncate a no-op failed nothing. Only a cross-unit
call after a truncation asks the registry, since a `CodeRef::Local` resolves
through the running frame's own list. `a_truncated_unit_s_functions_go_with_it`
is that call. And making `set_module_registry` a no-op left a binding reading
its old value, which the scenario matrix did not notice, **because it measures
reach and not values.** Both holes had the same shape: a correct piece of
machinery that no test could tell from a missing one. That is the argument for
injecting a fault per piece rather than per claim, and for asserting what a
program computed alongside how far an edit travelled.

**Generated sessions find what the hand-written cases did not think of.**
`generative_reactive_tests` found six bugs the tables passed: the shadow of
section 5, by an edit, an insert and a reorder; a reorder whose restore picked
a unit that no longer compiles; a Fix dropped from the reach (the paragraph on
units that compile differently); a rerun unit reporting a later unit's binding
of a shadowed name; and a unit's export marked given away when the unit had
bound the name again. Most were found only once worldgen made sessions that
overwrite, update, take, revive and shadow bindings across units
(`Feature::BindingAccess`).

Once worldgen also divided by a divisor a change could set to 0, units
returned early and blocked others, and the generated sessions found that a
unit blocked at run time had been taken to overwrite what it no longer
writes; see the paragraph on the reach being taken before anything runs.
Two more came out of later seeds: a take past a unit that typechecks and
fails ownership, which the typecheck graph took for the provider, and an
import that came to bind a name another unit had imported first, whose record
never said so. Both are the corrections to the post-edit graph in section 4.

Then the sessions came to require data, and to have their modules and data
edited: a number changed, or put back, a function renamed or one that fails
added to a module, data of another type or that does not parse. Those edits
found nothing in the module and data paths. Changing what every seed drew
found a reorder that put a take before a unit that read the binding, which
the forward rule took for a take that was there all along; a unit run after
a blocked one that would have revived what it read, which panicked reading
nothing; a `set` of a name bound by a unit that failed ownership, which
panicked in lowering; and a call to a function imported by such a unit, left
running when a reorder made that unit fail to typecheck too, which the
typecheck edge above now reaches.

Expression units came next: a binding's name, a const's name cloned, or an
int or bool expression, each a unit of its own. A rerun expression unit that
showed a binding looked the name up as the whole session has it, not as the
unit finds it where it sits, and panicked when a later shadow of the name had
been taken or had not run. And a reorder that moved a take past a revive was
taken for a take the readers after it had already seen.

Then functions declared in script units, `fun sfN`, whose bodies read consts
and call the functions before them, and calls of them from later units and
expression units; and a revive aimed after a take of a `var`, which the
generated units rarely made. A call of a function declared by a unit that
failed ownership panicked in lowering, as the `set` had.

The fault table below showed most later rules held by one kept session each,
so two more changes were tried, aimed at them: a take of a binding put before
a unit that uses it, which then typechecks and fails ownership, and a unit that
takes a binding reordered past another that uses it. Neither moved any of
those rules into the seeds -- each rule needs a particular unit after the one
that fails, which the take did not bring -- and both were dropped. The sessions
they changed found a compile bug, though: a function body's own binding -- a
`const`, a `let`, a parameter -- did not stand in front of an earlier unit's
const of the same name, and the body read the const's value as its own type.

Most of those rules were found at a few seeds in a thousand because each
needs a particular arrangement around one binding, and a generated session is
large, uses many names, and enters only units that compile. So each seed
also makes a **dense session**: a few units over two names, `x` and `y`, each
a line or two of a dozen kinds -- bind, take, clone, read, set, a conditional
set, update, divide by one, bind one and divide by it, write one from the
other, declare and call a function, require, import, call an imported one --
with changes made among those units alone, and units that may name what
nothing binds yet. And the check stopped counting a crash as agreement when
the fresh run crashed too: an engine panic fails the case however many make
it, which is what a panic in lowering on a `set` or a call of a failed unit's
binding needed to be found by a seed rather than by its kept session alone.

Dense sessions found nine bugs in their first thirty thousand seeds:

- **Lowering found an earlier binding behind a unit that failed.** A unit that
  typechecked and failed ownership analysis left its names to the typechecker
  and not to lowering, so a later `set` of one lowered against an earlier
  `let` of the same name, and panicked as an assignment to an immutable one; a
  read would have read the earlier binding, of whatever type. Its names now
  hide earlier ones in lowering too.
- **The typecheck edge looked where the units sit now.** A reorder that moved
  such a unit out from in front of a reader left the reader resolving the
  name to it.
- **An overwrite was held back by a slot a later unit emptied.** The executor
  blocked a unit naming a slot an unfinished unit would have written, when the
  slot was empty; the reach reruns an overwrite without rebuilding the
  binding, so a later take had emptied it. Only a read counts now.
- **`may_block` took a provider from the union of the two graphs**, so a unit
  whose provider an edit took away was judged by that provider.
- **A take still there exempted a unit that compiles differently**: a `set`
  that failed against a `let` and would compile against the `var` an edit put
  in its place.
- **An overwrite blocked last time was not run again** when its provider
  stopped returning early: the rule asking whether a unit may have been
  blocked before the edit, dropped in the last round as nothing needed it, is
  back.
- **A unit after a writer that may not finish may be blocked**, by the
  empty-slot rule, which `may_block` did not count.
- **A write by a later unit was looked for past a shadow it ran before**, a
  unit that failed to compile then and provides the name now.
- **A bare-name expression unit was not blocked by the empty-slot rule**, its
  binding being read outside its code, and panicked showing nothing; and a
  revival by a unit that may return early before it was taken as sure.

**A review then found what the check itself could not see.** It compared
each unit's end and bindings, and an expression unit binds nothing, so a
rerun one showing a stale value agreed with the fresh run; the expression
bugs above were found by their panics. Now each unit's shown value, and
what a unit that returned early returned, is compared too
(`Session::differs_from_fresh`), and seeds 0 to 1999 agree. `debuglog`
output is still not compared: the runtime does not say which unit printed
what, and a bare-name expression unit asks the reach what `debuglog` of
the name would. No session had reset, so the reset comparison had never
run; a dense line now overflows the stack when a name holds 0, which an
edit turns on and off, and about one dense session in fifteen resets.
And a shrink kept any disagreement as the failure it set out with, so it
could drift to another bug; it now keeps only one whose first difference
is of the same kind, at the same unit.

Planting a fault in each rule, as the sessions stood once they compared
what units show: how many of the 40 sessions `just test` runs fail, the
generated and the dense session of each of its 20 seeds; how many of seeds 0
to 199 fail, generated and dense apart; how many kept sessions in
`crates/datalove-tests/tests/generative_reactive/`; and which hand-written
tests -- the datafun script suites and engine fixtures, `engine_edit_tests`
and the step tables.

The faults are in `scripts/reach-faults.toml`, one per rule, and `just
measure-faults` plants each in turn and prints these rows; `just
faults-check` says which no longer match the code they break, once a rule's
code has moved. A rule added gets a fault there. Earlier tables were made
with faults written by hand each time, and "a rerun reruns no one after it"
was a broader one then, which also stopped the rerun of the units a splice
restores; its row is not comparable with theirs.

| fault | of 40 | generated, of 200 | dense, of 200 | kept | hand-written |
|---|---|---|---|---|---|
| no backward rule | 15 | 49 | 98 | 7 | 11 tests |
| the forward rule reaches only the seeds | 35 | 134 | 111 | 21 | 24 tests |
| a rerun reruns no one after it | 12 | 41 | 77 | 1 | 6 tests |
| no restore of a shadowed binding | 4 | 58 | 17 | 2 | the step tables |
| a reorder's restore in the new order | 5 | 36 | 6 | 5 | none |
| a departure's restore by the typecheck | 0 | 0 | 0 | 0 | none |
| a rerun reports the nearest binding | 0 | 0 | 0 | 0 | `a_unit_rerun_before_a_shadow_reports_its_own_binding` |
| an export given away by a shadowed binding | 0 | 0 | 0 | 0 | `a_name_given_away_and_bound_again_is_there_for_a_later_unit` |
| no unit may be blocked, now or before the edit | 0 | 0 | 1 | 5 | the step tables |
| an overwrite's provider not compared | 1 | 2 | 0 | 1 | the step tables |
| still taken by a unit that may be blocked | 0 | 0 | 0 | 1 | none |
| still taken whatever the reader found before | 0 | 0 | 0 | 2 | none |
| a unit that failed to compile provides | 0 | 0 | 0 | 0 | none |
| an import's check is no use | 0 | 0 | 0 | 1 | none |
| no typecheck edge | 0 | 1 | 0 | 1 | none |
| no block on a slot a blocked unit left empty | 0 | 0 | 0 | 5 | the step tables |
| a rerun expression unit looks its name up last | 5 | 8 | 16 | 2 | none |
| a `set` of a failed unit's binding panics | 0 | 0 | 1 | 2 | engine fixture `var_003`, `a_failed_unit_s_name_is_reported_where_it_is_used` |
| a call of a failed unit's function panics | 0 | 0 | 0 | 1 | engine fixture `var_004`, `a_failed_unit_s_name_is_reported_where_it_is_used` |
| no typecheck edge as the units stood | 0 | 0 | 1 | 1 | none |
| a failed unit's names do not hide in lowering | 0 | 0 | 0 | 1 | engine fixture `var_005` |
| a drop counts as a read of the slot | 0 | 0 | 0 | 0 | none |
| a store counts as a read of the slot | 0 | 0 | 0 | 0 | none |
| no writer may block a unit after it | 0 | 0 | 0 | 2 | none |
| `may_block` takes the provider from both graphs | 0 | 0 | 0 | 1 | none |
| a bare name's slot is not read | 0 | 0 | 0 | 2 | none |
| a revival is sure though its unit may return early | 0 | 0 | 0 | 1 | none |
| still taken though the provider moved | 0 | 0 | 0 | 1 | none |
| no unit may have been blocked before the edit | 0 | 0 | 0 | 1 | none |
| a later write looked for in the units as they stand | 0 | 0 | 0 | 1 | none |
| a departed binding's take stands in front of it | 0 | 0 | 0 | 1 | none |
| a take of a binding an edit removed is still a take | 0 | 0 | 0 | 1 | none |

The last row came from fuzzing the generated sessions
(see [fuzzing.md](fuzzing.md)): a delete's seeds stopped at a unit between
that took the deleted unit's binding, and missed a `set` that failed against
that binding and compiles against an earlier `var` once it is gone. No seed
of the 200 finds it.

**Dense sessions find the rules about failed units and shadows; the rest
are held by kept sessions.** Each rule a dense seed fails on is one about a
unit that failed to compile, or a binding behind another: few units over
two names make those arrangements often enough to land in 200 seeds. The
rules about units that may be blocked, and what they leave in a slot, need
a unit that returns early, a take after it and an edit between, in that
order, and 200 seeds hold few. So a kept session, or a step table, holds
each of those. Comparing what units show moved one rule into the 20
seeds: a rerun expression unit that looks its name up last now shows a
stale value in five of their sessions, where before it failed none.

Four faults fail nothing:

- **A departure's restore by the typecheck** cannot show. The departure
  reads the post-edit graph, which does not count a unit that failed to
  compile as a provider, and that unit is the one the fault would pick
  wrongly.
- **A store or a drop counted as a read** each undo half of the
  executor's fix for the session that found it,
  `overwrite-what-a-later-unit-took-after-one-that-returned-early`: an
  overwrite after a unit that returned early, rerun once a later unit has
  taken the binding. `set x = 30` drops what `x` held and stores, so the
  executor held it back for either. And the writer rule in `may_block`
  fixes the same session from the reach's side, counting the overwrite as
  one that may be blocked, so that the binding is rebuilt first: the
  session fails once the writer rule and either half are undone. The writer
  rule has its own session,
  `read-past-an-overwrite-a-revival-that-returned-early-blocks`, where
  the unit is blocked and a later reader is left reading what it did not
  write.
- **A unit that failed to compile provides** fails nothing because the
  typecheck edge as the units stood reaches the same readers: such a unit
  is a typecheck-only provider in the held graph. With both broken,
  `reorder-away-a-shadow-that-fails-ownership` and dense seed 103 fail.
  The correction is kept, since it says what the session holds at run
  time.

An export given away by a shadowed binding no fresh run can catch: it fails
a unit in the session and in the fresh run alike. It is a compile bug that a
shadow made reachable, and its test is the one named.

**A trap in the instrument.** `QueryRecorder` answers "what executed". It
cannot answer "would this re-run if asked". Typechecking is lazy, so a unit
whose key moved but which nothing asked about shows as not re-run. Ask the
units directly when the question is about validity.

## What is not covered, and what is known wrong

- **The lowering reach is the compiler's own answer.** The phases after
  typechecking are plain functions with no per-unit query to record, so unlike
  the compile reach the lowering reach is not measured from outside. It is held
  to a graph-derived expectation and to the falsification runs.
- **A change to the module set re-keys every unit.** The engine narrows its
  modules to what the units require on every step (see
  [repl-architecture.md](repl-architecture.md#the-engine)), and a
  step that moves them interns a new `ScriptEnv`. Every unit's typecheck then
  has a new key. The units already lowered keep their IR, which is sound
  because module ids are given by path. But the reach for a set change has
  never been asked about, and no engine path adds a module source mid-session;
  see [issues.md](issues.md#nothing-consumes-a-workspacedelta).
- **A unit that returns early keeps what it did to earlier units.** A `set` or
  an `out` argument writes into an earlier unit's frame, a move takes from one,
  and an early return after either leaves it done. `var p = (1, "a")` followed
  by a unit that does `set p.1 = "mutated"` before a failing `!` leaves `p`
  mutated. So a failed unit does influence the session until something
  re-derives it, when the rerun of section 5 builds `p` again first. See
  [issues.md](issues.md#a-repl-unit-that-fails-keeps-what-it-did-to-earlier-units).
- **A unit that did not run is assumed to have done what it would do.** Its
  record lists what it would take and write. So a blocked unit makes the names
  it would take unusable after it, and its provider reruns for it, though
  nothing was taken.
- **A splice runs every later unit's lookups again.** They walk back along
  the links, one of which moved, so each lookup a later unit made runs again
  and backdates. That is a walk per name per later unit, which is cheap next
  to the typechecks it saves, and grows with the session.
- **The engine keeps no history.** The REPL's `/undo` and `/redo` keep it,
  and need nothing new of the engine: undoing an edit *is* an edit, undoing an
  append is `truncate_units`, and undoing an insert, a delete or a move is
  the opposite splice. See
  [repl-architecture.md](repl-architecture.md#undo-and-redo).
- **Only pure `fun`s exist**, so the only output is `debuglog`, and skipping a
  unit's execution skips nothing observable beyond it. `proc`s and real I/O
  need the runtime's I/O behind a virtual layer, which does not exist yet:
  `datalove-vio` covers only the compiler's own file reads and writes; see
  [plan-vio.md](plan-vio.md).
