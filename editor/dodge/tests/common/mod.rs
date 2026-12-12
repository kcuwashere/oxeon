//! What the tests against dodge share: dodge started headless with the
//! companion, and the editor attached to it.

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use oxeon_editor::Editor;
use serde_json::Value;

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
