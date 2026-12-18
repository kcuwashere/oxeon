//! The UI's calls in the core (docs/editor/API.md, "UI"): names in the
//! caller's namespace, one owner per name, the user's commands. (The app's
//! `tests/ui.rs` checks the nodes.)

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use oxeon_editor::{Editor, Plugin, UiChange};
use serde_json::{Value, json};

/// An editor whose panels' entities count up from 100.
fn editor() -> Editor {
    let mut editor = Editor::new();
    let next = AtomicU64::new(100);
    editor.set_ui_entities(Arc::new(move || next.fetch_add(1, Ordering::Relaxed)));
    editor
}

fn call(editor: &mut Editor, plugin: &Plugin, message: Value) -> Result<Value, String> {
    editor.call_json_as(plugin, message).map_err(|e| e.code)
}

#[test]
fn panels_are_named_in_the_plugins_namespace() {
    let mut editor = editor();
    let alpha = Plugin::new("alpha-panel", []);
    let beta = Plugin::new("beta", []);
    let panel = call(
        &mut editor,
        &alpha,
        json!({ "call": "ui.panel", "name": "main", "title": "Alpha", "dock": "bottom" }),
    )
    .unwrap();
    assert_eq!(
        panel,
        json!({ "name": "alpha_panel.main", "title": "Alpha", "dock": "bottom", "entity": 100, "shown": true })
    );
    let open =
        |name: &str| json!({ "call": "ui.panel", "name": name, "title": "", "dock": "left" });
    for name in ["beta.main", "core.main", "alpha_panel.Main", "alpha_panel."] {
        assert_eq!(
            call(&mut editor, &alpha, open(name)),
            Err("bad_name".into()),
            "{name}"
        );
    }
    assert_eq!(
        call(
            &mut editor,
            &alpha,
            json!({ "call": "ui.panel", "name": "x", "title": "", "dock": "top" })
        ),
        Err("bad_call".into())
    );
    let long = "t".repeat(oxeon_editor::MAX_TITLE + 1);
    assert_eq!(
        call(
            &mut editor,
            &alpha,
            json!({ "call": "ui.panel", "name": "x", "title": long, "dock": "left" })
        ),
        Err("bad_argument".into())
    );
    // A title shows what it holds: no control, bidirectional or zero-width
    // characters.
    for title in ["a\u{1b}[2J", "a\nb", "evil\u{202e}txt", "a\u{200b}b"] {
        assert_eq!(
            call(
                &mut editor,
                &alpha,
                json!({ "call": "ui.panel", "name": "x", "title": title, "dock": "left" })
            ),
            Err("bad_argument".into()),
            "{title:?}"
        );
    }
    // Another plugin can't close it; the user's name may be any, but not
    // one a plugin has.
    assert_eq!(
        call(
            &mut editor,
            &beta,
            json!({ "call": "ui.close", "name": "alpha_panel.main" })
        ),
        Err("bad_name".into())
    );
    assert_eq!(
        editor.call_json(open("alpha_panel.main")).unwrap_err().code,
        "taken"
    );
    // Made again by its plugin: replaced, with a new node.
    let again = call(&mut editor, &alpha, open("main")).unwrap();
    assert_eq!(again["entity"], 101);
    assert_eq!(
        editor.take_ui_changes(),
        [
            UiChange::Opened {
                panel: serde_json::from_value(panel).unwrap(),
                owner: Some("alpha-panel".into()),
            },
            UiChange::Closed { entity: 100 },
            UiChange::Opened {
                panel: serde_json::from_value(again).unwrap(),
                owner: Some("alpha-panel".into()),
            },
        ]
    );
    let listed = call(&mut editor, &beta, json!({ "call": "ui.panels" })).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["dock"], "left");
    assert_eq!(
        call(
            &mut editor,
            &alpha,
            json!({ "call": "ui.close", "name": "main" })
        ),
        Ok(json!({}))
    );
    assert_eq!(
        call(
            &mut editor,
            &alpha,
            json!({ "call": "ui.close", "name": "main" })
        ),
        Err("no_panel".into())
    );
    assert_eq!(editor.take_ui_changes(), [UiChange::Closed { entity: 101 }]);
}

/// The user hides and shows panels; a plugin can't, whatever its grants.
#[test]
fn hiding_is_the_users() {
    let mut editor = editor();
    let alpha = Plugin::new("alpha", [oxeon_editor::EditorGrant::Full]);
    call(
        &mut editor,
        &alpha,
        json!({ "call": "ui.panel", "name": "main", "title": "A", "dock": "right" }),
    )
    .unwrap();
    editor.take_ui_changes();
    assert_eq!(
        call(
            &mut editor,
            &alpha,
            json!({ "call": "command.run", "line": "hide alpha.main" })
        ),
        Err("not_granted".into())
    );
    let hidden = editor.run_line(":hide alpha.main").unwrap();
    assert_eq!(hidden["shown"], false);
    assert_eq!(editor.run_line(":panels").unwrap()[0]["shown"], false);
    editor.run_line(":show alpha.main").unwrap();
    assert_eq!(
        editor.take_ui_changes(),
        [
            UiChange::Shown {
                entity: 100,
                shown: false
            },
            UiChange::Shown {
                entity: 100,
                shown: true
            },
        ]
    );
    editor.close_panels_of("alpha");
    assert_eq!(editor.run_line(":panels").unwrap(), json!([]));
}

/// Without the app, the core has no UI.
#[test]
fn without_the_app_there_are_no_panels() {
    let mut editor = Editor::new();
    let error = editor
        .call_json(json!({ "call": "ui.panel", "name": "core.x", "title": "", "dock": "left" }))
        .unwrap_err();
    assert_eq!(error.code, "unavailable");
}

/// A plugin has at most `MAX_PANELS` panels, each name at most
/// `MAX_PANEL_NAME` bytes; replacing one of its own is no new one.
#[test]
fn panels_are_limited() {
    let mut editor = editor();
    let alpha = Plugin::new("alpha", []);
    let open =
        |name: &str| json!({ "call": "ui.panel", "name": name, "title": "", "dock": "left" });
    for i in 0..oxeon_editor::MAX_PANELS {
        call(&mut editor, &alpha, open(&format!("p{i}"))).unwrap();
    }
    assert_eq!(
        call(&mut editor, &alpha, open("one_more")),
        Err("too_many_panels".into())
    );
    call(&mut editor, &alpha, open("p0")).unwrap();
    // Another plugin's count is its own; the user's isn't limited.
    call(&mut editor, &Plugin::new("beta", []), open("main")).unwrap();
    editor.call_json(open("user.extra")).unwrap();
    call(
        &mut editor,
        &alpha,
        json!({ "call": "ui.close", "name": "p1" }),
    )
    .unwrap();
    call(&mut editor, &alpha, open("one_more")).unwrap();

    let long = "n".repeat(oxeon_editor::MAX_PANEL_NAME);
    assert_eq!(
        call(&mut editor, &Plugin::new("beta", []), open(&long)),
        Err("bad_name".into())
    );
    assert_eq!(
        editor
            .call_json(open(&format!("user.{long}")))
            .unwrap_err()
            .code,
        "bad_name"
    );
    let fits = "n".repeat(oxeon_editor::MAX_PANEL_NAME - "beta.".len());
    call(&mut editor, &Plugin::new("beta", []), open(&fits)).unwrap();
}

/// A plugin unloaded, or reloaded without making its panels again, loses
/// them; the others' stay.
#[test]
fn an_unloaded_plugins_panels_go() {
    let mut editor = editor();
    let open =
        |name: &str| json!({ "call": "ui.panel", "name": name, "title": "", "dock": "left" });
    call(&mut editor, &Plugin::new("alpha", []), open("a")).unwrap();
    call(&mut editor, &Plugin::new("alpha", []), open("b")).unwrap();
    call(&mut editor, &Plugin::new("beta", []), open("main")).unwrap();
    editor.call_json(open("user.mine")).unwrap();
    editor.take_ui_changes();
    editor.plugin_unloaded("alpha");
    assert_eq!(
        editor.take_ui_changes(),
        [
            UiChange::Closed { entity: 100 },
            UiChange::Closed { entity: 101 }
        ]
    );
    let names: Vec<String> = editor.panels().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["beta.main", "user.mine"]);
    // Loaded again, it starts with none and may make them again.
    call(&mut editor, &Plugin::new("alpha", []), open("a")).unwrap();
    assert_eq!(editor.panels().len(), 3);
}
