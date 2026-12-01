//! Experimental features: `#[unstable]` items in a prelude need
//! `#![feature(..)]`, `experimental` in Oxeon.toml, or `--experimental`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use oxeon_compiler::sources::{Crate, Files, load};
use oxeon_compiler::{Options, compile_program_with, compile_with_options};

/// A game's declarations with an experimental function and method.
const PRELUDE: &str = "\
#[unstable(feature = \"warp\", reason = \"its range may change\")]
pub fn warp(x: i32) -> i32 { x * 10 }

pub struct Ship { pub speed: i32 }

impl Ship {
    #[unstable(feature = \"warp\")]
    pub fn engage(&self) -> i32 { self.speed * 100 }
    pub fn cruise(&self) -> i32 { self.speed }
}
";

fn errors(source: &str, experimental: &[&str]) -> Vec<String> {
    let options = Options {
        experimental: experimental.iter().map(|s| s.to_string()).collect(),
        ..Options::default()
    };
    match compile_with_options(source, PRELUDE, &options) {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .iter()
            .map(|e| {
                let at = source.get(e.span.range()).unwrap_or("");
                format!("{} [{at}]", e.message)
            })
            .collect(),
    }
}

#[test]
fn unstable_items_need_their_feature() {
    let uses = "pub fn f(s: &Ship) -> i32 {\n    warp(s.engage()) + s.cruise()\n}\n";
    assert_eq!(
        errors(uses, &[]),
        [
            "use of unstable `warp` (feature `warp`): its range may change [warp]",
            "use of unstable `engage` (feature `warp`) [engage]",
        ]
    );
    // Enabled in the file, or by the command line / Oxeon.toml.
    assert_eq!(
        errors(&format!("#![feature(warp)]\n{uses}"), &[]),
        Vec::<String>::new()
    );
    assert_eq!(errors(uses, &["warp"]), Vec::<String>::new());
    // Stable items need nothing.
    assert_eq!(
        errors("pub fn f(s: &Ship) -> i32 { s.cruise() }\n", &[]),
        Vec::<String>::new()
    );
}

#[test]
fn the_help_says_how_to_enable_it() {
    let Err(errors) = compile_with_options(
        "pub fn f() -> i32 { warp(1) }\n",
        PRELUDE,
        &Options::default(),
    ) else {
        panic!("compiled");
    };
    assert_eq!(errors[0].code, Some("E0658"));
    assert_eq!(
        errors[0].help,
        [
            "it's experimental: enable it with `#![feature(warp)]` at the top of the crate's root file, `experimental = [\"warp\"]` in `[package]` in Oxeon.toml, or `--experimental warp`"
        ]
    );
}

#[test]
fn unknown_features_are_errors() {
    assert_eq!(
        errors("#![feature(warp, hyperdrive)]\npub fn f() {}\n", &[]),
        ["unknown feature `hyperdrive` [hyperdrive]"]
    );
    assert_eq!(
        errors("pub fn f() {}\n", &["hyperdrive"]),
        ["unknown feature `hyperdrive` (enabled in Oxeon.toml or with --experimental) []"]
    );
    let Err(errors) = compile_with_options(
        "#![feature(hyperdrive)]\npub fn f() {}\n",
        PRELUDE,
        &Options::default(),
    ) else {
        panic!("compiled");
    };
    assert_eq!(errors[0].code, Some("E0635"));
    assert_eq!(errors[0].help, ["the experimental features are: warp"]);
}

#[test]
fn programs_cant_mark_their_own_items() {
    assert_eq!(
        errors("#[unstable(feature = \"warp\")]\npub fn f() {}\n", &[]),
        [
            "`#[unstable]` is only for preludes: the core one, or the declarations a game gives its mods [#[unstable(feature = \"warp\")]]"
        ]
    );
}

struct Mem(HashMap<PathBuf, String>);

impl Files for Mem {
    fn read(&self, path: &Path) -> Option<String> {
        self.0.get(path).cloned()
    }
}

#[test]
fn features_in_crate_roots() {
    let fs = Mem(HashMap::from([
        (
            PathBuf::from("app/src/main.ox"),
            "mod inner;\n\nfn main() {\n    println!(\"{}\", engine::go());\n}\n".to_owned(),
        ),
        (
            PathBuf::from("app/src/inner.ox"),
            "#![feature(warp)]\npub fn f() {}\n".to_owned(),
        ),
        (
            PathBuf::from("engine/src/lib.ox"),
            "#![feature(warp)]\n\npub fn go() -> i32 {\n    warp(2)\n}\n".to_owned(),
        ),
    ]));
    let mut app = Crate::new("app", "app/src/main.ox");
    app.deps.push(("engine".into(), 1));
    let engine = Crate::new("engine", "engine/src/lib.ox");
    let program = load(&[app, engine], &fs);
    // The dependency enables it in its root; a module can't.
    let Err(errors) = compile_program_with(&program, PRELUDE, &Options::default()) else {
        panic!("compiled");
    };
    // Paths compared as paths: the loader joins with Windows' `\` there.
    assert_eq!(errors.len(), 1, "{errors:?}");
    let (file, d) = program.map.locate(&errors[0]);
    assert_eq!(file.path, Path::new("app/src/inner.ox"));
    assert_eq!(
        d.message,
        "`#![feature(..)]` belongs at the top of the crate's root file (`src/main.ox` or `src/lib.ox`), not in a module"
    );
}
