//! Compiles an Oxeon program and runs its `main`, giving what it printed as
//! `oxeon run` shows it. The book's tests check its examples' output with
//! it, and the book's pages run their examples in the browser with it (see
//! `playground/runner`), so both show the same thing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use oxeon_compiler::format::{Level, render};
use oxeon_compiler::sources::{Crate, Files, load};
use oxeon_runtime::{HostCall, Runtime, RuntimeConfig};

struct Mem(HashMap<PathBuf, String>);

impl Files for Mem {
    fn read(&self, path: &Path) -> Option<String> {
        self.0.get(path).cloned()
    }
}

/// Compiles `code` as a package's `src/main.ox`. Its errors are
/// `error: message (line N)` lines if it fails.
pub fn compile(code: &str) -> Result<oxeon_compiler::Compiled, String> {
    let files = Mem(HashMap::from([(
        PathBuf::from("src/main.ox"),
        code.to_owned(),
    )]));
    let program = load(&[Crate::new("book", "src/main.ox")], &files);
    oxeon_compiler::compile_program(&program, "").map_err(|errors| {
        errors
            .iter()
            .map(|e| {
                let (file, d) = program.map.locate(e);
                let before = &file.text[..(d.span.start as usize).min(file.text.len())];
                let line = before.matches('\n').count() + 1;
                format!("error: {} (line {line})", d.message)
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// A run of `main`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// What it printed, as `oxeon run` shows it: `print!` and `println!`
    /// as they are, other logging with its level (`info: ..`), and an
    /// `error: ..` line if it failed.
    pub output: String,
    /// It panicked or ran out of fuel or memory.
    pub failed: bool,
}

/// Runs `main` with random numbers from `seed`, as `oxeon run --seed
/// <seed>` does.
pub fn run(compiled: &oxeon_compiler::Compiled, seed: u64) -> Run {
    let config = RuntimeConfig {
        random_seed: Some(seed),
        ..RuntimeConfig::default()
    };
    let out = Arc::new(Mutex::new(String::new()));
    let fail = |out: &Arc<Mutex<String>>, message: String| Run {
        output: format!("{}error: {message}\n", out.lock().unwrap()),
        failed: true,
    };
    let rt = match Runtime::new(config) {
        Ok(rt) => rt,
        Err(e) => return fail(&out, e.to_string()),
    };
    let mut instance = match rt
        .load(&compiled.wasm)
        .and_then(|module| rt.instantiate(&module))
    {
        Ok(instance) => instance,
        Err(e) => return fail(&out, e.to_string()),
    };
    let sites = Arc::new(compiled.log_sites.clone());
    let sink = out.clone();
    instance.set_log_sink(Some(Box::new(move |site, args| {
        let Some(site) = sites.get(site as usize) else {
            return;
        };
        let text = render(&site.pieces, args);
        let mut out = sink.lock().unwrap();
        match site.level {
            Level::Print | Level::EPrint => out.push_str(&text),
            level => out.push_str(&format!("{}: {text}\n", level.name())),
        }
    })));
    let result = instance.call("main", &[]);
    if let Err(e) = result {
        // A panic's message, as `oxeon run` shows it.
        let calls = instance.take_host_calls();
        let message = match HostCall::panic_in(&calls) {
            Some((site, args)) => render(&compiled.log_sites[site as usize].pieces, args),
            None => e.to_string(),
        };
        return fail(&out, message);
    }
    let output = out.lock().unwrap().clone();
    Run {
        output,
        failed: false,
    }
}

/// Compiles and runs `code`: what it printed, or why it doesn't compile.
pub fn compile_and_run(code: &str, seed: u64) -> Run {
    match compile(code) {
        Ok(compiled) => run(&compiled, seed),
        Err(errors) => Run {
            output: format!("{errors}\n"),
            failed: true,
        },
    }
}
