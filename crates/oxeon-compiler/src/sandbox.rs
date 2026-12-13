//! Mods don't reach the operating system (docs/STD.md, "Keeping mods
//! sandboxed"): a mod naming `std::fs`, `std::env`, `std::net`,
//! `std::thread`, `std::process`, standard input and output or the clocks
//! is an error, where it names it. A module compiled for a mod that still
//! imports an OS function is refused too, and the runtime never gives a mod
//! one, so one mistake doesn't open a hole.

use oxeon_diagnostics::{Diagnostic, Span};
use oxeon_types::{DefId, Resolution, TypeckResults};

/// What code is compiled for: a program, which may reach the operating
/// system through the grants its sandbox gives, a mod, which reaches the
/// game only through its systems, or a game's root module (a package with
/// `[game]`), which has systems as a mod does and reaches the operating
/// system as a program does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Program,
    Mod,
    Game,
}

impl Target {
    /// Whether naming the operating system is refused: in a mod.
    pub fn refuses_os(self) -> bool {
        self == Target::Mod
    }

    /// Whether Bevy's types are bound: in a mod and a game.
    pub fn has_bevy(self) -> bool {
        matches!(self, Target::Mod | Target::Game)
    }
}

/// What of the operating system a mod may name all the same: the
/// machine's grants of an editor plugin the user approved (docs/EDITOR.md,
/// "Grants"). The runtime checks each function it imports against the
/// grants it runs with; every other part (the environment, threads,
/// standard input and output, the clock, the terminal, host extensions)
/// stays refused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Reach {
    /// `std::fs`, and `Path`'s functions that read the file system.
    pub fs: bool,
    /// `std::net`, and TLS over its connections (`native_tls`, which
    /// reaches nothing a connection doesn't).
    pub net: bool,
    /// `std::process`.
    pub process: bool,
}

impl Reach {
    /// Whether it reaches anything.
    pub fn any(self) -> bool {
        self.fs || self.net || self.process
    }

    /// Whether it lets a mod name `path` (under `std`, or a built-in
    /// crate's).
    fn allows(self, path: &[&str]) -> bool {
        match path.first() {
            Some(&"fs") => self.fs,
            Some(&"path") => self.fs,
            Some(&"net") | Some(&"native_tls") => self.net,
            Some(&"process") => self.process,
            _ => false,
        }
    }

    /// Whether it lets a mod's module import from `module`. WASI's files
    /// for `fs`, and for `net` and `process` as their handles are closed
    /// and read through it too; each function is checked against the
    /// grants when the module loads.
    fn imports(self, module: oxeon_host::Module) -> bool {
        match module {
            oxeon_host::Module::Wasi => self.any(),
            oxeon_host::Module::Net => self.net,
            oxeon_host::Module::Process => self.process,
            _ => false,
        }
    }
}

/// A part of `std` that reaches the operating system, and what a mod does
/// instead.
struct Refused {
    /// Its path under `std`: a module (`["fs"]`) or an item in one
    /// (`["time", "Instant"]`, `["path", "Path", "exists"]`).
    path: &'static [&'static str],
    help: Option<&'static str>,
}

const TIME: Option<&str> = Some("a system reads the game's time from Bevy's `Time` resource");
const OUTPUT: Option<&str> = Some("`println!` and `info!` write to the game's log");

/// The operating system in `std`, for mods.
const REFUSED: &[Refused] = &[
    Refused {
        path: &["fs"],
        help: None,
    },
    Refused {
        path: &["env"],
        help: None,
    },
    Refused {
        path: &["net"],
        help: None,
    },
    // (A crate of its own, not `std`'s: see `shown`.)
    Refused {
        path: &["native_tls"],
        help: None,
    },
    Refused {
        path: &["crossterm"],
        help: Some("a mod gets the player's input from Bevy's `ButtonInput`"),
    },
    Refused {
        path: &["thread"],
        help: Some("Bevy runs a mod's systems in parallel by itself"),
    },
    Refused {
        path: &["process"],
        help: Some("a system returns when its work is done, and `panic!` stops the call"),
    },
    Refused {
        path: &["io", "stdin"],
        help: None,
    },
    Refused {
        path: &["io", "Stdin"],
        help: None,
    },
    Refused {
        path: &["io", "StdinLock"],
        help: None,
    },
    Refused {
        path: &["io", "stdout"],
        help: OUTPUT,
    },
    Refused {
        path: &["io", "Stdout"],
        help: OUTPUT,
    },
    Refused {
        path: &["io", "StdoutLock"],
        help: OUTPUT,
    },
    Refused {
        path: &["io", "stderr"],
        help: OUTPUT,
    },
    Refused {
        path: &["io", "Stderr"],
        help: OUTPUT,
    },
    Refused {
        path: &["io", "StderrLock"],
        help: OUTPUT,
    },
    Refused {
        path: &["time", "Instant"],
        help: TIME,
    },
    Refused {
        path: &["time", "SystemTime"],
        help: TIME,
    },
    Refused {
        path: &["time", "UNIX_EPOCH"],
        help: TIME,
    },
    // `Path` and `PathBuf` are text; these look at the file system.
    Refused {
        path: &["path", "Path", "exists"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "try_exists"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "is_file"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "is_dir"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "is_symlink"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "metadata"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "symlink_metadata"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "read_dir"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "read_link"],
        help: None,
    },
    Refused {
        path: &["path", "Path", "canonicalize"],
        help: None,
    },
];

/// The uses of the operating system in a mod's own code (the first
/// `own_len` bytes of the text): names (`use std::fs;`, `std::env::args()`,
/// `Instant::now()`) and methods (`path.exists()`). An error for each part
/// of `std` used, where it's first used, saying what isn't available.
pub fn os_uses(resolution: &Resolution, types: &TypeckResults, own_len: usize) -> Vec<Diagnostic> {
    os_uses_reaching(resolution, types, own_len, Reach::default())
}

/// [`os_uses`], but for a mod that may reach `reach`: what it reaches isn't
/// refused.
pub fn os_uses_reaching(
    resolution: &Resolution,
    types: &TypeckResults,
    own_len: usize,
    reach: Reach,
) -> Vec<Diagnostic> {
    let mut uses: Vec<(Span, DefId)> = resolution
        .references
        .iter()
        .chain(&types.member_refs)
        .filter(|r| (r.span.start as usize) < own_len)
        .map(|r| (r.span, r.def))
        .collect();
    uses.sort_by_key(|(span, _)| span.start);
    uses.dedup();
    let mut out: Vec<Diagnostic> = Vec::new();
    // Each once, where it's first used (often its `use`).
    let mut reported = Vec::new();
    for (span, def) in uses {
        let Some(rule) = refused(resolution, def, own_len) else {
            continue;
        };
        if reported.contains(&rule) {
            continue;
        }
        reported.push(rule);
        let refused = &REFUSED[rule];
        if reach.allows(refused.path) {
            continue;
        }
        let mut d = Diagnostic::error(
            format!(
                "`{}` isn't available to mods: they reach the game only through its systems",
                shown(refused.path)
            ),
            span,
        )
        .with_code("os_in_mod")
        .with_note("a mod can't reach the operating system: files, the environment, the network, threads, processes, standard input and output, or the clock");
        if let Some(help) = refused.help {
            d = d.with_help(help);
        }
        out.push(d);
    }
    out
}

/// Whether the library's `def` is (or is in) the operating system mods are
/// refused: the language server leaves it out of their completions.
pub fn reaches_os(resolution: &Resolution, def: DefId, own_len: usize) -> bool {
    refused(resolution, def, own_len).is_some()
}

/// Which of [`REFUSED`] the library's `def` is (or is in), if any.
fn refused(resolution: &Resolution, def: DefId, own_len: usize) -> Option<usize> {
    // Only the library's: a mod's own `fs` module is its own.
    if (resolution.def(def).name_span.start as usize) < own_len {
        return None;
    }
    let mut path = Vec::new();
    let mut at = Some(def);
    while let Some(d) = at {
        let d = resolution.def(d);
        path.push(d.name.as_str());
        at = d.parent;
    }
    path.reverse();
    // Under `std`, or the built-in crates `native_tls` and `crossterm`.
    let under_std = match path.iter().position(|n| *n == "std") {
        Some(at) => &path[at + 1..],
        None => &path[path.iter().position(|n| CRATES.contains(n))?..],
    };
    REFUSED.iter().position(|r| under_std.starts_with(r.path))
}

/// The built-in crates that reach the operating system.
const CRATES: [&str; 2] = ["native_tls", "crossterm"];

/// A refused path as code names it: `std::fs`, or `native_tls`, a crate.
fn shown(path: &[&str]) -> String {
    if path.first().is_some_and(|c| CRATES.contains(c)) {
        path.join("::")
    } else {
        format!("std::{}", path.join("::"))
    }
}

/// The operating system functions a module imports (`wasi_snapshot_preview1
/// fd_write`): none, for a mod.
pub fn os_imports(wasm: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        let Ok(wasmparser::Payload::ImportSection(imports)) = payload else {
            continue;
        };
        for import in imports.into_imports().flatten() {
            // WASI, and Oxeon's own for the network, threads, processes
            // and the terminal.
            // and host extensions'.
            if oxeon_host::Module::named(import.module).is_some_and(|m| m.is_os())
                || oxeon_host::extension_of(import.module).is_some()
            {
                out.push(format!("{}::{}", import.module, import.name));
            }
        }
    }
    out
}

/// A module for a mod that imports the operating system (which the names
/// [`os_uses`] refuses should have stopped): an error naming what.
pub fn refuse_os_imports(wasm: &[u8]) -> Option<Diagnostic> {
    refuse_os_imports_reaching(wasm, Reach::default())
}

/// [`refuse_os_imports`], but for a mod that may reach `reach`: imports
/// from the modules it needs aren't refused here (the runtime checks each
/// against the grants it loads with).
pub fn refuse_os_imports_reaching(wasm: &[u8], reach: Reach) -> Option<Diagnostic> {
    let imports = os_imports(wasm);
    let first = imports.iter().find(|import| {
        let module = import.split("::").next().unwrap_or_default();
        !oxeon_host::Module::named(module).is_some_and(|m| reach.imports(m))
    })?;
    Some(
        Diagnostic::error(
            format!(
                "this mod reaches the operating system (`{first}`), which mods can't: they reach the game only through its systems"
            ),
            Span::new(0, 0),
        )
        .with_code("os_in_mod"),
    )
}
