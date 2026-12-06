//! Programs of several files and crates (`oxeon_compiler::sources`),
//! compiled and run.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use oxeon_compiler::sources::{Crate, Files, Program, load, load_file};
use oxeon_runtime::{Runtime, RuntimeConfig, Value};

struct Mem(HashMap<PathBuf, String>);

impl Files for Mem {
    fn read(&self, path: &Path) -> Option<String> {
        self.0.get(path).cloned()
    }
}

fn mem(files: &[(&str, &str)]) -> Mem {
    Mem(files
        .iter()
        .map(|(p, t)| (PathBuf::from(p), t.to_string()))
        .collect())
}

/// Compiles `program` and calls `function`, which returns an `i32`.
fn run(program: &Program, function: &str) -> i32 {
    let compiled = match oxeon_compiler::compile_program(program, "") {
        Ok(c) => c,
        Err(errors) => {
            let shown: Vec<String> = errors
                .iter()
                .map(|e| {
                    let (file, d) = program.map.locate(e);
                    d.render_plain(&file.path.display().to_string(), &file.text)
                })
                .collect();
            panic!("{}", shown.join("\n"));
        }
    };
    let rt = Runtime::new(RuntimeConfig::default()).unwrap();
    let module = rt.load(&compiled.wasm).unwrap();
    let mut instance = rt.instantiate(&module).unwrap();
    match instance.call(function, &[]).unwrap()[..] {
        [Value::I32(v)] => v,
        ref other => panic!("{other:?}"),
    }
}

#[test]
fn modules_in_files() {
    let fs = mem(&[
        (
            "src/main.ox",
            "mod shapes;\nmod util;\n\npub fn answer() -> i32 {\n    shapes::square::area(3) + util::double(crate::util::ONE)\n}\n",
        ),
        ("src/shapes/mod.ox", "pub mod square;\n"),
        (
            "src/shapes/square.ox",
            "pub fn area(side: i32) -> i32 {\n    super::super::util::double(side) * side / 2\n}\n",
        ),
        (
            "src/util.ox",
            "pub const ONE: i32 = 1;\n\npub fn double(x: i32) -> i32 {\n    x * 2\n}\n",
        ),
    ]);
    let program = load_file(Path::new("src/main.ox"), &fs);
    assert_eq!(run(&program, "answer"), 9 + 2);
    // Laid out for editors, each file in one piece: the same program.
    let program = oxeon_compiler::sources::load_file_with(
        Path::new("src/main.ox"),
        &fs,
        oxeon_compiler::sources::Layout::Contiguous,
    );
    assert_eq!(run(&program, "answer"), 9 + 2);
}

#[test]
fn crates_and_their_dependencies() {
    let fs = mem(&[
        (
            "app/src/main.ox",
            "mod scoring;\n\npub fn answer() -> i32 {\n    scoring::score() + numbers::triple(1)\n}\n",
        ),
        (
            "app/src/scoring.ox",
            "use stats::total;\n\npub fn score() -> i32 {\n    total(10)\n}\n",
        ),
        (
            "stats/src/lib.ox",
            "mod inner;\n\npub fn total(x: i32) -> i32 {\n    crate::inner::bonus() + numbers::triple(x)\n}\n",
        ),
        (
            "stats/src/inner.ox",
            "pub fn bonus() -> i32 {\n    100\n}\n",
        ),
        (
            "numbers/src/lib.ox",
            "pub fn triple(x: i32) -> i32 {\n    x * 3\n}\n",
        ),
    ]);
    // app depends on stats and numbers; stats on numbers (once).
    let mut app = Crate::new("app", "app/src/main.ox");
    app.deps = vec![("stats".into(), 1), ("numbers".into(), 2)];
    let mut stats = Crate::new("stats", "stats/src/lib.ox");
    stats.deps = vec![("numbers".into(), 2)];
    let numbers = Crate::new("numbers", "numbers/src/lib.ox");
    let program = load(&[app, stats, numbers], &fs);
    assert_eq!(run(&program, "answer"), 100 + 30 + 3);
}

#[test]
fn a_crate_only_sees_its_own_dependencies() {
    let fs = mem(&[
        (
            "app/src/main.ox",
            "pub fn answer() -> i32 {\n    hidden::f()\n}\n",
        ),
        ("lib/src/lib.ox", "pub fn g() -> i32 {\n    1\n}\n"),
        ("hidden/src/lib.ox", "pub fn f() -> i32 {\n    2\n}\n"),
    ]);
    let mut app = Crate::new("app", "app/src/main.ox");
    app.deps = vec![("lib".into(), 1)];
    let mut lib = Crate::new("lib", "lib/src/lib.ox");
    lib.deps = vec![("hidden".into(), 2)];
    let hidden = Crate::new("hidden", "hidden/src/lib.ox");
    let program = load(&[app, lib, hidden], &fs);
    // `hidden` is lib's dependency, not app's.
    let Err(errors) = oxeon_compiler::compile_program(&program, "") else {
        panic!("compiled");
    };
    let (file, d) = program.map.locate(&errors[0]);
    assert_eq!(file.path, Path::new("app/src/main.ox"));
    assert_eq!(
        d.message,
        "failed to resolve: use of undeclared crate or module `hidden`"
    );
    assert_eq!(&file.text[d.span.range()], "hidden");
}

#[test]
fn unknown_crates_in_use_are_errors_but_std_and_rand_are_known() {
    let fs = mem(&[
        (
            "src/main.ox",
            "use std::ops::Add;\nuse nowhere::thing;\n\nmod inner;\n\npub fn answer() -> i32 {\n    inner::roll()\n}\n",
        ),
        (
            "src/inner.ox",
            "pub fn roll() -> i32 {\n    rand::random_range(1..2)\n}\n",
        ),
    ]);
    let program = load(&[Crate::new("main", "src/main.ox")], &fs);
    let Err(errors) = oxeon_compiler::compile_program(&program, "") else {
        panic!("compiled");
    };
    let shown: Vec<String> = errors
        .iter()
        .map(|e| {
            let (file, d) = program.map.locate(e);
            format!("{}: {}", file.path.display(), d.message)
        })
        .collect();
    assert_eq!(shown, ["src/main.ox: unresolved import `nowhere::thing`"]);
}

/// `include_str!` and `include_bytes!`: the file's contents, its path
/// relative to the file that names it (`..` too), in a `const`, a
/// `static` of a slice and an expression. A file that can't be read is an
/// error at the macro.
#[test]
fn files_are_included() {
    let fs = mem(&[
        (
            "src/main.ox",
            "mod sub;
             const WORDS: &str = include_str!(\"data/words.txt\");
             static BYTES: &[u8] = include_bytes!(\"data/words.txt\");
             pub fn answer() -> i32 {
                 let quoted: &[u8; 4] = include_bytes!(\"data/q.txt\");
                 WORDS.lines().count() as i32 * 1000 + BYTES.len() as i32 * 10 + sub::inner::first() + quoted[1] as i32 * 100_000
             }
",
        ),
        ("src/sub/mod.ox", "pub mod inner;\n"),
        (
            "src/sub/inner.ox",
            "pub fn first() -> i32 {
    include_str!(\"../data/words.txt\").len() as i32 % 7
}
",
        ),
        ("src/data/words.txt", "one\ntwo \"#\nthree\n"),
        ("src/data/q.txt", "a\"\\b"),
    ]);
    let program = load_file(Path::new("src/main.ox"), &fs);
    // 3 lines, 17 bytes, 17 % 7 = 3, and `"` is 34.
    assert_eq!(
        run(&program, "answer"),
        3 * 1000 + 17 * 10 + 3 + 34 * 100_000
    );

    let fs = mem(&[(
        "src/main.ox",
        "pub fn answer() -> i32 {
    include_str!(\"missing.txt\").len() as i32
}
",
    )]);
    let program = load_file(Path::new("src/main.ox"), &fs);
    let Err(errors) = oxeon_compiler::compile_program(&program, "") else {
        panic!("compiled");
    };
    let (file, d) = program.map.locate(&errors[0]);
    // (With the platform's separator, as rustc shows it.)
    let path = Path::new("src").join("missing.txt");
    assert_eq!(d.message, format!("couldn't read `{}`", path.display()));
    assert_eq!(&file.text[d.span.range()], "include_str!(\"missing.txt\")");
}

/// `include_str!` and `include_bytes!` read only files in their crate's
/// package folder: a dependency can't read the program's files, or the
/// user's (`../../..` from where it's checked out), and an absolute path
/// is refused. A file in its own package, out of `src`, is fine.
#[test]
fn included_files_stay_in_their_package() {
    let fs = mem(&[
        (
            "app/src/main.ox",
            "pub fn answer() -> i32 {\n    util::size() + include_str!(\"../notes.txt\").len() as i32\n}\n",
        ),
        ("app/notes.txt", "12345"),
        (
            "util/src/lib.ox",
            "pub fn size() -> i32 {\n    include_str!(\"../data/x.txt\").len() as i32 * 10\n}\n",
        ),
        ("util/data/x.txt", "abc"),
        ("secret.txt", "secret"),
    ]);
    let mut app = Crate::new("app", "app/src/main.ox");
    app.deps = vec![("util".into(), 1)];
    let util = Crate::new("util", "util/src/lib.ox");
    let program = load(&[app.clone(), util], &fs);
    assert_eq!(run(&program, "answer"), 30 + 5);

    for (path, bytes) in [
        ("../../secret.txt", false),
        ("../../app/notes.txt", true),
        ("/secret.txt", false),
    ] {
        let macro_name = if bytes {
            "include_bytes"
        } else {
            "include_str"
        };
        let fs = mem(&[
            (
                "app/src/main.ox",
                "pub fn answer() -> i32 {\n    util::size()\n}\n",
            ),
            ("app/notes.txt", "12345"),
            (
                "util/src/lib.ox",
                &format!(
                    "pub fn size() -> i32 {{\n    {macro_name}!(\"{path}\").len() as i32\n}}\n"
                ),
            ),
            ("secret.txt", "secret"),
            ("/secret.txt", "secret"),
        ]);
        let util = Crate::new("util", "util/src/lib.ox");
        let program = load(&[app.clone(), util], &fs);
        let Err(errors) = oxeon_compiler::compile_program(&program, "") else {
            panic!("`{path}` was included");
        };
        let (_, d) = program.map.locate(&errors[0]);
        assert!(
            d.message.starts_with(&format!(
                "`{macro_name}!` reads only files in its package's folder"
            )),
            "{path}: {}",
            d.message
        );
    }
}

/// On disk, a link in the package to a file outside it is refused too.
#[cfg(unix)]
#[test]
fn included_files_are_not_reached_through_links() {
    let root = std::env::temp_dir().join(format!("oxeon-include-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("pkg/src")).unwrap();
    std::fs::write(root.join("secret.txt"), "secret").unwrap();
    std::fs::write(root.join("pkg/inside.txt"), "ok").unwrap();
    std::os::unix::fs::symlink("../secret.txt", root.join("pkg/leak.txt")).unwrap();
    std::os::unix::fs::symlink("inside.txt", root.join("pkg/also.txt")).unwrap();
    let main = root.join("pkg/src/main.ox");
    std::fs::write(
        &main,
        "pub fn answer() -> i32 {\n    include_str!(\"../also.txt\").len() as i32\n}\n",
    )
    .unwrap();
    let program = load(&[Crate::new("pkg", &main)], &oxeon_compiler::sources::Disk);
    assert_eq!(run(&program, "answer"), 2);
    std::fs::write(
        &main,
        "pub fn answer() -> i32 {\n    include_str!(\"../leak.txt\").len() as i32\n}\n",
    )
    .unwrap();
    let program = load(&[Crate::new("pkg", &main)], &oxeon_compiler::sources::Disk);
    let Err(errors) = oxeon_compiler::compile_program(&program, "") else {
        panic!("a link to outside the package was included");
    };
    let (_, d) = program.map.locate(&errors[0]);
    assert!(
        d.message
            .contains("reads only files in its package's folder"),
        "{}",
        d.message
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn errors_point_into_their_file() {
    let fs = mem(&[
        (
            "src/main.ox",
            "mod a;\n\npub fn answer() -> i32 {\n    a::f()\n}\n",
        ),
        ("src/a.ox", "pub fn f() -> i32 {\n    true\n}\n"),
    ]);
    let program = load_file(Path::new("src/main.ox"), &fs);
    let Err(errors) = oxeon_compiler::compile_program(&program, "") else {
        panic!("compiled");
    };
    let (file, d) = program.map.locate(&errors[0]);
    assert_eq!(file.path, Path::new("src/a.ox"));
    assert_eq!(&file.text[d.span.range()], "true");
    assert!(
        d.render_plain("src/a.ox", &file.text)
            .starts_with("src/a.ox:2:5: error"),
        "{}",
        d.render_plain("src/a.ox", &file.text)
    );
}

#[test]
fn rand_and_std_work_from_submodules() {
    let fs = mem(&[
        (
            "src/main.ox",
            "mod inner;\n\npub fn answer() -> i32 {\n    inner::roll()\n}\n",
        ),
        (
            "src/inner.ox",
            "use std::ops::Add;\n\n#[derive(Clone, Copy)]\nstruct P(i32);\n\nimpl Add for P {\n    type Output = P;\n    fn add(self, o: P) -> P {\n        P(self.0 + o.0)\n    }\n}\n\npub fn roll() -> i32 {\n    (P(rand::random_range(5..6)) + P(1)).0\n}\n",
        ),
    ]);
    let program = load_file(Path::new("src/main.ox"), &fs);
    assert_eq!(run(&program, "answer"), 6);
}

#[test]
fn in_a_package_unknown_names_are_errors() {
    let fs = mem(&[(
        "src/main.ox",
        "pub fn answer(side: i32) -> i32 {\n    let s: Strin = side * sid;\n    s\n}\n\nfn apply<F: FnOnce() -> i32>(f: F) -> i32 {\n    f()\n}\n",
    )]);
    let program = load(&[Crate::new("main", "src/main.ox")], &fs);
    let Err(errors) = oxeon_compiler::compile_program(&program, "") else {
        panic!("compiled");
    };
    let shown: Vec<String> = errors
        .iter()
        .map(|e| {
            let (_, d) = program.map.locate(e);
            format!("{} ({})", d.message, d.help.join("; "))
        })
        .collect();
    assert_eq!(
        shown,
        [
            "cannot find type `Strin` in this scope (a similar name exists: `String`)",
            "cannot find value `sid` in this scope (a similar name exists: `side`)",
        ]
    );
    // A lone file may use names its game defines.
    let program = load_file(Path::new("src/main.ox"), &fs);
    assert!(oxeon_compiler::compile_program(&program, "").is_ok());
}
