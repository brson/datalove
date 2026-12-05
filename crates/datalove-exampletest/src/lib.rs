//! Example-based test harness for datalove.
//!
//! This crate provides infrastructure for running example-based tests that compare
//! actual output against expected output, with support for the "blessed" pattern
//! (updating expected output via BLESS=1 environment variable).
//!
//! ## Test Filtering
//!
//! Tests can be filtered by passing arguments after `--` to cargo test:
//!
//! ```bash
//! cargo test -p datalove-datafun --test parser_tests -- foo
//! ```
//!
//! This runs only tests whose names contain "foo". Multiple filters can be
//! provided and a test runs if it matches any filter.

use rmx::rayon::prelude::*;
use rmx::prelude::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use rmx::termcolor::{Color, ColorChoice, ColorSpec, StandardStream, WriteColor};

/// Parse command-line arguments for test filtering.
///
/// Returns a list of filter patterns. A test matches if its name contains
/// any of the patterns (case-sensitive substring match).
pub fn parse_test_filters() -> Vec<String> {
    std::env::args().skip(1).collect()
}

/// Check if a test name matches the given filters.
///
/// Returns true if filters is empty (run all tests) or if the test name
/// contains any of the filter strings as a substring.
pub fn matches_filters(test_name: &str, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    filters.iter().any(|filter| test_name.contains(filter.as_str()))
}

/// Whether this is the build with 64-bit collection indexes, `index-64`.
///
/// For a test in a crate without the feature, which this one has, and which
/// `cargo test --all --features index-64` turns on.
pub fn index_is_64() -> bool {
    cfg!(feature = "index-64")
}

/// The engines [`engine_enabled`] knows, as `engine_tests` names them.
pub const ENGINES: &[&str] = &["bytecode", "plain", "jit", "chaos", "osr", "aot", "c", "noconst", "nospec", "spec", "specjit", "specchaos", "specaot", "specosr", "jitspec", "jitspecosr"];

/// Whether a test should run `engine`, according to `DATALOVE_TEST_ENGINES`.
///
/// The variable is a comma-separated list of [`ENGINES`], and unset it allows
/// every one. The IR walker is not among them: it is the reference the others
/// are held to, and runs whatever this says. A name not in the list panics,
/// so that a misspelling fails rather than quietly running nothing.
///
/// For a configuration that only changes what happens before code reaches an
/// engine -- parallel compilation stops at lowering -- running every backend
/// again tests what the default configuration already has.
pub fn engine_enabled(engine: &str) -> bool {
    assert!(ENGINES.contains(&engine), "unknown engine {engine:?}");
    let Some(list) = std::env::var_os("DATALOVE_TEST_ENGINES") else {
        return true;
    };
    let list = list.to_str().expect("DATALOVE_TEST_ENGINES is not UTF-8");
    let mut enabled = false;
    for name in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        assert!(ENGINES.contains(&name), "DATALOVE_TEST_ENGINES names an unknown engine {name:?}; known: {}", ENGINES.join(", "));
        enabled |= name == engine;
    }
    enabled
}

/// Result of running a single test case.
#[derive(Debug)]
pub enum TestResult {
    /// Test passed (actual matches expected).
    Passed,
    /// Test failed (actual doesn't match expected).
    Failed { expected: String, actual: String },
    /// Test was blessed (expected file was updated).
    Blessed,
    /// No expected file exists yet.
    NoExpected,
    /// An error occurred during analysis.
    Error(String),
}

/// Configuration and runner for example-based tests.
///
/// The analyzer is handed a context as well as a fixture path. `Init` builds one
/// per worker thread, which is how a suite keeps something expensive -- a
/// compiled module world, say -- without sharing it between threads. A suite that
/// wants no context uses [`new`](ExampleTestRunner::new) and never sees it.
pub struct ExampleTestRunner<Init, F> {
    manifest_dir: PathBuf,
    fixture_subdir: String,
    file_extension: String,
    output_tag: Option<String>,
    init: Init,
    analyzer: F,
    allow_errors: bool,
    skip_names: Vec<String>,
    after_all: Option<Box<dyn FnOnce() -> Result<(), String> + Send + Sync>>,
}

impl ExampleTestRunner<fn(), ()> {
    /// Create a test runner whose analyzer is given only the fixture path.
    ///
    /// The analyzer takes a path to a test fixture file and returns either the
    /// test output (Ok) or an error message (Err).
    ///
    /// **Important:** You must pass `env!("CARGO_MANIFEST_DIR")` as the first argument.
    /// This ensures the path is resolved from the test crate, not the library crate.
    ///
    /// # Example
    /// ```ignore
    /// ExampleTestRunner::new(env!("CARGO_MANIFEST_DIR"), analyze_file)
    /// ```
    #[allow(clippy::new_ret_no_self)]
    pub fn new<F>(
        manifest_dir: impl Into<PathBuf>,
        analyzer: F,
    ) -> ExampleTestRunner<
        fn(),
        impl Fn(&mut (), &Path) -> Result<String, String> + Sync + Send,
    >
    where
        F: Fn(&Path) -> Result<String, String> + Sync + Send,
    {
        fn nothing() {}
        ExampleTestRunner::with_worker_context(
            manifest_dir,
            nothing as fn(),
            move |_: &mut (), path: &Path| analyzer(path),
        )
    }
}

impl<Ctx, Init, F> ExampleTestRunner<Init, F>
where
    Ctx: Send,
    Init: Fn() -> Ctx + Sync + Send,
    F: Fn(&mut Ctx, &Path) -> Result<String, String> + Sync + Send,
{
    /// Create a test runner whose analyzer is given a context built per worker.
    ///
    /// `init` runs once on each thread that ends up analyzing a fixture, and the
    /// value it returns is handed to every fixture that thread takes. It is the
    /// place for state that is expensive to build and cannot be shared between
    /// threads -- a salsa database is both.
    pub fn with_worker_context(
        manifest_dir: impl Into<PathBuf>,
        init: Init,
        analyzer: F,
    ) -> Self {
        Self {
            manifest_dir: manifest_dir.into(),
            fixture_subdir: String::new(),
            file_extension: String::new(),
            output_tag: None,
            init,
            analyzer,
            allow_errors: false,
            skip_names: Vec::new(),
            after_all: None,
        }
    }

    /// Run a check once every fixture has, failing the suite if it fails.
    ///
    /// For what no one fixture can show, like that some machinery was
    /// exercised somewhere in the corpus.
    pub fn after_all(mut self, check: impl FnOnce() -> Result<(), String> + Send + Sync + 'static) -> Self {
        self.after_all = Some(Box::new(check));
        self
    }

    /// Set the subdirectory within tests/fixtures/ where test files are located.
    pub fn fixture_subdir(mut self, subdir: impl Into<String>) -> Self {
        self.fixture_subdir = subdir.into();
        self
    }

    /// Set the file extension to search for (without the dot).
    pub fn file_extension(mut self, ext: impl Into<String>) -> Self {
        self.file_extension = ext.into();
        self
    }

    /// Distinguish this suite's output files from other suites sharing the fixtures.
    ///
    /// Without a tag the output files are `<stem>.out.expected` and
    /// `<stem>.out.actual`; with tag `c` they become `<stem>.c.out.expected` and
    /// `<stem>.c.out.actual`. Two suites reading the same fixture directory must
    /// use distinct tags, otherwise they compare against - and concurrently
    /// overwrite - each other's files.
    pub fn output_tag(mut self, tag: impl Into<String>) -> Self {
        self.output_tag = Some(tag.into());
        self
    }

    /// Build an output path for a fixture, e.g. `<stem>.c.out.expected`.
    fn output_path(&self, base_path: &Path, suffix: &str) -> PathBuf {
        match &self.output_tag {
            Some(tag) => PathBuf::from(format!("{}.{}.out.{}", base_path.display(), tag, suffix)),
            None => PathBuf::from(format!("{}.out.{}", base_path.display(), suffix)),
        }
    }

    /// Allow tests that return errors (adds Error variant to results).
    pub fn allow_errors(mut self, allow: bool) -> Self {
        self.allow_errors = allow;
        self
    }

    /// Skip tests whose stem matches any of the given names.
    pub fn skip_names(mut self, names: &[&str]) -> Self {
        self.skip_names = names.iter().map(|s| s.S()).collect();
        self
    }

    /// Find test fixture files in the configured directory, with their stems.
    fn find_test_fixtures(&self) -> Vec<(String, PathBuf)> {
        let fixtures_dir = self.manifest_dir
            .join("tests")
            .join("fixtures")
            .join(&self.fixture_subdir);

        let mut fixtures = Vec::new();
        if !fixtures_dir.exists() {
            return fixtures;
        }

        // Names are matched and sorted as strings rather than parsed as paths,
        // which for thousands of files takes minutes under Miri. They are all
        // in one directory, so the order is the same.
        let suffix = format!(".{}", self.file_extension);
        for entry in std::fs::read_dir(&fixtures_dir).X() {
            let entry = entry.X();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(stem) = name.strip_suffix(&suffix) {
                fixtures.push((stem.S(), entry.path()));
            }
        }

        fixtures.sort_by(|a, b| a.0.cmp(&b.0));
        fixtures
    }

    /// Run a single test case.
    fn run_test_case(&self, ctx: &mut Ctx, input_path: &Path) -> TestResult {
        let base_path = input_path.with_extension("");
        let actual_path = self.output_path(&base_path, "actual");

        // Feature-specific expected file takes precedence over default.
        #[cfg(feature = "index-64")]
        let expected_path = {
            let feature_path = self.output_path(&base_path, "expected.64");
            if feature_path.exists() {
                feature_path
            } else {
                self.output_path(&base_path, "expected")
            }
        };
        #[cfg(not(feature = "index-64"))]
        let expected_path = self.output_path(&base_path, "expected");

        let analysis = match (self.analyzer)(ctx, input_path) {
            Ok(result) => result,
            Err(error) => {
                if self.allow_errors {
                    // Write error to actual file for debugging.
                    std::fs::write(&actual_path, &error).I();
                    return TestResult::Error(error);
                } else {
                    // Treat errors as test output.
                    error
                }
            }
        };

        std::fs::write(&actual_path, &analysis).X();

        let bless = std::env::var("BLESS").is_ok();

        if bless {
            std::fs::copy(&actual_path, &expected_path).X();
            TestResult::Blessed
        } else if expected_path.exists() {
            let expected = std::fs::read_to_string(&expected_path).X();
            if analysis != expected {
                TestResult::Failed {
                    expected,
                    actual: analysis,
                }
            } else {
                TestResult::Passed
            }
        } else {
            TestResult::NoExpected
        }
    }

    /// Run all tests and report results.
    ///
    /// This is the main entry point. It will find all test fixtures, run them,
    /// print colored output, and exit with an appropriate status code.
    ///
    /// Test filtering is supported via command-line arguments. Pass filter
    /// strings after `--` to cargo test, e.g.:
    ///
    /// ```bash
    /// cargo test -p crate --test test_name -- filter
    /// ```
    pub fn run(self) -> ! {
        let filters = parse_test_filters();
        let all_fixtures = self.find_test_fixtures();

        if all_fixtures.is_empty() {
            eprintln!(
                "No test fixtures found in tests/fixtures/{}/",
                self.fixture_subdir
            );
            std::process::exit(1);
        }

        // Filter fixtures based on command-line arguments and skip list.
        let fixtures: Vec<_> = all_fixtures
            .into_iter()
            .filter(|(name, _)| {
                if self.skip_names.iter().any(|s| s == name) {
                    return false;
                }
                matches_filters(name, &filters)
            })
            .map(|(_, path)| path)
            .collect();

        if fixtures.is_empty() {
            eprintln!(
                "No tests matched the filter(s): {:?}",
                filters
            );
            std::process::exit(0);
        }

        let mut stdout = StandardStream::stdout(ColorChoice::Auto);
        let mut stderr = StandardStream::stderr(ColorChoice::Auto);

        // Print filter info if filtering is active.
        if !filters.is_empty() {
            stdout
                .set_color(ColorSpec::new().set_fg(Some(Color::Cyan)))
                .X();
            write!(&mut stdout, "Filter: ").X();
            stdout.reset().X();
            writeln!(&mut stdout, "{:?}", filters).X();
            writeln!(&mut stdout).X();
        }

        // Run in parallel, borrowing a context from a pool rather than building
        // one per fixture.
        //
        // A pool rather than rayon's `map_init`, which calls its initializer once
        // per work split and so built eighty contexts for a hundred and forty
        // fixtures. And a pool rather than one context per chunk, which builds the
        // fewest but gives up rayon's per-fixture work stealing and lets a chunk
        // of slow fixtures straggle. Borrowing keeps both: the pool never holds
        // more contexts than there are threads running at once, and a fixture is
        // still free to go to whichever thread is idle.
        let pool: Mutex<Vec<Ctx>> = Mutex::new(Vec::new());
        let results: Vec<_> = fixtures
            .par_iter()
            .map(|fixture| {
                let mut ctx = pool
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pop()
                    .unwrap_or_else(|| (self.init)());
                let result = self.run_test_case(&mut ctx, fixture);
                pool.lock().unwrap_or_else(|e| e.into_inner()).push(ctx);
                (fixture.C(), result)
            })
            .collect();

        let mut passed = 0;
        let mut failed = 0;
        let mut blessed = 0;
        let mut no_expected = 0;
        let mut errors = 0;

        // Report results sequentially for consistent output.
        for (fixture, result) in &results {
            let test_name = fixture.file_stem().X().to_str().X();
            match result {
                TestResult::Passed => {
                    stdout
                        .set_color(ColorSpec::new().set_fg(Some(Color::Green)).set_bold(true))
                        .X();
                    write!(&mut stdout, "  PASS ").X();
                    stdout.reset().X();
                    writeln!(&mut stdout, " {}", test_name).X();
                    passed += 1;
                }
                TestResult::Failed { expected, actual } => {
                    stdout
                        .set_color(ColorSpec::new().set_fg(Some(Color::Red)).set_bold(true))
                        .X();
                    write!(&mut stdout, "  FAIL ").X();
                    stdout.reset().X();
                    writeln!(&mut stdout, " {}", test_name).X();

                    stderr
                        .set_color(ColorSpec::new().set_fg(Some(Color::Yellow)))
                        .X();
                    writeln!(&mut stderr, "\nExpected:").X();
                    stderr.reset().X();
                    writeln!(&mut stderr, "{}", expected).X();
                    stderr
                        .set_color(ColorSpec::new().set_fg(Some(Color::Yellow)))
                        .X();
                    writeln!(&mut stderr, "Actual:").X();
                    stderr.reset().X();
                    writeln!(&mut stderr, "{}", actual).X();
                    failed += 1;
                }
                TestResult::Blessed => {
                    stdout
                        .set_color(ColorSpec::new().set_fg(Some(Color::Cyan)).set_bold(true))
                        .X();
                    write!(&mut stdout, "  BLESS").X();
                    stdout.reset().X();
                    writeln!(&mut stdout, " {}", test_name).X();
                    blessed += 1;
                }
                TestResult::NoExpected => {
                    stdout
                        .set_color(ColorSpec::new().set_fg(Some(Color::Yellow)).set_bold(true))
                        .X();
                    write!(&mut stdout, "  WARN ").X();
                    stdout.reset().X();
                    writeln!(&mut stdout, " {} (no expected file)", test_name).X();
                    no_expected += 1;
                }
                TestResult::Error(error) => {
                    stdout
                        .set_color(ColorSpec::new().set_fg(Some(Color::Red)).set_bold(true))
                        .X();
                    write!(&mut stdout, "  ERROR").X();
                    stdout.reset().X();
                    writeln!(&mut stdout, " {}", test_name).X();

                    stderr
                        .set_color(ColorSpec::new().set_fg(Some(Color::Red)))
                        .X();
                    writeln!(&mut stderr, "\nError:").X();
                    stderr.reset().X();
                    writeln!(&mut stderr, "{}", error).X();
                    errors += 1;
                }
            }
        }

        if let Some(check) = self.after_all {
            if let Err(error) = check() {
                stderr.set_color(ColorSpec::new().set_fg(Some(Color::Red))).X();
                writeln!(&mut stderr, "\nError:").X();
                stderr.reset().X();
                writeln!(&mut stderr, "{}", error).X();
                errors += 1;
            }
        }

        writeln!(&mut stdout).X();
        write!(&mut stdout, "Results: ").X();

        stdout
            .set_color(ColorSpec::new().set_fg(Some(Color::Green)))
            .X();
        write!(&mut stdout, "{} passed", passed).X();
        stdout.reset().X();
        write!(&mut stdout, ", ").X();

        stdout
            .set_color(ColorSpec::new().set_fg(Some(Color::Red)))
            .X();
        write!(&mut stdout, "{} failed", failed).X();
        stdout.reset().X();
        write!(&mut stdout, ", ").X();

        if self.allow_errors {
            stdout
                .set_color(ColorSpec::new().set_fg(Some(Color::Red)))
                .X();
            write!(&mut stdout, "{} errors", errors).X();
            stdout.reset().X();
            write!(&mut stdout, ", ").X();
        }

        stdout
            .set_color(ColorSpec::new().set_fg(Some(Color::Cyan)))
            .X();
        write!(&mut stdout, "{} blessed", blessed).X();
        stdout.reset().X();
        write!(&mut stdout, ", ").X();

        stdout
            .set_color(ColorSpec::new().set_fg(Some(Color::Yellow)))
            .X();
        write!(&mut stdout, "{} no expected", no_expected).X();
        stdout.reset().X();
        writeln!(&mut stdout).X();

        if failed > 0 || errors > 0 {
            stderr
                .set_color(ColorSpec::new().set_fg(Some(Color::Yellow)))
                .X();
            writeln!(&mut stderr, "\nRun with BLESS=1 to update expected output.").X();
            stderr.reset().X();
            std::process::exit(1);
        }

        if no_expected > 0 {
            stderr
                .set_color(ColorSpec::new().set_fg(Some(Color::Yellow)))
                .X();
            writeln!(&mut stderr, "\nRun with BLESS=1 to create expected files.").X();
            stderr.reset().X();
            std::process::exit(1);
        }

        std::process::exit(0);
    }
}
