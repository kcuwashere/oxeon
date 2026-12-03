//! Executables: `oxeon build` puts a program, compiled ahead of time, on a
//! runner: `oxeon-standalone` (the sandbox and Wasmtime, without the
//! compiler) or, when there's none, a copy of `oxeon`. `oxeon` runs the
//! programs put on it (see `oxeon_standalone`).

use std::path::{Path, PathBuf};

use oxeon_runtime::{LoadedModule, OsGrants, Runtime};
use oxeon_standalone::Payload;

/// The runner's file name.
fn runner_name() -> String {
    format!("oxeon-standalone{}", std::env::consts::EXE_SUFFIX)
}

/// What a program is put on.
pub enum Runner {
    /// `oxeon-standalone`, of this version.
    Standalone(PathBuf),
    /// This `oxeon`, with its compiler: none was found next to it.
    Oxeon(PathBuf),
}

impl Runner {
    pub fn path(&self) -> &Path {
        match self {
            Runner::Standalone(p) | Runner::Oxeon(p) => p,
        }
    }
}

/// The runner to put programs on: `given` (`--runner`), or the one next to
/// this `oxeon`, which must be of this version; else this `oxeon` itself.
pub fn find_runner(given: Option<&Path>) -> Result<Runner, String> {
    let exe = std::env::current_exe().map_err(|e| format!("could not find oxeon itself: {e}"))?;
    let path = match given {
        Some(p) => p.to_owned(),
        None => {
            let next = exe.with_file_name(runner_name());
            if !next.is_file() {
                return Ok(Runner::Oxeon(exe));
            }
            next
        }
    };
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("could not read the runner `{}`: {e}", path.display()))?;
    let ours = (env!("CARGO_PKG_VERSION"), oxeon_standalone::VERSION);
    match oxeon_standalone::runner_marker(&bytes) {
        Some((version, format)) if (version.as_str(), format) == ours => {
            Ok(Runner::Standalone(path))
        }
        Some((version, format)) => Err(format!(
            "the runner `{}` is oxeon-standalone {version} (format {format}), but this is oxeon {} (format {}): install the same version of both (`cargo install oxeon-cli oxeon-standalone`)",
            path.display(),
            ours.0,
            ours.1
        )),
        None => Err(format!(
            "`{}` isn't an oxeon-standalone runner",
            path.display()
        )),
    }
}

/// The note `oxeon build` prints when it puts programs on `oxeon` itself.
pub const NO_RUNNER: &str = "note: oxeon-standalone isn't installed next to oxeon, so the executable carries the whole compiler and is much larger (install it with `cargo install oxeon-standalone`)";

/// Writes `payload` onto `runner` at `out`, with its module compiled ahead
/// of time with its sandbox's settings.
pub fn write(out: &Path, runner: &Runner, mut payload: Payload) -> Result<(), String> {
    let rt = Runtime::new(payload.config.clone()).map_err(|e| e.to_string())?;
    payload.code = rt.precompile(&payload.wasm).map_err(|e| e.to_string())?;
    oxeon_standalone::write(out, runner.path(), &payload)
        .map_err(|e| format!("could not write `{}`: {e}", out.display()))
}

/// How `oxeon` loads a program put on it: its code compiled ahead of time,
/// or, if that doesn't run here, its module, compiled now.
pub fn load(rt: &Runtime, payload: &Payload, os: &OsGrants) -> Result<LoadedModule, String> {
    oxeon_standalone::load_precompiled(rt, payload, os).or_else(|_| {
        rt.load_program(&payload.wasm, os)
            .map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod schema_tests {
    /// `Oxeon.toml`'s documented capabilities are the runtime's.
    #[test]
    fn capabilities_match_the_runtime() {
        let documented: Vec<&str> = oxeon_package::schema::CAPABILITIES
            .iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(documented, oxeon_runtime::Capabilities::NAMES);
    }
}
