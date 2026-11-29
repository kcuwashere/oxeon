//! The game in a web page: the page sends mods' source text in, and hears
//! back the game's bindings and what happened to each mod, as JSON.
//!
//! ```js
//! import init, { start, load_mod, unload_mod, set_paused, reset_hud, set_listener }
//!     from "./oxeon_playground.js";
//! await init();
//! set_listener((json) => console.log(JSON.parse(json)));
//! start("#game");
//! load_mod("orbit.ox", source);
//! ```
//!
//! Events: `{"type": "bindings", "text": ..}` once, then for each mod
//! `{"type": "loaded", "name", "systems"}`, `{"type": "compile_failed",
//! "name", "errors", "kept_previous"}` or `{"type": "disabled", "name",
//! "system", "error"}`, and `{"type": "log", "name", "level", "text"}` for
//! each message a mod logs (`level` is `trace`, `debug`, `info`, `warn`,
//! `error`, `print` or `eprint`).

use std::cell::RefCell;

use bevy::prelude::*;
use oxeon::{LoadModSource, ModLog, ModReport, OxeonBindings, UnloadMod};
use serde_json::json;
use wasm_bindgen::prelude::*;

enum Request {
    Load { name: String, source: String },
    Unload { name: String },
    Pause(bool),
    ResetHud,
}

thread_local! {
    /// What the page asked for since the last frame.
    static INBOX: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    /// The page's function for events.
    static LISTENER: RefCell<Option<js_sys::Function>> = const { RefCell::new(None) };
}

/// Starts the game in the canvas `canvas` (a CSS selector, like
/// `"#game"`). It keeps running after this returns.
#[wasm_bindgen]
pub fn start(canvas: String) {
    let mut app = crate::app(Some(canvas));
    app.add_systems(PreUpdate, apply_requests)
        .add_systems(Last, (send_bindings, send_reports, send_logs).chain());
    app.run();
}

/// Adds a mod from its source text, or replaces the mod with that name.
#[wasm_bindgen]
pub fn load_mod(name: String, source: String) {
    INBOX.with(|inbox| inbox.borrow_mut().push(Request::Load { name, source }));
}

/// Removes a mod.
#[wasm_bindgen]
pub fn unload_mod(name: String) {
    INBOX.with(|inbox| inbox.borrow_mut().push(Request::Unload { name }));
}

/// Pauses or resumes the game: time stands still and mods see no input.
#[wasm_bindgen]
pub fn set_paused(paused: bool) {
    INBOX.with(|inbox| inbox.borrow_mut().push(Request::Pause(paused)));
}

/// Clears the score and lives, for starting over.
#[wasm_bindgen]
pub fn reset_hud() {
    INBOX.with(|inbox| inbox.borrow_mut().push(Request::ResetHud));
}

/// The function the game calls with each event, as JSON text.
#[wasm_bindgen]
pub fn set_listener(listener: js_sys::Function) {
    LISTENER.with(|l| *l.borrow_mut() = Some(listener));
}

fn emit(event: serde_json::Value) {
    LISTENER.with(|l| {
        if let Some(listener) = l.borrow().as_ref() {
            let _ = listener.call1(&JsValue::NULL, &JsValue::from_str(&event.to_string()));
        }
    });
}

fn apply_requests(
    mut loads: MessageWriter<LoadModSource>,
    mut unloads: MessageWriter<UnloadMod>,
    mut paused: ResMut<crate::Paused>,
    mut time: ResMut<Time<Virtual>>,
    mut hud: ResMut<crate::Hud>,
) {
    for request in INBOX.with(|inbox| std::mem::take(&mut *inbox.borrow_mut())) {
        match request {
            Request::Load { name, source } => {
                loads.write(LoadModSource { name, source });
            }
            Request::Unload { name } => {
                unloads.write(UnloadMod { name });
            }
            Request::Pause(p) => {
                paused.0 = p;
                if p {
                    time.pause();
                } else {
                    time.unpause();
                }
            }
            Request::ResetHud => *hud = crate::Hud::default(),
        }
    }
}

/// The game's bindings, once: the editor checks mods against them.
fn send_bindings(bindings: Res<OxeonBindings>, mut sent: Local<bool>) {
    if !*sent {
        *sent = true;
        emit(json!({"type": "bindings", "text": bindings.declarations}));
    }
}

fn send_reports(mut reports: MessageReader<ModReport>) {
    for report in reports.read() {
        emit(match report {
            ModReport::Loaded { name, systems } => {
                json!({"type": "loaded", "name": name, "systems": systems})
            }
            ModReport::CompileFailed {
                name,
                errors,
                kept_previous,
            } => json!({
                "type": "compile_failed", "name": name, "errors": errors, "kept_previous": kept_previous,
            }),
            ModReport::Disabled {
                name,
                system,
                error,
            } => json!({"type": "disabled", "name": name, "system": system, "error": error}),
        });
    }
}

fn send_logs(mut logs: MessageReader<ModLog>) {
    for l in logs.read() {
        emit(json!({"type": "log", "name": l.name, "level": l.level.name(), "text": l.text}));
    }
}
