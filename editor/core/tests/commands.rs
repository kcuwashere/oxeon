//! Plugins' commands in the core, with plugins' code stood in for by Rust
//! (`PluginCode`): names, limits and how deep commands nest. The app's
//! `tests/commands.rs` runs real plugins.

use std::sync::Arc;

use oxeon_editor::{
    ApiError, Call, CommandSpec, Editor, EditorGrant, MAX_COMMAND_DEPTH, MAX_COMMANDS_PER_PLUGIN,
    Plugin, PluginCode,
};
use serde_json::{Value, json};

/// Each plugin's handler `run:<line>` runs `<line>` as the plugin and
/// replies with its value or its error's code; `log` reads the edit log.
struct Code;

impl PluginCode for Code {
    fn has(&self, _plugin: &str, function: &str) -> bool {
        function.starts_with("run:") || function == "log"
    }

    fn run(&self, editor: &mut Editor, plugin: &Plugin, function: &str) -> Result<(), ApiError> {
        let outcome = match function.strip_prefix("run:") {
            Some(line) => editor.call_as(
                plugin,
                Call::CommandRun {
                    line: line.to_owned(),
                },
            ),
            None => editor.call_as(plugin, Call::LogList),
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
    assert_eq!(editor.run_line(":my_tool.log"), Ok(json!([])));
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
