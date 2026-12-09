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

/// The platform `oxeon build` builds for: `--target`'s (a triple of
/// [`oxeon_standalone::TARGETS`]), or `None` for this one.
#[derive(Clone, Copy)]
pub struct Target {
    pub triple: &'static str,
    pub platform: &'static str,
}

impl Target {
    /// `--target`'s triple, if `oxeon build` builds for it.
    pub fn parse(triple: &str) -> Result<Target, String> {
        oxeon_standalone::TARGETS
            .iter()
            .find(|(t, _)| *t == triple)
            .map(|&(triple, platform)| Target { triple, platform })
            .ok_or_else(|| {
                let all: Vec<String> = oxeon_standalone::TARGETS
                    .iter()
                    .map(|(t, _)| format!("`{t}`"))
                    .collect();
                format!(
                    "`oxeon build` doesn't build for `{triple}`: it builds for {}",
                    all.join(", ")
                )
            })
    }

    /// Whether it's another platform than the one `oxeon` runs on.
    pub fn foreign(&self) -> bool {
        self.platform != oxeon_standalone::platform()
    }

    /// Its executables' extension: `.exe` for Windows.
    pub fn exe_suffix(&self) -> &'static str {
        if self.platform.ends_with("-windows") {
            ".exe"
        } else {
            ""
        }
    }
}

/// The runner to put programs on: `given` (`--runner`), or the one next to
/// this `oxeon`, which must be of this version; else this `oxeon` itself.
/// For another platform (`target`), the one released with this version,
/// downloaded and checked (see `runners`), or one given for it.
pub fn find_runner(given: Option<&Path>, target: Option<Target>) -> Result<Runner, String> {
    let exe = std::env::current_exe().map_err(|e| format!("could not find oxeon itself: {e}"))?;
    let wanted = target.map_or_else(oxeon_standalone::platform, |t| t.platform.to_owned());
    let path = match (given, target) {
        (Some(p), _) => p.to_owned(),
        (None, Some(t)) if t.foreign() => {
            let name = format!("oxeon-standalone-{}{}", t.triple, t.exe_suffix());
            match crate::runners::released(t.triple, &name) {
                Some(found) => found?,
                None => {
                    return Err(format!(
                        "there's no runner for {} here, and oxeon {} wasn't released with one to download: give one with `--runner <path>`, an `oxeon-standalone` {1} built for `{}`",
                        t.platform,
                        env!("CARGO_PKG_VERSION"),
                        t.triple
                    ));
                }
            }
        }
        (None, _) => {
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
    // (`oxeon-game` may hold `oxeon-standalone`'s marker too: it's built
    // on its library.)
    let marker = oxeon_standalone::runner_marker(&bytes)
        .filter(|_| oxeon_standalone::game::runner_marker(&bytes).is_none());
    let Some(marker) = marker else {
        return Err(format!(
            "`{}` isn't an oxeon-standalone runner, which programs are put on",
            path.display()
        ));
    };
    if (marker.version.as_str(), marker.format) != ours {
        return Err(format!(
            "the runner `{}` is oxeon-standalone {} (format {}), but this is oxeon {} (format {}): install the same version of both (`cargo install oxeon-cli oxeon-standalone`)",
            path.display(),
            marker.version,
            marker.format,
            ours.0,
            ours.1
        ));
    }
    match marker.platform {
        Some(p) if p == wanted => Ok(Runner::Standalone(path)),
        p => Err(format!(
            "the runner `{}` is for {}, not {wanted}{}",
            path.display(),
            p.as_deref().unwrap_or("a platform it doesn't say"),
            match target {
                Some(t) => format!(" (`{}`)", t.triple),
                None => " (give `--target` to build for another platform)".to_owned(),
            }
        )),
    }
}

/// The note `oxeon build` prints when it puts programs on `oxeon` itself.
pub const NO_RUNNER: &str = "note: oxeon-standalone isn't installed next to oxeon, so the executable carries the whole compiler and is much larger (install it with `cargo install oxeon-standalone`)";

/// Writes `payload` onto `runner` at `out`, with its module compiled ahead
/// of time with its sandbox's settings, for `target` (or this platform).
pub fn write(
    out: &Path,
    runner: &Runner,
    payload: Payload,
    target: Option<Target>,
) -> Result<(), String> {
    write_on(out, runner.path(), payload, target)
}

/// [`write`], on the runner (`oxeon-standalone` or `oxeon-game`) at
/// `runner`.
pub fn write_on(
    out: &Path,
    runner: &Path,
    mut payload: Payload,
    target: Option<Target>,
) -> Result<(), String> {
    let rt = Runtime::new(payload.config.clone()).map_err(|e| e.to_string())?;
    payload.code = match target {
        Some(t) => rt.precompile_for(&payload.wasm, t.triple),
        None => rt.precompile(&payload.wasm),
    }
    .map_err(|e| e.to_string())?;
    oxeon_standalone::write(out, runner, &payload)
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
