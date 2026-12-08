//! `oxeon test`: runs a program's `#[test]` functions, each in its own
//! instance of the module, in the sandbox, and reports them as `cargo test`
//! does. What a test prints is kept, and shown if it fails.

use oxeon_compiler::Compiled;
use oxeon_runtime::{OsGrants, Runtime, RuntimeConfig};
use oxeon_standalone::harness::{self, Test, TestOptions};

/// Which tests run, and how.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct TestArgs {
    /// Run only the ignored tests (`#[ignore]`).
    #[arg(long, conflicts_with = "include_ignored")]
    pub ignored: bool,
    /// Run the ignored tests too.
    #[arg(long)]
    pub include_ignored: bool,
    /// Run only the test whose name is FILTER exactly.
    #[arg(long)]
    pub exact: bool,
    /// Show what tests print as they print it, instead of only for those
    /// that fail.
    #[arg(long)]
    pub nocapture: bool,
}

/// Splits `oxeon test`'s arguments into the file and filter, and the test
/// options among them (given after `--`, as `cargo test -- --ignored`
/// passes them to the test harness), added to `tests`.
pub fn harness_args(args: &[String], tests: &TestArgs) -> Result<(Vec<String>, TestArgs), String> {
    let mut options = tests.options();
    let rest = harness::take_options(args, &mut options)?;
    if rest.len() > 2 || (rest.len() == 2 && !rest[0].ends_with(".ox")) {
        return Err(format!(
            "expected a file and a filter at most, found {}",
            rest.iter()
                .map(|a| format!("`{a}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let tests = TestArgs {
        ignored: options.ignored,
        include_ignored: options.include_ignored,
        exact: options.exact,
        nocapture: options.nocapture,
    };
    Ok((rest, tests))
}

pub use oxeon_standalone::harness::Counts;

impl TestArgs {
    /// As the harness takes them.
    pub fn options(&self) -> TestOptions {
        TestOptions {
            ignored: self.ignored,
            include_ignored: self.include_ignored,
            exact: self.exact,
            nocapture: self.nocapture,
        }
    }
}

/// `compiled`'s tests, as the harness and a test executable have them.
pub fn tests_of(compiled: &Compiled) -> Vec<Test> {
    compiled
        .tests
        .iter()
        .map(|t| Test {
            name: t.name.clone(),
            ignore: t.ignore.clone(),
            should_panic: t.should_panic.clone(),
        })
        .collect()
}

/// Runs `compiled`'s tests whose names contain `filter`, in the sandbox
/// `config` and `os` describe, printing each and a summary. `label` says
/// what they're from (`src/main.ox`).
pub fn run(
    label: &str,
    compiled: &Compiled,
    config: RuntimeConfig,
    os: &OsGrants,
    filter: Option<&str>,
    args: &TestArgs,
) -> Result<Counts, String> {
    let load = || {
        let runtime = Runtime::new(config.clone()).map_err(|e| e.to_string())?;
        let module = runtime
            .load_program(&compiled.wasm, os)
            .map_err(|e| e.to_string())?;
        Ok((runtime, module))
    };
    harness::run(
        label,
        &tests_of(compiled),
        &compiled.log_sites,
        &load,
        os,
        filter,
        &args.options(),
    )
}
