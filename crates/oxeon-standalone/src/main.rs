//! `oxeon-standalone`: what `oxeon build` puts a program on. Run, it finds
//! the program at the end of its own file and runs it in its sandbox, or
//! with `OXEON_INSPECT=1`, says what it is. A runner with host extensions
//! is the same `main` with them (`oxeon_standalone::main_with`).

use std::process::ExitCode;

fn main() -> ExitCode {
    oxeon_standalone::main_with(Vec::new(), "")
}
