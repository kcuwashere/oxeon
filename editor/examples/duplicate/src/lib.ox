//! The duplicate tool, as a command: `:duplicate` copies each selected
//! entity, and the copies become the selection (docs/editor/API.md,
//! "Editing the world: the edit log", spawning).
//!
//! An example plugin, written against the API every plugin gets, to copy
//! and change. It shows how a command is made and how a plugin copies an
//! entity:
//!
//! - `command.register` from a `Startup` system names the handler, a
//!   public function taking nothing; the handler reads the selection
//!   (`selection.get`), and answers with `command.reply`, or fails with
//!   `command.reply`'s error;
//! - a copy is one `world.get` of the entity, then one `world.spawn` of
//!   what it read, less the components `world.spawn` refuses (a stable id,
//!   `Children`, ...); `ChildOf` is kept, so the copy of a child is its
//!   sibling, and a component the game couldn't read is left out, as
//!   `world.get` lists it in `skipped`;
//! - each copy is an entry of the edit log, which `:revert` undoes (it
//!   despawns the copy);
//! - the answer lists each copy (`of`, `entity`) with what it left out and
//!   why, and each entity that couldn't be copied with the error;
//! - a plugin's calls may take 100 ms a frame, and a copy waits for the
//!   game's frames, so one run copies what fits in that time: the entities
//!   left become the selection, and running the command again copies them.
//!
//! It needs `edit` (`world.spawn`; reading the selection and the entities
//! and selecting the copies need `read`, which `edit` gives).

use bevy::prelude::*;
use editor::Json;
use editor::command;

/// What `world.spawn` refuses (API.md, "Editing the world: the edit
/// log"), by type path, with why, as the answer says it.
const NOT_SPAWNED: [(&str, &str); 7] = [
    ("oxeon_editor_companion::StableId", "a stable id names one entity"),
    ("oxeon_editor_companion::Internal", "it marks Bevy's own entities"),
    ("bevy_ecs::resource::IsResource", "it marks the entities Bevy keeps resources in"),
    ("bevy_ecs::hierarchy::Children", "the copy has no children"),
    ("bevy_window::window::Window", "it would open a window"),
    ("bevy_window::window::PrimaryWindow", "the game has one primary window"),
    ("bevy_ecs::entity_disabling::Disabled", "it would hide the copy"),
];

fn start() {
    let registered = command::register(
        "duplicate",
        "Copies each selected entity (as a sibling); the copies become the selection.",
        Vec::new(),
        "duplicate",
    );
    if let Err(e) = registered {
        warn!("duplicate: no command: {}: {}", e.code, e.message);
    }
}

/// The command's handler.
pub fn duplicate() {
    let replied = match duplicate_selection() {
        Ok(answer) => command::reply(answer),
        Err(e) => command::fail(&e.code, &e.message),
    };
    if let Err(e) = replied {
        warn!("duplicate: no reply: {}: {}", e.code, e.message);
    }
}

/// Copies the selected entities (the selection's first page) and selects
/// the copies: `{ copies: [{ of, entity, skipped }], failed: [{ of, code,
/// message }], not_copied, stopped? }`. A plugin's calls may take 100 ms a
/// frame, and a copy waits for the game's frames, so a run copies what fits:
/// when the time runs out first, `stopped` says why, `not_copied` counts
/// the entities left, and they become the selection, so running the
/// command again goes on with them.
fn duplicate_selection() -> Result<Json, editor::Error> {
    let selection = editor::selection::get()?;
    let Some(session) = selection.get("session").and_then(|s| s.as_u64()) else {
        return Err(editor::Error {
            code: "nothing_selected".to_string(),
            message: "select the entities to copy first (`:select`, or the hierarchy)".to_string(),
        });
    };
    let session = session as u32;
    let empty = Json::Array(Vec::new());
    let entities = selection.get("entities").unwrap_or(&empty);
    let mut selected = Vec::new();
    for i in 0..entities.len() {
        if let Some(bits) = entities.at(i).and_then(|e| e.as_u64()) {
            selected.push(bits);
        }
    }
    let after = selection.get("truncated").and_then(|t| t.as_u64()).unwrap_or(0);

    let mut copies = Vec::new();
    let mut failed = Vec::new();
    let mut spawned = Vec::new();
    let mut stopped = None;
    let mut done = 0;
    while done < selected.len() {
        let bits = selected[done];
        match copy(session, bits) {
            Ok((entity, skipped)) => {
                spawned.push(entity);
                copies.push(Json::Object(vec![
                    ("of".to_string(), number(bits)),
                    ("entity".to_string(), number(entity)),
                    ("skipped".to_string(), skipped),
                ]));
            }
            // The frame's calls are spent: this entity and the rest wait.
            Err(e) if out_of_calls(&e) => {
                stopped = Some(e);
                break;
            }
            Err(e) => failed.push(Json::Object(vec![
                ("of".to_string(), number(bits)),
                ("code".to_string(), Json::Str(e.code)),
                ("message".to_string(), Json::Str(e.message)),
            ])),
        }
        done += 1;
    }
    let left = selected.split_off(done);
    let mut answer = vec![
        ("copies".to_string(), Json::Array(copies)),
        ("failed".to_string(), Json::Array(failed)),
        ("not_copied".to_string(), number(left.len() as u64 + after)),
    ];
    if let Some(e) = stopped {
        let why = format!("{}: {}; the entities left are selected: run it again to copy them", e.code, e.message);
        answer.push(("stopped".to_string(), Json::Str(why)));
        editor::selection::set(session, left)?;
    } else if !spawned.is_empty() {
        // Nothing copied leaves the selection as it was.
        editor::selection::set(session, spawned)?;
    }
    Ok(Json::Object(answer))
}

/// Whether `e` is the plugin's calls running out for this frame.
fn out_of_calls(e: &editor::Error) -> bool {
    e.code == "too_slow" || e.code == "too_many_calls"
}

/// One copy of `bits`: the entity spawned, and what it left out (type
/// path to why), as an object.
fn copy(session: u32, bits: u64) -> Result<(u64, Json), editor::Error> {
    let read = editor::world::get(session, bits)?;
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    if let Some(Json::Object(components)) = read.get("components") {
        for (path, value) in components {
            match refused(path) {
                Some(why) => skipped.push((path.clone(), Json::Str(why.to_string()))),
                None => kept.push((path.clone(), value.clone())),
            }
        }
    }
    // What the game couldn't give: `world.get`'s own reasons.
    if let Some(Json::Object(unread)) = read.get("skipped") {
        for (path, why) in unread {
            skipped.push((path.clone(), why.clone()));
        }
    }
    let entity = editor::world::spawn(session, Json::Object(kept))?;
    Ok((entity, Json::Object(skipped)))
}

/// Why `world.spawn` refuses the component `path`, if it does.
fn refused(path: &str) -> Option<&'static str> {
    for (refused, why) in NOT_SPAWNED {
        if refused == path {
            return Some(why);
        }
    }
    None
}

fn number(n: u64) -> Json {
    Json::Number(n.to_string())
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, start);
}
