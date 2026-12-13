//! What the tests against dodge share: dodge started headless with the
//! companion, the editor attached to it, and the editor's app running the
//! example plugins (`editor/examples/`), installed from their folders.

// Each test file uses its part.
#![allow(dead_code)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use bevy::ecs::message::Messages;
use bevy::prelude::*;
use oxeon::{ModLog, ModReport};
use oxeon_editor::Editor;
use oxeon_editor_app::text_field::TextField;
use oxeon_editor_app::{Core, PluginRefused, Theme};
use serde_json::{Value, json};

pub const TOKEN: &str = "dodge-test-token-0123";
/// Two minutes of the game at most: the test stops it before.
const FRAMES: &str = "7200";

/// The game's process, stopped when dropped.
pub struct Game(Child);

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A port nothing listens on now.
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// dodge, headless, in a folder of its own (it keeps its best score in
/// `data/best.txt`).
pub fn start_dodge(port: u16) -> Game {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dodge-{port}"));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_dodge-dev"))
        .current_dir(&dir)
        .env("OXEON_GAME_HEADLESS", FRAMES)
        .env("DODGE_SEED", "1")
        .env("OXEON_EDITOR_PORT", port.to_string())
        .env("OXEON_EDITOR_TOKEN", TOKEN)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Game(child)
}

/// Attaches once the game listens (Bevy takes a moment to start).
pub fn attach(editor: &mut Editor, port: u16) -> Value {
    let line = format!("attach 127.0.0.1:{port} {TOKEN}");
    let start = Instant::now();
    loop {
        match editor.run_line(&line) {
            Ok(session) => return session,
            Err(error)
                if error.code == "unreachable" && start.elapsed() < Duration::from_secs(60) =>
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => panic!("attaching to dodge: {} ({})", error.message, error.code),
        }
    }
}

/// The example plugin `name`'s folder, as the user would install it.
pub fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../examples")
        .join(name)
}

/// `hex` (`#rrggbb`) as Bevy's colour, as the app makes the theme's.
pub fn rgb(hex: &str) -> Color {
    let [r, g, b] = oxeon_editor::parse_color(hex).unwrap();
    Color::srgb_u8(r, g, b)
}

/// The editor's app, headless, with what its plugins logged and reported.
pub struct Run {
    pub app: App,
    pub logs: Vec<String>,
    pub reports: Vec<ModReport>,
    pub refused: Vec<PluginRefused>,
}

impl Run {
    /// The editor's app with `plugins` installed from their folders, each
    /// with the grants given (space-separated, all it asks for), in a
    /// configuration folder of its own, `name`; two frames run.
    pub fn start(name: &str, plugins: &[(PathBuf, &str)]) -> Run {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&root);
        let mut editor = Editor::with_config(root.join("config"));
        for (folder, grants) in plugins {
            let installed = editor
                .run_line(&format!(":install \"{}\" {grants}", folder.display()))
                .unwrap();
            assert_eq!(
                installed["grants"],
                json!(grants.split_whitespace().collect::<Vec<_>>()),
                "{installed}"
            );
        }
        let mut app = oxeon_editor_app::app(editor);
        app.finish();
        app.cleanup();
        let mut run = Run {
            app,
            logs: Vec::new(),
            reports: Vec::new(),
            refused: Vec::new(),
        };
        run.frames(2);
        run
    }

    pub fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.app.update();
            let world = self.app.world_mut();
            self.logs.extend(
                world
                    .resource_mut::<Messages<ModLog>>()
                    .drain()
                    .map(|log| log.text),
            );
            self.reports
                .extend(world.resource_mut::<Messages<ModReport>>().drain());
            self.refused
                .extend(world.resource_mut::<Messages<PluginRefused>>().drain());
        }
    }

    pub fn editor(&mut self) -> Mut<'_, Core> {
        self.app.world_mut().resource_mut::<Core>()
    }

    pub fn line(&mut self, line: &str) -> Value {
        self.editor().editor.run_line(line).unwrap()
    }

    pub fn theme(&self) -> Theme {
        self.app.world().resource::<Theme>().clone()
    }

    /// No plugin was refused or failed.
    pub fn assert_ran(&self) {
        assert!(self.refused.is_empty(), "{:?}", self.refused);
        assert!(
            !self
                .reports
                .iter()
                .any(|r| matches!(r, ModReport::Failed(_) | ModReport::CompileFailed { .. })),
            "{:?}",
            self.reports
        );
    }

    /// The edit log panel's lines, each with its colour, once `done` holds
    /// for them (the rows are made again a frame after the event).
    pub fn log_lines_once(
        &mut self,
        done: impl Fn(&[(String, Color)]) -> bool,
    ) -> Vec<(String, Color)> {
        self.lines_once("edit_log.log", done)
    }

    /// The text lines in the edit log panel, top first.
    pub fn log_lines(&mut self) -> Vec<(String, Color)> {
        self.lines("edit_log.log")
    }

    /// The edit log panel's node of rows.
    pub fn log_rows(&mut self) -> Entity {
        self.rows("edit_log.log")
    }

    /// The lines of the panel `name`, each with its colour, once `done`
    /// holds for them.
    pub fn lines_once(
        &mut self,
        name: &str,
        done: impl Fn(&[(String, Color)]) -> bool,
    ) -> Vec<(String, Color)> {
        // (Bound by the clock, not a frame count: a panel's reads come
        // on their own timers.)
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            let lines = self.lines(name);
            if done(&lines) {
                return lines;
            }
            self.frames(1);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!(
            "not shown: {:?} {:?} {:?} {:?}",
            self.lines(name),
            self.refused,
            self.reports,
            self.logs
        );
    }

    /// The text lines in the panel `name`, top first: the panel's one node
    /// of rows (made again on each refresh), then its children. A line
    /// without text of its own (a row with buttons) is its first child's,
    /// then its text field's value, if it has one.
    pub fn lines(&mut self, name: &str) -> Vec<(String, Color)> {
        self.line_entities(name)
            .into_iter()
            .map(|(text, color, _)| (text, color))
            .collect()
    }

    /// The panel's lines as [`Run::lines`] reads them, each with its node.
    pub fn line_entities(&mut self, name: &str) -> Vec<(String, Color, Entity)> {
        let Some(panel) = self.panel(name) else {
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
                let label = match world.get::<Text>(e) {
                    Some(_) => e,
                    None => world.get::<Children>(e).expect("a line without text")[0],
                };
                // A text field's value follows its label.
                let mut text = world.get::<Text>(label).unwrap().0.clone();
                if let Some(field) = world
                    .get::<Children>(e)
                    .into_iter()
                    .flatten()
                    .find_map(|c| world.get::<TextField>(*c))
                {
                    text.push_str(&field.value);
                }
                (text, world.get::<TextColor>(label).unwrap().0, e)
            })
            .collect()
    }

    /// The node of the panel `name`'s line `text`.
    pub fn line_entity(&mut self, name: &str, text: &str) -> Entity {
        let lines = self.line_entities(name);
        lines
            .iter()
            .find(|(t, _, _)| t == text)
            .unwrap_or_else(|| panic!("no line {text:?}: {lines:?}"))
            .2
    }

    /// Presses the button `entity`, as Bevy UI does when it's clicked
    /// (its `Activate`); the app is headless, so nothing else does.
    pub fn press(&mut self, entity: Entity) {
        self.app
            .world_mut()
            .trigger(bevy_ui_widgets::Activate { entity });
    }

    /// The node of the panel `name` (`edit_log.log`).
    pub fn panel(&mut self, name: &str) -> Option<Entity> {
        let panels = self.line(":panels");
        panels
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .map(|p| Entity::from_bits(p["entity"].as_u64().unwrap()))
    }

    /// The node of rows of the panel `name`.
    pub fn rows(&mut self, name: &str) -> Entity {
        let panel = self.panel(name).unwrap();
        self.app.world().get::<Children>(panel).unwrap()[0]
    }
}

/// The first of a panel's lines is `text`.
pub fn first(lines: &[(String, Color)], text: &str) -> bool {
    lines.first().is_some_and(|(t, _)| t == text)
}
