//! Commands on packages and workspaces (an `Oxeon.toml` with `[package]`
//! or `[workspace]`): `oxeon new`, `init`, and `check`, `build`, `run` and
//! `fmt` without a file.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use oxeon_compiler::sources::{self, Disk, Program};
use oxeon_package::{PackageInfo, Project, Target};

/// `oxeon new PATH`: a package in a new folder.
pub fn new(path: &Path, lib: bool, name: Option<&str>) -> ExitCode {
    if path.exists() && path.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        eprintln!(
            "error: `{}` already exists (to make a package there, use `oxeon init`)",
            path.display()
        );
        return ExitCode::FAILURE;
    }
    create(path, lib, name, "Created")
}

/// `oxeon init [PATH]`: a package in an existing folder.
pub fn init(path: &Path, lib: bool, name: Option<&str>) -> ExitCode {
    if let Ok(Some(existing)) = oxeon_package::manifest_in(path) {
        eprintln!(
            "error: `{}` already has an `{}`",
            path.display(),
            existing.file_name().unwrap_or_default().to_string_lossy()
        );
        return ExitCode::FAILURE;
    }
    create(path, lib, name, "Created")
}

fn create(path: &Path, lib: bool, name: Option<&str>, verb: &str) -> ExitCode {
    let name = match name {
        Some(name) => name.to_owned(),
        None => {
            let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
            match absolute.file_name() {
                Some(n) => n.to_string_lossy().into_owned(),
                None => {
                    eprintln!(
                        "error: can't name a package after `{}`: use `--name`",
                        path.display()
                    );
                    return ExitCode::FAILURE;
                }
            }
        }
    };
    if let Err(message) = oxeon_package::check_name(&name) {
        eprintln!("error: {message}\n  (choose another with `--name`)");
        return ExitCode::FAILURE;
    }
    for (file, text) in oxeon_package::template(&name, lib) {
        let dest = path.join(file);
        // `init` keeps what's there.
        if dest.exists() {
            continue;
        }
        if let Some(parent) = dest.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            eprintln!("error: could not create `{}`: {e}", parent.display());
            return ExitCode::FAILURE;
        }
        if let Err(e) = std::fs::write(&dest, text) {
            eprintln!("error: could not write `{}`: {e}", dest.display());
            return ExitCode::FAILURE;
        }
    }
    eprintln!(
        "    {verb} {} `{name}` package",
        if lib { "library" } else { "program" }
    );
    ExitCode::SUCCESS
}

/// The project the current folder is in.
fn find() -> Result<Project, ExitCode> {
    find_updating(None)
}

/// [`find`], moving the git dependencies `update` names (all, if it's
/// empty) to their newest commits.
fn find_updating(update: Option<Vec<String>>) -> Result<Project, ExitCode> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let progress = |verb: &str, what: &str| eprintln!("{verb:>12} {what}");
    let options = oxeon_package::LoadOptions {
        fetch: oxeon_package::Fetch::Allowed,
        update,
        progress: &progress,
    };
    let project = Project::find_with(&cwd, &options).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    })?;
    for path in project.old_manifests() {
        eprintln!(
            "warning: `{}`: rename it to `{}`, the settings file's name now (the old name still works)",
            path.display(),
            oxeon_package::MANIFEST
        );
    }
    Ok(project)
}

/// `oxeon update`: moves the project's git dependencies (those named, or
/// all) to the newest commits of their branches or tags, in `Oxeon.lock`.
pub fn update(names: &[String]) -> ExitCode {
    match find_updating(Some(names.to_vec())) {
        Ok(_) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

/// `oxeon extensions approve`: approves the host extensions `names` (all,
/// if it's empty) of the selected packages, showing each one's crate and
/// source, so that `oxeon` builds and runs them.
pub fn approve_extensions(names: &[String], package: Option<&str>) -> ExitCode {
    let fail = |message: String| {
        eprintln!("error: {message}");
        ExitCode::FAILURE
    };
    let project = match find() {
        Ok(project) => project,
        Err(code) => return code,
    };
    let selected = match selected(&project, package) {
        Ok(selected) => selected,
        Err(code) => return code,
    };
    let packages: Vec<&oxeon_package::PackageInfo> =
        selected.iter().map(|&i| &project.packages[i]).collect();
    for name in names {
        if !packages
            .iter()
            .any(|p| p.extensions.iter().any(|e| &e.name == name))
        {
            let mut has: Vec<&str> = packages
                .iter()
                .flat_map(|p| p.extensions.iter().map(|e| e.name.as_str()))
                .collect();
            has.sort_unstable();
            has.dedup();
            return fail(format!(
                "no host extension `{name}` in `[extensions]` (it has: {})",
                if has.is_empty() {
                    "none".to_owned()
                } else {
                    has.join(", ")
                }
            ));
        }
    }
    let path = match trusted_home(&project) {
        Ok(home) => home.join(oxeon_package::approval::APPROVALS),
        Err(message) => return fail(message),
    };
    let mut approvals = match oxeon_package::Approvals::read(&path) {
        Ok(approvals) => approvals,
        Err(e) => return fail(e.to_string()),
    };
    let (mut approved, mut already) = (0, 0);
    for p in packages {
        for e in &p.extensions {
            if !names.is_empty() && !names.contains(&e.name) {
                continue;
            }
            let approval = match oxeon_package::Approval::of(&p.dir, e) {
                Ok(approval) => approval,
                Err(message) => {
                    return fail(format!("could not approve `{}`: {message}", e.name));
                }
            };
            let source = approval.source.clone();
            if approvals.approve(approval) {
                eprintln!(
                    "{:>12} {} for `{}`: {} {} ({})",
                    "Approving",
                    e.name,
                    p.name,
                    e.crate_name,
                    oxeon_package::extension::plain(&e.version),
                    oxeon_package::extension::plain(&source)
                );
                if e.git.is_none() {
                    eprintln!(
                        "note: `{}` is a `path` extension: it's approved as its files are now, and a change to any of them (a `git pull`, its `build.rs`) needs approving again",
                        e.name
                    );
                }
                approved += 1;
            } else {
                already += 1;
            }
        }
    }
    if approved > 0 {
        if let Err(e) = approvals.write(&path) {
            return fail(e.to_string());
        }
    } else if already > 0 {
        eprintln!("note: approved already");
    } else {
        eprintln!("note: no host extensions to approve (`[extensions]` names none)");
    }
    ExitCode::SUCCESS
}

/// `$OXEON_HOME`, where approvals are kept and extension runners built,
/// created if it isn't there: refused inside the project, whose files the
/// package writes (approvals it wrote itself would approve its extensions,
/// and Cargo run there would read its `.cargo/config.toml`).
fn trusted_home(project: &Project) -> Result<PathBuf, String> {
    let home = oxeon_package::git::oxeon_home()?;
    std::fs::create_dir_all(&home)
        .map_err(|e| format!("could not write `{}`: {e}", home.display()))?;
    let canonical = oxeon_package::canonical(&home)
        .map_err(|e| format!("could not open `{}`: {e}", home.display()))?;
    let root = oxeon_package::canonical(&project.root).unwrap_or_else(|_| project.root.clone());
    if canonical.starts_with(&root)
        || project.packages[..project.members]
            .iter()
            .any(|p| canonical.starts_with(&p.dir))
    {
        return Err(format!(
            "`OXEON_HOME` (`{}`) is inside the project `{}`: approvals of host extensions and their runners are yours, and the project's files are its own; set `OXEON_HOME` to a folder outside it",
            oxeon_package::extension::plain(&home.display().to_string()),
            oxeon_package::extension::plain(&root.display().to_string())
        ));
    }
    Ok(canonical)
}

/// Refuses to build package `p`'s host extensions unless the user approved
/// each for it, at its source (`oxeon extensions approve`): building one
/// runs its code on this machine.
fn check_approved(home: &Path, p: &oxeon_package::PackageInfo) -> Result<(), String> {
    let path = home.join(oxeon_package::approval::APPROVALS);
    let approvals = oxeon_package::Approvals::read(&path).map_err(|e| e.to_string())?;
    let mut missing: Vec<&oxeon_package::ExtensionInfo> = Vec::new();
    for e in &p.extensions {
        // A `path` one's files are hashed again: a change since its
        // approval is refused as another commit is.
        let approval = oxeon_package::Approval::of(&p.dir, e)
            .map_err(|message| format!("host extension `{}`: {message}", e.name))?;
        if !approvals.allows(&approval) {
            missing.push(e);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let shown: Vec<String> = missing
        .iter()
        .map(|e| {
            format!(
                "`{}` ({} {}, {})",
                e.name,
                e.crate_name,
                oxeon_package::extension::plain(&e.version),
                e.origin()
            )
        })
        .collect();
    let names: Vec<&str> = missing.iter().map(|e| e.name.as_str()).collect();
    let (what, them, isnt) = if missing.len() == 1 {
        ("extension", "it", "isn't")
    } else {
        ("extensions", "them", "aren't")
    };
    Err(format!(
        "the host {what} {} of `{}` {isnt} approved: building {them} runs {} code on this machine (build scripts, procedural macros), outside the sandbox\n\nhelp: read {} code, then run `oxeon extensions approve {}`",
        shown.join(", "),
        p.name,
        if missing.len() == 1 { "its" } else { "their" },
        if missing.len() == 1 { "its" } else { "their" },
        names.join(" ")
    ))
}

/// The packages a command works on: the one named with `-p`, the one the
/// current folder is in, or all of the project's own.
fn selected(project: &Project, package: Option<&str>) -> Result<Vec<usize>, ExitCode> {
    if let Some(name) = package {
        return match project.package(name) {
            Some(i) => Ok(vec![i]),
            None => {
                let names: Vec<&str> = project.own().iter().map(|p| p.name.as_str()).collect();
                eprintln!(
                    "error: no package `{name}` in this project (it has: {})",
                    names.join(", ")
                );
                Err(ExitCode::FAILURE)
            }
        };
    }
    let cwd = std::env::current_dir()
        .and_then(oxeon_package::canonical)
        .unwrap_or_default();
    let here = project
        .own()
        .iter()
        .enumerate()
        .filter(|(_, p)| cwd.starts_with(&p.dir) && p.dir != project.root)
        .max_by_key(|(_, p)| p.dir.components().count());
    Ok(match here {
        Some((i, _)) => vec![i],
        None => (0..project.members).collect(),
    })
}

/// `selected`, with each package after the ones it depends on.
fn in_build_order(project: &Project, selected: Vec<usize>) -> Vec<usize> {
    fn visit(project: &Project, i: usize, seen: &mut Vec<bool>, out: &mut Vec<usize>) {
        if std::mem::replace(&mut seen[i], true) {
            return;
        }
        for &(_, dep) in &project.packages[i].deps {
            visit(project, dep, seen, out);
        }
        out.push(i);
    }
    let mut seen = vec![false; project.packages.len()];
    let mut all = Vec::new();
    for &i in &selected {
        visit(project, i, &mut seen, &mut all);
    }
    all.retain(|i| selected.contains(i));
    all
}

/// The first of package `i`'s dependencies (direct or not) in `failed`.
fn failed_dependency<'p>(project: &'p Project, i: usize, failed: &[usize]) -> Option<&'p str> {
    let mut stack: Vec<usize> = project.packages[i].deps.iter().map(|d| d.1).collect();
    let mut seen = Vec::new();
    while let Some(d) = stack.pop() {
        if failed.contains(&d) {
            return Some(&project.packages[d].name);
        }
        if !seen.contains(&d) {
            seen.push(d);
            stack.extend(project.packages[d].deps.iter().map(|d| d.1));
        }
    }
    None
}

/// Compiles each selected package's targets, dependencies first; a
/// package whose dependency has errors is skipped. Calls `done` with each
/// program that compiled, and each mod (its library: a mod is one, as a
/// Bevy plugin crate is), a mod with the game's `bindings` if given.
/// Whether everything compiled.
fn compile_all(
    project: &Project,
    selected: Vec<usize>,
    verb: &str,
    check: bool,
    bindings: Option<&Path>,
    mut done: impl FnMut(&PackageInfo, &oxeon_compiler::Compiled) -> bool,
) -> bool {
    let mut failed = Vec::new();
    for i in in_build_order(project, selected) {
        let p = &project.packages[i];
        if let Some(dep) = failed_dependency(project, i, &failed) {
            eprintln!("    Skipping {} (`{dep}` has errors)", p.name);
            failed.push(i);
            continue;
        }
        eprintln!("{verb:>12} {}", p.name);
        let mut ok = true;
        // A mod is its library; a program of its own is only checked.
        let built = if is_mod(p) { Target::Lib } else { Target::Bin };
        for target in targets(p) {
            match compile_for(
                project,
                i,
                target,
                &Default::default(),
                false,
                check,
                bindings,
            ) {
                Ok((_, compiled)) if target == built => ok &= done(p, &compiled),
                Ok(_) => {}
                Err(_) => {
                    ok = false;
                    // A library with errors: the program would repeat them.
                    break;
                }
            }
        }
        if !ok {
            failed.push(i);
        }
    }
    failed.is_empty()
}

/// A package's targets: its program, its library, or both.
fn targets(p: &PackageInfo) -> Vec<Target> {
    let mut out = Vec::new();
    if p.lib.is_some() {
        out.push(Target::Lib);
    }
    if p.bin.is_some() {
        out.push(Target::Bin);
    }
    out
}

/// Loads `target` of package `index` with its dependencies.
fn load(project: &Project, index: usize, target: Target) -> Result<Program, ExitCode> {
    let specs = project.crates(index, target).map_err(|e| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    })?;
    let mut crates: Vec<sources::Crate> = specs
        .into_iter()
        .map(|s| sources::Crate {
            name: s.name,
            root: s.root,
            dir: s.dir,
            deps: s.deps,
            text: s.text,
            modules: s.modules,
            shared: s.shared,
        })
        .collect();
    // An editor plugin (`[editor]`) gets the `editor` library, as the
    // editor's app builds it.
    if project.packages[index].manifest.editor.is_some() {
        sources::add_editor_library(&mut crates);
    }
    Ok(sources::load(&crates, &Disk))
}

/// Loads and compiles a target, to run in its sandbox with the options
/// `sandbox`, printing its diagnostics.
pub(crate) fn compile(
    project: &Project,
    index: usize,
    target: Target,
    sandbox: &crate::SandboxArgs,
) -> Result<(Program, oxeon_compiler::Compiled), ExitCode> {
    compile_for(project, index, target, sandbox, false, false, None)
}

/// What a package's `target` is compiled as, and with what besides the
/// language's prelude: a mod's (`[package] kind = "mod"`) reaches the
/// game, not the system, with Bevy's types and the game's ([`mod_prelude`]),
/// an editor plugin's (a mod with `[editor]`) with the editor app's;
/// a game's (`[game]`) has Bevy's types and built-ins bound, and reaches
/// the system through its `[sandbox]`, and its program is the game's root
/// module, with `plugin(app)`.
fn compiler_target(
    package: &PackageInfo,
    target: Target,
    bindings: Option<&Path>,
    note: bool,
) -> Result<(oxeon_compiler::Target, String), String> {
    Ok(if is_mod(package) && package.manifest.editor.is_some() {
        // An editor plugin's host is the editor's app: its bindings, never
        // a game's.
        if bindings.is_some() {
            return Err(format!(
                "`--bindings` doesn't apply to `{}`: an editor plugin (`[editor]`) is checked with the editor's bindings",
                package.name
            ));
        }
        (
            oxeon_compiler::Target::Mod,
            oxeon_compiler::editor_prelude(),
        )
    } else if is_mod(package) {
        (
            oxeon_compiler::Target::Mod,
            mod_prelude(&package.dir, bindings, note)?,
        )
    } else if package.game().is_some() {
        // (Its library too has Bevy's types, for the game's code it holds.)
        let compiler_target = match target {
            Target::Bin => oxeon_compiler::Target::Game,
            Target::Lib => oxeon_compiler::Target::Program,
        };
        (compiler_target, oxeon_compiler::game_prelude())
    } else {
        (oxeon_compiler::Target::Program, String::new())
    })
}

/// Whether package `p` is a mod (`[package] kind = "mod"`).
fn is_mod(p: &PackageInfo) -> bool {
    p.manifest
        .package
        .as_ref()
        .is_some_and(|p| p.kind == oxeon_package::Kind::Mod)
}

/// A mod package's host prelude: Bevy's types, then the game's from
/// `bindings`, or else from the bindings file the game writes
/// (`oxeon-bindings.ox`) in the package's folder or the one above it, as
/// the language server finds a mod package's ([`oxeon_package::package_bindings`]),
/// with a note naming it if `note`. Without one, Bevy's built-ins, as a
/// game's own code has them.
fn mod_prelude(dir: &Path, bindings: Option<&Path>, note: bool) -> Result<String, String> {
    let found = || {
        let path = oxeon_package::package_bindings(dir)?;
        if note {
            eprintln!("note: using bindings from {}", path.display());
        }
        Some(path)
    };
    let Some(path) = bindings.map(Path::to_path_buf).or_else(found) else {
        return Ok(oxeon_compiler::game_prelude());
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    Ok(format!("{}{text}", oxeon_compiler::bevy_prelude()))
}

/// [`compile`], for tests with `test`, or for `oxeon check` with `check`
/// (the `#[cfg(test)]` code is checked too); a mod with the game's
/// `bindings`, if given.
fn compile_for(
    project: &Project,
    index: usize,
    target: Target,
    sandbox: &crate::SandboxArgs,
    test: bool,
    check: bool,
    bindings: Option<&Path>,
) -> Result<(Program, oxeon_compiler::Compiled), ExitCode> {
    let program = load(project, index, target)?;
    // A program with unlimited fuel (its `[sandbox]`'s, or `--fuel`) runs
    // for long: its memory is reused when freed (the free-list allocator).
    // Its memory may grow to its `max_memory`. (A sandbox with errors is
    // reported where it's used.)
    let (table, manifest_path) = sandbox_table(project, index);
    let config = crate::sandbox_from(table, Some(&manifest_path), sandbox)
        .map(|(c, _)| c)
        .unwrap_or_default();
    let options = crate::program_options(&config, &project.experimental(index));
    let (compiler_target, prelude) =
        compiler_target(&project.packages[index], target, bindings, true).map_err(|message| {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        })?;
    let options = oxeon_compiler::Options {
        target: compiler_target,
        root: Some(project.root.clone()),
        // (A game's module is called as a mod's is, its memory per call
        // made afresh.)
        free_list: target == Target::Bin
            && options.free_list
            && compiler_target != oxeon_compiler::Target::Game,
        test,
        // `[profile] overflow-checks`: the package's, or its workspace's.
        overflow_wraps: !project.packages[index]
            .manifest
            .profile
            .overflow_checks
            .or(project.manifest.profile.overflow_checks)
            .unwrap_or(true),
        ..options
    };
    let compiled = if check {
        oxeon_compiler::check_program_with(&program, &prelude, &options)
    } else {
        oxeon_compiler::compile_program_with(&program, &prelude, &options)
    };
    // What Cargo's summary calls it: `` `app` (bin "app") ``, `` `app`
    // (lib test) ``.
    let name = project.packages[index]
        .manifest
        .package
        .as_ref()
        .map_or("", |p| p.name.as_str());
    let kind = match target {
        Target::Bin => format!("bin \"{name}\""),
        Target::Lib => "lib".to_owned(),
    };
    let unit = format!("`{name}` ({kind}{})", if test { " test" } else { "" });
    match compiled {
        Ok(compiled) => {
            crate::print_program_diagnostics_for(&program, &compiled.warnings, Some(&unit));
            Ok((program, compiled))
        }
        Err(errors) => Err(crate::report_program_for(&program, &errors, Some(&unit))),
    }
}

/// `oxeon check` in a project.
pub fn check(package: Option<&str>) -> ExitCode {
    let project = match find() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let selected = match selected(&project, package) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let ok = compile_all(&project, selected, "Checking", true, None, |_, _| true);
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// `oxeon build` in a project: each program becomes an executable,
/// `target/<name>` (for another platform, `target/<triple>/<name>`; or
/// with `wasm`, its module, `target/<name>.wasm`), on `oxeon-standalone`;
/// each game too, on `oxeon-game`; each mod becomes the module a game loads,
/// `target/<name>.wasm`, with the game's `bindings` (or those found by
/// [`mod_prelude`]); libraries are checked.
pub fn build(
    package: Option<&str>,
    bindings: Option<&Path>,
    wasm: bool,
    runner: Option<&Path>,
    target: Option<&str>,
) -> ExitCode {
    let target = match target.map(crate::standalone::Target::parse).transpose() {
        Ok(t) => t,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let project = match find() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let given_runner = runner;
    // Programs' runner, found for the first program: a project of games
    // needs none.
    let mut runner: Option<crate::standalone::Runner> = None;
    let mut noted = false;
    let selected = match selected(&project, package) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let target_dir = project.target_dir();
    let ok = compile_all(
        &project,
        selected,
        "Compiling",
        false,
        bindings,
        |p, compiled| {
            let index = project.package(&p.name).expect("a package of the project");
            // For a mod, the shared names a game must allow for it.
            let mut sharing = Vec::new();
            let written = if is_mod(p) {
                sharing = oxeon_compiler::used_shared(compiled);
                // The module the game loads, with its dependencies' code, and
                // the game's types it was compiled with.
                let prelude = match compiler_target(p, Target::Lib, bindings, false) {
                    Ok((_, prelude)) => prelude,
                    Err(message) => {
                        eprintln!("error: {message}");
                        return false;
                    }
                };
                let out = target_dir.join(format!("{}.wasm", p.name));
                std::fs::create_dir_all(&target_dir)
                    .and_then(|()| {
                        std::fs::write(&out, oxeon_compiler::metadata::embed(compiled, &prelude))
                    })
                    .map(|()| out)
                    .map_err(|e| format!("could not write `{}`: {e}", target_dir.display()))
            } else if p.game().is_some() {
                crate::game::build(&project, index, compiled, wasm, given_runner, target)
            } else if wasm {
                let out = target_dir.join(format!("{}.wasm", p.name));
                std::fs::create_dir_all(&target_dir)
                    .and_then(|()| {
                        std::fs::write(&out, oxeon_compiler::metadata::embed(compiled, ""))
                    })
                    .map(|()| out)
                    .map_err(|e| format!("could not write `{}`: {e}", target_dir.display()))
            } else {
                let payload =
                    match payload_of(&project, index, compiled, &Default::default(), target) {
                        Ok(payload) => payload,
                        Err(message) => {
                            eprintln!("error: {message}");
                            return false;
                        }
                    };
                // A program with host extensions goes on a runner with them.
                let with_extensions = if p.extensions.is_empty() {
                    None
                } else {
                    match extension_runner(&project, p, given_runner, target) {
                        Ok(r) => Some(r),
                        Err(message) => {
                            eprintln!("error: {message}");
                            return false;
                        }
                    }
                };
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
                if with_extensions.is_none() && runner.is_none() {
                    match crate::standalone::find_runner(given_runner, target) {
                        Ok(r) => runner = Some(r),
                        Err(message) => {
                            eprintln!("error: {message}");
                            return false;
                        }
                    }
                }
                let runner = with_extensions
                    .as_ref()
                    .or(runner.as_ref())
                    .expect("a runner for executables");
                if matches!(runner, crate::standalone::Runner::Oxeon(_)) && !noted {
                    eprintln!("{}", crate::standalone::NO_RUNNER);
                    noted = true;
                }
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("could not write `{}`: {e}", dir.display()))
                    .and_then(|()| crate::standalone::write(&out, runner, payload, target))
                    .map(|()| out)
            };
            match written {
                Ok(out) => {
                    eprintln!("{:>12} {}", "Wrote", shown(&out));
                    if !sharing.is_empty() {
                        let names: Vec<String> =
                            sharing.iter().map(|n| format!("\"{n}\".into()")).collect();
                        eprintln!(
                            "note: it shares its dependencies' types with the mods depending on them; a game loading it allows that with `OxeonPlugin {{ precompiled_shared: vec![{}], .. }}`",
                            names.join(", ")
                        );
                    }
                    true
                }
                Err(message) => {
                    eprintln!("error: {message}");
                    false
                }
            }
        },
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// The executable's payload for package `index`'s program `compiled`, with
/// its sandbox and the options `sandbox`, for `target` (or this platform);
/// its code is compiled when it's written.
pub(crate) fn payload_of(
    project: &Project,
    index: usize,
    compiled: &oxeon_compiler::Compiled,
    sandbox: &crate::SandboxArgs,
    target: Option<crate::standalone::Target>,
) -> Result<oxeon_standalone::Payload, String> {
    let p = &project.packages[index];
    let (table, manifest_path) = sandbox_table(project, index);
    let (config, _) = crate::sandbox_from(table, Some(&manifest_path), sandbox)?;
    let grants = crate::grants_from(table, sandbox);
    crate::check_extension_grants(&grants, &p.extensions)
        .map_err(|e| format!("`{}`: {e}", shown(&manifest_path)))?;
    Ok(oxeon_standalone::Payload {
        built_by: env!("CARGO_PKG_VERSION").to_owned(),
        platform: target.map_or_else(oxeon_standalone::platform, |t| t.platform.to_owned()),
        name: p.name.clone(),
        wasm: compiled.wasm.clone(),
        code: Vec::new(),
        config,
        log_sites: compiled.log_sites.clone(),
        grants,
        frames: frames_of(p, compiled)?,
        bundle: bundle_of(project, index)?,
        extensions: crate::ext_runner::listed(&p.extensions),
        tests: None,
        game: None,
    })
}

/// The runner for package `p`'s host extensions: `given` (`--runner`), or
/// the one `oxeon` builds for them, which is for this platform only. It
/// must have each extension, at the version the program was compiled with.
fn extension_runner(
    project: &Project,
    p: &oxeon_package::PackageInfo,
    given: Option<&Path>,
    target: Option<crate::standalone::Target>,
) -> Result<crate::standalone::Runner, String> {
    let runner = match given {
        Some(path) => crate::standalone::find_runner(Some(path), target)?,
        None => {
            if let Some(t) = target.filter(|t| t.foreign()) {
                return Err(format!(
                    "`{}` uses host extensions, and `oxeon` builds a runner with them only for this platform: give one for `{}` with `--runner` (`oxeon build` on {} builds it, into `~/.oxeon/runners/ext/cargo/runner/`)",
                    p.name, t.triple, t.platform
                ));
            }
            let home = trusted_home(project)?;
            check_approved(&home, p)?;
            let path = crate::ext_runner::build(&home, &p.extensions)?;
            crate::standalone::find_runner(Some(&path), None)?
        }
    };
    let bytes = std::fs::read(runner.path())
        .map_err(|e| format!("could not read `{}`: {e}", runner.path().display()))?;
    let has = oxeon_standalone::runner_extensions(&bytes).unwrap_or_default();
    for (name, version) in crate::ext_runner::listed(&p.extensions) {
        if !has.contains(&(name.clone(), version.clone())) {
            let list: Vec<String> = has.iter().map(|(n, v)| format!("{n} {v}")).collect();
            return Err(format!(
                "the runner `{}` doesn't have the host extension `{name}` {version}, which `{}` uses (it has {})",
                runner.path().display(),
                p.name,
                if list.is_empty() {
                    "none".to_owned()
                } else {
                    list.join(", ")
                }
            ));
        }
    }
    Ok(runner)
}

/// `oxeon run` for a program with host extensions, which `oxeon` can't run
/// itself (their code isn't in it): built onto its runner, as `oxeon build`
/// does, into `target/run/`, and run there with `args`, as `cargo run`
/// does. Its `[sandbox]` folders are found from the current folder, as the
/// executable finds them.
fn run_built(
    project: &Project,
    index: usize,
    compiled: &oxeon_compiler::Compiled,
    sandbox: &crate::SandboxArgs,
    frames: &crate::FrameArgs,
    args: &[String],
) -> Result<ExitCode, String> {
    let p = &project.packages[index];
    let mut payload = payload_of(project, index, compiled, sandbox, None)?;
    if let Some(f) = &mut payload.frames {
        f.fps = frames.fps.or(f.fps);
        f.count = frames.frames.or(f.count);
    }
    let runner = extension_runner(project, p, None, None)?;
    let dir = project.target_dir().join("run");
    let out = dir.join(format!("{}{}", p.name, std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not write `{}`: {e}", dir.display()))?;
    crate::standalone::write(&out, &runner, payload, None)?;
    eprintln!("{:>12} `{}`", "Running", shown(&out));
    let status = std::process::Command::new(&out)
        .args(args)
        .status()
        .map_err(|e| format!("could not run `{}`: {e}", out.display()))?;
    Ok(match status.code() {
        Some(code) => ExitCode::from(code as u8),
        None => ExitCode::FAILURE,
    })
}

/// `oxeon test` for a package with host extensions, which `oxeon` can't
/// run itself: its `target`'s tests, `compiled`, become a test executable
/// on its runner, `target/test/<name>` (`<name>-lib` for its library's), as
/// `cargo test` builds a test binary, run with the filter and the options.
/// Whether they passed.
#[allow(clippy::too_many_arguments)]
fn test_built(
    project: &Project,
    index: usize,
    target: Target,
    root: &Path,
    compiled: &oxeon_compiler::Compiled,
    sandbox: &crate::SandboxArgs,
    filter: Option<&str>,
    args: &crate::test::TestArgs,
) -> Result<bool, String> {
    let p = &project.packages[index];
    let mut payload = payload_of(project, index, compiled, sandbox, None)?;
    payload.frames = None;
    payload.tests = Some(oxeon_standalone::TestSuite {
        label: shown(root),
        tests: crate::test::tests_of(compiled),
    });
    let runner = extension_runner(project, p, None, None)?;
    let dir = project.target_dir().join("test");
    let name = match target {
        Target::Bin => p.name.clone(),
        Target::Lib => format!("{}-lib", p.name),
    };
    let out = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not write `{}`: {e}", dir.display()))?;
    crate::standalone::write(&out, &runner, payload, None)?;
    let mut command = std::process::Command::new(&out);
    command.args(filter);
    for (on, flag) in [
        (args.ignored, "--ignored"),
        (args.include_ignored, "--include-ignored"),
        (args.exact, "--exact"),
        (args.nocapture, "--nocapture"),
    ] {
        if on {
            command.arg(flag);
        }
    }
    let status = command
        .status()
        .map_err(|e| format!("could not run `{}`: {e}", out.display()))?;
    match status.code() {
        Some(0) => Ok(true),
        Some(101) => Ok(false),
        _ => Err(format!("the test executable `{}` failed", shown(&out))),
    }
}

/// The files package `index` bundles (`[package] include`), from its folder.
fn bundle_of(project: &Project, index: usize) -> Result<oxeon_standalone::Bundle, String> {
    let package = &project.packages[index];
    let include = package
        .manifest
        .package
        .as_ref()
        .map_or(&[][..], |p| p.include.as_slice());
    // From the package's own folder, even when its `[sandbox]` is the
    // workspace's.
    let manifest_path = package.manifest_path();
    let root = manifest_path.parent().unwrap_or(Path::new("."));
    oxeon_standalone::collect_bundle(root, include)
}

/// Package `index`'s bundled files, unpacked for a run and added to `os`
/// as its executable will have them (read-only, by their folders): kept
/// while the run lasts.
pub(crate) fn bundled(
    project: &Project,
    index: usize,
    os: &mut oxeon_runtime::OsGrants,
) -> Result<Option<oxeon_standalone::Extracted>, String> {
    let extracted = oxeon_standalone::Extracted::new(&bundle_of(project, index)?)?;
    if let Some(e) = &extracted {
        e.grant(os)?;
    }
    Ok(extracted)
}

/// `oxeon run` in a project: compiles its program and calls `main` in the
/// sandbox its `[sandbox]` (and the options) describe.
pub fn run(
    package: Option<&str>,
    sandbox: &crate::SandboxArgs,
    frames: &crate::FrameArgs,
    program_args: &[String],
) -> ExitCode {
    let project = match find() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let selected = match selected(&project, package) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let programs: Vec<usize> = selected
        .into_iter()
        .filter(|&i| project.packages[i].bin.is_some())
        .collect();
    let index = match programs[..] {
        [i] => i,
        [] => {
            eprintln!("error: there's no program to run (a `src/main.ox`)");
            return ExitCode::FAILURE;
        }
        _ => {
            let names: Vec<&str> = programs
                .iter()
                .map(|&i| project.packages[i].name.as_str())
                .collect();
            eprintln!(
                "error: which program? Choose one with `-p`: {}",
                names.join(", ")
            );
            return ExitCode::FAILURE;
        }
    };
    let Ok((_, compiled)) = compile(&project, index, Target::Bin, sandbox) else {
        return ExitCode::FAILURE;
    };
    if project.packages[index].game().is_some() {
        return crate::game::run(&project, index, compiled, sandbox, program_args);
    }
    if !project.packages[index].extensions.is_empty() {
        return match run_built(&project, index, &compiled, sandbox, frames, program_args) {
            Ok(code) => code,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        };
    }
    let (table, manifest_path) = sandbox_table(&project, index);
    let (config, _) = match crate::sandbox_from(table, Some(&manifest_path), sandbox) {
        Ok(c) => c,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    if sandbox.stats {
        crate::print_settings(&config, Some(&manifest_path));
    }
    let grants = crate::grants_from(table, sandbox);
    if let Err(message) = crate::check_extension_grants(&grants, &[]) {
        eprintln!("error: `{}`: {message}", shown(&manifest_path));
        return ExitCode::FAILURE;
    }
    let base = manifest_path
        .parent()
        .map_or_else(|| std::path::PathBuf::from("."), |p| p.to_path_buf());
    let mut os = match grants.os_grants(&project.packages[index].name, program_args, &base) {
        Ok(os) => os,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    // Its bundled files, as the executable will have them.
    let _bundle = match bundled(&project, index, &mut os) {
        Ok(b) => b,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    // Its `[run]`, with the options' rate and count instead of its own.
    let run = project.packages[index].manifest.run.as_ref();
    if let Err(message) = frames_of(&project.packages[index], &compiled) {
        eprintln!("error: {message}");
        return ExitCode::FAILURE;
    }
    let frames = crate::FrameArgs {
        frames: frames.frames.or(run.and_then(|r| r.frames)),
        fps: frames.fps.or(run.and_then(|r| r.fps)),
        always: run.is_some(),
    };
    match crate::run(
        &compiled,
        run.map_or("main", |r| r.function()),
        &[],
        config,
        Some(&os),
        sandbox.stats,
        &frames,
    ) {
        Ok(_) => ExitCode::SUCCESS,
        Err(stop) => stop.report("error: ", 1),
    }
}

/// Package `p`'s `[run]`, for its program `compiled`: its function, which
/// takes nothing or the frame number.
fn frames_of(
    p: &oxeon_package::PackageInfo,
    compiled: &oxeon_compiler::Compiled,
) -> Result<Option<oxeon_standalone::Frames>, String> {
    let Some(run) = &p.manifest.run else {
        return Ok(None);
    };
    let name = run.function();
    let Some(f) = compiled.functions.iter().find(|f| f.name == name) else {
        return Err(format!(
            "`{}`: `[run] function` is `{name}`, which isn't a compiled function of its program",
            shown(&p.manifest_path())
        ));
    };
    let frame_param = match &f.params[..] {
        [] => None,
        [ty] if crate::is_integer(ty) => Some(ty.clone()),
        _ => {
            return Err(format!(
                "`{}`: `[run] function` `{name}` takes ({}): a frame's function takes nothing, or the frame number (an integer)",
                shown(&p.manifest_path()),
                f.params.join(", ")
            ));
        }
    };
    Ok(Some(oxeon_standalone::Frames {
        function: name.to_owned(),
        frame_param,
        fps: run.fps,
        count: run.frames,
    }))
}

/// Package `index`'s `[sandbox]`, or the workspace's if it has none, and
/// the file it's in.
pub(crate) fn sandbox_table(project: &Project, index: usize) -> (&oxeon_package::Sandbox, PathBuf) {
    let p = &project.packages[index];
    if p.manifest.sandbox != Default::default() {
        (&p.manifest.sandbox, p.manifest_path())
    } else {
        (
            &project.manifest.sandbox,
            oxeon_package::manifest_in(&project.root)
                .ok()
                .flatten()
                .unwrap_or_else(|| project.root.join(oxeon_package::MANIFEST)),
        )
    }
}

/// `oxeon fmt` in a project: every `.ox` file in its packages' `src`.
pub fn fmt(check: bool) -> ExitCode {
    let project = match find() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let mut files = Vec::new();
    for p in project.own() {
        ox_files(&p.dir.join("src"), &mut files);
    }
    files.sort();
    let files: Vec<PathBuf> = files.iter().map(|f| PathBuf::from(shown(f))).collect();
    crate::fmt(&files, check)
}

pub(crate) fn ox_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            ox_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "ox") {
            out.push(path);
        }
    }
}

/// A path relative to the current folder when it's inside it.
pub(crate) fn shown(path: &Path) -> String {
    let cwd = std::env::current_dir()
        .and_then(oxeon_package::canonical)
        .unwrap_or_default();
    path.strip_prefix(&cwd)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// `oxeon test` in a project: each selected package's library and program,
/// compiled for tests, run with `filter` in the package's sandbox.
pub fn test(
    package: Option<&str>,
    filter: Option<&str>,
    args: &crate::test::TestArgs,
    sandbox: &crate::SandboxArgs,
) -> ExitCode {
    let project = match find() {
        Ok(p) => p,
        Err(code) => return code,
    };
    let selected = match selected(&project, package) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let mut failed = false;
    for index in selected {
        let p = &project.packages[index];
        for target in targets(p) {
            let root = match target {
                Target::Lib => p.lib.clone(),
                Target::Bin => p.bin.clone(),
            }
            .expect("a package's targets have files");
            let Ok((_, compiled)) =
                compile_for(&project, index, target, sandbox, true, false, None)
            else {
                return ExitCode::FAILURE;
            };
            // With host extensions: a test executable on their runner.
            if !p.extensions.is_empty() {
                match test_built(
                    &project, index, target, &root, &compiled, sandbox, filter, args,
                ) {
                    Ok(passed) => failed |= !passed,
                    Err(message) => {
                        eprintln!("error: {message}");
                        return ExitCode::FAILURE;
                    }
                }
                continue;
            }
            let (table, manifest_path) = sandbox_table(&project, index);
            let (config, _) = match crate::sandbox_from(table, Some(&manifest_path), sandbox) {
                Ok(c) => c,
                Err(message) => {
                    eprintln!("error: {message}");
                    return ExitCode::FAILURE;
                }
            };
            let base = manifest_path
                .parent()
                .map_or_else(|| std::path::PathBuf::from("."), |p| p.to_path_buf());
            let grants = crate::grants_from(table, sandbox);
            if let Err(message) = crate::check_extension_grants(&grants, &[]) {
                eprintln!("error: `{}`: {message}", shown(&manifest_path));
                return ExitCode::FAILURE;
            }
            let mut os = match grants.os_grants(&p.name, &[], &base) {
                Ok(os) => os,
                Err(message) => {
                    eprintln!("error: {message}");
                    return ExitCode::FAILURE;
                }
            };
            let _bundle = match bundled(&project, index, &mut os) {
                Ok(b) => b,
                Err(message) => {
                    eprintln!("error: {message}");
                    return ExitCode::FAILURE;
                }
            };
            match crate::test::run(&shown(&root), &compiled, config, &os, filter, args) {
                Ok(counts) => failed |= counts.failed > 0,
                Err(message) => {
                    eprintln!("error: {message}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    if failed {
        ExitCode::from(101)
    } else {
        ExitCode::SUCCESS
    }
}
