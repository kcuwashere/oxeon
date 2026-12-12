//! The edit log panel (`editor/examples/edit_log`), the editor's first
//! example plugin, against dodge: installed from its folder as a user
//! installs it, run by the editor's app headless, its panel's rows read
//! from the app's world as the user edits dodge's score text.

mod common;

use std::path::{Path, PathBuf};

use bevy::ecs::message::Messages;
use bevy::prelude::*;
use oxeon::ModReport;
use oxeon_editor::Editor;
use oxeon_editor_app::{Core, PluginRefused, Theme};
use serde_json::{Value, json};

use common::{attach, free_port, start_dodge};

/// The example's folder, as the user would install it.
fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/edit_log")
}

struct Run {
    app: App,
    reports: Vec<ModReport>,
    refused: Vec<PluginRefused>,
}

impl Run {
    /// The editor's app with the example installed (with `read`, all it
    /// asks for) in a configuration folder of its own, `name`.
    fn start(name: &str) -> Run {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("edit-log-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        let mut editor = Editor::with_config(root.join("config"));
        let installed = editor
            .run_line(&format!(":install \"{}\" read", example().display()))
            .unwrap();
        assert_eq!(installed["grants"], json!(["read"]), "{installed}");
        let mut app = oxeon_editor_app::app(editor);
        app.finish();
        app.cleanup();
        let mut run = Run {
            app,
            reports: Vec::new(),
            refused: Vec::new(),
        };
        run.frames(2);
        run
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.app.update();
            let world = self.app.world_mut();
            self.reports
                .extend(world.resource_mut::<Messages<ModReport>>().drain());
            self.refused
                .extend(world.resource_mut::<Messages<PluginRefused>>().drain());
        }
    }

    fn editor(&mut self) -> Mut<'_, Core> {
        self.app.world_mut().resource_mut::<Core>()
    }

    fn line(&mut self, line: &str) -> Value {
        self.editor().editor.run_line(line).unwrap()
    }

    /// The panel's lines, each with its colour, once `done` holds for them
    /// (the rows are made again a frame after the event).
    fn lines_once(&mut self, done: impl Fn(&[(String, Color)]) -> bool) -> Vec<(String, Color)> {
        for _ in 0..50 {
            let lines = self.lines();
            if done(&lines) {
                return lines;
            }
            self.frames(1);
        }
        panic!(
            "not shown: {:?} {:?} {:?}",
            self.lines(),
            self.refused,
            self.reports
        );
    }

    /// The text lines in the panel, top first: the panel's one node of rows
    /// (made again on each refresh), then its children.
    fn lines(&mut self) -> Vec<(String, Color)> {
        let Some(panel) = self.panel() else {
            return Vec::new();
        };
        let world = self.app.world();
        let Some(rows) = world.get::<Children>(panel) else {
            return Vec::new();
        };
        assert_eq!(rows.len(), 1, "one node of rows");
        let Some(lines) = world.get::<Children>(rows[0]) else {
            return Vec::new();
        };
        lines
            .iter()
            .map(|e| {
                (
                    world.get::<Text>(e).unwrap().0.clone(),
                    world.get::<TextColor>(e).unwrap().0,
                )
            })
            .collect()
    }

    fn panel(&mut self) -> Option<Entity> {
        let panels = self.line(":panels");
        panels
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "edit_log.log")
            .map(|p| Entity::from_bits(p["entity"].as_u64().unwrap()))
    }

    fn rows(&mut self) -> Entity {
        let panel = self.panel().unwrap();
        self.app.world().get::<Children>(panel).unwrap()[0]
    }

    fn theme(&self) -> Theme {
        self.app.world().resource::<Theme>().clone()
    }
}

fn first(lines: &[(String, Color)], text: &str) -> bool {
    lines.first().is_some_and(|(t, _)| t == text)
}

/// The panel lists the edits made to dodge, newest first, as they're
/// applied, overwritten by the game and reverted, each line in the colour
/// its state takes from the theme, and restyles when the theme changes.
#[test]
fn the_edit_log_panel_follows_edits_to_dodge() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start("panel");
    let theme = run.theme();
    assert_eq!(
        run.lines_once(|l| first(l, "No edits yet")),
        [("No edits yet".to_owned(), theme.text_muted)],
        "{:?} {:?}",
        run.refused,
        run.reports
    );
    assert!(run.refused.is_empty(), "{:?}", run.refused);
    let panels = run.line(":panels");
    assert_eq!(panels[0]["title"], "Edit log");
    assert_eq!(panels[0]["dock"], "bottom");
    let rows = run.rows();
    assert_eq!(
        run.app.world().get::<BackgroundColor>(rows).map(|b| b.0),
        Some(theme.surface)
    );

    attach(&mut run.editor().editor, port);
    run.line("set #score Transform.translation.1 100");
    assert_eq!(
        run.lines_once(|l| first(l, "1 edit")),
        [
            ("1 edit".to_owned(), theme.text_muted),
            (
                "1 applied #score Transform.translation.1: 280.0 -> 100".to_owned(),
                theme.text
            ),
        ]
    );

    // dodge writes its score text every frame: overwritten, a warning.
    run.line("set #score Text2d \"hello there\"");
    let lines = run.lines_once(|l| first(l, "2 edits, newest first"));
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines[1]
            .0
            .starts_with("2 overwritten #score Text2d: \"score "),
        "{lines:?}"
    );
    assert!(lines[1].0.ends_with(" -> \"hello there\""), "{lines:?}");
    assert_eq!(lines[1].1, theme.warning);

    run.line("revert 1");
    let lines = run.lines_once(|l| l.len() == 3 && l[2].0.starts_with("1 reverted"));
    assert_eq!(
        lines[2],
        (
            "1 reverted #score Transform.translation.1: 280.0 -> 100".to_owned(),
            theme.text_muted
        )
    );

    // Another theme: the rows are made again in its colours and sizes.
    run.editor()
        .editor
        .call_json(
            json!({ "call": "theme.define", "name": "mine.light", "tokens": {
                "surface": "#fafafa", "surface_raised": "#eeeeee", "text": "#1a1a1a",
                "text_muted": "#595959", "accent": "#0b5cad", "selection": "#cce0ff",
                "warning": "#7a4d00", "error": "#b00020", "border": "#c0c0c0",
                "space": [3.0, 6.0, 12.0, 24.0], "font_size_small": 13.0, "font_size": 15.0,
                "font_size_large": 20.0, "line_height": 1.5
            }}),
        )
        .unwrap();
    run.line(":theme mine.light");
    run.frames(2);
    let light = run.theme();
    assert_eq!(light.name, "mine.light");
    let lines = run.lines();
    assert_eq!(
        lines.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
        [light.text_muted, light.warning, light.text_muted]
    );
    let rows = run.rows();
    let world = run.app.world();
    assert_eq!(
        world.get::<BackgroundColor>(rows).map(|b| b.0),
        Some(light.surface)
    );
    let node = world.get::<Node>(rows).unwrap();
    assert_eq!(node.padding.left, Val::Px(6.0));
    assert_eq!(node.row_gap, Val::Px(13.0 * 0.5));
    let first = world.get::<Children>(rows).unwrap()[0];
    assert_eq!(
        world.get::<TextFont>(first).map(|f| f.font_size),
        Some(FontSize::Px(13.0))
    );

    assert!(
        !run.reports
            .iter()
            .any(|r| matches!(r, ModReport::Failed(_))),
        "{:?}",
        run.reports
    );
}

/// A long log shows its newest 50 entries, and counts the rest.
#[test]
fn the_edit_log_panel_shows_the_newest_entries() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut run = Run::start("long");
    attach(&mut run.editor().editor, port);
    for i in 0..52 {
        run.line(&format!("set #score Transform.translation.0 {i}"));
    }
    let lines = run.lines_once(|l| first(l, "52 edits, newest first"));
    assert_eq!(lines.len(), 52, "{lines:?}");
    assert_eq!(
        lines[1].0,
        "52 applied #score Transform.translation.0: 50.0 -> 51"
    );
    assert!(lines[50].0.starts_with("3 applied "), "{lines:?}");
    assert_eq!(lines[51].0, "2 earlier not shown");
}
