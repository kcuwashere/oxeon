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
    format!("\"{}\"", path.display())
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
        format!(":install {} read fs net process", plugin.display())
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
        "fs = { write = [\".\"], read = [\"data\"] }",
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
    // `b` is there.
    editor.run_line(":uninstall b").unwrap();
    editor
        .run_line(&format!(":install {} fs", quoted(&a)))
        .unwrap();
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
