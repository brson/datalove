//! The REPL under the JIT, as `datalove repl` runs it, over a long session.

use rmx::prelude::*;

use datalove_datafun_cranelift_jit::JitEngine;
use datalove_repl::script::Engine;
use datalove_repl::{Session, run_source};

/// The JIT's arena in these tests, small enough to fill in a few dozen edits
/// where the binary's takes hundreds of a function a thousand times this size.
const ARENA: usize = 1024 * 1024;

/// Statements in the function the session edits, each a few instructions.
const LINES: usize = 1000;

/// Edits of it, about twice what fills the arena.
const EDITS: usize = 120;

/// A function of `LINES` statements, the `k`th version of it.
fn big(k: usize) -> String {
    let body: String = (0..LINES)
        .map(|i| fmt!("  set acc = acc *% (: u32 / 3) +% (: u32 / {})\n", k + i))
        .collect();
    fmt!("fun f(x: u32): u32\n  var acc: u32 = x\n{body}  ret acc\nend fun")
}

/// Editing a function the session calls compiles it again each time, and
/// what was compiled before stays in the arena, which the session's JIT
/// keeps across its edits; so a session that edits a hot function long
/// enough fills it. From then on nothing more is compiled and the session
/// goes on interpreted.
///
/// The compile that did not fit was a runtime error in the unit that
/// called, and a runtime error resets the session, every unit gone.
#[test]
fn a_session_that_fills_the_jit_goes_on_interpreted() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let mut engine = Engine::with_local(datalove_sys_packages::system_library(), None).X();
    engine.use_dispatcher(|| Box::new(JitEngine::with_arena_size(1, ARENA).expect("the JIT starts"))).X();
    let mut session = Session::new(engine);

    let mut inputs = vec![
        big(0),
        "fun drive(): u32\n  var acc: u32 = 0\n  var i: u32 = 0\n  loop while i .< 300\n    set acc = f(acc)\n    set i +%= 1\n  end loop\n  ret acc\nend fun".S(),
        "let r = drive()".S(),
    ];
    inputs.extend((1..=EDITS).map(|k| fmt!("/edit 1 {}", big(k))));
    let source = inputs.join("\n---\n");

    let results = run_source(&mut session, &source);
    assert_eq!(results.len(), inputs.len());
    for (i, result) in results.iter().enumerate() {
        let json = rmx::serde_json::to_string(result).X();
        assert!(!json.contains("RuntimeError") && !json.contains("CommandError"),
            "input {i} of {}: {}", inputs.len(), &json[json.len().saturating_sub(600)..]);
    }

    let dispatcher = session.engine().take_dispatcher().expect("the session runs under the JIT");
    let jit = dispatcher.as_any().downcast_ref::<JitEngine>().X();
    assert!(jit.stats().arena_full, "the session never filled the arena");
}
