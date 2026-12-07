//! The REPL under the JIT, as `datalove repl` runs it, over a long session.

use rmx::prelude::*;

use datalove_datafun::driver::{ModuleDescriptor, PackageDescriptor, PackageLibrary, WorkspaceDescriptor};
use datalove_datafun_cranelift_jit::JitEngine;
use datalove_repl::script::Engine;
use datalove_repl::{Command, Input, InputParse, JitCommand, Outcome, ReplCommand, Session, parse_input, run_source};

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
    let mut session = session_under_jit(ARENA);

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

    assert!(jit_stats(&mut session).arena_full, "the session never filled the arena");

    // A new JIT has the whole arena again, and compiles the next edit.
    assert!(matches!(enter(&mut session, "/jit reset"), Outcome::Jit(_)));
    let (compiled, full) = (jit_stats(&mut session).compiled_count, jit_stats(&mut session).arena_full);
    assert_eq!((compiled, full), (0, false), "the new JIT starts empty");
    let outcome = enter(&mut session, &fmt!("/edit 1 {}", big(EDITS + 1)));
    assert!(matches!(outcome, Outcome::Edited(_)), "{outcome:?}");
    let stats = jit_stats(&mut session);
    assert!(stats.compiled_count > 0 && !stats.arena_full, "the new JIT compiled nothing after the edit");
}

/// The session's JIT, under the threshold every test here compiles at.
fn session_under_jit(arena: usize) -> Session {
    let mut engine = Engine::with_local(datalove_sys_packages::system_library(), None).X();
    engine.use_dispatcher(move || Box::new(JitEngine::with_arena_size(1, arena).expect("the JIT starts"))).X();
    Session::new(engine)
}

/// What entering `input` in the session comes to, as typed multiline input.
fn enter(session: &mut Session, input: &str) -> Outcome {
    match parse_input(Input::Multiline(input.S())) {
        InputParse::Command(command) => session.eval(command),
        other => panic!("{input:?} is not a command: {other:?}"),
    }
}

/// The statistics of the session's JIT, a copy.
fn jit_stats(session: &mut Session) -> datalove_datafun_cranelift_jit::JitStats {
    session.engine()
        .inspect_dispatcher(|dispatcher| dispatcher.as_any().downcast_ref::<JitEngine>().X().stats().C())
        .expect("the session runs under the JIT")
}

/// The value bound to `name`, rendered.
fn value_of(session: &mut Session, name: &str) -> String {
    session.engine().get_environment().into_iter()
        .find(|binding| binding.name == name)
        .and_then(|binding| binding.value)
        .unwrap_or_else(|| panic!("nothing is bound to {name}"))
}

/// **`/jit reset` frees the old JIT's memory**, with nothing else holding
/// it, and keeps the session: what the units bound stays, and the functions
/// they define are compiled again by the new JIT when they are next called.
///
/// `n` calls a rider native, which compiled code calls directly; so the new
/// JIT compiling it says it was told of the natives the old one was.
#[test]
fn a_jit_reset_frees_the_code_and_keeps_the_session() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let mut session = session_under_jit(ARENA);
    let inputs = [
        "require module sys/std/string",
        "fun f(x: u32): u32\n  ret x *% (: u32 / 3) +% (: u32 / 1)\nend fun",
        "fun n(s: string): bool\n  ret string.contains(ref s, ref \"ell\")\nend fun",
        "let a = f(5)",
        "let c = n(\"hello\")",
    ];
    for input in inputs {
        let outcome = enter(&mut session, input);
        assert!(matches!(outcome, Outcome::Unit(_)) && !outcome.reset_the_session(), "{input}: {outcome:?}");
    }
    assert_eq!(jit_stats(&mut session).compiled_count, 2, "f and n are compiled");
    let memory = session.engine()
        .inspect_dispatcher(|dispatcher| std::rc::Rc::downgrade(&dispatcher.code_memory().X()))
        .X();

    assert!(matches!(enter(&mut session, "/jit reset"), Outcome::Jit(_)));
    assert!(memory.upgrade().is_none(), "the old JIT's memory outlived it");
    assert_eq!(jit_stats(&mut session).compiled_count, 0, "the new JIT starts empty");
    assert_eq!(value_of(&mut session, "a"), "16");
    assert_eq!(value_of(&mut session, "c"), "true");

    for input in ["let b = f(a)", "let d = n(\"yellow\")"] {
        let outcome = enter(&mut session, input);
        assert!(matches!(outcome, Outcome::Unit(_)) && !outcome.reset_the_session(), "{input}: {outcome:?}");
    }
    assert_eq!(value_of(&mut session, "b"), "49");
    assert_eq!(value_of(&mut session, "d"), "true");
    let stats = jit_stats(&mut session);
    assert_eq!((stats.compiled_count, stats.refused_count), (2, 0), "f and n are compiled again");
}

/// `/jit` reports what the JIT did, and both forms are errors in a session
/// that runs without it.
#[test]
fn jit_commands_report_and_need_the_jit() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let mut session = session_under_jit(ARENA);
    enter(&mut session, "fun f(x: u32): u32\n  ret x\nend fun");
    enter(&mut session, "let a = f(1)");
    match enter(&mut session, "/jit") {
        Outcome::Jit(report) => assert!(report.starts_with("jit: compiled 1 functions"), "{report}"),
        other => panic!("/jit came to {other:?}"),
    }

    let mut session = Session::new(Engine::with_local(datalove_sys_packages::system_library(), None).X());
    for command in [JitCommand::Stats, JitCommand::Reset] {
        let outcome = session.eval(Command::ReplCommand(ReplCommand::Jit(command)));
        assert!(matches!(outcome, Outcome::CommandError(_)), "{command:?}: {outcome:?}");
    }
}

/// **An edit forgets the compiled code of the units it runs again, and no
/// other**: a module's functions, and the functions of the units before the
/// one edited, keep theirs.
///
/// Editing `s` runs the units from it on again, `string.len` among the calls
/// they make, which enters the code compiled before rather than compiling it
/// again; `f` is defined before `s` and is not compiled again either. Editing
/// `f` compiles it again, at its new body.
#[test]
fn an_edit_keeps_the_code_it_does_not_replace() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let mut session = session_under_jit(ARENA);
    let inputs = [
        "require module sys/std/string",
        "fun f(x: u32): u32\n  ret x *% (: u32 / 3)\nend fun",
        "let s = \"hello\"",
        "let l = string.len(ref s)",
        "let a = f(2)",
    ];
    for input in inputs {
        let outcome = enter(&mut session, input);
        assert!(matches!(outcome, Outcome::Unit(_)) && !outcome.reset_the_session(), "{input}: {outcome:?}");
    }
    let compiled = jit_stats(&mut session).compiled_count;
    assert_eq!(compiled, 2, "f and string.len are compiled");

    let outcome = enter(&mut session, "/edit 3 let s = \"hi\"");
    assert!(matches!(outcome, Outcome::Edited(_)), "{outcome:?}");
    assert_eq!(value_of(&mut session, "l"), "2");
    let outcome = enter(&mut session, "let b = f(3)");
    assert!(matches!(outcome, Outcome::Unit(_)), "{outcome:?}");
    assert_eq!(value_of(&mut session, "b"), "9");
    assert_eq!(jit_stats(&mut session).compiled_count, compiled, "the edit compiled something again");

    let outcome = enter(&mut session, "/edit 2 fun f(x: u32): u32\n  ret x *% (: u32 / 5)\nend fun");
    assert!(matches!(outcome, Outcome::Edited(_)), "{outcome:?}");
    assert_eq!(value_of(&mut session, "a"), "10");
    assert_eq!(value_of(&mut session, "b"), "15");
    assert_eq!(jit_stats(&mut session).compiled_count, compiled + 1, "f is compiled again, and only f");
}

/// **An edited generic's instances go with it**, along with the table its
/// compiled entry passes calls on to them through.
///
/// `h` calls `g` at its own type parameter, so `g`'s compiled entry is what
/// those calls reach, and it passes each on to the instance at the
/// binding the call was made at. The table it does that through used to
/// outlive the edit, and the new `g`'s entry passed calls on to instances of
/// the old one, which returned 1 where the new body returns 2.
#[test]
fn an_edited_generic_drops_its_instances() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let mut engine = Engine::with_local(datalove_sys_packages::system_library(), None).X();
    engine.use_dispatcher(|| {
        let mut jit = JitEngine::with_arena_size(2, ARENA).expect("the JIT starts");
        jit.set_work_sample(1);
        Box::new(jit)
    }).X();
    let mut session = Session::new(engine);
    let inputs = [
        "fun g<T>(ref x: T): u32\n  ret (: u32 / 1)\nend fun",
        "fun h<T>(ref x: T): u32\n  var acc: u32 = 0\n  var i: u32 = 0\n  loop while i .< 50\n    set acc = acc +% g(ref x)\n    set i +%= 1\n  end loop\n  ret acc\nend fun",
        "fun d(): u32\n  var acc: u32 = 0\n  var i: u32 = 0\n  loop while i .< 200\n    set acc = acc +% h(ref i) +% h(ref \"s\") +% h(ref acc)\n    set i +%= 1\n  end loop\n  ret acc\nend fun",
        "let a = d()",
    ];
    for input in inputs {
        let outcome = enter(&mut session, input);
        assert!(matches!(outcome, Outcome::Unit(_)) && !outcome.reset_the_session(), "{input}: {outcome:?}");
    }
    assert_eq!(value_of(&mut session, "a"), "30000");
    let stats = jit_stats(&mut session);
    assert!(stats.instances_compiled > 0 && stats.work_samples > 0, "g's entry passed no calls on");

    let outcome = enter(&mut session, "/edit 1 fun g<T>(ref x: T): u32\n  ret (: u32 / 2)\nend fun");
    assert!(matches!(outcome, Outcome::Edited(_)), "{outcome:?}");
    assert_eq!(value_of(&mut session, "a"), "60000");
}

/// **A module edit forgets the compiled code of what it replaced, and of what
/// calls that, and no other.**
///
/// Editing `f` replaces it, and `g`, which calls it, compiles to other code
/// too; `k` in the same module and `string.len` in another keep the code
/// they had. Of the four, the two are compiled again and the two are not.
#[test]
fn a_module_edit_keeps_the_code_it_does_not_replace() {
    if !datalove_exampletest::engine_enabled("jit") {
        return;
    }
    let module = |factor: u32| fmt!(
        "fun f(x: u32): u32\n    ret x *% (: u32 / {factor})\nend fun\n\n\
         fun g(x: u32): u32\n    ret f(x) +% (: u32 / 1)\nend fun\n\n\
         fun k(x: u32): u32\n    ret x +% (: u32 / 7)\nend fun\n"
    );
    let sys = datalove_sys_packages::system_library();
    let mut workspace = WorkspaceDescriptor::from_system_library(&sys);
    workspace.user_libraries.push(PackageLibrary {
        name: "local".S(),
        packages: [("test".S(), PackageDescriptor {
            name: "test".S(),
            modules: [("m".S(), ModuleDescriptor { name: "m".S(), source: module(3).into(), origin: None })]
                .into_iter().collect(),
            data: Default::default(),
            rider: None,
        })].into_iter().collect(),
    });
    let mut engine = Engine::with_workspace(sys, workspace).X();
    engine.use_dispatcher(|| Box::new(JitEngine::with_arena_size(1, ARENA).expect("the JIT starts"))).X();
    let mut session = Session::new(engine);
    let inputs = [
        "require module local/test/m\nrequire module sys/std/string",
        "let a = m.g(2)",
        "let b = m.k(2)",
        "let l = string.len(ref \"hello\")",
    ];
    for input in inputs {
        let outcome = enter(&mut session, input);
        assert!(matches!(outcome, Outcome::Unit(_)) && !outcome.reset_the_session(), "{input}: {outcome:?}");
    }
    assert_eq!(jit_stats(&mut session).compiled_count, 4, "f, g, k and string.len are compiled");

    session.engine().edit_module("local", "test", "m", &module(5));
    assert_eq!(value_of(&mut session, "a"), "11");
    for input in ["let a2 = m.g(3)", "let b2 = m.k(3)", "let l2 = string.len(ref \"hi\")"] {
        let outcome = enter(&mut session, input);
        assert!(matches!(outcome, Outcome::Unit(_)) && !outcome.reset_the_session(), "{input}: {outcome:?}");
    }
    assert_eq!(value_of(&mut session, "a2"), "16");
    assert_eq!(value_of(&mut session, "b2"), "10");
    assert_eq!(value_of(&mut session, "l2"), "2");
    assert_eq!(jit_stats(&mut session).compiled_count, 6, "f and g are compiled again, and only they");
}
