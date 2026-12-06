# The datalove REPL

Everything you submit is a **script unit**: a fragment of statements, whose
bindings the session keeps, or an expression, whose value it shows. Units stay in the
session in order, and the **Code** panel above shows them all, each with a
number it keeps for as long as the session lasts.

## The panels

- **Code** -- the session's units, as their source, one after another.
- **Input** -- where a new unit is typed, or a unit is edited.
- **The tabs below** -- **Environment**, the bindings the session has;
  **History**, everything entered and what it came to; **Detail**, all about
  the selected unit; **Modules**, while a module the session requires does
  not compile, what is wrong with it; and this **Help**.

The bar beside each unit says how it fared the last time it was compiled or
run:

- green -- it ran;
- red -- it did not compile;
- yellow -- it returned early, through `!` or `?`;
- magenta -- it was not run, because it reads from a unit that did not finish;
- cyan -- it is waiting on the engine.

The right half of the bar says what the last change did to the unit: its top
corner if the unit was compiled again, and its bottom corner if it ran again.
A bar with no right half was left alone.

## The selected unit

One unit is always selected, its number in white: the one last entered, or
the one moved to in the Code panel. The **Detail** tab says what there is to
know about it -- how it fared and what the last change did to it, its errors,
what its bindings hold now, the functions it defines, and how it uses earlier
units' bindings: which it reads, takes, overwrites, updates and revives. A change that leaves the selected unit broken shows the Detail
tab.

## Modules

A unit that requires a module that does not compile fails, saying which
module. The **Modules** tab, there only while one does not compile, shows
what is wrong, at the module's own lines: the modules a broken one requires
first, since what a module requires is as often as not what is wrong with
it. It is shown when what is wrong changes.

## Typing

- **Enter** submits a unit.
- A line that opens a block -- `fun`, `if`, `match`, `loop`, `for` -- goes on
  over several lines until its `end`. There **Enter** starts a new line and
  **Alt+Enter** submits.
- **Ctrl+C** twice throws away a multiline input, or an edit.

## Changing the code

With focus on the Code panel, **Up** and **Down** select a unit, and:

- **Enter** edits it in the input;
- **Delete** deletes it;
- **Insert** writes a new unit to go before it.
- **Alt+Up** and **Alt+Down** move it one place up or down.

After an edit, a delete, an insert or a move, the units that use what it
touched are compiled and run again, and the rest are left as they were. The
same changes can be typed as commands:

```
/edit N <source>
/delete N
/insert before N <source>
/insert after N <source>
/move N before M
/move N after M
```

A unit moved keeps its number.

## Commands

- `/help` -- this help; **F1** too.
- `/undo` -- take back the last change to the code; what is taken back is
  grayed out in the History tab.
- `/redo` -- make again the change last taken back. Entering anything new
  forgets what was taken back.
- `/edit-data <library/package/name> <text>` -- replace a data file's text,
  as the world outside the session would; the units that require it run
  again. It is not a change to the code, so `/undo` does not take it back.
- `/reset` -- start the session again, empty.
- `/jit` -- what the JIT has compiled, and what calls went through it.
- `/jit reset` -- drop the JIT, and the memory its code is in, and start a
  new one. The units and their bindings stay; what was compiled is compiled
  again as calls warm up.
- `/save` -- save everything entered to `repl-session.world`.
- `/load` -- start the session again as `repl-session.world` has it.
- `/exit` -- leave; **Ctrl+C** twice too.

## Moving around

- **Tab** and **Shift+Tab** move focus between the panels.
- **F2** cycles the tabs, and **Alt+1** to **Alt+4** pick one.
- **Up**, **Down**, **PageUp** and **PageDown** scroll the panel with focus;
  with **Ctrl** they scroll the other one.
