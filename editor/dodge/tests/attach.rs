//! The editor against its reference game (docs/EDITOR.md): dodge runs
//! headless with the companion, and the editor attaches and reads one of
//! its entities by stable id.

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use oxeon_editor::Editor;
use serde_json::{Value, json};

const TOKEN: &str = "dodge-test-token-0123";
/// Two minutes of the game at most: the test stops it before.
const FRAMES: &str = "7200";

/// The game's process, stopped when dropped.
struct Game(Child);

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A port nothing listens on now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// dodge, headless, in a folder of its own (it keeps its best score in
/// `data/best.txt`).
fn start_dodge(port: u16) -> Game {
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
fn attach(editor: &mut Editor, port: u16) -> Value {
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

#[test]
fn reads_dodges_score_text_by_stable_id() {
    let port = free_port();
    let _game = start_dodge(port);
    let mut editor = Editor::new();
    let session = attach(&mut editor, port);
    assert_eq!(session["bevy"], json!("0.20"));
    assert_eq!(session["state"], json!("attached"));

    let score = editor.run_line("get #score").unwrap();
    assert_eq!(score["id"], json!("score"));
    assert!(score["entity"].is_u64(), "{score}");
    let components = &score["components"];
    let text = components["bevy_sprite::text2d::Text2d"].as_str().unwrap();
    assert!(text.starts_with("score "), "{text}");
    assert_eq!(
        components["bevy_transform::components::transform::Transform"]["translation"],
        json!([0.0, 280.0, 1.0])
    );
    // dodge's own marker isn't registered for reflection: listed, not read.
    assert!(
        score["skipped"]["dodge_dev::dodge::ScoreText"].is_string(),
        "{score}"
    );

    // One component, by its short name; the camera by its id.
    let text = editor.run_line("get #score Text2d").unwrap();
    assert_eq!(text["components"].as_object().unwrap().len(), 1, "{text}");
    let camera = editor.run_line("get #camera").unwrap();
    assert!(
        camera["components"]["bevy_camera::components::Camera2d"].is_object(),
        "{camera}"
    );
    assert_ne!(camera["entity"], score["entity"]);

    // Dodge's time per frame, and the editor's share of it.
    let timing = editor.run_line("timing").unwrap();
    assert!(timing["frames"].as_u64().unwrap() > 0, "{timing}");
    assert!(
        timing["remote_us"].as_u64().unwrap() <= timing["frame_us"].as_u64().unwrap(),
        "{timing}"
    );
}

/// Edits through the edit log: the score text's place, which nothing in
/// dodge moves, is applied and reverted; its text, which dodge writes every
/// frame, is overwritten by the game.
#[test]
fn edits_dodges_score_text() {
    const TRANSFORM: &str = "bevy_transform::components::transform::Transform";
    const TEXT: &str = "bevy_sprite::text2d::Text2d";
    let port = free_port();
    let _game = start_dodge(port);
    let mut editor = Editor::new();
    attach(&mut editor, port);

    let entry = editor
        .run_line("set #score Transform.translation.1 100")
        .unwrap();
    assert_eq!(entry["id"], json!("score"));
    assert_eq!(entry["component"], json!(TRANSFORM));
    assert_eq!((&entry["old"], &entry["new"]), (&json!(280.0), &json!(100)));
    assert_eq!(entry["state"], json!("applied"), "{entry}");
    let score = editor.run_line("get #score Transform").unwrap();
    assert_eq!(
        score["components"][TRANSFORM]["translation"],
        json!([0.0, 100.0, 1.0])
    );

    let reverted = editor.run_line("revert 1").unwrap();
    assert_eq!(reverted["state"], json!("reverted"));
    let score = editor.run_line("get #score Transform").unwrap();
    assert_eq!(
        score["components"][TRANSFORM]["translation"],
        json!([0.0, 280.0, 1.0])
    );

    // dodge's `show_score` writes the text every frame it differs.
    let entry = editor
        .run_line("set #score Text2d \"hello there\"")
        .unwrap();
    assert_eq!(entry["component"], json!(TEXT));
    assert_eq!(entry["new"], json!("hello there"));
    assert!(
        entry["old"].as_str().unwrap().starts_with("score "),
        "{entry}"
    );
    assert_eq!(entry["state"], json!("overwritten"), "{entry}");
    assert_eq!(code_of(editor.run_line("revert 2")), "overwritten");
    let text = editor.run_line("get #score Text2d").unwrap();
    assert!(
        text["components"][TEXT]
            .as_str()
            .unwrap()
            .starts_with("score "),
        "{text}"
    );
    let log = editor.run_line("log").unwrap();
    let states: Vec<&Value> = log
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["state"])
        .collect();
    assert_eq!(states, [&json!("reverted"), &json!("overwritten")]);
}

fn code_of(result: Result<Value, oxeon_editor::ApiError>) -> String {
    result.expect_err("an error").code
}
