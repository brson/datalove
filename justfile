default:
    just --list

# Leak checking, which the runtime leaves off unless asked.
#
# Set on every recipe that runs tests, and on those three CI runs in particular.
# A shipped binary defaults to off because tracking every live allocation so that
# shutdown can list what leaked costs 17% of an allocation-heavy program; the
# suite has no such cost and a hundred-odd fixtures exist to be checked by it.
#
# Children inherit it, so this one variable also reaches the executables the AOT
# backends build and the `datalove` binary the cli tests spawn.
LEAK_CHECK := "panic"

# Run the tests, check benches compile since they are not tested, and check
# the runtime interface and the integer modules are what `gen-rti` and
# `gen-std-int` would write.
#
# The check is clippy's, for the one lint that has to hold: no hash container
# but `LookupMap` and `LookupSet`; see clippy.toml.
test:
    uv run --no-project scripts/gen-rti.py --check
    uv run --no-project scripts/gen-std-int.py --check
    cargo clippy --all --all-targets -- -A clippy::all -D clippy::disallowed_types -D clippy::disallowed_methods
    DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test --all --lib --bins --tests --examples

# Smoke test the sys riders built and loaded rather than linked in.
#
# A sys rider is compiled into the binary, so the interpreter takes its
# addresses directly: no cargo, no component, no dlopen. That is worth having
# and it means the path every other rider takes goes untested for exactly the
# riders this suite leans on hardest. The binary's script tests are enough to
# see that the riders build and load: they run through the driver the switch
# reaches, and `04_u32_bits` calls a native.
test-sys-riders:
    DATALOVE_BUILD_SYS_RIDERS=1 DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test -p datalove-cli --test script_tests

# Run tests with 64-bit collection indexes.
test-64:
    DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test --all --lib --bins --tests --examples --features index-64

# The slow configuration: the property tests and exhaustive cases, the wasm
# build and the wasm smoke test, the sys riders built from source, generated
# programs, generated script sessions, and generated literals.
test-slow:
    DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test -p datalove-rt --features slow_tests
    DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test -p datalove-rt-tests --features slow_tests
    just check-wasm
    just test-wasm
    just test-sys-riders
    just test-worldgen-engines
    just test-generative-reactive
    just test-literal-equiv

# The suites that generate what they test from seeds take them alike: COUNT
# seeds from SEED, which may be `random` to draw the first from the OS. Each
# prints the seeds it ran as the variables that give them, so that a run can be
# repeated, and a test run alone defaults to a fixed range, so that a failure
# is a change and not a draw. `test-generative-random` runs them all from
# drawn seeds.

# Generated programs on every engine, each held to the IR walker, as the
# engine fixtures are. `just test` runs 40 seeds from 0; this runs 1000 from
# far past them, about two minutes in a debug build. A failing world is
# shrunk and written out; see the test's docs.
test-worldgen-engines SEED='1000000' COUNT='1000':
    WORLDGEN_ENGINES_SEED={{SEED}} WORLDGEN_ENGINES_COUNT={{COUNT}} DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test -p datalove-tests --test worldgen_engine_tests

# What of the language generated programs cover, printed. Over seeds other
# than the test's default only a kind written down as never generated that
# turns up fails.
test-worldgen-coverage SEED='1000000' COUNT='1000':
    WORLDGEN_COVERAGE_SEED={{SEED}} WORLDGEN_COVERAGE_COUNT={{COUNT}} cargo test -p datalove-worldgen --test coverage_tests -- --nocapture --test-threads 1

# Generated script sessions, changed at random a step at a time, each step held
# to a fresh run of the session's code. `just test` runs a few seeds from the
# test's default; this runs 1000 from far past it, so as not to repeat them,
# about 10 minutes in a debug build on four CPUs. A failing seed is shrunk and written out;
# see the test's docs.
test-generative-reactive SEED='1000000' COUNT='1000':
    GENERATIVE_REACTIVE_SEED={{SEED}} GENERATIVE_REACTIVE_COUNT={{COUNT}} DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test -p datalove-tests --test generative_reactive_tests

# Generated datalit expressions, inferred, valued, checked, placed and broken,
# put to datalit and to datafun, which must agree. `just test` runs 500 seeds
# from 0; this runs 100000 from far past them, about two and a half minutes in
# a debug build on four CPUs. A difference is shrunk and written out; see the
# test's docs.
test-literal-equiv SEED='1000000' COUNT='100000':
    LITERAL_EQUIV_SEED={{SEED}} LITERAL_EQUIV_COUNT={{COUNT}} cargo test -p datalove-datafun --test literal_equiv_tests

# Generated functions that move, clone, lend and change heap values across
# nested branches, loops and ways out, through the binary, which must never
# panic and must run what it accepts without a leak. `just test` runs 2000
# seeds from 0; this runs 100000 from 1000000.
test-ownership-fuzz SEED='1000000' COUNT='100000':
    OWNERSHIP_FUZZ_SEED={{SEED}} OWNERSHIP_FUZZ_COUNT={{COUNT}} DATALOVE_LEAK_CHECK=panic cargo test -p datalove-cli --test ownership_fuzz_tests -- --nocapture

# Every generative suite from seeds drawn from the OS, COUNT of each.
test-generative-random COUNT='100':
    just test-literal-equiv random {{COUNT}}
    just test-worldgen-coverage random {{COUNT}}
    just test-worldgen-engines random {{COUNT}}
    just test-generative-reactive random {{COUNT}}
    just test-ownership-fuzz random {{COUNT}}

# Build the Lean model of the type system in formal/, which checks its
# proofs, and the oracle the Rust is tested against. Any warning fails it, a
# `sorry` among them, as does a declaration resting on an axiom beyond Lean's
# three (formal/AxiomCheck.lean). Needs Lean through elan; see botdocs/formal.md.
formal-build:
    cd formal && lake build --wfail

# The type relations, datalit's literal typing and datafun's statements held
# to the Lean model's oracle, over COUNT seeds from SEED for each. Not in `just test`, which has no
# Lean, but in CI's formal job; the laws the model proves are in `law_tests`,
# without it.
test-formal SEED='0' COUNT='1000':
    just formal-build
    cargo build -p datalove-cli
    FORMAL_ORACLE_TEST=1 FORMAL_ORACLE_SEED={{SEED}} FORMAL_ORACLE_COUNT={{COUNT}} FORMAL_LIT_SEED={{SEED}} FORMAL_LIT_COUNT={{COUNT}} FORMAL_FUN_SEED={{SEED}} FORMAL_FUN_COUNT={{COUNT}} cargo test -p datalove-formal-tests --test oracle_tests --test lit_tests --test fun_tests

# Break each reach rule in turn, by the faults in scripts/reach-faults.toml,
# and print what the tests catch of it as the planted-fault table's rows; see
# script-reactivity-architecture.md. IDS picks faults, all by default. Takes
# a few minutes a fault.
measure-faults START='0' COUNT='200' *IDS='':
    uv run scripts/faults.py measure --start {{START}} --count {{COUNT}} {{IDS}}

# Say which reach faults no longer match the code they break.
faults-check:
    uv run scripts/faults.py check

# The programs outside the test suite, in release: the benchvs benches built
# and AOT-compiled, and the store demo's report checked against its Python
# twin on a small dataset. Needs uv and a C compiler.
test-demos:
    cd benchvs && just build
    cd demos/store && just gen 2000 && just check

# The slow configuration and the demos, which CI runs as one job.
test-extras: test-slow test-demos

# Everything CI runs, which it does one configuration per runner.
test-ci: test test-64 test-cut test-extras test-formal

# Run tests with sequential compilation, which is not part of CI.
#
# A parallel compile is the sequential one with each step's per-module queries
# computed ahead of it, so `test` runs every line this does; this is for when
# that needs checking rather than trusting. The engine suites run the
# reference and the bytecode only, with const inlining and specialization each
# turned off, which lower differently.
test-sequential:
    DATALOVE_PARALLEL=0 DATALOVE_TEST_ENGINES=bytecode,noconst,nospec DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test --all --lib --bins --tests --examples

# Run tests with every datalit collection literal parsed in chunks, after every
# element, which a parallel compile parses ahead of time as it would; see
# `bct::chunk`. A collection in chunks parses to what it parses to whole, so
# nothing a test checks may change. The engine suites run as for
# `test-sequential`, since chunks stop at the parse.
test-cut:
    DATALOVE_CUT_COLLECTIONS=1 DATALOVE_TEST_ENGINES=bytecode,noconst,nospec DATALOVE_LEAK_CHECK={{LEAK_CHECK}} cargo test --all --lib --bins --tests --examples

# Time all tests, showing only tests that take over 1 second.
test-time:
    env RUST_TEST_TIME_UNIT=1000,10000 \
        RUST_TEST_TIME_INTEGRATION=1000,10000 \
        RUST_TEST_TIME_DOCTEST=1000,10000 \
        cargo +nightly test --all -- -Zunstable-options --report-time 2>&1 | rg '\s+<\d+\.\d+s>'

# Time all tests, showing all tests with slow tests highlighted (>1s warn, >10s critical).
test-time-all:
    env RUST_TEST_TIME_UNIT=1000,10000 \
        RUST_TEST_TIME_INTEGRATION=1000,10000 \
        RUST_TEST_TIME_DOCTEST=1000,10000 \
        cargo +nightly test --all -- -Zunstable-options --report-time

# Run all benchmarks.
bench:
    cargo bench -p datalove-bench

# Run benchmarks matching filter.
bench-filter FILTER:
    cargo bench -p datalove-bench -- {{FILTER}}

test-sanitizers-all:
    just test-san-address
    just test-san-leak
    just test-san-memory

test-san-address *ARGS='':
    env ASAN_SYMBOLIZER_PATH="$(which llvm-symbolizer-18)" ASAN_OPTIONS="symbolize=1" RUSTFLAGS="-Z sanitizer=address" cargo +nightly test --target x86_64-unknown-linux-gnu -j1 {{ARGS}}

test-san-leak *ARGS='':
    env RUSTFLAGS="-Z sanitizer=leak" \
        RUSTDOCFLAGS="-Z sanitizer=leak" \
        cargo +nightly test --all --target x86_64-unknown-linux-gnu {{ARGS}}

test-san-memory *ARGS='':
    env RUSTFLAGS="-Z sanitizer=memory" \
        RUSTDOCFLAGS="-Z sanitizer=memory" \
        cargo +nightly test --all -Zbuild-std --target x86_64-unknown-linux-gnu {{ARGS}}

# Proptests run under Miri with few cases; at the default 256 a run takes hours.
#
# Every Miri recipe checks strict provenance -- a pointer made from an integer
# is an error, not a guess at which allocation it meant -- but the two that
# reach crossbeam-epoch, `roundtrip_tests` and `test-miri-interp`: it makes
# pointers from integers itself. See botdocs/miri.md.
test-miri-rt *ARGS='':
    env PROPTEST_CASES=8 MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-strict-provenance" \
        cargo +nightly miri test -p datalove-rt --lib {{ARGS}}

test-miri-rt-one TEST:
    env PROPTEST_CASES=8 MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-strict-provenance" \
        cargo +nightly miri test -p datalove-rt --lib {{TEST}}

# Every rt-tests binary but the slow-tests proptests. `roundtrip_tests` goes
# through salsa, whose crossbeam-epoch stacked borrows rejects, so it runs
# under tree borrows; the rest under stacked borrows, which is stricter.
# The largest collection sizes are dropped under Miri; see
# `datalove_rt_tests::sizes`.
test-miri-rt-tests *ARGS='':
    env PROPTEST_CASES=8 MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-strict-provenance" \
        cargo +nightly miri test -p datalove-rt-tests --no-fail-fast \
        --test anypack_tests --test boxing_tests --test btreemap_tests --test btreeset_tests --test clone_tests --test cmp_tests --test cmp_total_tests --test cursor_tests --test destroy_tests --test eq_tests --test eq_unique_tests --test instantiate_tests --test int_math_tests --test list_generic_tests --test list_tests --test pretty_tests --test rust_api_tests --test string_tests --test table_tests --test tensor_tests \
        {{ARGS}}
    env MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-tree-borrows" \
        cargo +nightly miri test -p datalove-rt-tests --test roundtrip_tests {{ARGS}}

test-miri-rt-tests-one TEST_FILE *ARGS='':
    env PROPTEST_CASES=8 MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-strict-provenance" \
        cargo +nightly miri test -p datalove-rt-tests --test {{TEST_FILE}} {{ARGS}}

# The unit tests of the other crates with unsafe code: the descriptor types,
# datalit's instantiation, and the interpreter's own.
test-miri-libs *ARGS='':
    env PROPTEST_CASES=8 MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-strict-provenance" \
        cargo +nightly miri test --no-fail-fast \
        -p datalove-rtdt -p datalove-datalit -p datalove-datafun-interp --lib {{ARGS}}

# The engine fixtures under Miri, on the IR walker and the bytecode: the
# bytecode's frame access is raw pointer arithmetic, which this checks as it
# runs. The runner leaves out the engines that generate code.
#
# Tree borrows, because the test harness's rayon pulls in crossbeam-epoch,
# which stacked borrows rejects and tree borrows accepts; under stacked
# borrows the run stops in crossbeam before reaching the interpreter.
test-miri-interp *ARGS='':
    env MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-tree-borrows" \
        cargo +nightly miri test -p datalove-tests --test engine_tests {{ARGS}}

# The standard library fixtures under Miri, with the compiling done natively:
# the native run compiles each fixture and writes its IR to target/ir-replay,
# and the Miri run reads it back and runs it on the walker and the bytecode,
# calling the std rider's natives. Seconds a fixture, where compiling under
# Miri takes hours. Arguments filter fixtures by name. Deterministic floats,
# since Miri otherwise adds error to `exp` and the like, as platforms may.
test-miri-replay *ARGS='':
    cargo test -p datalove-datafun --test ir_replay_tests -- {{ARGS}}
    env MIRIFLAGS="-Zmiri-disable-isolation -Zmiri-strict-provenance -Zmiri-deterministic-floats" \
        cargo +nightly miri test -p datalove-datafun --test ir_replay_tests -- {{ARGS}}

# The bounded proofs of the runtime's arithmetic, under Kani: the layouts,
# the byte copies, the allocator's size classes, the big integer's limbs,
# the tensor views, the temporal values and the binary format's ordered
# encodings, for every input up to each harness's bound; see botdocs/kani.md.
# Not in `just test`, which has no Kani, but in CI's kani job. About forty
# minutes, most of it timestamps read as datetimes, the division at four-bit
# limbs, the byte copies and the escaped strings. The
# index-64 run is the one harness that takes an
# `IndexRepr`.
verify-kani:
    cargo kani -p datalove-rtdt
    cargo kani -p datalove-rt
    cargo kani -p datalove-datalit-bin
    cargo kani -p datalove-rtdt --features index-64 --harness table_columns_follow_one_another

# Fuzz one target of crates/datalove-fuzz -- parse, compile, worldgen,
# engines or reactive -- with libFuzzer through cargo fuzz, for SECS seconds; see
# botdocs/fuzzing.md. The corpus grows in crates/datalove-fuzz/corpus/TARGET
# from one run to the next. parse and compile start from every .dfs in the
# repository, and engines from worldgen's corpus, whose inputs are the same
# kind and much cheaper to find. A failing input is written to
# crates/datalove-fuzz/artifacts/TARGET. Needs `cargo install cargo-fuzz`;
# the first build takes several minutes. ARGS go to libFuzzer, such as
# `-jobs=4` for four processes.
fuzz TARGET SECS="600" *ARGS:
    #!/usr/bin/env bash
    set -euo pipefail
    dir=crates/datalove-fuzz
    mkdir -p "$dir/corpus/{{TARGET}}"
    seeds=()
    case "{{TARGET}}" in
    worldgen|reactive) ;;
    engines)
        mkdir -p "$dir/corpus/worldgen"
        seeds=("$dir/corpus/worldgen") ;;
    *)
        seeds=("$dir/target/seeds")
        mkdir -p "$dir/target/seeds"
        git ls-files -z '*.dfs' | xargs -0 -I{} sh -c 'cp "{}" "'"$dir"'/target/seeds/$(echo "{}" | tr / _)"' ;;
    esac
    # Without ASan, which the compiler's safe Rust gains little from and
    # pays for in speed; with debug assertions, which are most of the
    # compiler's oracles. Worldgen's inputs are its choices, and a short
    # input leaves most of them to a generator the fuzzer cannot steer, so
    # it starts at full length.
    # Nor do they gain from tracing comparisons, which is for matching the
    # constants a parser looks for and halves their speed; built without
    # it, they have a target directory of their own, so that switching
    # targets does not rebuild everything.
    len=()
    build=()
    case "{{TARGET}}" in worldgen|engines|reactive)
        len=(-max_len=2048 -len_control=0)
        build=(--no-trace-compares --target-dir target/fuzz-nocmp) ;;
    esac
    cargo +nightly fuzz run --fuzz-dir "$dir" --features libfuzzer -s none -a "${build[@]}" {{TARGET}} \
        "$dir/corpus/{{TARGET}}" "${seeds[@]}" -- \
        -max_total_time={{SECS}} -timeout=20 -rss_limit_mb=4096 "${len[@]}" {{ARGS}}

# Shrink the world a failing worldgen or engines input makes, as
# worldgen_engine_tests shrinks a failing seed's: sections, then blocks,
# then lines dropped while it fails the same way. Writes the world and the
# shrunk world under the target directory and prints where; the shrunk one
# is for making an engine_tests fixture of. Fails while the world does.
fuzz-shrink INPUT:
    #!/usr/bin/env bash
    set -euo pipefail
    world="$(mktemp -d)/$(basename "{{INPUT}}").world"
    cargo run -q -p datalove-fuzz --bin world -- "{{INPUT}}" > "$world"
    echo "the input's world: $world"
    WORLDGEN_ENGINES_SHRINK="$world" DATALOVE_LEAK_CHECK={{LEAK_CHECK}} \
        cargo test -q -p datalove-tests --test worldgen_engine_tests

# Shrink the session a failing reactive input makes, as
# generative_reactive_tests shrinks a failing seed's: changes, then units,
# then lines dropped while it fails the same way. Writes it out as a
# reactive session and prints how to run it. Fails while the session does.
fuzz-shrink-reactive INPUT:
    GENERATIVE_REACTIVE_INPUT="$(realpath "{{INPUT}}")" DATALOVE_LEAK_CHECK={{LEAK_CHECK}} \
        cargo test -q -p datalove-tests --test generative_reactive_tests

# Install the `datalove` binary from this working copy.
install:
    cargo install --path crates/datalove-cli --locked

check:
    cargo check --all

check-wasm:
    cargo check -p datalove --target wasm32-unknown-unknown

# Compile the system library and run a script on the bytecode in wasm, under
# wasmi, where there are no threads: sequentially and with the parallel paths,
# which rayon runs on the calling thread there.
test-wasm:
    cargo test --release -p datalove-wasm-smoke --test wasm_smoke -- --ignored

# Lines of code: everything tokei knows, then datalove sources, which it does
# not, counted by `datalove loc`.
loc:
    tokei
    echo
    cargo run -q -p datalove-cli -- loc

# The docs, with a stub page in place of the API docs and source browser
# under docs/code/, which `doc-full` builds.
doc:
    mkdir -p target/site-code-stub/code
    printf '%s\n' {{CODE_STUB}} > target/site-code-stub/code/index.html
    cargo run -p datalove-cli -- docs --deployed-with target/site-code-stub
    cp -r target/site-code-stub/code docs/code

# The docs, and the API docs and source browser under docs/code/.
doc-full: doc-code
    cargo run -p datalove-cli -- docs --deployed-with target/site-code
    cp -r target/site-code/code docs/code

# Build the full docs into docs/ for deployment, with analytics.
#
# The site's own pages get the tracker from their templates; the pages
# rustmax writes get it after, inserted before the first `</head>`.
doc-production: doc-code
    cargo run -p datalove-cli -- docs --production --deployed-with target/site-code
    cp -r target/site-code/code docs/code
    find docs/code -name '*.html' -exec sed -i '0,/<\/head>/s||{{GOATCOUNTER}}</head>|' {} +

# The API docs and source browser, from `rustmax rmxdoc-browse`, in
# target/site-code/code/, outside docs/ since building the docs clears it.
# Slow: it indexes the workspace with rust-analyzer. Needs rustmax-cli,
# rust-analyzer, and the nightly rustmax names for rustdoc JSON.
doc-code:
    rm -rf target/site-code
    rustmax rmxdoc-browse -o target/site-code/code --no-deps --exclude '*.expected'

CODE_STUB := "'<!DOCTYPE html><html><head><title>Not built</title></head><body><p>The API docs and source browser are built by <code>just doc-full</code>.</p></body></html>'"

GOATCOUNTER := '<script data-goatcounter="https://datalove.goatcounter.com/count" async src="//gc.zgo.at/count.js"></script>'

# Show module memoization test results table.
memo-table:
    python3 scripts/memo-table.py

# Regenerate the runtime interface declarations from the runtime's definitions.
#
# Run after adding, removing or changing a `dtlv_rti_*` function in
# `datalove-rt`'s `c/mod.rs`. Leaving it unrun is a compile error rather than a
# quiet mismatch, since the runtime fills the table it generates; `just test`
# runs it with `--check`, which also holds each export to the rules it checks.
gen-rti:
    uv run --no-project scripts/gen-rti.py

# Regenerate the functions every fixed-width integer module in sys/std shares.
gen-std-int:
    uv run --no-project scripts/gen-std-int.py

# Check that every crate would publish, without publishing any.
#
# Manifests only. `--no-verify` skips building each packaged crate, which is
# the slow half and says nothing a normal build does not.
publish-check:
    cargo publish --dry-run --workspace --no-verify

# Build a local registry holding this workspace, for trying the release path.
#
# Vendors the third-party crates, packages ours, and puts both in one
# directory a cargo config can stand in for crates.io with. See
# `scripts/local-registry.py` for what to do with it.
#
# This is the answer to the release path being untestable until a release:
# it is testable, against crates nobody published.
local-registry DIR="target/local-registry":
    cargo vendor --versioned-dirs {{DIR}}
    uv run --no-project scripts/local-registry.py {{DIR}}

# Publish the workspace in one shot.
#
# Right for a release of crates that are all already up, which rate limits
# barely touch: a new version of an existing name gets a burst of thirty and a
# refill a minute. Wrong for a first publish and wrong for resuming a run that
# stopped part way, because cargo checks the whole set against the index
# before it uploads anything and fails on the first crate already published.
# Use `publish-drip` for those.
publish:
    cargo publish --workspace

# Publish the workspace a crate at a time, waiting out the rate limit.
#
# A new crate name is limited to one per ten minutes after a burst of five, so
# a first publish of this workspace stops after five and 429s, and cargo has
# no way to pace itself. This reads the index to see what is already up,
# excludes it, publishes what is left, and sleeps when the registry says to.
# It verifies the whole workspace once at the start and publishes
# `--no-verify` thereafter, so the waiting is not spent rebuilding. Hours,
# then: interruptible and re-runnable. See `botdocs/release.md`.
publish-drip:
    uv run --no-project scripts/publish-drip.py

benchvs:
    cd benchvs && just run

