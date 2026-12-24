//! The editor's calls for its plugins (`oxeon_editor`, docs/EDITOR.md,
//! "Running in the editor"): only the editor's app gives them, with
//! [`serve`] and [`oxeon_runtime::RuntimeConfig::editor_calls`]. A
//! plugin's system or observer that imports them takes the resource that
//! answers mutably, so Bevy runs them one at a time and it needs no lock;
//! each call is made as the plugin whose code runs (its module's name).

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use bevy_app::App;
use bevy_ecs::component::{ComponentId, Mutable};
use bevy_ecs::prelude::*;
use bevy_ecs::world::FilteredEntityMut;
use oxeon_runtime::EditorCall;

use crate::bridge::LoadedMod;

/// The most editor calls a plugin's systems and observers may make in one
/// frame, together: past it, each gets a `too_many_calls` error.
pub const MAX_CALLS_PER_FRAME: usize = 64;

/// The most time a plugin's editor calls may take in one frame, together:
/// once they have, the rest that frame get `too_slow` errors. (A call that
/// waits for a game is cut at the core's own timeout for plugins' calls.)
pub const MAX_TIME_PER_FRAME: Duration = Duration::from_millis(100);

/// The calls the editor answers from its own memory, never waiting for a
/// game: made once a plugin's calls have spent [`MAX_TIME_PER_FRAME`],
/// they still run (they count among [`MAX_CALLS_PER_FRAME`]), so a command
/// whose edits spent the frame's time still reads its arguments, gives its
/// answer and sets the selection. Only a request of at most
/// [`MAX_UNTIMED_REQUEST`] bytes, while the frame's
/// [`MAX_UNTIMED_BYTES`] last: past them, these are timed like the rest.
pub const UNTIMED_CALLS: [&str; 4] = [
    "command.args",
    "command.reply",
    "selection.get",
    "selection.set",
];

/// The longest request that is one of [`UNTIMED_CALLS`] for the time per
/// frame: a longer one is timed, and its name isn't read.
pub const MAX_UNTIMED_REQUEST: usize = 256 * 1024;

/// The bytes of requests a plugin's [`UNTIMED_CALLS`] may run past
/// [`MAX_TIME_PER_FRAME`] in one frame, together: once spent, the rest
/// that frame are timed like other calls.
pub const MAX_UNTIMED_BYTES: usize = 1024 * 1024;

/// What answers plugins' editor calls: the editor's core, as a resource.
/// For the length of a plugin's call it's moved out of the resource (the
/// runtime holds it: no borrow to keep) and its `Default` stands in, which
/// no one sees: the plugin's system has the resource to itself.
pub trait EditorHost: Resource<Mutability = Mutable> + Default {
    /// `request` (the API's JSON message), made by the plugin `plugin`;
    /// the response, `{ "ok": value }` or `{ "error": { "code",
    /// "message" } }`.
    fn call(&mut self, plugin: &str, request: &[u8]) -> Vec<u8>;

    /// Carries out in the world what a plugin's calls asked for (the
    /// panels the editor made for it): run after each call of a plugin's
    /// system or observer, before the call's own commands apply, so they
    /// can name what the calls made.
    fn apply(world: &mut World) {
        let _ = world;
    }

    /// The plugin `plugin`'s old version was taken out of the world: it's
    /// unloaded, or a new version is about to be installed (whose
    /// `plugin(app)` and `Startup` systems run right after this). Nothing
    /// of the old version runs from here on.
    fn unloaded(world: &mut World, plugin: &str) {
        let _ = (world, plugin);
    }

    /// Whether the host is delivering its own events to plugins'
    /// observers now (the editor refuses their calls that would make
    /// more). A call that waits on the machine across frames keeps what
    /// it was when the call started ([`EditorHost::set_delivering`] for
    /// each later poll), so an observer's call is answered as one after
    /// its wait as before it.
    fn delivering(&self) -> bool {
        false
    }

    /// Sets what [`EditorHost::delivering`] says.
    fn set_delivering(&mut self, delivering: bool) {
        let _ = delivering;
    }
}

/// Answers plugins' editor calls with the resource `R`. The runtime must
/// give them too ([`oxeon_runtime::RuntimeConfig::editor_calls`]):
/// without it, a module importing them is refused when it loads. The
/// plugins loaded, for running their commands' handlers ([`run_command`]).
pub fn serve<R: EditorHost>(app: &mut App) -> EditorPlugins {
    let id = app.world_mut().register_component::<R>();
    let plugins = EditorPlugins::default();
    app.insert_resource(EditorHook {
        id,
        run: run_with::<R>,
        apply: R::apply,
        unloaded: R::unloaded,
    })
    .insert_resource(plugins.clone());
    plugins
}

/// The resource answering editor calls, by id, and how to lend it to a
/// call.
#[derive(Resource, Clone, Copy)]
pub(crate) struct EditorHook {
    pub id: ComponentId,
    pub run: Run,
    pub apply: fn(&mut World),
    pub unloaded: fn(&mut World, &str),
}

/// Tells the editor's host (if this is the editor) that the plugin
/// `plugin`'s old version is out of the world ([`EditorHost::unloaded`]).
pub(crate) fn unloaded(world: &mut World, plugin: &str) {
    if let Some(hook) = world.get_resource::<EditorHook>().copied() {
        (hook.unloaded)(world, plugin);
    }
}

/// Runs `f` (a plugin's call, or one poll of a call waiting on the
/// machine) with the resource (in the entity) lent to it, as the plugin,
/// within what it has left this frame: `f` gets it (`None` without one:
/// the calls get `unavailable`) and gives it back. The stand-in is kept
/// between calls (`Spare`).
pub(crate) type Run = fn(&mut FilteredEntityMut, &mut Spare, Plugin, &mut Lend);

/// What runs with the editor lent: gets it, gives it back.
pub(crate) type Lend<'a> =
    dyn FnMut(Option<Box<dyn EditorCall>>) -> Option<Box<dyn EditorCall>> + 'a;

/// The plugin making the calls: its name, what it has used this frame, and
/// the frame.
pub(crate) struct Plugin<'a> {
    pub name: &'a str,
    pub used: &'a Mutex<FrameUse>,
    pub frame: u64,
    /// Whether the host delivered its events when the call started
    /// ([`EditorHost::delivering`]): `None` until its first lend, which
    /// records it; later lends (polls of a call waiting on the machine)
    /// give it back to the host for their length.
    pub delivering: &'a mut Option<bool>,
}

/// What stands in for the resource while it's lent (an `R`), kept by the
/// system so it's made once.
pub(crate) type Spare = Option<Box<dyn Any + Send + Sync>>;

/// A plugin's editor calls in one frame, and their time.
#[derive(Default, Clone, Copy)]
pub struct FrameUse {
    frame: u64,
    calls: usize,
    time: Duration,
    /// The bytes of [`UNTIMED_CALLS`]' requests run past the time.
    untimed_bytes: usize,
}

/// The resource, lent to one call of a plugin's: the calls it makes, as
/// it, counted with the plugin's others this frame.
struct Lent<R> {
    host: R,
    plugin: String,
    used: FrameUse,
}

impl<R: EditorHost> EditorCall for Lent<R> {
    fn call(&mut self, request: &[u8]) -> Vec<u8> {
        if self.used.calls >= MAX_CALLS_PER_FRAME {
            return oxeon_runtime::editor_error(
                "too_many_calls",
                &format!(
                    "a plugin may make {MAX_CALLS_PER_FRAME} editor calls each frame, from all its systems and observers"
                ),
            );
        }
        // Every call counts, refused `too_slow` or not: a plugin past its
        // time can't make more than the 64.
        self.used.calls += 1;
        if self.used.time >= MAX_TIME_PER_FRAME {
            if self.used.untimed_bytes + request.len() > MAX_UNTIMED_BYTES || !untimed(request) {
                return oxeon_runtime::editor_error(
                    "too_slow",
                    &format!(
                        "a plugin's editor calls may take {MAX_TIME_PER_FRAME:?} each frame, and this frame's have"
                    ),
                );
            }
            self.used.untimed_bytes += request.len();
        }
        let started = Instant::now();
        let response = self.host.call(&self.plugin, request);
        self.used.time += started.elapsed();
        response
    }
}

/// Whether `request` is one of [`UNTIMED_CALLS`], at most
/// [`MAX_UNTIMED_REQUEST`] bytes long: the length is checked first, and
/// only the name is read (the other fields are skipped, not built).
fn untimed(request: &[u8]) -> bool {
    #[derive(serde::Deserialize)]
    struct Name {
        call: String,
    }
    request.len() <= MAX_UNTIMED_REQUEST
        && serde_json::from_slice::<Name>(request)
            .is_ok_and(|name| UNTIMED_CALLS.contains(&name.call.as_str()))
}

fn run_with<R: EditorHost>(
    entity: &mut FilteredEntityMut,
    spare: &mut Spare,
    plugin: Plugin,
    f: &mut Lend,
) {
    // Without it, the calls get `unavailable` errors.
    let Some(mut host) = entity.get_mut::<R>() else {
        f(None);
        return;
    };
    let stand_in = match spare.take().map(|s| s.downcast::<R>()) {
        Some(Ok(s)) => *s,
        _ => R::default(),
    };
    let mut used = *plugin.used.lock().expect("not poisoned");
    if used.frame != plugin.frame {
        used = FrameUse {
            frame: plugin.frame,
            ..FrameUse::default()
        };
    }
    let mut lent = Lent {
        host: std::mem::replace(&mut *host, stand_in),
        plugin: plugin.name.to_owned(),
        used,
    };
    let now = lent.host.delivering();
    let started = *plugin.delivering.get_or_insert(now);
    lent.host.set_delivering(started);
    // Given back also when the call traps; a panic of the host's ends the
    // app (Bevy's systems don't catch them). (The plugin's systems that
    // make calls run one at a time, as each takes `R`: nothing else
    // changes `used` meanwhile.)
    let back = f(Some(Box::new(lent)));
    let back: Option<Box<dyn Any>> = back.map(|b| b as Box<dyn Any>);
    let Some(Ok(mut lent)) = back.map(|b| b.downcast::<Lent<R>>()) else {
        unreachable!("what was lent is given back")
    };
    lent.host.set_delivering(now);
    *plugin.used.lock().expect("not poisoned") = lent.used;
    *spare = Some(Box::new(std::mem::replace(&mut *host, lent.host)));
}

/// The plugins loaded with the editor's calls, by name, and the frame: for
/// running their commands' handlers outside their systems
/// ([`run_command`]). [`serve`] adds it; it's shared, so the editor's core
/// can hold it.
#[derive(Resource, Clone, Default)]
pub struct EditorPlugins(Arc<Mutex<Loaded>>);

#[derive(Default)]
struct Loaded {
    frame: u64,
    mods: HashMap<String, Weak<LoadedMod>>,
}

impl EditorPlugins {
    fn lock(&self) -> std::sync::MutexGuard<'_, Loaded> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `m` loaded (or reloaded): its handlers run in it from now on.
    pub(crate) fn loaded(&self, m: &Arc<LoadedMod>) {
        self.lock().mods.insert(m.path.clone(), Arc::downgrade(m));
    }

    pub(crate) fn new_frame(&self, frame: u64) {
        self.lock().frame = frame;
    }

    fn get(&self, plugin: &str) -> Option<(Arc<LoadedMod>, u64)> {
        let loaded = self.lock();
        Some((loaded.mods.get(plugin)?.upgrade()?, loaded.frame))
    }

    /// Whether `plugin` is loaded and exports `function`, taking nothing
    /// and returning nothing: a command's handler.
    pub fn has_handler(&self, plugin: &str, function: &str) -> bool {
        self.get(plugin)
            .is_some_and(|(m, _)| m.module.exports_unit_fn(function))
    }
}

/// Why a command's handler didn't run to its end: an error code of the
/// editor's API (`unavailable`, `command_failed`) and a message.
pub type HandlerFailed = (&'static str, String);

/// Runs `plugin`'s `function` (a command's handler, taking nothing and
/// returning nothing) with `host` answering its editor calls, as a system's
/// call would: within the plugin's fuel and editor calls for the frame,
/// and its call's time limit. Commands it queues aren't applied (it runs
/// outside the world). `host` is given back, also when the handler fails.
///
/// The caller makes sure the plugin's code isn't running further up (the
/// editor refuses re-entry): with its one instance busy, this would wait.
pub fn run_command<R: EditorHost>(
    plugins: &EditorPlugins,
    plugin: &str,
    function: &str,
    host: R,
) -> (Result<(), HandlerFailed>, R) {
    let Some((m, frame)) = plugins.get(plugin) else {
        return (
            Err(("unavailable", format!("plugin `{plugin}` isn't loaded"))),
            host,
        );
    };
    if m.health.lock().expect("not poisoned").disabled {
        return (
            Err((
                "unavailable",
                format!("plugin `{plugin}` was stopped after it failed"),
            )),
            host,
        );
    }
    let fuel = m.draw_fuel(frame, m.runtime.config().fuel_per_instance);
    if fuel == 0 {
        return (
            Err((
                "command_failed",
                format!("plugin `{plugin}` used up its fuel for this frame"),
            )),
            host,
        );
    }
    let mut instance = match m.take_instance() {
        Ok(instance) => instance,
        Err(e) => {
            m.return_fuel(frame, fuel);
            return (Err(("command_failed", e)), host);
        }
    };
    if let Err(e) = instance.refuel_with(fuel) {
        m.give_back(instance);
        m.return_fuel(frame, fuel);
        return (Err(("command_failed", e.to_string())), host);
    }
    instance.take_host_calls();
    let base = match crate::bridge::data_base(&mut instance, m.runtime.config().max_memory_bytes) {
        Ok(base) => base,
        Err(e) => {
            m.give_back(instance);
            m.return_fuel(frame, fuel);
            return (Err(("command_failed", e)), host);
        }
    };
    instance.reset_heap((base.div_ceil(8) * 8) as i32);
    let mut used = *m.editor_frame.lock().expect("not poisoned");
    if used.frame != frame {
        used = FrameUse {
            frame,
            ..FrameUse::default()
        };
    }
    let lent = Lent {
        host,
        plugin: plugin.to_owned(),
        used,
    };
    let (result, lent) = instance.with_editor(lent, |i| i.call(function, &[]));
    *m.editor_frame.lock().expect("not poisoned") = lent.used;
    m.return_fuel(frame, instance.remaining_fuel().min(fuel));
    let calls = instance.take_host_calls();
    m.give_back(instance);
    let result = result.map(|_| ()).map_err(|e| {
        let failure = crate::bridge::failure(&m, &e, &calls);
        (
            "command_failed",
            format!(
                "plugin `{plugin}`'s `{function}` failed: {}",
                failure.message
            ),
        )
    });
    (result, lent.host)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers every call `ok`, counting them.
    #[derive(Resource, Default)]
    struct Host {
        answered: usize,
    }

    impl EditorHost for Host {
        fn call(&mut self, _plugin: &str, _request: &[u8]) -> Vec<u8> {
            self.answered += 1;
            b"{\"ok\":null}".to_vec()
        }
    }

    /// A plugin's calls whose time this frame is spent.
    fn spent() -> Lent<Host> {
        Lent {
            host: Host::default(),
            plugin: "p".to_string(),
            used: FrameUse {
                time: MAX_TIME_PER_FRAME,
                ..FrameUse::default()
            },
        }
    }

    fn code(response: &[u8]) -> String {
        let v: serde_json::Value = serde_json::from_slice(response).unwrap();
        v["error"]["code"].as_str().unwrap_or("ok").to_string()
    }

    /// `selection.set` with a padding field making it `len` bytes long.
    fn selection_set(len: usize) -> Vec<u8> {
        let head = r#"{"call":"selection.set","entities":[],"pad":""#;
        let pad = len - head.len() - 2;
        format!("{head}{}\"}}", "x".repeat(pad)).into_bytes()
    }

    #[test]
    fn refused_calls_count_toward_the_calls_per_frame() {
        let mut lent = spent();
        for _ in 0..MAX_CALLS_PER_FRAME {
            assert_eq!(code(&lent.call(br#"{"call":"log.list"}"#)), "too_slow");
        }
        // The 65th is past the calls, even one that isn't timed.
        assert_eq!(
            code(&lent.call(br#"{"call":"selection.get"}"#)),
            "too_many_calls"
        );
        assert_eq!(lent.host.answered, 0);
    }

    #[test]
    fn untimed_calls_run_past_the_time() {
        let mut lent = spent();
        assert_eq!(code(&lent.call(br#"{"call":"selection.get"}"#)), "ok");
        assert_eq!(code(&lent.call(&selection_set(MAX_UNTIMED_REQUEST))), "ok");
    }

    #[test]
    fn a_long_untimed_call_is_timed() {
        let mut lent = spent();
        let long = selection_set(MAX_UNTIMED_REQUEST + 1);
        assert_eq!(code(&lent.call(&long)), "too_slow");
        // Within the time, it runs.
        let mut fresh = spent();
        fresh.used.time = Duration::ZERO;
        assert_eq!(code(&fresh.call(&long)), "ok");
    }

    #[test]
    fn untimed_calls_share_a_byte_budget_per_frame() {
        let mut lent = spent();
        let request = selection_set(MAX_UNTIMED_REQUEST);
        for _ in 0..MAX_UNTIMED_BYTES / MAX_UNTIMED_REQUEST {
            assert_eq!(code(&lent.call(&request)), "ok");
        }
        assert_eq!(code(&lent.call(&request)), "too_slow");
        assert_eq!(code(&lent.call(br#"{"call":"selection.get"}"#)), "too_slow");
    }
}
