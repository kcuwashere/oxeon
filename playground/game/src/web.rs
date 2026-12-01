//! The game in a web page: the page sends mods' source text in, and hears
//! back the game's bindings and what happened to each mod, as JSON.
//!
//! ```js
//! import init, { start, load_mod, unload_mod, set_paused, reset_game, set_listener }
//!     from "./oxeon_playground.js";
//! await init();
//! set_listener((json) => console.log(JSON.parse(json)));
//! start("#game");
//! load_mod("orbit.ox", source);
//! ```
//!
//! Events: `{"type": "bindings", "text": ..}` once, then for each mod
//! `{"type": "loaded", "name", "systems"}`, `{"type": "compile_failed",
//! "name", "errors", "kept_previous"}` or `{"type": "failed", "name",
//! "system", "error", "in_a_row", "action"}` (`action` is `skip`,
//! `disable_system` or `disable_mod`), and `{"type": "log", "name", "level", "text"}` for
//! each message a mod logs (`level` is `trace`, `debug`, `info`, `warn`,
//! `error`, `print` or `eprint`).

use std::cell::RefCell;

use bevy::prelude::*;
use oxeon::{FailureAction, LoadModSource, ModLog, ModReport, OxeonBindings, UnloadMod};
use serde_json::json;
use wasm_bindgen::prelude::*;

enum Request {
    Load { name: String, source: String },
    Unload { name: String },
    Pause(bool),
    Mute(bool),
    ResetGame,
}

thread_local! {
    /// What the page asked for since the last frame.
    static INBOX: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    /// The browser's audio, made with the first sound.
    static AUDIO: RefCell<Option<web_sys::AudioContext>> = const { RefCell::new(None) };
    /// The page muted the game.
    static MUTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The page's function for events.
    static LISTENER: RefCell<Option<js_sys::Function>> = const { RefCell::new(None) };
}

/// Starts the game in the canvas `canvas` (a CSS selector, like
/// `"#game"`). It keeps running after this returns.
#[wasm_bindgen]
pub fn start(canvas: String) {
    let mut app = crate::app(Some(canvas));
    app.add_systems(PreUpdate, apply_requests)
        .add_systems(Last, (send_bindings, send_reports, send_logs).chain())
        .add_systems(PostUpdate, play_sounds);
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

/// Mutes or unmutes the game's sounds.
#[wasm_bindgen]
pub fn set_muted(muted: bool) {
    INBOX.with(|inbox| inbox.borrow_mut().push(Request::Mute(muted)));
}

/// Puts back what mods may have changed in the game: the score and lives,
/// the camera and the background. For starting over, or switching mods.
#[wasm_bindgen]
pub fn reset_game() {
    INBOX.with(|inbox| inbox.borrow_mut().push(Request::ResetGame));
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

// A Bevy system: its parameters are what it changes.
#[allow(clippy::too_many_arguments)]
fn apply_requests(
    mut loads: MessageWriter<LoadModSource>,
    mut unloads: MessageWriter<UnloadMod>,
    mut paused: ResMut<crate::Paused>,
    mut time: ResMut<Time<Virtual>>,
    mut hud: ResMut<crate::Hud>,
    mut view: ResMut<crate::api::View>,
    mut background: ResMut<crate::api::Background>,
    mut view3d: ResMut<crate::api::View3d>,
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
            Request::Mute(m) => MUTED.with(|muted| muted.set(m)),
            Request::ResetGame => {
                *hud = crate::Hud::default();
                *view = crate::api::View::default();
                *background = crate::api::Background::default();
                *view3d = crate::api::View3d::default();
            }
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
            ModReport::Loaded {
                name,
                systems,
                notes,
            } => {
                json!({"type": "loaded", "name": name, "systems": systems, "notes": notes})
            }
            ModReport::CompileFailed {
                name,
                errors,
                kept_previous,
            } => json!({
                "type": "compile_failed", "name": name, "errors": errors, "kept_previous": kept_previous,
            }),
            ModReport::Failed(f) => json!({
                "type": "failed", "name": f.name, "system": f.system, "error": f.error,
                "in_a_row": f.in_a_row,
                "action": match f.action {
                    FailureAction::Skip => "skip",
                    FailureAction::DisableSystem => "disable_system",
                    FailureAction::DisableMod | FailureAction::Panic => "disable_mod",
                },
            }),
        });
    }
}

fn send_logs(mut logs: MessageReader<ModLog>) {
    for l in logs.read() {
        emit(json!({"type": "log", "name": l.name, "level": l.level.name(), "text": l.text}));
    }
}

/// Plays this frame's sounds (a few at most) with the browser's audio.
fn play_sounds(mut sounds: MessageReader<crate::api::Sound>, paused: Res<crate::Paused>) {
    let muted = MUTED.with(|m| m.get()) || paused.0;
    for sound in sounds.read().take(8) {
        if !muted {
            // A browser that hasn't allowed audio yet just stays quiet.
            let _ = play(sound);
        }
    }
}

fn play(sound: &crate::api::Sound) -> Result<(), JsValue> {
    use web_sys::{AudioContext, AudioContextState, OscillatorType};
    let ctx = AUDIO.with(|a| -> Result<AudioContext, JsValue> {
        let mut a = a.borrow_mut();
        if a.is_none() {
            *a = Some(AudioContext::new()?);
        }
        Ok(a.clone().expect("just made"))
    })?;
    if ctx.state() == AudioContextState::Suspended {
        let _ = ctx.resume();
    }
    let now = ctx.current_time();
    let duration = f64::from(sound.duration.clamp(0.01, 5.0));
    let volume = sound.volume.clamp(0.0, 1.0) * 0.4;
    let gain = ctx.create_gain()?;
    gain.gain().set_value_at_time(volume.max(0.0001), now)?;
    gain.gain()
        .exponential_ramp_to_value_at_time(0.0001, now + duration)?;
    gain.connect_with_audio_node(&ctx.destination())?;
    if sound.wave == 4 {
        let rate = ctx.sample_rate();
        let frames = (f64::from(rate) * duration) as u32;
        let buffer = ctx.create_buffer(1, frames.max(1), rate)?;
        // xorshift noise
        let mut x: u32 = 0x9E37_79B9;
        let data: Vec<f32> = (0..frames.max(1))
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as f32 / u32::MAX as f32 * 2.0 - 1.0
            })
            .collect();
        buffer.copy_to_channel(&data, 0)?;
        let source = ctx.create_buffer_source()?;
        source.set_buffer(Some(&buffer));
        source.connect_with_audio_node(&gain)?;
        source.start()?;
    } else {
        let osc = ctx.create_oscillator()?;
        osc.set_type(match sound.wave {
            1 => OscillatorType::Square,
            2 => OscillatorType::Sawtooth,
            3 => OscillatorType::Triangle,
            _ => OscillatorType::Sine,
        });
        let frequency = sound.frequency.clamp(20.0, 20_000.0);
        osc.frequency().set_value_at_time(frequency, now)?;
        if sound.slide_to > 0.0 {
            osc.frequency().exponential_ramp_to_value_at_time(
                sound.slide_to.clamp(20.0, 20_000.0),
                now + duration,
            )?;
        }
        osc.connect_with_audio_node(&gain)?;
        osc.start_with_when(now)?;
        osc.stop_with_when(now + duration)?;
    }
    Ok(())
}
