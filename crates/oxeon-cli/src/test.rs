//! `oxeon test`: runs a program's `#[test]` functions, each in its own
//! instance of the module, in the sandbox, and reports them as `cargo test`
//! does. What a test prints is kept, and shown if it fails.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use oxeon_compiler::Compiled;
use oxeon_compiler::testing::Test;
use oxeon_runtime::{HostCall, OsGrants, Runtime, RuntimeConfig, RuntimeError};
use oxeon_standalone::{Stop, outcome};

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
    let mut tests = tests.clone();
    let mut rest = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ignored" => tests.ignored = true,
            "--include-ignored" => tests.include_ignored = true,
            "--exact" => tests.exact = true,
            "--nocapture" => tests.nocapture = true,
            // Tests run one at a time: nothing to set.
            "--test-threads" => {
                args.next();
            }
            a if a.starts_with("--test-threads=") => {}
            a if a.starts_with('-') && a.len() > 1 => {
                return Err(format!(
                    "unknown test option `{a}` (`oxeon help test` lists them)"
                ));
            }
            _ => rest.push(arg.clone()),
        }
    }
    if tests.ignored && tests.include_ignored {
        return Err("`--ignored` and `--include-ignored` can't both be given".to_owned());
    }
    if rest.len() > 2 || (rest.len() == 2 && !rest[0].ends_with(".ox")) {
        return Err(format!(
            "expected a file and a filter at most, found {}",
            rest.iter()
                .map(|a| format!("`{a}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok((rest, tests))
}

/// How many tests did what.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub filtered: usize,
}

/// How one test ended.
enum Verdict {
    Ok,
    Ignored(Option<String>),
    /// It failed: why, after what it printed.
    Failed(String),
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
    eprintln!("{:>12} {label}", "Running");
    let started = Instant::now();
    let mut counts = Counts::default();
    let mut tests: Vec<&Test> = compiled.tests.iter().collect();
    tests.sort_by(|a, b| a.name.cmp(&b.name));
    let tests: Vec<&Test> = tests
        .into_iter()
        .filter(|t| {
            let named = match filter {
                Some(f) if args.exact => t.name == f,
                Some(f) => t.name.contains(f),
                None => true,
            };
            let wanted = !args.ignored || t.ignore.is_some();
            if !(named && wanted) {
                counts.filtered += 1;
            }
            named && wanted
        })
        .collect();
    println!();
    println!(
        "running {} test{}",
        tests.len(),
        if tests.len() == 1 { "" } else { "s" }
    );
    let runtime = Runtime::new(config).map_err(|e| e.to_string())?;
    // Compiled once; each test gets an instance of its own.
    let module = if tests.is_empty() {
        None
    } else {
        Some(
            runtime
                .load_program(&compiled.wasm, os)
                .map_err(|e| e.to_string())?,
        )
    };
    let sites = Arc::new(compiled.log_sites.clone());
    let mut failures: Vec<(&str, String)> = Vec::new();
    for test in tests {
        let run_it = test.ignore.is_none() || args.ignored || args.include_ignored;
        let verdict = match (&module, run_it) {
            (_, false) => Verdict::Ignored(test.ignore.clone().flatten()),
            (Some(module), true) => one(&runtime, module, os, test, &sites, args.nocapture),
            (None, true) => unreachable!("loaded when there are tests"),
        };
        // A test that runs and should panic says so, as libtest has it.
        let shown = if test.should_panic.is_some() {
            format!("{} - should panic", test.name)
        } else {
            test.name.clone()
        };
        match verdict {
            Verdict::Ok => {
                println!("test {shown} ... ok");
                counts.passed += 1;
            }
            Verdict::Ignored(reason) => {
                match reason {
                    Some(reason) => println!("test {} ... ignored, {reason}", test.name),
                    None => println!("test {} ... ignored", test.name),
                }
                counts.ignored += 1;
            }
            Verdict::Failed(output) => {
                println!("test {shown} ... FAILED");
                counts.failed += 1;
                failures.push((&test.name, output));
            }
        }
    }
    if !failures.is_empty() {
        println!();
        println!("failures:");
        for (name, output) in &failures {
            println!();
            println!("---- {name} stdout ----");
            print!("{output}");
        }
        println!();
        println!("failures:");
        for (name, _) in &failures {
            println!("    {name}");
        }
    }
    println!();
    println!(
        "test result: {}. {} passed; {} failed; {} ignored; 0 measured; {} filtered out; finished in {:.2}s",
        if counts.failed == 0 { "ok" } else { "FAILED" },
        counts.passed,
        counts.failed,
        counts.ignored,
        counts.filtered,
        started.elapsed().as_secs_f64()
    );
    println!();
    Ok(counts)
}

/// Runs one test in an instance of its own.
fn one(
    runtime: &Runtime,
    module: &oxeon_runtime::LoadedModule,
    os: &OsGrants,
    test: &Test,
    sites: &Arc<Vec<oxeon_compiler::format::Site>>,
    nocapture: bool,
) -> Verdict {
    let mut instance = match runtime.instantiate_program(module, os) {
        Ok(i) => i,
        Err(e) => return Verdict::Failed(format!("{e}\n")),
    };
    // What it prints: shown as it's printed, or kept for a failure.
    let captured = Arc::new(Mutex::new(String::new()));
    let (keep, printing) = (captured.clone(), sites.clone());
    instance.set_log_sink(Some(Box::new(move |site, args| {
        let Some(site) = printing.get(site as usize) else {
            return;
        };
        if nocapture {
            oxeon_standalone::print_log(site, args);
            return;
        }
        use oxeon_compiler::format::{Level, render};
        let text = render(&site.pieces, args);
        let mut out = keep.lock().unwrap_or_else(|e| e.into_inner());
        match site.level {
            Level::Print | Level::EPrint => out.push_str(&text),
            level => {
                out.push_str(&format!("{}: {text}\n", level.name()));
            }
        }
    })));
    let result = instance.call(&test.name, &[]);
    if let Err(RuntimeError::MissingExport(_)) = result {
        return Verdict::Failed(format!(
            "`{}` isn't compiled to WebAssembly yet (the notes above say why)\n",
            test.name
        ));
    }
    let calls = instance.take_host_calls();
    let panicked = HostCall::panic_in(&calls).is_some();
    let mut output = std::mem::take(&mut *captured.lock().unwrap_or_else(|e| e.into_inner()));
    match (outcome(result, &calls, sites), &test.should_panic) {
        (Ok(_), None) => Verdict::Ok,
        (Ok(_), Some(_)) => {
            output.push_str("note: test did not panic as expected\n");
            Verdict::Failed(output)
        }
        (
            Err(Stop::Failed(message) | Stop::Panicked(message) | Stop::Hooked(message)),
            Some(expected),
        ) if panicked => match expected {
            Some(expected) if !payload(&message).contains(expected.as_str()) => {
                output.push_str(&format!(
                    "{message}\nnote: panic did not contain expected string\n      panic message: {:?}\n expected substring: {expected:?}\n",
                    payload(&message)
                ));
                Verdict::Failed(output)
            }
            _ => Verdict::Ok,
        },
        (Err(Stop::Failed(message) | Stop::Panicked(message) | Stop::Hooked(message)), _) => {
            output.push_str(&message);
            output.push('\n');
            Verdict::Failed(output)
        }
        (Err(Stop::Error(message)), _) => {
            output.push_str(&format!("Error: {message}\n"));
            Verdict::Failed(output)
        }
        (Err(Stop::Exit(code)), _) => {
            output.push_str(&format!("the test called `std::process::exit({code})`\n"));
            Verdict::Failed(output)
        }
        (Err(Stop::Aborted), _) => {
            output.push_str("the test called `std::process::abort()`\n");
            Verdict::Failed(output)
        }
    }
}

/// A panic's message without where it was: `panicked at src/main.ox:3:5:
/// boom` gives `boom`, as `#[should_panic(expected = ..)]` sees it.
fn payload(message: &str) -> &str {
    if let Some(rest) = message.strip_prefix("panicked at ") {
        // After the place (`file:line:col`, whose file may hold `: `).
        if let Some(at) = rest.find(|c: char| c.is_ascii_digit())
            && let Some(end) = rest[at..].find(": ")
        {
            return &rest[at + end + 2..];
        }
    }
    message.strip_prefix("panicked: ").unwrap_or(message)
}

#[cfg(test)]
mod tests {
    #[test]
    fn panic_payloads() {
        assert_eq!(super::payload("panicked at src/main.ox:3:5: boom"), "boom");
        assert_eq!(super::payload("panicked at 3:5: a: b"), "a: b");
        assert_eq!(
            super::payload("panicked: called `Option::unwrap()` on a `None` value"),
            "called `Option::unwrap()` on a `None` value"
        );
        assert_eq!(super::payload("out of fuel"), "out of fuel");
    }
}
