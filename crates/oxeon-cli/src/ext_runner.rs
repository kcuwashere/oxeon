//! Runners with host extensions (docs/PROGRAMS.md, section 7): a package
//! whose `[extensions]` names some runs on a runner that has their code. It
//! is a Rust program, `oxeon_standalone::main_with` and the extension
//! crates, which `oxeon` writes into `$OXEON_HOME/runners/ext/<hash>/`
//! and builds with Cargo there, outside the package: a package writes its
//! own folder (`target/` included), so a crate or build output in it could
//! run its code beside the extensions the user approved.

use std::path::{Path, PathBuf};
use std::process::Command;

use oxeon_package::ExtensionInfo;
use sha2::{Digest, Sha256};

/// The profile runners are built with: the workspace's `runner` profile,
/// small and with no measured cost (see the workspace's `Cargo.toml`).
const PROFILE: &str = "[profile.runner]
inherits = \"release\"
opt-level = \"s\"
lto = \"fat\"
codegen-units = 1
strip = \"symbols\"
";

/// The extensions, by name and version, as a runner and a payload list them.
pub fn listed(extensions: &[ExtensionInfo]) -> Vec<(String, String)> {
    extensions
        .iter()
        .map(|e| (e.name.clone(), e.version.clone()))
        .collect()
}

/// The runner for `extensions` (a package's, in order of name), built in
/// `home` (`$OXEON_HOME`, outside the package): its file. Cargo runs each
/// time, which does nothing when nothing changed.
pub fn build(home: &Path, extensions: &[ExtensionInfo]) -> Result<PathBuf, String> {
    let source = std::env::var_os("OXEON_RUNNER_SOURCE").map(PathBuf::from);
    let key = key(extensions, source.as_deref());
    let name = format!("oxeon-runner-{key}");
    let runners = home.join("runners").join("ext");
    let dir = runners.join(&key);
    let files = [
        (
            "Cargo.toml",
            manifest(&name, extensions, source.as_deref())?,
        ),
        ("main.rs", main_rs(extensions)),
    ];
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not write `{}`: {e}", dir.display()))?;
    // Built against a checkout, it has the versions the checkout is tested
    // with, as they are now (copied when they change, so that Cargo
    // doesn't look them up again on every run).
    let mut copied = false;
    if let Some(source) = &source
        && let Ok(lock) = std::fs::read(source.join("Cargo.lock"))
        && std::fs::read(dir.join("source.lock")).ok() != Some(lock.clone())
    {
        let _ = std::fs::write(dir.join("Cargo.lock"), &lock);
        let _ = std::fs::write(dir.join("source.lock"), &lock);
        copied = true;
    }
    // The crates it was built with stay those of its lock file once it has
    // one: `--locked`, unless an extension is a `path` one, whose crate
    // (and its dependencies) can change under the same runner (and not
    // when the lock was just copied from the checkout, which lacks the
    // runner's own crate).
    let locked =
        !copied && dir.join("Cargo.lock").is_file() && extensions.iter().all(|e| e.git.is_some());
    for (file, text) in files {
        let path = dir.join(file);
        // Written only when it changes: Cargo rebuilds what's newer.
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text)
                .map_err(|e| format!("could not write `{}`: {e}", path.display()))?;
        }
    }
    let build_dir = match std::env::var_os("OXEON_RUNNER_TARGET_DIR") {
        Some(d) => std::path::absolute(d).map_err(|e| format!("`OXEON_RUNNER_TARGET_DIR`: {e}"))?,
        None => runners.join("cargo"),
    };
    // Cargo runs in `$OXEON_HOME`, never in the package: Cargo reads
    // `.cargo/config.toml` (a linker, a `rustc` wrapper) and rustup
    // `rust-toolchain.toml` (a toolchain's path) from the folder it runs
    // in and those above, and the package writes its own folder. Its code
    // that's built is the extensions', which the user approved. The
    // manifest turns off every target Cargo would find by itself
    // (`build.rs`, `src/bin/`, `tests/`, ..): the runner is `main.rs` only.
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    // `runner` unless `OXEON_RUNNER_PROFILE` says (`dev` builds sooner).
    let profile = std::env::var("OXEON_RUNNER_PROFILE")
        .ok()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "runner".to_owned());
    let shown: Vec<String> = extensions
        .iter()
        .map(|e| {
            format!(
                "{} {} ({})",
                e.name,
                oxeon_package::extension::plain(&e.version),
                e.origin()
            )
        })
        .collect();
    eprintln!(
        "{:>12} the runner for the host extensions {}",
        "Building",
        shown.join(", ")
    );
    let status = Command::new(&cargo)
        .args(["build", "--profile", &profile, "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&build_dir)
        .args(locked.then_some("--locked"))
        .current_dir(home)
        .status()
        .map_err(|e| {
            format!(
                "could not run `{}` to build the runner for the host extensions: {e} (a package with extensions needs Rust: https://rustup.rs)",
                Path::new(&cargo).display()
            )
        })?;
    if !status.success() {
        return Err(format!(
            "the runner for the host extensions didn't build (Cargo's messages are above): its crate is `{}`",
            dir.display()
        ));
    }
    // Cargo's folder for the profile (`dev`'s is `debug`).
    let out = if profile == "dev" { "debug" } else { &profile };
    Ok(build_dir
        .join(out)
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
}

/// What names a runner: `oxeon`'s version and each extension's name,
/// crate, version and folder, and the source it's built against.
fn key(extensions: &[ExtensionInfo], source: Option<&Path>) -> String {
    let mut text = format!("oxeon {}\n", env!("CARGO_PKG_VERSION"));
    if let Some(source) = source {
        text.push_str(&format!("source {}\n", source.display()));
    }
    for e in extensions {
        text.push_str(&format!(
            "{} {} {} {}\n",
            e.name,
            e.crate_name,
            e.version,
            e.dir.display()
        ));
    }
    let digest = Sha256::digest(text.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// A string in TOML.
fn toml_str(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

/// The runner crate's `Cargo.toml`: `oxeon-standalone` of this version, from
/// crates.io or (with `OXEON_RUNNER_SOURCE`) from a checkout of Oxeon, and
/// each extension crate from its folder.
fn manifest(
    name: &str,
    extensions: &[ExtensionInfo],
    source: Option<&Path>,
) -> Result<String, String> {
    let mut out = format!(
        "# Written by oxeon: a runner with the host extensions a package uses.\n[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\nbuild = false\nautobins = false\nautoexamples = false\nautotests = false\nautobenches = false\nautolib = false\n\n[[bin]]\nname = \"{name}\"\npath = \"main.rs\"\n\n[dependencies]\noxeon-standalone = \"={}\"\n",
        env!("CARGO_PKG_VERSION")
    );
    for e in extensions {
        out.push_str(&format!(
            "{} = {{ path = {} }}\n",
            e.crate_name,
            toml_str(&e.dir.to_string_lossy())
        ));
    }
    // Its own workspace, even inside another.
    out.push_str("\n[workspace]\n\n");
    out.push_str(PROFILE);
    if let Some(source) = source {
        out.push_str("\n[patch.crates-io]\n");
        for (krate, dir) in oxeon_crates(source)? {
            out.push_str(&format!(
                "{krate} = {{ path = {} }}\n",
                toml_str(&dir.to_string_lossy())
            ));
        }
    }
    Ok(out)
}

/// The crates of the checkout of Oxeon at `source` that a runner is built
/// from: `oxeon-standalone`, `oxeon-host`, and the Oxeon crates they
/// depend on, each with its folder.
fn oxeon_crates(source: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let crates = source.join("crates");
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut todo = vec!["oxeon-standalone".to_owned(), "oxeon-host".to_owned()];
    while let Some(krate) = todo.pop() {
        if out.iter().any(|(k, _)| *k == krate) {
            continue;
        }
        let dir = crates.join(&krate);
        let path = dir.join("Cargo.toml");
        let text = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "`OXEON_RUNNER_SOURCE`: could not read `{}`: {e}",
                path.display()
            )
        })?;
        let toml: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| format!("`{}`: {}", path.display(), e.message()))?;
        if let Some(deps) = toml.get("dependencies").and_then(|d| d.as_table()) {
            todo.extend(deps.keys().filter(|k| k.starts_with("oxeon-")).cloned());
        }
        out.push((krate, dir));
    }
    out.sort();
    Ok(out)
}

/// The runner's `main`: `main_with` its extensions, and the line that
/// lists them in its file.
fn main_rs(extensions: &[ExtensionInfo]) -> String {
    let made: Vec<String> = extensions
        .iter()
        .map(|e| {
            format!(
                "        Arc::new({}::extension()) as Arc<dyn Extension>,\n",
                e.crate_name.replace('-', "_")
            )
        })
        .collect();
    let line = oxeon_standalone::extensions_line(&listed(extensions));
    format!(
        "//! Written by oxeon: a runner with the host extensions a package uses.\n\nuse std::sync::Arc;\n\nuse oxeon_standalone::oxeon_host::Extension;\n\nfn main() -> std::process::ExitCode {{\n    oxeon_standalone::main_with(\n        vec![\n{}        ],\n        {:?},\n    )\n}}\n",
        made.concat(),
        line
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext(name: &str, version: &str) -> ExtensionInfo {
        ExtensionInfo {
            name: name.to_owned(),
            crate_name: format!("oxeon-ext-{name}"),
            version: version.to_owned(),
            dir: PathBuf::from(format!("/src/{name}")),
            git: None,
        }
    }

    #[test]
    fn runner_crates() {
        let exts = [ext("sqlite", "0.1.0"), ext("test", "0.2.0")];
        let main = main_rs(&exts);
        assert!(main.contains("Arc::new(oxeon_ext_sqlite::extension()) as Arc<dyn Extension>,"));
        assert!(main.contains("\"OXEON-RUNNER-EXTENSIONS sqlite 0.1.0, test 0.2.0\\n\""));
        let m = manifest("oxeon-runner-x", &exts, None).unwrap();
        assert!(
            m.contains("oxeon-ext-sqlite = { path = \"/src/sqlite\" }"),
            "{m}"
        );
        assert!(m.contains(&format!(
            "oxeon-standalone = \"={}\"",
            env!("CARGO_PKG_VERSION")
        )));
        assert!(m.contains("[workspace]") && !m.contains("[patch"), "{m}");
        let _: toml::Table = m.parse().unwrap();
        // Built against this checkout: its crates, patched in.
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let m = manifest("oxeon-runner-x", &exts, Some(&here)).unwrap();
        let toml: toml::Table = m.parse().unwrap();
        let patched = toml["patch"]["crates-io"].as_table().unwrap();
        for krate in ["oxeon-standalone", "oxeon-host", "oxeon-runtime"] {
            assert!(patched.contains_key(krate), "{m}");
        }
        assert!(!patched.contains_key("oxeon-compiler"), "{m}");
        // Another extension's version is another runner.
        assert_ne!(key(&exts, None), key(&[ext("sqlite", "0.1.1")], None));
        assert_eq!(key(&exts, None), key(&exts, None));
    }
}
