//! The plugin installer (docs/EDITOR.md, "The installer"): what a plugin
//! asks for is shown, what the user approves is recorded in `Plugins.lock`,
//! and a plugin loaded from it has the approved grants, not the declared.

use std::path::{Path, PathBuf};
use std::process::Command;

use oxeon_editor::{API_LEVEL, Editor, EditorGrant, PLUGINS_LOCK};
use serde_json::{Value, json};

/// An empty folder of the test's own.
fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("install-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a plugin's `Oxeon.toml` into `dir`: `inspector`, version 0.1.0,
/// for API level `api`, asking for `grants`.
fn write_plugin(dir: &Path, api: u32, grants: &str) {
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"inspector\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = {api}\n\n[sandbox]\neditor = [{grants}]\n"
        ),
    )
    .unwrap();
}

/// A test's plugin folder and the editor's configuration folder.
fn setup(name: &str, grants: &str) -> (PathBuf, PathBuf) {
    let root = folder(name);
    let plugin = root.join("inspector");
    std::fs::create_dir_all(&plugin).unwrap();
    write_plugin(&plugin, 0, grants);
    (plugin, root.join("config"))
}

fn quoted(path: &Path) -> String {
    // As the command line reads it: `\\` and `\"` are escapes (a canonical
    // Windows path starts with `\\?\`).
    let text = path.display().to_string();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn set_score() -> Value {
    json!({
        "call": "world.set", "session": 1, "entity": { "id": "player" },
        "component": "Score", "value": 1
    })
}

/// `:inspect` shows what a plugin asks for; `:install` records the grants
/// approved, with the plugin's version and API level, in `Plugins.lock`.
#[test]
fn install_records_the_approved_grants() {
    let (plugin, config) = setup("records", "\"edit\", \"scene\"");
    let mut editor = Editor::with_config(&config);
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    assert_eq!(asks["name"], "inspector");
    assert_eq!(asks["version"], "0.1.0");
    assert_eq!(asks["api"], 0);
    assert_eq!(
        asks["grants"],
        json!([
            { "grant": "edit", "allows": EditorGrant::Edit.summary() },
            { "grant": "scene", "allows": EditorGrant::Scene.summary() },
        ])
    );
    // Inspecting installs nothing.
    assert!(!config.join(PLUGINS_LOCK).exists());

    let installed = editor
        .run_line(&format!(":install {} read scene", quoted(&plugin)))
        .unwrap();
    assert_eq!(installed["asked"], json!(["edit", "scene"]));
    assert_eq!(installed["grants"], json!(["read", "scene"]));
    let lock = std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap();
    let source = format!("path+{}", std::path::absolute(&plugin).unwrap().display());
    for line in [
        "version = 1".to_owned(),
        "[[plugin]]".to_owned(),
        "name = \"inspector\"".to_owned(),
        format!("source = {}", toml_string(&source)),
        "version = \"0.1.0\"".to_owned(),
        "api = 0".to_owned(),
        "asked = [\"edit\", \"scene\"]".to_owned(),
        "grants = [\"read\", \"scene\"]".to_owned(),
    ] {
        assert!(lock.lines().any(|l| l == line), "no `{line}` in:\n{lock}");
    }
    assert_eq!(
        editor.run_line(":plugins").unwrap(),
        json!([installed.clone()])
    );
    // A new editor reads it back.
    let again = Editor::with_config(&config);
    assert_eq!(again.installed().unwrap().len(), 1);

    // A grant it doesn't ask for can't be approved; nothing changes.
    let error = editor
        .run_line(&format!(":install {} sessions", quoted(&plugin)))
        .unwrap_err();
    assert_eq!(error.code, "bad_argument");
    assert!(
        error.message.contains("doesn't ask for `sessions`"),
        "{error}"
    );
    assert_eq!(
        std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap(),
        lock
    );
}

/// TOML's basic string, as the lockfile writes one.
fn toml_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A loaded plugin has what the user approved, not what it declares.
#[test]
fn approved_grants_are_enforced() {
    let (plugin, config) = setup("enforced", "\"edit\", \"sessions\"");
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap();
    let loaded = editor.plugin("inspector").unwrap();
    assert_eq!(loaded.grants(), [EditorGrant::Read]);
    // `edit` is declared but not approved.
    let error = editor.call_json_as(&loaded, set_score()).unwrap_err();
    assert_eq!(error.code, "not_granted");
    assert!(error.message.contains("`edit`"), "{error}");
    let error = editor
        .call_json_as(
            &loaded,
            json!({ "call": "session.attach", "address": "127.0.0.1:1", "token": "t" }),
        )
        .unwrap_err();
    assert_eq!(error.code, "not_granted");
    // `read` is approved.
    assert_eq!(
        editor
            .call_json_as(&loaded, json!({ "call": "session.list" }))
            .unwrap(),
        json!([])
    );

    // Approving none installs it with none.
    editor
        .run_line(&format!(":install {}", quoted(&plugin)))
        .unwrap();
    assert_eq!(editor.plugin("inspector").unwrap().grants(), []);

    // A grant it stops asking for is lost, even approved.
    editor
        .run_line(&format!(":install {} edit sessions", quoted(&plugin)))
        .unwrap();
    write_plugin(&plugin, 0, "\"read\"");
    assert_eq!(
        editor.plugin("inspector").unwrap().grants(),
        [EditorGrant::Read]
    );

    let error = editor.plugin("hierarchy").unwrap_err();
    assert_eq!(error.code, "not_installed");
}

/// A plugin that asks for more than was approved is refused until the user
/// approves again.
#[test]
fn grown_grants_are_refused() {
    let (plugin, config) = setup("grown", "\"read\"");
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap();
    write_plugin(&plugin, 0, "\"read\", \"sessions\"");
    let error = editor.plugin("inspector").unwrap_err();
    assert_eq!(error.code, "grants_grew");
    assert!(error.message.contains("`sessions`"), "{error}");
    assert!(error.message.contains(":install"), "{error}");
    // Also when it asks for `full`, which covers later grants too.
    write_plugin(&plugin, 0, "\"full\"");
    assert_eq!(editor.plugin("inspector").unwrap_err().code, "grants_grew");
    // Approved again, it loads.
    write_plugin(&plugin, 0, "\"read\", \"sessions\"");
    editor
        .run_line(&format!(":install {} read sessions", quoted(&plugin)))
        .unwrap();
    assert_eq!(
        editor.plugin("inspector").unwrap().grants(),
        [EditorGrant::Read, EditorGrant::Sessions]
    );
}

/// A plugin for an API level the editor doesn't support is refused, at
/// install and when it's loaded.
#[test]
fn api_level_is_checked() {
    let (plugin, config) = setup("level", "\"read\"");
    write_plugin(&plugin, API_LEVEL + 1, "\"read\"");
    let mut editor = Editor::with_config(&config);
    for line in [
        format!(":inspect {}", quoted(&plugin)),
        format!(":install {} read", quoted(&plugin)),
    ] {
        let error = editor.run_line(&line).unwrap_err();
        assert_eq!(error.code, "api_level", "{line}");
        assert!(
            error
                .message
                .contains(&format!("API level {}", API_LEVEL + 1)),
            "{error}"
        );
    }
    assert!(!config.join(PLUGINS_LOCK).exists());

    write_plugin(&plugin, API_LEVEL, "\"read\"");
    editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap();
    write_plugin(&plugin, API_LEVEL + 1, "\"read\"");
    assert_eq!(editor.plugin("inspector").unwrap_err().code, "api_level");
}

/// What isn't an editor plugin is refused.
#[test]
fn a_plugin_is_a_mod_with_an_api_level() {
    let (plugin, config) = setup("not-a-plugin", "");
    let mut editor = Editor::with_config(&config);
    let inspect = format!(":inspect {}", quoted(&plugin));
    std::fs::write(
        plugin.join("Oxeon.toml"),
        "[package]\nname = \"tool\"\n[sandbox]\neditor = [\"read\"]\n",
    )
    .unwrap();
    let error = editor.run_line(&inspect).unwrap_err();
    assert_eq!(error.code, "bad_plugin");
    assert!(error.message.contains("kind = \"mod\""), "{error}");
    std::fs::write(
        plugin.join("Oxeon.toml"),
        "[package]\nname = \"tool\"\nkind = \"mod\"\n",
    )
    .unwrap();
    let error = editor.run_line(&inspect).unwrap_err();
    assert_eq!(error.code, "bad_plugin");
    assert!(error.message.contains("[editor]"), "{error}");
    std::fs::remove_file(plugin.join("Oxeon.toml")).unwrap();
    assert_eq!(editor.run_line(&inspect).unwrap_err().code, "bad_plugin");
}

/// Only the user installs plugins and approves grants: a plugin can't,
/// even with `full`.
#[test]
fn plugins_cannot_install() {
    let (plugin, config) = setup("user-only", "\"full\"");
    let mut editor = Editor::with_config(&config);
    editor
        .run_line(&format!(":install {} full", quoted(&plugin)))
        .unwrap();
    let full = editor.plugin("inspector").unwrap();
    assert_eq!(full.grants(), EditorGrant::ALL);
    for line in [
        format!(":install {} full", quoted(&plugin)),
        format!(":inspect {}", quoted(&plugin)),
        ":plugins".to_owned(),
        ":uninstall inspector".to_owned(),
        ":core.uninstall inspector".to_owned(),
    ] {
        let error = editor
            .call_json_as(&full, json!({ "call": "command.run", "line": line }))
            .unwrap_err();
        assert_eq!(error.code, "not_granted", "{line}");
        assert!(error.message.contains("only the user"), "{error}");
    }
}

/// Without a configuration folder there's nowhere to install.
#[test]
fn no_config_no_install() {
    let (plugin, _) = setup("no-config", "\"read\"");
    let mut editor = Editor::new();
    let error = editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap_err();
    assert_eq!(error.code, "no_config");
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A plugin from git is pinned to the commit installed: an update upstream
/// changes nothing until it's installed again.
#[test]
fn git_plugins_load_from_the_locked_commit() {
    let root = folder("git");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    write_plugin(&repo, 0, "\"read\"");
    git(&repo, &["add", "Oxeon.toml"]);
    git(&repo, &["commit", "--quiet", "-m", "one"]);
    let config = root.join("config");
    let mut editor = Editor::with_config(&config);
    let source = format!("git+{}?branch=main", repo.display());
    let installed = editor
        .run_line(&format!(":install \"{source}\" read"))
        .unwrap();
    let commit = installed["commit"].as_str().unwrap().to_owned();
    assert_eq!(commit.len(), 40, "{installed}");
    assert_eq!(installed["source"], source);
    let lock = std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap();
    assert!(lock.contains(&format!("commit = \"{commit}\"")), "{lock}");

    // Upstream asks for more; the locked commit doesn't.
    write_plugin(&repo, 0, "\"read\", \"sessions\"");
    git(&repo, &["commit", "--quiet", "-am", "two"]);
    assert_eq!(
        editor.plugin("inspector").unwrap().grants(),
        [EditorGrant::Read]
    );
    // Updating shows the new grant, and approving it moves the lock.
    let asks = editor.run_line(&format!(":inspect \"{source}\"")).unwrap();
    assert_eq!(asks["grants"][1]["grant"], "sessions");
    let updated = editor
        .run_line(&format!(":install \"{source}\" read sessions"))
        .unwrap();
    assert_ne!(updated["commit"], commit.as_str());
    assert_eq!(
        editor.plugin("inspector").unwrap().grants(),
        [EditorGrant::Read, EditorGrant::Sessions]
    );
}

/// `:inspect` gives a git source pinned to the commit it read, and the
/// line installing it: a branch that moves in between changes nothing.
#[test]
fn inspect_pins_the_commit_it_shows() {
    let root = folder("pinned");
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    write_plugin(&repo, 0, "\"read\"");
    git(&repo, &["add", "Oxeon.toml"]);
    git(&repo, &["commit", "--quiet", "-m", "one"]);
    let mut editor = Editor::with_config(root.join("config"));
    let asks = editor
        .run_line(&format!(":inspect \"git+{}?branch=main\"", repo.display()))
        .unwrap();
    let commit = asks["commit"].as_str().unwrap().to_owned();
    let pinned = format!("git+{}?rev={commit}", repo.display());
    assert_eq!(asks["pinned"], pinned);
    let install = asks["install"].as_str().unwrap();
    assert!(install.starts_with(":install "), "{install}");
    assert!(
        install.contains(&pinned) && install.ends_with(" read"),
        "{install}"
    );

    // The branch moves on, asking for more.
    write_plugin(&repo, 0, "\"read\", \"sessions\"");
    git(&repo, &["commit", "--quiet", "-am", "two"]);
    let installed = editor.run_line(install).unwrap();
    assert_eq!(installed["commit"], commit.as_str());
    assert_eq!(installed["asked"], json!(["read"]));
    assert_eq!(
        editor.plugin("inspector").unwrap().grants(),
        [EditorGrant::Read]
    );
}

/// Installing a plugin of the same name from elsewhere says what it
/// replaces.
#[test]
fn install_says_what_it_replaces() {
    let (plugin, config) = setup("replaces", "\"read\"");
    let other = plugin.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    write_plugin(&other, 0, "\"read\"");
    let mut editor = Editor::with_config(&config);
    let first = editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap();
    assert_eq!(first.get("replaced"), None);
    let again = editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap();
    assert_eq!(again.get("replaced"), None);
    let moved = editor
        .run_line(&format!(":install {} read", quoted(&other)))
        .unwrap();
    assert_eq!(moved["replaced"], first["source"]);
    assert_eq!(editor.installed().unwrap().len(), 1);
}

/// Sources `git` could take as options or run as commands are refused.
#[test]
fn bad_git_sources_are_refused() {
    let root = folder("bad-git");
    let mut editor = Editor::with_config(root.join("config"));
    let error = editor
        .run_line(":inspect git+--upload-pack=touch")
        .unwrap_err();
    assert_eq!(error.code, "bad_argument");
    let marker = root.join("ran");
    let error = editor
        .run_line(&format!(
            ":inspect \"git+ext::sh -c touch% {}\"",
            marker.display()
        ))
        .unwrap_err();
    assert_eq!(error.code, "fetch_failed");
    assert!(!marker.exists());
    let error = editor.run_line(":inspect git+x?commit=1").unwrap_err();
    assert_eq!(error.code, "bad_argument");
}

/// A lock entry that doesn't fit its source is `bad_lock`.
#[test]
fn bad_lock_entries() {
    let root = folder("bad-lock");
    let config = root.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let editor = Editor::with_config(&config);
    let entry = |source: &str, commit: &str| {
        format!(
            "version = 1\n[[plugin]]\nname = \"inspector\"\nsource = {}\n{commit}api = 0\nasked = []\ngrants = []\n",
            toml_string(source)
        )
    };
    let commit = format!("commit = \"{}\"\n", "a".repeat(40));
    let digest = format!("digest = \"sha256:{}\"\n", "b".repeat(64));
    let folder = format!("path+{}", root.display());
    for lock in [
        entry("git+https://example.com/x", ""),
        entry(&folder, &commit),
        // A git plugin's commit pins it; a digest is a folder's.
        entry("git+https://example.com/x", &format!("{commit}{digest}")),
        entry(&folder, "digest = \"md5:0123\"\n"),
        entry(
            &folder,
            &format!("digest = \"sha256:{}\"\n", "B".repeat(64)),
        ),
        // `changed` is `core.plugins`' answer, never the file's.
        entry(&folder, "changed = true\n"),
        "version = 2\n".to_owned(),
        "version = 1\n[[plugin]]\nname = \"inspector\"\n".to_owned(),
    ] {
        std::fs::write(config.join(PLUGINS_LOCK), &lock).unwrap();
        assert_eq!(
            editor.plugin("inspector").unwrap_err().code,
            "bad_lock",
            "{lock}"
        );
    }
}

/// A folder whose name starts with `git+` is typed with `./`.
#[test]
fn a_folder_named_like_git() {
    let root = folder("git-named");
    let plugin = root.join("git+x");
    std::fs::create_dir_all(&plugin).unwrap();
    write_plugin(&plugin, 0, "\"read\"");
    let mut editor = Editor::with_config(root.join("config"));
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    assert_eq!(asks["name"], "inspector");
    assert!(
        asks["source"].as_str().unwrap().starts_with("path+"),
        "{asks}"
    );
}

/// Two plugins whose names differ only in `-` and `_` would share their
/// commands' namespace (`foo_bar.`): the second is refused, at install and
/// at load (a `Plugins.lock` changed by hand).
#[test]
fn one_plugin_per_namespace() {
    let root = folder("namespace");
    let config = root.join("config");
    let mut editor = Editor::with_config(&config);
    for name in ["foo-bar", "foo_bar"] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("Oxeon.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n"),
        )
        .unwrap();
    }
    editor
        .run_line(&format!(":install {}", quoted(&root.join("foo-bar"))))
        .unwrap();
    let refused = editor
        .run_line(&format!(":install {}", quoted(&root.join("foo_bar"))))
        .unwrap_err();
    assert_eq!(refused.code, "namespace_taken", "{refused}");
    assert!(refused.message.contains("`foo-bar`"), "{refused}");
    // Both in the lock, by hand: neither loads.
    let lock = config.join(PLUGINS_LOCK);
    let text = std::fs::read_to_string(&lock).unwrap();
    let entry = &text[text.find("[[plugin]]").unwrap()..];
    let twin = entry
        .replace("name = \"foo-bar\"", "name = \"foo_bar\"")
        .replace("foo-bar\"", "foo_bar\"");
    std::fs::write(&lock, format!("{text}\n{twin}")).unwrap();
    for name in ["foo-bar", "foo_bar"] {
        let refused = editor.plugin(name).unwrap_err();
        assert_eq!(refused.code, "namespace_taken", "{name}: {refused}");
    }
}

/// A plugin named `name` in `dir`, asking for `read`, with a source file.
fn named_plugin(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"{name}\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"read\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.ox"), "pub fn plugin(app: &mut App) {}\n").unwrap();
}

/// `:uninstall` removes a plugin's entry, giving it, and nothing else; the
/// app is told (`take_uninstalled`). A name not installed is refused.
#[test]
fn uninstall_removes_the_entry() {
    let root = folder("uninstall");
    let config = root.join("config");
    let mut editor = Editor::with_config(&config);
    for name in ["inspector", "hierarchy"] {
        named_plugin(&root.join(name), name);
        editor
            .run_line(&format!(":install {} read", quoted(&root.join(name))))
            .unwrap();
    }
    let before = editor.run_line(":plugins").unwrap();
    let removed = editor.run_line(":uninstall inspector").unwrap();
    assert_eq!(removed, before[1], "{before}");
    assert_eq!(editor.take_uninstalled(), ["inspector"]);
    assert_eq!(editor.take_uninstalled(), Vec::<String>::new());
    assert_eq!(editor.run_line(":plugins").unwrap(), json!([before[0]]));
    let lock = std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap();
    assert!(!lock.contains("inspector"), "{lock}");
    assert_eq!(
        editor.plugin("inspector").unwrap_err().code,
        "not_installed"
    );
    assert!(editor.plugin("hierarchy").is_ok());
    // Its folder stays.
    assert!(root.join("inspector/Oxeon.toml").exists());

    let error = editor.run_line(":uninstall inspector").unwrap_err();
    assert_eq!(error.code, "not_installed");
    assert!(error.message.contains(":plugins"), "{error}");

    // Until the app takes it, an uninstalled plugin's calls are refused,
    // even installed again; the others' aren't.
    let hierarchy = editor.plugin("hierarchy").unwrap();
    editor.run_line(":uninstall hierarchy").unwrap();
    assert!(editor.uninstalling("hierarchy"));
    editor
        .run_line(&format!(
            ":install {} read",
            quoted(&root.join("hierarchy"))
        ))
        .unwrap();
    let error = editor
        .call_json_as(&hierarchy, json!({ "call": "ui.panels" }))
        .unwrap_err();
    assert_eq!(error.code, "not_granted");
    assert!(error.message.contains("was uninstalled"), "{error}");
    assert_eq!(editor.take_uninstalled(), ["hierarchy"]);
    assert!(!editor.uninstalling("hierarchy"));
    assert!(
        editor
            .call_json_as(&hierarchy, json!({ "call": "ui.panels" }))
            .is_ok()
    );
    let error = editor.run_line(":uninstall inspector").unwrap_err();
    assert_eq!(error.code, "not_installed");
    assert!(error.message.contains(":plugins"), "{error}");
    assert!(editor.take_uninstalled().is_empty());
    // A new editor reads the lockfile without it; installing it again works.
    assert_eq!(Editor::with_config(&config).installed().unwrap().len(), 1);
    editor
        .run_line(&format!(
            ":install {} read",
            quoted(&root.join("inspector"))
        ))
        .unwrap();
    assert!(editor.plugin("inspector").is_ok());
}

/// A folder plugin's entry records a digest of the files it's built from,
/// as `:inspect` shows it; files changed since don't stop it loading, with
/// the grants approved, and `:plugins` marks it `changed` until it's
/// installed again.
#[test]
fn a_folders_digest_records_its_files() {
    let root = folder("digest");
    let plugin = root.join("inspector");
    named_plugin(&plugin, "inspector");
    let config = root.join("config");
    let mut editor = Editor::with_config(&config);
    let asks = editor
        .run_line(&format!(":inspect {}", quoted(&plugin)))
        .unwrap();
    let digest = asks["digest"].as_str().unwrap().to_owned();
    assert!(digest.starts_with("sha256:"), "{digest}");
    assert_eq!(digest.len(), "sha256:".len() + 64, "{digest}");
    assert_eq!(oxeon_editor::digest(&plugin).unwrap(), digest);
    let installed = editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap();
    assert_eq!(installed["digest"], digest.as_str());
    let lock = std::fs::read_to_string(config.join(PLUGINS_LOCK)).unwrap();
    assert!(
        lock.lines().any(|l| l == format!("digest = \"{digest}\"")),
        "{lock}"
    );
    let changed = |editor: &Editor| editor.plugins().unwrap()[0].changed;
    // The lockfile as it is, never marked.
    std::fs::write(plugin.join("src/lib.ox"), "").unwrap();
    assert!(!editor.installed().unwrap()[0].changed);
    assert!(changed(&editor));
    std::fs::write(
        plugin.join("src/lib.ox"),
        "pub fn plugin(app: &mut App) {}\n",
    )
    .unwrap();
    assert!(!changed(&editor));
    assert!(
        editor.run_line(":plugins").unwrap()[0]
            .get("changed")
            .is_none()
    );

    // What it isn't built from changes nothing: other files, hidden
    // folders, `target`.
    std::fs::write(plugin.join("README.md"), "hello").unwrap();
    for sub in [".git", "target"] {
        std::fs::create_dir_all(plugin.join(sub)).unwrap();
        std::fs::write(plugin.join(sub).join("x.ox"), "fn f() {}").unwrap();
    }
    assert_eq!(oxeon_editor::digest(&plugin).unwrap(), digest);
    assert!(!changed(&editor));

    // A source file changed: it loads, with the grants approved, marked.
    std::fs::write(
        plugin.join("src/lib.ox"),
        "pub fn plugin(app: &mut App) { }\n",
    )
    .unwrap();
    assert!(changed(&editor));
    assert_eq!(editor.run_line(":plugins").unwrap()[0]["changed"], true);
    assert_eq!(
        editor.plugin("inspector").unwrap().grants(),
        [EditorGrant::Read]
    );
    // A new file is a change too, as is a renamed one.
    std::fs::write(
        plugin.join("src/lib.ox"),
        "pub fn plugin(app: &mut App) {}\n",
    )
    .unwrap();
    assert!(!changed(&editor));
    std::fs::write(plugin.join("src/more.ox"), "").unwrap();
    assert!(changed(&editor));
    std::fs::remove_file(plugin.join("src/more.ox")).unwrap();
    std::fs::rename(plugin.join("src/lib.ox"), plugin.join("src/main.ox")).unwrap();
    assert!(changed(&editor));
    // A changed folder asking for more is refused all the same.
    std::fs::write(
        plugin.join("Oxeon.toml"),
        "[package]\nname = \"inspector\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"edit\"]\n",
    )
    .unwrap();
    assert_eq!(editor.plugin("inspector").unwrap_err().code, "grants_grew");

    // Installed again, its digest is the files' now.
    editor
        .run_line(&format!(":install {} edit", quoted(&plugin)))
        .unwrap();
    assert!(!changed(&editor));
    assert_ne!(
        editor.installed().unwrap()[0].digest.as_deref(),
        Some(digest.as_str())
    );
    // A folder gone is changed, not an error.
    std::fs::remove_dir_all(&plugin).unwrap();
    assert!(changed(&editor));
}

/// A folder of more files and folders than a plugin's files are read
/// from can't be installed: its digest couldn't cover them.
#[test]
fn a_folder_too_big_for_a_digest_is_refused() {
    let root = folder("digest-big");
    let plugin = root.join("inspector");
    named_plugin(&plugin, "inspector");
    for i in 0..oxeon_editor::MAX_PLUGIN_ENTRIES {
        std::fs::write(plugin.join(format!("{i}.txt")), "").unwrap();
    }
    let mut editor = Editor::with_config(root.join("config"));
    let error = editor
        .run_line(&format!(":install {} read", quoted(&plugin)))
        .unwrap_err();
    assert_eq!(error.code, "bad_plugin");
    assert!(error.message.contains("more than"), "{error}");
}

/// A plugin's digest reads only regular files of a bounded size: a FIFO
/// named as a source is refused (reading it would wait forever or never
/// end), as is a file too large; a link to a file in the plugin's folder
/// counts as the file, a link to a folder isn't followed, and a link out
/// of it (to a device, a file, a folder) is refused.
#[cfg(unix)]
#[test]
fn a_digest_reads_only_bounded_regular_files() {
    use std::os::unix::fs::symlink;
    let root = folder("digest-special");
    let plugin = root.join("inspector");
    named_plugin(&plugin, "inspector");
    let refused = |what: &str| {
        let error = oxeon_editor::digest(&plugin).unwrap_err();
        assert_eq!(error.code, "bad_plugin", "{what}");
        error.message
    };
    let plain = oxeon_editor::digest(&plugin).unwrap();

    let fifo = plugin.join("pipe.ox");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    assert!(refused("fifo").contains("neither a file nor a folder"));
    std::fs::remove_file(&fifo).unwrap();

    // (A link out of the plugin's folder is refused before it's read.)
    symlink("/dev/zero", plugin.join("zero.ox")).unwrap();
    assert!(refused("device").contains("outside the plugin's folder"));
    std::fs::remove_file(plugin.join("zero.ox")).unwrap();

    let big = plugin.join("big.ox");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(oxeon_editor::MAX_PLUGIN_FILE_BYTES + 1)
        .unwrap();
    assert!(refused("large").contains("larger than"));
    std::fs::remove_file(&big).unwrap();

    // Many files each within the limit, too much in all.
    let each = oxeon_editor::MAX_PLUGIN_FILE_BYTES;
    for i in 0..=(oxeon_editor::MAX_PLUGIN_BYTES / each) {
        let file = std::fs::File::create(plugin.join(format!("part{i}.ox"))).unwrap();
        file.set_len(each).unwrap();
    }
    assert!(refused("total").contains("in all"));
    for i in 0..=(oxeon_editor::MAX_PLUGIN_BYTES / each) {
        std::fs::remove_file(plugin.join(format!("part{i}.ox"))).unwrap();
    }
    assert_eq!(oxeon_editor::digest(&plugin).unwrap(), plain);

    // Inside its folder, a link to a folder isn't followed; a link to a
    // file is read. Out of it, either is refused.
    let inside = plugin.join("target");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::write(inside.join("x.ox"), "fn x() {}").unwrap();
    symlink(&inside, plugin.join("linked.ox")).unwrap();
    assert_eq!(oxeon_editor::digest(&plugin).unwrap(), plain);
    symlink(inside.join("x.ox"), plugin.join("x.ox")).unwrap();
    assert_ne!(oxeon_editor::digest(&plugin).unwrap(), plain);
    let outside = root.join("outside.ox");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("y.ox"), "fn y() {}").unwrap();
    symlink(&outside, plugin.join("out.ox")).unwrap();
    assert!(refused("folder out").contains("outside the plugin's folder"));
    std::fs::remove_file(plugin.join("out.ox")).unwrap();
    symlink(outside.join("y.ox"), plugin.join("y.ox")).unwrap();
    assert!(refused("file out").contains("outside the plugin's folder"));
}
