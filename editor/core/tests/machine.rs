//! The machine's grants of a plugin (docs/EDITOR.md, "Grants"): `fs`,
//! `net` and `process` in its `[sandbox]`, shown by `:inspect`, approved
//! whole per kind by `:install`, pinned in `Plugins.lock`, refused when
//! they grow, and confined: folders in the plugin's own, never the
//! editor's configuration folder or another plugin's folder to write.

use std::path::{Path, PathBuf};

use oxeon_editor::{AccessDir, Editor, MachineGrant, PLUGINS_LOCK};

/// An empty folder of the test's own.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::canonicalize(dir).unwrap()
}

/// Writes plugin `name`'s `Oxeon.toml` into `dir`, with `sandbox` as its
/// `[sandbox]`'s lines.
fn write_plugin(dir: &Path, name: &str, sandbox: &str) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.ox"), "").unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\n{sandbox}\n"
        ),
    )
    .unwrap();
}

fn quoted(path: &Path) -> String {
    // As the command line reads it: `\\` and `\"` are escapes (a canonical
    // Windows path starts with `\\?\`).
    let text = path.display().to_string();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

const ALL: &str = "editor = [\"read\"]\nfs = { read = [\"data\"], write = [\"out\"] }\nnet = { connect = [\"example.com:443\"], listen = [\"127.0.0.1:*\"] }\nprocess = [\"git\"]";

/// A plugin asking for `fs`, `net` and `process`, with its folders.
fn setup(name: &str, sandbox: &str) -> (PathBuf, PathBuf) {
    let root = folder(name);
    let plugin = root.join("tool");
    write_plugin(&plugin, "tool", sandbox);
    std::fs::create_dir_all(plugin.join("data")).unwrap();
    std::fs::create_dir_all(plugin.join("out")).unwrap();
    (plugin, root.join("config"))
}

/// `:inspect`'s `install` line pins a folder to the files it read: lists
/// changed in `[sandbox]` before that line runs are refused, `changed`,
/// and nothing is installed; inspected again, the line installs them.
#[test]
fn lists_changed_after_inspect_are_refused() {
    let (plugin, config) = setup("changed", "fs = { read = [\"data\"] }");
    let mut editor = Editor::with_config(&config);
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    let digest = asks["digest"].as_str().unwrap().to_owned();
    write_plugin(
        &plugin,
        "tool",
        "fs = { read = [\"data\"], write = [\"out\"] }",
    );
    let install = format!(":install {} {digest} fs", quoted(&plugin));
    let error = editor.run_line(&install).unwrap_err();
    assert_eq!(error.code, "changed", "{}", error.message);
    assert!(error.message.contains(&digest), "{}", error.message);
    assert!(!config.join(PLUGINS_LOCK).exists());
    // Not a digest, two, and a digest for a git source.
    for line in [
        format!(":install {} sha256:12 fs", quoted(&plugin)),
        format!(":install {} {digest} {digest} fs", quoted(&plugin)),
        format!(":install git+https://example.com/tool {digest}"),
    ] {
        assert_eq!(
            editor.run_line(&line).unwrap_err().code,
            "bad_argument",
            "{line}"
        );
    }
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    let digest = asks["digest"].as_str().unwrap();
    let installed = editor
        .run_line(&format!(":install {} {digest} fs", quoted(&plugin)))
        .unwrap();
    assert_eq!(installed["digest"], digest);
    assert_eq!(
        installed["machine"]["fs_write"],
        serde_json::json!(["out"]),
        "{installed}"
    );
}

/// `:inspect` lists each folder, address and program; `:install` approves
/// each kind whole, and what's approved is pinned in `Plugins.lock` and is
/// what the plugin reaches.
#[test]
fn approved_machine_grants_are_what_a_plugin_reaches() {
    let (plugin, config) = setup("approved", ALL);
    let mut editor = Editor::with_config(&config);
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    assert_eq!(
        asks["install"],
        format!(
            ":install {} {} read fs net process",
            plugin.display(),
            asks["digest"].as_str().unwrap()
        )
    );
    let machine = asks["machine"].as_array().unwrap();
    assert_eq!(machine.len(), 3, "{asks}");
    assert_eq!(machine[0]["grant"], "fs");
    assert_eq!(
        machine[0]["lists"],
        serde_json::json!(["read data", "write out"])
    );
    assert_eq!(
        machine[1]["lists"],
        serde_json::json!(["connect example.com:443", "listen 127.0.0.1:*"])
    );
    assert_eq!(machine[2]["lists"], serde_json::json!(["git"]));
    // Listening on this machine's own address is warned of; running a
    // program is said to be running anything.
    let warnings = machine[1]["warnings"].as_array().unwrap();
    assert!(
        warnings[0]
            .as_str()
            .unwrap()
            .contains("`listen` `127.0.0.1:*`: every program on this machine"),
        "{warnings:?}"
    );
    assert!(machine[0].get("warnings").is_none(), "{asks}");
    assert!(
        machine[2]["allows"]
            .as_str()
            .unwrap()
            .contains("can run any code as you"),
        "{asks}"
    );

    // Without a machine grant approved, it reaches none of the machine.
    editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap();
    let package = editor.plugin_package("tool").unwrap();
    assert!(package.access.is_empty(), "{:?}", package.access);

    // `fs` and `process`, not `net`.
    let installed = editor
        .run_line(&format!(":install {} read fs process", quoted(&plugin)))
        .unwrap();
    assert_eq!(installed["machine_asked"]["connect"][0], "example.com:443");
    assert!(installed["machine"].get("connect").is_none(), "{installed}");
    let lock = std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap();
    assert!(lock.contains("fs_write = [\"out\"]"), "{lock}");
    let access = editor.plugin_package("tool").unwrap().access;
    assert_eq!(
        access.dirs,
        [
            AccessDir {
                host: plugin.join("data"),
                guest: "data".to_owned(),
                write: false
            },
            AccessDir {
                host: plugin.join("out"),
                guest: "out".to_owned(),
                write: true
            },
        ]
    );
    assert!(access.connect.is_empty() && access.listen.is_empty());
    assert_eq!(access.process, ["git"]);

    // A kind it doesn't ask for can't be approved.
    write_plugin(&plugin, "tool", "fs = { read = [\"data\"] }");
    let error = editor
        .run_line(&format!(":install {} net", quoted(&plugin)))
        .unwrap_err();
    assert_eq!(error.code, "bad_argument");
    assert!(error.message.contains("`net`"), "{error}");
    // Not a grant at all.
    let error = editor
        .run_line(&format!(":install {} env", quoted(&plugin)))
        .unwrap_err();
    assert!(
        error.message.contains("`fs`, `net` or `process`"),
        "{error}"
    );
    // Asking for less, it reaches less, with nothing to approve again.
    editor
        .run_line(&format!(":install {} fs", quoted(&plugin)))
        .unwrap();
    write_plugin(&plugin, "tool", "");
    assert!(editor.plugin_package("tool").unwrap().access.is_empty());
}

/// A plugin asking for more of the machine than it asked for when
/// installed is refused until it's approved again: a folder, a folder to
/// write that it only read, an address, a program.
#[test]
fn grown_machine_grants_are_refused() {
    let (plugin, config) = setup("grown", ALL);
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install {} read fs net process", quoted(&plugin)))
        .unwrap();
    assert!(editor.plugin_package("tool").is_ok());
    std::fs::create_dir_all(plugin.join("more")).unwrap();
    for (sandbox, grew) in [
        (
            "fs = { read = [\"data\", \"more\"], write = [\"out\"] }",
            "`fs` read `more`",
        ),
        ("fs = { write = [\"data\", \"out\"] }", "`fs` write `data`"),
        (
            "net = { connect = [\"example.com:443\", \"example.org:80\"] }",
            "`net` connect `example.org:80`",
        ),
        (
            "net = { listen = [\"0.0.0.0:*\"] }",
            "`net` listen `0.0.0.0:*`",
        ),
        ("process = [\"git\", \"sh\"]", "`process` `sh`"),
    ] {
        write_plugin(&plugin, "tool", &format!("editor = [\"read\"]\n{sandbox}"));
        let error = editor.plugin_package("tool").unwrap_err();
        assert_eq!(error.code, "grants_grew", "{sandbox}: {error}");
        assert!(error.message.contains(grew), "{sandbox}: {error}");
        assert!(error.message.contains(":install"), "{error}");
    }
    // Approved again, it loads with it.
    write_plugin(&plugin, "tool", "process = [\"git\", \"sh\"]");
    editor
        .run_line(&format!(":install {} process", quoted(&plugin)))
        .unwrap();
    assert_eq!(
        editor.plugin_package("tool").unwrap().access.process,
        ["git", "sh"]
    );
}

/// What a plugin can't ask for at all: `env`, `threads`, a program of its
/// own, a folder outside its own.
#[test]
fn what_plugins_are_never_granted() {
    let (plugin, config) = setup("never", "");
    let mut editor = Editor::with_config(&config);
    for (sandbox, says) in [
        ("env = [\"HOME\"]", "`env`"),
        ("threads = 2", "`threads`"),
        ("process = [\"./tools/run\"]", "never a file of its own"),
        ("process = [\"/usr/bin/git\"]", "`process`"),
        ("fs = { read = [\"../other\"] }", "in the package"),
        ("fs = { write = [\"/tmp\"] }", "in the package"),
    ] {
        write_plugin(&plugin, "tool", sandbox);
        let error = editor
            .run_line(&format!(":inspect {}", quoted(&plugin)))
            .unwrap_err();
        assert_eq!(error.code, "bad_plugin", "{sandbox}: {error}");
        assert!(error.message.contains(says), "{sandbox}: {error}");
    }
    // A folder inside one it may write: it could swap it for a link
    // between the check and the runtime opening it.
    std::fs::create_dir_all(plugin.join("out/data")).unwrap();
    for sandbox in [
        "fs = { write = [\"out\"], read = [\"out/data\"] }",
        "fs = { write = [\"out\", \"out/data\"] }",
    ] {
        write_plugin(&plugin, "tool", sandbox);
        std::fs::create_dir_all(plugin.join("data")).unwrap();
        let error = editor
            .run_line(&format!(":install {} fs", quoted(&plugin)))
            .unwrap_err();
        assert_eq!(error.code, "grant_refused", "{sandbox}: {error}");
        assert!(error.message.contains("which it may write"), "{error}");
    }
    // A folder that's a link out of the plugin's folder.
    #[cfg(unix)]
    {
        let outside = plugin.parent().unwrap().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, plugin.join("link")).unwrap();
        write_plugin(&plugin, "tool", "fs = { read = [\"link\"] }");
        // (A link out of its folder is refused whatever it's for.)
        let error = editor
            .run_line(&format!(":install {} fs", quoted(&plugin)))
            .unwrap_err();
        assert_eq!(error.code, "bad_plugin", "{error}");
        assert!(
            error.message.contains("outside the plugin's folder"),
            "{error}"
        );
        std::fs::remove_file(plugin.join("link")).unwrap();
        // In `target`, which isn't built from, it's refused as a folder.
        std::fs::create_dir_all(plugin.join("target")).unwrap();
        std::os::unix::fs::symlink(&outside, plugin.join("target/link")).unwrap();
        write_plugin(&plugin, "tool", "fs = { read = [\"target/link\"] }");
        let error = editor
            .run_line(&format!(":install {} fs", quoted(&plugin)))
            .unwrap_err();
        assert_eq!(error.code, "grant_refused", "{error}");
        assert!(
            error.message.contains("outside the plugin's folder"),
            "{error}"
        );
    }
}

/// The editor's configuration folder (`Plugins.lock`, git plugins'
/// checkouts) is never in a plugin's folders, and a folder one plugin may
/// write never holds another plugin, at install and when loading.
#[test]
fn plugins_lock_and_other_plugins_are_out_of_reach() {
    // A plugin whose folder holds the configuration folder.
    let root = folder("config-inside");
    write_plugin(&root, "tool", "fs = { write = [\".\"] }");
    let config = root.join("config");
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install {} ", quoted(&root.join("other"))))
        .unwrap_err();
    std::fs::create_dir_all(&config).unwrap();
    for (sandbox, line) in [
        ("fs = { write = [\".\"] }", "fs"),
        ("fs = { read = [\"config\"] }", "fs"),
    ] {
        write_plugin(&root, "tool", sandbox);
        let error = editor
            .run_line(&format!(":install {} {line}", quoted(&root)))
            .unwrap_err();
        assert_eq!(error.code, "grant_refused", "{sandbox}: {error}");
        assert!(error.message.contains("configuration folder"), "{error}");
        assert!(!config.join(PLUGINS_LOCK).exists());
    }

    // Plugin `a` may write a folder holding plugin `b`.
    let root = folder("others");
    let config = root.join("config");
    let a = root.join("a");
    let b = a.join("shared").join("b");
    write_plugin(&a, "a", "fs = { write = [\"shared\"] }");
    write_plugin(&b, "b", "");
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install {}", quoted(&b)))
        .unwrap();
    let error = editor
        .run_line(&format!(":install {} fs", quoted(&a)))
        .unwrap_err();
    assert_eq!(error.code, "grant_refused", "{error}");
    assert!(error.message.contains("plugin `b`'s folder"), "{error}");
    // Installed the other way round, `b` is refused, and `a` too once
    // `b` is there. (`a` is installed while `b`'s folder is elsewhere: a
    // folder to write holding a package's files is refused anyway.)
    editor.run_line(":uninstall b").unwrap();
    let away = root.join("b-away");
    std::fs::rename(&b, &away).unwrap();
    editor
        .run_line(&format!(":install {} fs", quoted(&a)))
        .unwrap();
    std::fs::rename(&away, &b).unwrap();
    let error = editor
        .run_line(&format!(":install {}", quoted(&b)))
        .unwrap_err();
    assert_eq!(error.code, "grant_refused", "{error}");
    assert!(
        error.message.contains("which plugin `a` may write"),
        "{error}"
    );
    // (Approving `a` without `fs` lets both be.)
    editor
        .run_line(&format!(":install {}", quoted(&a)))
        .unwrap();
    editor
        .run_line(&format!(":install {}", quoted(&b)))
        .unwrap();
    assert!(editor.plugin_package("a").unwrap().access.is_empty());
    assert!(editor.plugin_package("b").is_ok());
    // A lockfile approving `a`'s `fs` by hand: loading either is refused.
    let lock = std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap();
    assert!(
        lock.contains("machine_asked = { fs_write = [\"shared\"] }"),
        "{lock}"
    );
    let lock = lock.replacen(
        "name = \"a\"",
        "name = \"a\"\nmachine = { fs_write = [\"shared\"] }",
        1,
    );
    std::fs::write(config.join(PLUGINS_LOCK), lock).unwrap();
    let error = editor.plugin_package("a").unwrap_err();
    assert_eq!(error.code, "grant_refused", "{error}");
    assert_eq!(
        editor.plugin_package("b").unwrap_err().code,
        "grant_refused"
    );
    let _ = MachineGrant::ALL;
}

/// A folder to write is never the plugin's own, one holding a package's
/// code or a git repository, nor one in a `.git`: links followed, at
/// install and at every load.
#[test]
fn folders_with_code_are_never_writable() {
    let (plugin, config) = setup("code", "");
    let mut editor = Editor::with_config(&config);
    let out = plugin.join("out");
    let refused = |editor: &mut Editor, sandbox: &str, says: &str| {
        write_plugin(&plugin, "tool", sandbox);
        let error = editor
            .run_line(&format!(":install {} fs", quoted(&plugin)))
            .unwrap_err();
        assert_eq!(error.code, "grant_refused", "{sandbox}: {error}");
        assert!(error.message.contains(says), "{sandbox}: {error}");
    };
    refused(
        &mut editor,
        "fs = { write = [\".\"] }",
        "is the plugin's own folder",
    );
    refused(
        &mut editor,
        "fs = { write = [\"./\"] }",
        "is the plugin's own folder",
    );
    for held in ["Oxeon.toml", "Oxeon.lock", "src", ".git"] {
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        if held == "src" || held == ".git" {
            std::fs::create_dir_all(out.join(held)).unwrap();
        } else {
            std::fs::write(out.join(held), "").unwrap();
        }
        refused(
            &mut editor,
            "fs = { write = [\"out\"] }",
            &format!("holds `{held}`"),
        );
    }
    // The last round left `out/.git`.
    std::fs::remove_dir_all(&out).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::create_dir_all(plugin.join(".git/hooks")).unwrap();
    refused(
        &mut editor,
        "fs = { write = [\".git/hooks\"] }",
        "in a `.git` folder",
    );
    // Through a link: `out` leads to a package's folder.
    #[cfg(unix)]
    {
        let _ = std::fs::remove_dir_all(&out);
        write_plugin(&plugin.join("pkg"), "pkg", "");
        std::os::unix::fs::symlink(plugin.join("pkg"), &out).unwrap();
        refused(
            &mut editor,
            "fs = { write = [\"out\"] }",
            "holds `Oxeon.toml`",
        );
        std::fs::remove_file(&out).unwrap();
    }
    // Reading those folders is fine.
    std::fs::create_dir_all(out.join("src")).unwrap();
    write_plugin(&plugin, "tool", "fs = { read = [\".\", \"out\"] }");
    editor
        .run_line(&format!(":install {} fs", quoted(&plugin)))
        .unwrap();
    // A folder that was fine when installed, given a `.git` since: the
    // next load is refused.
    std::fs::remove_dir_all(out.join("src")).unwrap();
    write_plugin(&plugin, "tool", "fs = { write = [\"out\"] }");
    editor
        .run_line(&format!(":install {} fs", quoted(&plugin)))
        .unwrap();
    assert!(editor.plugin_package("tool").is_ok());
    std::fs::create_dir_all(out.join(".git")).unwrap();
    let error = editor.plugin_package("tool").unwrap_err();
    assert_eq!(error.code, "grant_refused", "{error}");
    assert!(error.message.contains("holds `.git`"), "{error}");
    let _ = config;
}

/// A plugin never listens on the editor's port (the companion's, BRP's).
#[test]
fn the_editors_port_is_never_a_plugins() {
    let (plugin, config) = setup("port", "net = { listen = [\"127.0.0.1:15702\"] }");
    let mut editor = Editor::with_config(&config);
    let error = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap_err();
    assert_eq!(error.code, "grant_refused", "{error}");
    assert!(
        error.message.contains("port 15702 is the editor's"),
        "{error}"
    );
    // Another port is listed, and warned of.
    write_plugin(&plugin, "tool", "net = { listen = [\"localhost:8080\"] }");
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    assert!(
        asks["machine"][0]["warnings"][0]
            .as_str()
            .unwrap()
            .contains("`localhost:8080`"),
        "{asks}"
    );
    // One on another machine's address isn't.
    write_plugin(&plugin, "tool", "net = { listen = [\"192.168.1.5:8080\"] }");
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    assert!(asks["machine"][0].get("warnings").is_none(), "{asks}");
}

/// A link out of the plugin's folder is refused when it's installed, and
/// before every build: one made since it was installed too.
#[cfg(unix)]
#[test]
fn links_out_of_a_plugin_are_refused() {
    let (plugin, config) = setup("links", "");
    let outside = plugin.parent().unwrap().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.ox"), "pub fn x() {}").unwrap();
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install {}", quoted(&plugin)))
        .unwrap();
    // A link inside is fine.
    std::os::unix::fs::symlink(plugin.join("src/lib.ox"), plugin.join("src/same.ox")).unwrap();
    assert!(editor.plugin_package("tool").is_ok());
    for (link, to) in [
        ("src/secret.ox", outside.join("secret.ox")),
        ("src/more", outside.clone()),
    ] {
        std::os::unix::fs::symlink(&to, plugin.join(link)).unwrap();
        let error = editor.plugin_package("tool").unwrap_err();
        assert_eq!(error.code, "bad_plugin", "{error}");
        assert!(
            error.message.contains("outside the plugin's folder"),
            "{error}"
        );
        let error = editor
            .run_line(&format!(":install {}", quoted(&plugin)))
            .unwrap_err();
        assert_eq!(error.code, "bad_plugin", "{error}");
        std::fs::remove_file(plugin.join(link)).unwrap();
    }
    assert!(editor.plugin_package("tool").is_ok());
}

/// A folder to write is never in the plugin's `src`, and holds, at no
/// depth, a package (`Oxeon.toml`, `Oxeon.lock`, `src`), a git repository
/// (`.git`) or a file the plugin's build reads (a link to one from its
/// sources included); a folder too large or deep to check is refused.
#[test]
fn code_anywhere_in_a_folder_to_write_is_refused() {
    let (plugin, config) = setup("code-deep", "");
    let mut editor = Editor::with_config(&config);
    let out = plugin.join("out");
    let refused = |editor: &mut Editor, sandbox: &str, says: &str| {
        write_plugin(&plugin, "tool", sandbox);
        let error = editor
            .run_line(&format!(":install {} fs", quoted(&plugin)))
            .unwrap_err();
        assert_eq!(error.code, "grant_refused", "{sandbox}: {error}");
        assert!(error.message.contains(says), "{sandbox}: {error}");
    };
    std::fs::create_dir_all(plugin.join("src/out")).unwrap();
    refused(
        &mut editor,
        "fs = { write = [\"src/out\"] }",
        "is in the plugin's `src`",
    );
    std::fs::remove_dir_all(plugin.join("src/out")).unwrap();
    for (held, path) in [
        ("Oxeon.toml", "a/b/Oxeon.toml"),
        ("Oxeon.lock", "a/Oxeon.lock"),
        ("src", "a/b/c/src"),
        (".git", ".hidden/.git"),
    ] {
        let _ = std::fs::remove_dir_all(&out);
        let at = out.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        if held == "src" || held == ".git" {
            std::fs::create_dir_all(&at).unwrap();
        } else {
            std::fs::write(&at, "").unwrap();
        }
        refused(
            &mut editor,
            "fs = { write = [\"out\"] }",
            &format!("holds `{path}`"),
        );
    }
    // A file the build reads: an `.ox` file in it.
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("gen")).unwrap();
    std::fs::write(out.join("gen/more.ox"), "").unwrap();
    refused(
        &mut editor,
        "fs = { write = [\"out\"] }",
        "which the plugin's build reads",
    );
    // Through a link: a source in `src` leading into a hidden folder of
    // `.cache`, which the build doesn't read itself.
    #[cfg(unix)]
    {
        let cache = plugin.join(".cache");
        std::fs::create_dir_all(cache.join("gen")).unwrap();
        std::fs::write(cache.join("gen/real.ox"), "").unwrap();
        std::os::unix::fs::symlink(cache.join("gen/real.ox"), plugin.join("src/linked.ox"))
            .unwrap();
        refused(
            &mut editor,
            "fs = { write = [\".cache\"] }",
            "which the plugin's build reads",
        );
        std::fs::remove_file(plugin.join("src/linked.ox")).unwrap();
        std::fs::remove_dir_all(&cache).unwrap();
    }
    // Too large or too deep to check.
    let cache = plugin.join(".cache");
    std::fs::create_dir_all(&cache).unwrap();
    for i in 0..=oxeon_editor::MAX_PLUGIN_ENTRIES {
        std::fs::write(cache.join(format!("{i}")), "").unwrap();
    }
    refused(
        &mut editor,
        "fs = { write = [\".cache\"] }",
        "too many to check",
    );
    std::fs::remove_dir_all(&cache).unwrap();
    let mut deep = cache.clone();
    for i in 0..=oxeon_editor::MAX_PLUGIN_DEPTH {
        deep = deep.join(format!("{i}"));
    }
    std::fs::create_dir_all(&deep).unwrap();
    refused(
        &mut editor,
        "fs = { write = [\".cache\"] }",
        "too deep to check",
    );
    std::fs::remove_dir_all(&cache).unwrap();
    // Anything else is fine, and so is reading those folders.
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("a/b")).unwrap();
    std::fs::write(out.join("a/b/notes.txt"), "").unwrap();
    write_plugin(&plugin, "tool", "fs = { write = [\"out\"] }");
    editor
        .run_line(&format!(":install {} fs", quoted(&plugin)))
        .unwrap();
    std::fs::write(out.join("a/Oxeon.toml"), "").unwrap();
    let error = editor.plugin_package("tool").unwrap_err();
    assert_eq!(error.code, "grant_refused", "{error}");
    assert!(error.message.contains("holds `a/Oxeon.toml`"), "{error}");
    write_plugin(&plugin, "tool", "fs = { read = [\"out\"] }");
    editor
        .run_line(&format!(":install {} fs", quoted(&plugin)))
        .unwrap();
}

/// `:inspect` warns of a `listen` on every address (other machines reach
/// it) apart from one on this machine's own (`localhost`, `*.localhost`,
/// loopback).
#[test]
fn listening_everywhere_is_warned_of_as_reachable_from_the_network() {
    let (plugin, config) = setup("listen-warnings", "");
    let mut editor = Editor::with_config(&config);
    for (listen, says) in [
        ("0.0.0.0:8080", "other machines"),
        ("[::]:8080", "other machines"),
        ("app.localhost:8080", "every program on this machine"),
        ("[::1]:8080", "every program on this machine"),
    ] {
        write_plugin(
            &plugin,
            "tool",
            &format!("net = {{ listen = [\"{listen}\"] }}"),
        );
        let asks = editor
            .run_line(&format!(":inspect {}", quoted(&plugin)))
            .unwrap();
        let warning = asks["machine"][0]["warnings"][0].as_str().unwrap_or("");
        assert!(warning.contains(says), "{listen}: {asks}");
        if says == "every program on this machine" {
            assert!(!warning.contains("other machines"), "{listen}: {asks}");
        }
    }
}
