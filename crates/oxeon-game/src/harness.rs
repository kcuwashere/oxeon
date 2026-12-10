//! How a game runs, whichever build it is: Bevy's plugins for a window or
//! for none, and, without one, a fixed time step, keys from a script and
//! snapshots of the world. `oxeon-game` runs games written in Oxeon on it,
//! and a game's Rust build can run on it too ([`run`], with this crate's
//! default features off: Bevy only), so the two can be compared frame by
//! frame (`examples/programs/dodge`).
//!
//! Headless, from the environment:
//!
//! - `OXEON_GAME_HEADLESS=<frames>`: no window or graphics card; that many
//!   frames of the game, each 1/60 s of its time (the first one too), at
//!   60 a second, then it stops. Frames are counted from the game's first.
//! - `OXEON_GAME_KEYS=<frame>[-<frame>]:<key>,..`: keys pressed at those
//!   frames, as if from the keyboard: `30:Space` presses `Space` for frame
//!   30, `10-40:ArrowLeft` holds `ArrowLeft` from frame 10 to 40. Keys are
//!   `KeyCode`'s variants; entries are separated by commas or white space.
//! - `OXEON_GAME_SNAPSHOTS=<n>`: every `n` frames, prints `frame <i>:` and
//!   a line for each entity with a `Transform`: its position, and its
//!   `Text2d`'s text if it has one, the lines sorted (entities' ids and
//!   order are each build's own).

use std::time::Duration;

use bevy::app::Plugins;
use bevy::app::{PluginGroupBuilder, ScheduleRunnerPlugin};
use bevy::input::InputSystems;
use bevy::log::LogPlugin;
use bevy::prelude::*;
use bevy::reflect::enums::{DynamicEnum, DynamicVariant};
use bevy::render::RenderPlugin;
use bevy::render::settings::WgpuSettings;
use bevy::time::TimeUpdateStrategy;
use bevy::window::ExitCondition;
use bevy::winit::WinitPlugin;

/// A frame's time when headless: Bevy's usual rate.
pub const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// How the game runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// In a window, until it's closed.
    Window,
    /// Without a window, for this many frames.
    Headless { frames: u64 },
}

impl Mode {
    /// `OXEON_GAME_HEADLESS`'s, or a window.
    pub fn from_env() -> Result<Mode, String> {
        match std::env::var("OXEON_GAME_HEADLESS") {
            Err(_) => Ok(Mode::Window),
            Ok(v) => v
                .trim()
                .parse()
                .map(|frames| Mode::Headless { frames })
                .map_err(|_| {
                    format!("`OXEON_GAME_HEADLESS` is a number of frames to run, not `{v}`")
                }),
        }
    }
}

/// A game's window: `[game]`'s `title`, `width` and `height`.
#[derive(Debug, Clone)]
pub struct GameWindow {
    pub title: String,
    pub width: u32,
    pub height: u32,
}

/// Keys pressed from a script, by frame (`OXEON_GAME_KEYS`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keys(Vec<KeyPress>);

/// A key held from one frame to another, both included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyPress {
    pub from: u64,
    pub to: u64,
    pub key: KeyCode,
}

impl Keys {
    /// The script: `<frame>[-<frame>]:<key>`, separated by commas or white
    /// space.
    pub fn parse(text: &str) -> Result<Keys, String> {
        let mut keys = Vec::new();
        for entry in text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|e| !e.is_empty())
        {
            let bad = |why: &str| {
                format!(
                    "`{entry}` in `OXEON_GAME_KEYS`: {why} (as in `30:Space` or `10-40:ArrowLeft`)"
                )
            };
            let (frames, key) = entry
                .split_once(':')
                .ok_or_else(|| bad("a frame and a key are `<frame>:<key>`"))?;
            let frame = |n: &str| {
                n.parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| bad("frames are counted from 1"))
            };
            let (from, to) = match frames.split_once('-') {
                Some((from, to)) => (frame(from)?, frame(to)?),
                None => (frame(frames)?, frame(frames)?),
            };
            if to < from {
                return Err(bad("the last frame is before the first"));
            }
            let key = key_code(key).ok_or_else(|| bad("not one of Bevy's `KeyCode`s"))?;
            keys.push(KeyPress { from, to, key });
        }
        Ok(Keys(keys))
    }
}

/// The `KeyCode` named `name` (one of its variants without fields).
fn key_code(name: &str) -> Option<KeyCode> {
    let variant = DynamicEnum::new(name, DynamicVariant::Unit);
    KeyCode::from_reflect(&variant)
}

/// The harness: the plugins the game's app starts with, and, headless,
/// its frames, keys and snapshots.
#[derive(Debug, Clone)]
pub struct Harness {
    pub mode: Mode,
    pub keys: Keys,
    /// Print a snapshot every this many frames.
    pub snapshots: Option<u64>,
    /// Whether the game has started at the first frame, as a Rust build's
    /// has; `oxeon-game` starts it when its module loads
    /// ([`GameFrame::started`]).
    pub started: bool,
}

impl Harness {
    /// From `OXEON_GAME_HEADLESS`, `OXEON_GAME_KEYS` and
    /// `OXEON_GAME_SNAPSHOTS`.
    pub fn from_env() -> Result<Harness, String> {
        let mode = Mode::from_env()?;
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let keys = var("OXEON_GAME_KEYS");
        let snapshots = var("OXEON_GAME_SNAPSHOTS");
        if mode == Mode::Window && (keys.is_some() || snapshots.is_some()) {
            return Err(
                "`OXEON_GAME_KEYS` and `OXEON_GAME_SNAPSHOTS` are for a run without a window: set `OXEON_GAME_HEADLESS` to its number of frames too"
                    .to_owned(),
            );
        }
        let snapshots = match snapshots {
            None => None,
            Some(v) => Some(v.trim().parse().ok().filter(|n| *n > 0).ok_or_else(|| {
                format!("`OXEON_GAME_SNAPSHOTS` is how many frames apart snapshots are, not `{v}`")
            })?),
        };
        Ok(Harness {
            mode,
            keys: Keys::parse(keys.as_deref().unwrap_or(""))?,
            snapshots,
            started: true,
        })
    }

    /// Bevy's default plugins, for `window` or, headless, for none and no
    /// graphics card (the renderer there, doing nothing, so the 2D
    /// built-ins are registered as in a window).
    pub fn plugins(&self, window: &GameWindow) -> PluginGroupBuilder {
        let plugins = DefaultPlugins.build();
        match self.mode {
            Mode::Window => plugins.set(WindowPlugin {
                primary_window: Some(Window {
                    title: window.title.clone(),
                    resolution: (window.width, window.height).into(),
                    ..default()
                }),
                ..default()
            }),
            Mode::Headless { .. } => plugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .disable::<WinitPlugin>()
                .set(RenderPlugin {
                    render_creation: WgpuSettings {
                        backends: None,
                        ..default()
                    }
                    .into(),
                    ..default()
                })
                // (The renderer says it has no graphics card, which isn't
                // news here.)
                .set(LogPlugin {
                    filter: format!(
                        "{},bevy_extract=off,bevy_render=off,bevy_gizmos_render=off",
                        bevy::log::DEFAULT_FILTER
                    ),
                    ..default()
                })
                .add(ScheduleRunnerPlugin::run_loop(FRAME)),
        }
    }
}

/// The game's frame, headless: 0 until it starts, then counted from 1 in
/// `PreUpdate` ([`HarnessSystems`]), before the game's systems run.
#[derive(Resource, Debug, Default)]
pub struct GameFrame {
    /// Whether the game has started: a system that starts it (when its
    /// module loads) runs before [`HarnessSystems`].
    pub started: bool,
    pub frame: u64,
}

/// The harness's systems in `PreUpdate`: the frame counted, and its keys
/// pressed, after Bevy's input.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct HarnessSystems;

#[derive(Resource)]
struct Script {
    frames: u64,
    keys: Keys,
    snapshots: Option<u64>,
}

impl Plugin for Harness {
    fn build(&self, app: &mut App) {
        let Mode::Headless { frames } = self.mode else {
            return;
        };
        app.insert_resource(TimeUpdateStrategy::ManualDuration(FRAME))
            .insert_resource(GameFrame {
                started: self.started,
                frame: 0,
            })
            .insert_resource(Script {
                frames,
                keys: self.keys.clone(),
                snapshots: self.snapshots,
            })
            .configure_sets(PreUpdate, HarnessSystems.after(InputSystems))
            .add_systems(PreStartup, first_frame_too)
            .add_systems(PreUpdate, press_keys.in_set(HarnessSystems))
            .add_systems(Last, (snapshot, stop).chain());
    }
}

/// Bevy's first frame takes no time; here each takes 1/60 s, the first
/// one too, whichever frame the game starts at.
fn first_frame_too(mut time: ResMut<Time<Real>>) {
    time.update_with_duration(Duration::ZERO);
}

/// Counts the frame, and presses and releases the script's keys for it.
fn press_keys(
    mut frame: ResMut<GameFrame>,
    script: Res<Script>,
    mut input: ResMut<ButtonInput<KeyCode>>,
) {
    if !frame.started {
        return;
    }
    frame.frame += 1;
    let n = frame.frame;
    for press in &script.keys.0 {
        if press.to + 1 == n {
            input.release(press.key);
        }
    }
    for press in &script.keys.0 {
        if press.from == n {
            input.press(press.key);
        }
    }
}

/// Prints the world every `snapshots` frames.
fn snapshot(
    frame: Res<GameFrame>,
    script: Res<Script>,
    entities: Query<(&Transform, Option<&Text2d>)>,
) {
    let Some(every) = script.snapshots else {
        return;
    };
    if frame.frame == 0 || !frame.frame.is_multiple_of(every) {
        return;
    }
    let mut lines: Vec<String> = entities
        .iter()
        .map(|(t, text)| {
            let p = t.translation;
            match text {
                Some(text) => format!("  ({:.1}, {:.1}) {:?}", p.x, p.y, text.0),
                None => format!("  ({:.1}, {:.1})", p.x, p.y),
            }
        })
        .collect();
    lines.sort();
    println!("frame {}:\n{}", frame.frame, lines.join("\n"));
}

/// Stops after the game's last frame.
fn stop(frame: Res<GameFrame>, script: Res<Script>, mut exit: MessageWriter<AppExit>) {
    if frame.frame >= script.frames {
        exit.write(AppExit::Success);
    }
}

/// Runs a game's Rust build as `oxeon-game` runs its Oxeon one: `plugin`
/// (the game's `plugin(app)`) in a window titled and sized as `[game]`
/// says, or headless as the environment says. A Rust game's `main`:
///
/// ```no_run
/// # use bevy::prelude::*;
/// # fn plugin(_: &mut App) {}
/// fn main() -> AppExit {
///     oxeon_game::harness::run("Dodge", 480, 640, plugin)
/// }
/// ```
pub fn run<M>(title: &str, width: u32, height: u32, plugin: impl Plugins<M>) -> AppExit {
    let harness = match Harness::from_env() {
        Ok(harness) => harness,
        Err(message) => {
            eprintln!("error: {message}");
            return AppExit::from_code(1);
        }
    };
    let window = GameWindow {
        title: title.to_owned(),
        width,
        height,
    };
    let mut app = App::new();
    app.add_plugins(harness.plugins(&window))
        .add_plugins(harness)
        .add_plugins(plugin);
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_parsed() {
        let keys = Keys::parse("10-40:ArrowLeft, 30:Space\n50:KeyA").unwrap();
        assert_eq!(
            keys.0,
            [
                KeyPress {
                    from: 10,
                    to: 40,
                    key: KeyCode::ArrowLeft
                },
                KeyPress {
                    from: 30,
                    to: 30,
                    key: KeyCode::Space
                },
                KeyPress {
                    from: 50,
                    to: 50,
                    key: KeyCode::KeyA
                },
            ]
        );
        assert_eq!(Keys::parse("").unwrap(), Keys::default());
        for bad in [
            "Space",
            "0:Space",
            "x:Space",
            "40-10:Space",
            "3:Spacebar",
            "3:Unidentified",
        ] {
            assert!(Keys::parse(bad).is_err(), "{bad}");
        }
    }
}
