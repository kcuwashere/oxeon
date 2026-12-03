//! `oxeon-standalone`: what `oxeon build` puts a program on. Run, it finds
//! the program at the end of its own file and runs it in its sandbox, or
//! with `OXEON_INSPECT=1`, says what it is.

use std::process::ExitCode;

/// The stack programs run on: as `oxeon run` gives them, more than some
/// platforms' main threads have (Windows gives 1 MiB).
const STACK: usize = 64 << 20;

fn main() -> ExitCode {
    std::thread::Builder::new()
        .name("oxeon-standalone".to_owned())
        .stack_size(STACK)
        .spawn(run)
        .expect("a thread for the program")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

fn run() -> ExitCode {
    match oxeon_standalone::start(oxeon_standalone::load_precompiled) {
        Some(code) => code,
        None => {
            // What it is, for `oxeon build` (which reads this text from the
            // file) and for anyone who runs it by itself.
            eprint!("{}", oxeon_standalone::MARKER);
            eprintln!(
                "This runs programs built by `oxeon build`, and has none: build one with `oxeon build`."
            );
            ExitCode::from(2)
        }
    }
}
