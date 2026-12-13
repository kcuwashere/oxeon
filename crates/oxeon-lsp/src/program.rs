//! Documents that are part of a program of several files: a package's
//! (`Oxeon.toml`, `src/main.ox` or `src/lib.ox`, `mod name;`, path
//! dependencies), or a mod that declares `mod name;`.
//!
//! Such a document is analyzed with the whole program, laid out so that
//! each file is in one piece ([`Layout::Contiguous`]): the document is a
//! window of the program's text, and results in other files are turned into
//! locations in them. Open documents are read from the editor, the rest
//! from disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lsp_types::Uri;
use oxeon_compiler::Target;
use oxeon_compiler::sources::{self, Files, Layout, Program};
use oxeon_diagnostics::Diagnostic;

use crate::navigation::ProgramFile;

/// A document's program: its text (then the prelude), where each file is.
#[derive(Debug, Clone)]
pub struct View {
    /// The program's text, then the prelude.
    pub full: String,
    /// Where the document is.
    pub start: u32,
    /// The program's own text (before the prelude).
    pub own_len: u32,
    /// The other files.
    pub files: Vec<ProgramFile>,
    /// Problems loading it (a missing module's file), in the program's text.
    pub load_errors: Vec<Diagnostic>,
    /// Every file of the program, the document's included.
    pub paths: Vec<PathBuf>,
    /// Experimental features its packages enable in `Oxeon.toml`.
    pub experimental: Vec<String>,
    /// A mod (`[package] kind = "mod"`, or a game's mod), which can't
    /// reach the operating system, or a program.
    pub target: Target,
}

/// Open documents' text, over the files on disk.
struct Overlay<'a>(&'a HashMap<PathBuf, String>);

impl Files for Overlay<'_> {
    fn read(&self, path: &Path) -> Option<String> {
        let key = oxeon_package::canonical(path).unwrap_or_else(|_| path.to_owned());
        self.0
            .get(&key)
            .cloned()
            .or_else(|| std::fs::read_to_string(path).ok())
    }
    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }
}

/// The program the document at `path` (with `text`) is part of, if any.
/// `mod_prelude` is what a mod is compiled with (Bevy's types and the
/// game's), and whether the game's bindings were found (so it's a game's
/// mod); a package gets the core prelude.
pub fn view(
    path: &Path,
    text: &str,
    open: &HashMap<PathBuf, String>,
    mod_prelude: impl FnOnce() -> (String, bool),
) -> Option<View> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let path = oxeon_package::canonical(path).ok()?;
    let files = Overlay(open);
    if let Some(found) = in_package(&path, &files) {
        return Some(found);
    }
    // A mod that declares `mod name;`: it's the root.
    let declares_modules = oxeon_syntax::parse(text)
        .file
        .items
        .iter()
        .any(|i| matches!(&i.kind, oxeon_syntax::ast::ItemKind::Mod(m) if m.items.is_none()));
    if !declares_modules {
        return None;
    }
    let program = sources::load_file_with(&path, &files, Layout::Contiguous);
    let (prelude, game) = mod_prelude();
    let target = if game { Target::Mod } else { Target::Program };
    make(program, &path, &prelude, Vec::new(), target)
}

/// The program of the package whose `src` the file is in: its program
/// (`src/main.ox`) or its library, whichever includes the file.
fn in_package(path: &Path, files: &Overlay) -> Option<View> {
    use oxeon_package::{Project, Target};
    let project = Project::find(path.parent()?).ok()?;
    let (index, package) = project
        .packages
        .iter()
        .enumerate()
        .find(|(_, p)| path.starts_with(p.dir.join("src")))?;
    let targets = [
        (package.bin.is_some(), Target::Bin),
        (package.lib.is_some(), Target::Lib),
    ];
    for (_, target) in targets.into_iter().filter(|(has, _)| *has) {
        let Ok(specs) = project.crates(index, target) else {
            continue;
        };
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
        if package.manifest.editor.is_some() {
            sources::add_editor_library(&mut crates);
        }
        let program = sources::load_with(&crates, files, Layout::Contiguous);
        if program.map.files.iter().any(|f| f.path == path) {
            let mut prelude = oxeon_types::prelude::core_prelude().to_owned();
            let is_mod = package
                .manifest
                .package
                .as_ref()
                .is_some_and(|p| p.kind == oxeon_package::Kind::Mod);
            // A game's code has Bevy's built-ins bound, and its program is
            // the game's root module.
            // A mod package's code has Bevy's types and the game's
            // bindings, found as `oxeon build` finds them (the bindings
            // file in its folder or the one above, not the game's Rust
            // source), or the games' common prelude without them.
            let target = if is_mod && package.manifest.editor.is_some() {
                // An editor plugin's host is the editor's app: its
                // bindings, as `oxeon check` and the app use.
                prelude.push_str(&oxeon_compiler::editor_prelude());
                oxeon_compiler::Target::Mod
            } else if is_mod {
                let bindings = oxeon_package::package_bindings(&package.dir)
                    .and_then(|f| std::fs::read_to_string(f).ok());
                match bindings {
                    Some(bindings) => {
                        prelude.push_str(oxeon_types::prelude::bevy_prelude());
                        prelude.push_str(&bindings);
                    }
                    None => prelude.push_str(&oxeon_compiler::game_prelude()),
                }
                oxeon_compiler::Target::Mod
            } else if package.game().is_some() {
                prelude.push_str(&oxeon_compiler::game_prelude());
                match target {
                    Target::Bin => oxeon_compiler::Target::Game,
                    Target::Lib => oxeon_compiler::Target::Program,
                }
            } else {
                oxeon_compiler::Target::Program
            };
            return make(program, path, &prelude, project.experimental(index), target);
        }
    }
    None
}

fn make(
    program: Program,
    path: &Path,
    prelude: &str,
    experimental: Vec<String>,
    target: Target,
) -> Option<View> {
    let doc = program.map.files.iter().position(|f| f.path == path)?;
    let (start, _) = program.map.window(doc)?;
    let files = (0..program.map.files.len())
        .filter(|&i| i != doc)
        .filter_map(|i| {
            let (start, len) = program.map.window(i)?;
            Some(ProgramFile {
                uri: file_uri(&program.map.files[i].path)?,
                start,
                len,
            })
        })
        .collect();
    let paths = program.map.files.iter().map(|f| f.path.clone()).collect();
    Some(View {
        own_len: program.text.len() as u32,
        full: format!("{}\n{prelude}", program.text),
        start,
        files,
        load_errors: program.errors,
        paths,
        experimental,
        target,
    })
}

/// The `file:` URI of a path.
pub fn file_uri(path: &Path) -> Option<Uri> {
    let mut text = path.to_string_lossy().replace('\\', "/");
    if !text.starts_with('/') {
        // `C:/..` on Windows.
        text.insert(0, '/');
    }
    let mut encoded = String::from("file://");
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                encoded.push(b as char)
            }
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    encoded.parse().ok()
}
