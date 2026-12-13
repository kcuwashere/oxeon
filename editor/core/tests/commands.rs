//! Plugins' commands in the core, with plugins' code stood in for by Rust
//! (`PluginCode`): names, limits and how deep commands nest. The app's
//! `tests/commands.rs` runs real plugins.

use std::sync::Arc;

use oxeon_editor::{
    ApiError, Call, CommandSpec, Editor, EditorGrant, MAX_COMMAND_DEPTH, MAX_COMMAND_VALUE,
    MAX_COMMANDS_PER_PLUGIN, Plugin, PluginCode,
};
use serde_json::{Value, json};

/// Each plugin's handler `run:<line>` runs `<line>` as the plugin and
/// replies with its value or its error's code; `log` reads the edit log.
struct Code;

impl PluginCode for Code {
    fn has(&self, _plugin: &str, function: &str) -> bool {
        function.starts_with("run:")
            || function.starts_with("reply:")
            || function == "log"
            || function.starts_with("oxeon_")
    }

    fn run(&self, editor: &mut Editor, plugin: &Plugin, function: &str) -> Result<(), ApiError> {
        if let Some(size) = function.strip_prefix("reply:") {
            let big = "x".repeat(size.parse().unwrap());
            return editor
                .call_as(
                    plugin,
                    Call::CommandReply {
                        value: Some(Value::String(big)),
                        error: None,
                    },
                )
                .map(|_| ());
        }
        let outcome = match function.strip_prefix("run:") {
            Some(line) => editor.call_as(
                plugin,
                Call::CommandRun {
                    line: line.to_owned(),
                },
            ),
            None => editor.call_as(
                plugin,
                Call::LogList {
                    offset: None,
                    limit: None,
                },
            ),
        };
        let value = match outcome {
            Ok(value) => value,
            Err(e) => Value::String(e.code),
        };
        editor
            .call_as(
                plugin,
                Call::CommandReply {
                    value: Some(value),
                    error: None,
                },
            )
            .map(|_| ())
    }
}

fn editor() -> Editor {
    let mut editor = Editor::new();
    editor.set_plugin_code(Arc::new(Code));
    editor
}

fn register(
    editor: &mut Editor,
    plugin: &Plugin,
    name: &str,
    handler: &str,
) -> Result<Value, ApiError> {
    editor.call_as(
        plugin,
        Call::CommandRegister {
            spec: CommandSpec {
                name: name.to_owned(),
                summary: String::new(),
                args: Vec::new(),
            },
            handler: handler.to_owned(),
        },
    )
}

/// A plugin's namespace is its package's name with `-` as `_`; a plugin
/// named `core` still can't register in `core.`.
#[test]
fn a_plugin_registers_in_its_own_namespace() {
    let mut editor = editor();
    let tool = Plugin::new("my-tool", [EditorGrant::Read]);
    register(&mut editor, &tool, "log", "log").unwrap();
    assert_eq!(
        editor.run_line(":my_tool.log"),
        Ok(json!({ "entries": [], "truncated": 0 }))
    );
    let core = Plugin::new("core", []);
    let refused = register(&mut editor, &core, "mine", "log").unwrap_err();
    assert_eq!(refused.code, "bad_name", "{refused}");
    // Without the app, there's no plugin code to run.
    let mut bare = Editor::new();
    let refused = register(&mut bare, &tool, "log", "log").unwrap_err();
    assert_eq!(refused.code, "unavailable", "{refused}");
}

/// Commands nest at most `MAX_COMMAND_DEPTH` deep; a plugin registers at
/// most `MAX_COMMANDS_PER_PLUGIN`, and replacing its own isn't one more.
#[test]
fn commands_nest_and_count_within_limits() {
    assert_eq!(MAX_COMMAND_DEPTH, 2);
    let mut editor = editor();
    let names = ["a", "b", "c"];
    for (i, name) in names.iter().enumerate() {
        let plugin = Plugin::new(*name, []);
        let next = names.get(i + 1).copied().unwrap_or("a");
        register(&mut editor, &plugin, "go", &format!("run:{next}.go")).unwrap();
    }
    // a runs b's, whose handler runs c's: the third, refused.
    assert_eq!(editor.run_line(":a.go"), Ok(json!("too_deep")));
    // c runs a's, which runs b's: within the limit; b's runs c's, which
    // waits further up.
    assert_eq!(editor.run_line(":c.go"), Ok(json!("too_deep")));

    let many = Plugin::new("many", []);
    for i in 0..MAX_COMMANDS_PER_PLUGIN {
        register(&mut editor, &many, &format!("c{i}"), "log").unwrap();
    }
    let refused = register(&mut editor, &many, "one_more", "log").unwrap_err();
    assert_eq!(refused.code, "too_many_commands", "{refused}");
    register(&mut editor, &many, "c0", "log").unwrap();
    let long = "x".repeat(5000);
    let refused = editor
        .call_as(
            &many,
            Call::CommandRegister {
                spec: CommandSpec {
                    name: "many.c1".to_owned(),
                    summary: long,
                    args: Vec::new(),
                },
                handler: "log".to_owned(),
            },
        )
        .unwrap_err();
    assert_eq!(refused.code, "too_large", "{refused}");
}

/// `command.args` and `command.reply` are for a handler while it runs.
#[test]
fn args_and_reply_are_the_handlers() {
    let mut editor = editor();
    let plugin = Plugin::new("p", []);
    let refused = editor.call_as(&plugin, Call::CommandArgs).unwrap_err();
    assert_eq!(refused.code, "no_command", "{refused}");
    let refused = editor.call(Call::CommandArgs).unwrap_err();
    assert_eq!(refused.code, "no_command", "{refused}");
}

/// A handler naming the runtime's own exports (`oxeon_init`, ...) is
/// refused, even where the module has them.
#[test]
fn oxeon_exports_arent_handlers() {
    let mut editor = editor();
    let plugin = Plugin::new("p", []);
    let refused = register(&mut editor, &plugin, "init", "oxeon_init").unwrap_err();
    assert_eq!(refused.code, "bad_handler", "{refused}");
}

/// A command's arguments and its reply are at most `MAX_COMMAND_VALUE`
/// bytes each, as JSON: past it, `too_large`.
#[test]
fn args_and_reply_are_capped() {
    let mut editor = editor();
    let plugin = Plugin::new("p", []);
    register(
        &mut editor,
        &plugin,
        "big",
        &format!("reply:{}", MAX_COMMAND_VALUE + 1),
    )
    .unwrap();
    register(&mut editor, &plugin, "fits", "reply:1000").unwrap();
    register(&mut editor, &plugin, "echo", "log").unwrap();
    let refused = editor.run_line(":big").unwrap_err();
    // The reply was refused, so the command has none: the handler's
    // error is the reply call's.
    assert_eq!(refused.code, "too_large", "{refused}");
    assert_eq!(
        editor.run_line(":fits").unwrap().as_str().unwrap().len(),
        1000
    );
    // Arguments: a line past the limit.
    let spec = CommandSpec {
        name: "p.words".to_owned(),
        summary: String::new(),
        args: vec![oxeon_editor::ArgSpec::new("w", oxeon_editor::ArgKind::String).many()],
    };
    editor
        .call_as(
            &plugin,
            Call::CommandRegister {
                spec,
                handler: "log".to_owned(),
            },
        )
        .unwrap();
    let line = format!(":p.words {}", "y".repeat(MAX_COMMAND_VALUE));
    let refused = editor.run_line(&line).unwrap_err();
    assert_eq!(refused.code, "too_large", "{refused}");
}
