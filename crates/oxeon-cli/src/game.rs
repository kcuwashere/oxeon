//! `oxeon run` for a game, a package with `[game]` (docs/PROGRAMS.md,
//! section 8). Its window is opened by `oxeon-game`, the runner with Bevy
//! and the mods' plugin, which `oxeon` doesn't have: `oxeon` compiles the
//! game and hands it over in a file (`target/game/<name>.run`), then
//! watches the game's source. When it changes, `oxeon` compiles it again
//! and writes the file anew, and the runner reloads the game in its
//! window, as it would reload a mod; a version with errors is reported
//! here and leaves the running one alone. The module goes with its native
//! code, which `oxeon` compiles ahead of time (the runner has no compiler),
//! in a file signed with a key made for the run, which the runner is given
//! in its environment.
//!
//! `oxeon build` on a game puts it at the end of a copy of `oxeon-game`,
//! as it puts a program on `oxeon-standalone`: its module and native code,
//! its `[sandbox]`, its bundled files (`include`) and its assets, in the
//! payload (format 12, `oxeon_standalone::GameInfo`). Either way the
//! names of the dependencies whose types the module shares go with it,
//! from this compile: the runner doesn't take the module's own list.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use oxeon_package::{Project, Target};
use oxeon_runtime::Runtime;
use oxeon_standalone::game::{GameRun, RunKey};

use crate::project::shown;

/// How often the game's source is looked at for changes.
const WATCH: Duration = Duration::from_millis(250);

/// The runner's file name.
fn runner_name() -> String {
    format!("oxeon-game{}", std::env::consts::EXE_SUFFIX)
}

/// Runs package `index`, a game, compiled as `compiled`, with `args` (its
/// `std::env::args`, if `[sandbox]` grants `args`).
pub fn run(
    project: &Project,
    index: usize,
    compiled: oxeon_compiler::Compiled,
    sandbox: &crate::SandboxArgs,
    args: &[String],
) -> ExitCode {
    match run_game(project, index, compiled, sandbox, args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run_game(
    project: &Project,
    index: usize,
    compiled: oxeon_compiler::Compiled,
    sandbox: &crate::SandboxArgs,
    args: &[String],
) -> Result<ExitCode, String> {
    let p = &project.packages[index];
    let game = p.game().expect("a game");
    let (table, manifest_path) = crate::project::sandbox_table(project, index);
    let (config, _) = crate::sandbox_from(table, Some(&manifest_path), sandbox)?;
    if sandbox.stats {
        crate::print_settings(&config, Some(&manifest_path));
    }
    let grants = crate::grants_from(table, sandbox);
    refuse_what_games_lack(p, &grants, &manifest_path)?;
    let base = manifest_path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let mut os = grants.os_grants(&p.name, args, &base)?;
    // Its bundled files, as for a program, kept while it runs.
    let _bundle = crate::project::bundled(project, index, &mut os)?;
    let prelude = oxeon_compiler::game_prelude();
    let (width, height) = game.size();
    let module = oxeon_compiler::metadata::embed(&compiled, &prelude);
    let precompiler = Runtime::new(config.clone()).map_err(|e| e.to_string())?;
    let mut run = GameRun {
        built_by: env!("CARGO_PKG_VERSION").to_owned(),
        name: p.name.clone(),
        title: game.title(&p.name).to_owned(),
        width,
        height,
        assets: p.dir.join(game.assets()),
        config,
        os,
        shared: shared_names(project, index)?,
        code: native(&precompiler, &module)?,
        module,
    };
    let key = RunKey::random()?;
    let dir = project.target_dir().join("game");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not write `{}`: {e}", dir.display()))?;
    let file = dir.join(format!("{}.run", p.name));
    run.write(&file, &key)?;
    let runner = find_runner()?;
    eprintln!("{:>12} `{}`", "Running", p.name);
    let mut child = Runner(
        std::process::Command::new(&runner)
            .arg(&file)
            .env(oxeon_standalone::game::KEY_VAR, key.to_hex())
            .spawn()
            .map_err(|e| format!("could not run `{}`: {e}", runner.display()))?,
    );
    // Until the game ends: its source, compiled again when it changes.
    let mut seen = stamp(project);
    loop {
        match child.0.try_wait() {
            Ok(Some(status)) => return Ok(ExitCode::from(exit_status(status.code()))),
            Ok(None) => {}
            Err(e) => return Err(format!("could not wait for the game: {e}")),
        }
        std::thread::sleep(WATCH);
        let now = stamp(project);
        if now == seen {
            continue;
        }
        seen = now;
        // Errors are printed, and the game keeps its last version.
        match crate::project::compile(project, index, Target::Bin, sandbox) {
            Ok((_, compiled)) => {
                run.module = oxeon_compiler::metadata::embed(&compiled, &prelude);
                run.code = native(&precompiler, &run.module)?;
                run.write(&file, &key)?;
                eprintln!("{:>12} `{}`", "Reloading", p.name);
            }
            Err(_) => eprintln!(
                "note: `{}` keeps running its previous version until the errors are fixed",
                p.name
            ),
        }
    }
}

/// The names the types of package `index`'s dependencies are shared under
/// (`common@0.1#9f3c..`), from the project: the runner lets the game's
/// module use these, never the names the module lists itself.
fn shared_names(project: &Project, index: usize) -> Result<Vec<String>, String> {
    let crates = project
        .crates(index, Target::Bin)
        .map_err(|e| e.to_string())?;
    let mut names: Vec<String> = crates.into_iter().filter_map(|c| c.shared).collect();
    names.sort();
    names.dedup();
    Ok(names)
}

/// The runner, killed (and waited for) if `oxeon` stops watching it before
/// it ends: `Child` itself would leave it running.
struct Runner(std::process::Child);

impl Drop for Runner {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// The exit status `oxeon run` ends with for the runner's `code`: its own,
/// when it fits one (0 to 255), else a failure (as for a status of 256 on
/// Windows, whose low byte alone would read as success).
fn exit_status(code: Option<i32>) -> u8 {
    match code {
        Some(code) => u8::try_from(code).unwrap_or(1),
        None => 1,
    }
}

/// `module`'s native code, for the runner, made with `rt`'s settings (the
/// game's `[sandbox]`'s, which the runner runs it with).
fn native(rt: &Runtime, module: &[u8]) -> Result<Vec<u8>, String> {
    rt.precompile(module).map_err(|e| e.to_string())
}

/// What a game can't have yet: its systems are called as a mod's are, one
/// instance at a time each, which a program's threads and host extensions
/// aren't made for.
fn refuse_what_games_lack(
    p: &oxeon_package::PackageInfo,
    grants: &oxeon_standalone::ProgramGrants,
    manifest_path: &Path,
) -> Result<(), String> {
    if grants.threads > 0 {
        return Err(format!(
            "`{}`: a game can't start threads yet: remove `threads` from its `[sandbox]`",
            shown(manifest_path)
        ));
    }
    if !p.extensions.is_empty() || !grants.extensions.is_empty() {
        return Err(format!(
            "`{}`: a game can't use host extensions yet",
            shown(manifest_path)
        ));
    }
    Ok(())
}

/// `oxeon build` for package `index`, a game, compiled as `compiled`: its
/// executable, `target/<name>` (`target/<triple>/<name>` for another
/// platform), on `oxeon-game` (`given`, `--runner`'s, or the one found as
/// `oxeon run` finds it; for another platform, the one released with this
/// version), with its module's native code and its assets; or with `wasm`,
/// its module (with its metadata), `target/<name>.wasm`. Where it wrote.
pub fn build(
    project: &Project,
    index: usize,
    compiled: &oxeon_compiler::Compiled,
    wasm: bool,
    given: Option<&Path>,
    target: Option<crate::standalone::Target>,
) -> Result<PathBuf, String> {
    let p = &project.packages[index];
    let game = p.game().expect("a game");
    let module = oxeon_compiler::metadata::embed(compiled, &oxeon_compiler::game_prelude());
    let target_dir = project.target_dir();
    let write_in = |dir: &Path, name: String, bytes: &[u8]| {
        let out = dir.join(name);
        std::fs::create_dir_all(dir)
            .and_then(|()| std::fs::write(&out, bytes))
            .map(|()| out)
            .map_err(|e| format!("could not write `{}`: {e}", dir.display()))
    };
    if wasm {
        return write_in(&target_dir, format!("{}.wasm", p.name), &module);
    }
    let (table, manifest_path) = crate::project::sandbox_table(project, index);
    refuse_what_games_lack(
        p,
        &crate::grants_from(table, &Default::default()),
        &manifest_path,
    )?;
    let runner = game_runner(given, target)?;
    let mut payload =
        crate::project::payload_of(project, index, compiled, &Default::default(), target)?;
    let (width, height) = game.size();
    payload.wasm = module;
    // (They're in the module's metadata, which the runner reads.)
    payload.log_sites = Vec::new();
    payload.game = Some(oxeon_standalone::GameInfo {
        title: game.title(&p.name).to_owned(),
        width,
        height,
        assets: oxeon_standalone::collect_assets(&p.dir, game.assets())
            .map_err(|e| format!("`{}`: {e}", shown(&manifest_path)))?,
        shared: shared_names(project, index)?,
    });
    let (dir, out) = match target {
        Some(t) => {
            let dir = target_dir.join(t.triple);
            let out = dir.join(format!("{}{}", p.name, t.exe_suffix()));
            (dir, out)
        }
        None => (
            target_dir.clone(),
            target_dir.join(format!("{}{}", p.name, std::env::consts::EXE_SUFFIX)),
        ),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not write `{}`: {e}", dir.display()))?;
    crate::standalone::write_on(&out, &runner, payload, target)?;
    Ok(out)
}

/// The `oxeon-game` to put a game on for `target` (this platform's if
/// `None`): `given` (`--runner`), or for this platform the one `oxeon run`
/// runs games on, or for another the one released with this version,
/// downloaded and checked (see `runners`). It must be of this version, and
/// for that platform.
fn game_runner(
    given: Option<&Path>,
    target: Option<crate::standalone::Target>,
) -> Result<PathBuf, String> {
    let wanted = target.map_or_else(oxeon_standalone::platform, |t| t.platform.to_owned());
    let version = env!("CARGO_PKG_VERSION");
    let path = match (given, target) {
        (Some(p), _) => p.to_owned(),
        (None, Some(t)) if t.foreign() => {
            let name = format!("oxeon-game-{}{}", t.triple, t.exe_suffix());
            match crate::runners::released_game(t.triple, &name) {
                Some(found) => found?,
                None => {
                    return Err(format!(
                        "there's no game runner for {} here, and oxeon {version} wasn't released with one to download: give one with `--runner <path>`, an `oxeon-game` {version} built for `{}`",
                        t.platform, t.triple
                    ));
                }
            }
        }
        (None, _) => find_runner()?,
    };
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("could not read the runner `{}`: {e}", path.display()))?;
    let Some(marker) = oxeon_standalone::game::runner_marker(&bytes) else {
        return Err(format!(
            "`{}` isn't an oxeon-game runner, which games are put on (`oxeon-standalone` runs programs)",
            path.display()
        ));
    };
    if (marker.version.as_str(), marker.format) != (version, oxeon_standalone::VERSION) {
        return Err(format!(
            "the runner `{}` is oxeon-game {} (format {}), but this is oxeon {version} (format {}): install the same version of both",
            path.display(),
            marker.version,
            marker.format,
            oxeon_standalone::VERSION
        ));
    }
    match marker.platform {
        Some(p) if p == wanted => Ok(path),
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

/// The game's source as it is now: each `.ox` file of the project's
/// packages (those on the disk, not fetched with git), with its size and
/// when it changed.
fn stamp(project: &Project) -> Vec<(PathBuf, u64, Option<SystemTime>)> {
    let mut files = Vec::new();
    for p in project.packages.iter().filter(|p| p.git.is_none()) {
        crate::project::ox_files(&p.dir.join("src"), &mut files);
    }
    files.sort();
    files
        .into_iter()
        .map(|f| {
            let meta = std::fs::metadata(&f).ok();
            let len = meta.as_ref().map_or(0, |m| m.len());
            let modified = meta.and_then(|m| m.modified().ok());
            (f, len, modified)
        })
        .collect()
}

/// The `oxeon-game` to run games on: `OXEON_GAME_RUNNER`'s, the one next to
/// this `oxeon`, or the one `oxeon` built before for this version (in
/// `$OXEON_HOME/game/<version>/`); else, with a checkout of Oxeon named by
/// `OXEON_RUNNER_SOURCE`, it's built there now, once, with Cargo. (Not
/// from crates.io: `oxeon-game` isn't published yet, and a name nobody
/// holds could be anyone's.)
fn find_runner() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("OXEON_GAME_RUNNER").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!(
                "`OXEON_GAME_RUNNER` is `{}`, which isn't a file",
                path.display()
            ))
        };
    }
    let exe = std::env::current_exe().map_err(|e| format!("could not find oxeon itself: {e}"))?;
    let next = exe.with_file_name(runner_name());
    if next.is_file() {
        return Ok(next);
    }
    let root = oxeon_package::git::oxeon_home()?
        .join("game")
        .join(env!("CARGO_PKG_VERSION"));
    let built = root.join("bin").join(runner_name());
    if built.is_file() {
        return Ok(built);
    }
    let Some(source) = std::env::var_os("OXEON_RUNNER_SOURCE").filter(|s| !s.is_empty()) else {
        return Err(format!(
            "oxeon-game, which runs games, isn't installed next to oxeon: build it from a checkout of Oxeon {} with `cargo install --locked --path crates/oxeon-game`, or set `OXEON_RUNNER_SOURCE` to the checkout and `oxeon run` builds it (or give one with `OXEON_GAME_RUNNER`)",
            env!("CARGO_PKG_VERSION")
        ));
    };
    build_runner(&root, &PathBuf::from(source))?;
    if built.is_file() {
        Ok(built)
    } else {
        Err(format!("Cargo didn't build `{}`", shown(&built)))
    }
}

/// Builds `oxeon-game` from the checkout `source` into `root` with `cargo
/// install`.
fn build_runner(root: &Path, source: &Path) -> Result<(), String> {
    let version = env!("CARGO_PKG_VERSION");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let source = std::path::absolute(source).map_err(|e| format!("`OXEON_RUNNER_SOURCE`: {e}"))?;
    let root = std::path::absolute(root).map_err(|e| format!("`{}`: {e}", root.display()))?;
    let mut command = std::process::Command::new(&cargo);
    command
        .args(["install", "--locked", "--root"])
        .arg(&root)
        .arg("--path")
        .arg(source.join("crates").join("oxeon-game"))
        // In the checkout, never in the game's package: Cargo and rustup
        // read `.cargo/config.toml` and `rust-toolchain.toml` from the
        // folder they run in, and the package writes its own.
        .current_dir(&source);
    eprintln!(
        "{:>12} oxeon-game {version}, which runs games (once for this version of oxeon, into `{}`: Bevy takes a few minutes)",
        "Building",
        root.display()
    );
    let status = command
        .status()
        .map_err(|e| format!("could not run Cargo to build oxeon-game, which runs games: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "Cargo couldn't build oxeon-game {version}, which runs games, from `{}`",
            source.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::exit_status;

    #[test]
    fn exit_statuses_that_dont_fit_are_failures() {
        assert_eq!(exit_status(Some(0)), 0);
        assert_eq!(exit_status(Some(101)), 101);
        assert_eq!(exit_status(Some(255)), 255);
        assert_eq!(exit_status(Some(256)), 1);
        assert_eq!(exit_status(Some(512)), 1);
        assert_eq!(exit_status(Some(-1)), 1);
        assert_eq!(exit_status(Some(-1073741819)), 1);
        assert_eq!(exit_status(None), 1);
    }
}
