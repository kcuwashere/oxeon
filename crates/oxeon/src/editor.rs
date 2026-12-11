//! The editor's calls for its plugins (`oxeon_editor`, docs/EDITOR.md,
//! "Running in the editor"): only the editor's app gives them, with
//! [`serve`] and [`oxeon_runtime::RuntimeConfig::editor_calls`]. A
//! plugin's system or observer that imports them takes the resource that
//! answers mutably, so Bevy runs them one at a time and it needs no lock;
//! each call is made as the plugin whose code runs (its module's name).

use std::any::Any;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bevy_app::App;
use bevy_ecs::component::{ComponentId, Mutable};
use bevy_ecs::prelude::*;
use bevy_ecs::world::FilteredEntityMut;
use oxeon_runtime::{EditorCall, ModInstance, RuntimeError, Value};

/// The most editor calls a plugin's systems and observers may make in one
/// frame, together: past it, each gets a `too_many_calls` error.
pub const MAX_CALLS_PER_FRAME: usize = 64;

/// The most time a plugin's editor calls may take in one frame, together:
/// once they have, the rest that frame get `too_slow` errors. (A call that
/// waits for a game is cut at the core's own timeout for plugins' calls.)
pub const MAX_TIME_PER_FRAME: Duration = Duration::from_millis(100);

/// What answers plugins' editor calls: the editor's core, as a resource.
/// For the length of a plugin's call it's moved out of the resource (the
/// runtime holds it: no borrow to keep) and its `Default` stands in, which
/// no one sees: the plugin's system has the resource to itself.
pub trait EditorHost: Resource<Mutability = Mutable> + Default {
    /// `request` (the API's JSON message), made by the plugin `plugin`;
    /// the response, `{ "ok": value }` or `{ "error": { "code",
    /// "message" } }`.
    fn call(&mut self, plugin: &str, request: &[u8]) -> Vec<u8>;
}

/// Answers plugins' editor calls with the resource `R`. The runtime must
/// give them too ([`oxeon_runtime::RuntimeConfig::editor_calls`]):
/// without it, a module importing them is refused when it loads.
pub fn serve<R: EditorHost>(app: &mut App) {
    let id = app.world_mut().register_component::<R>();
    app.insert_resource(EditorHook {
        id,
        run: run_with::<R>,
    });
}

/// The resource answering editor calls, by id, and how to lend it to a
/// call.
#[derive(Resource, Clone, Copy)]
pub(crate) struct EditorHook {
    pub id: ComponentId,
    pub run: Run,
}

/// Runs a plugin's call (`f`) with the resource (in the entity) lent to
/// it, as the plugin, within what it has left this frame; the stand-in is
/// kept between calls (`Spare`).
pub(crate) type Run = fn(
    &mut FilteredEntityMut,
    &mut Spare,
    Plugin,
    &mut ModInstance,
    &mut dyn FnMut(&mut ModInstance) -> Result<Vec<Value>, RuntimeError>,
) -> Result<Vec<Value>, RuntimeError>;

/// The plugin making the calls: its name, what it has used this frame, and
/// the frame.
pub(crate) struct Plugin<'a> {
    pub name: &'a str,
    pub used: &'a Mutex<FrameUse>,
    pub frame: u64,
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
        if self.used.time >= MAX_TIME_PER_FRAME {
            return oxeon_runtime::editor_error(
                "too_slow",
                &format!(
                    "a plugin's editor calls may take {MAX_TIME_PER_FRAME:?} each frame, and this frame's have"
                ),
            );
        }
        self.used.calls += 1;
        let started = Instant::now();
        let response = self.host.call(&self.plugin, request);
        self.used.time += started.elapsed();
        response
    }
}

fn run_with<R: EditorHost>(
    entity: &mut FilteredEntityMut,
    spare: &mut Spare,
    plugin: Plugin,
    instance: &mut ModInstance,
    f: &mut dyn FnMut(&mut ModInstance) -> Result<Vec<Value>, RuntimeError>,
) -> Result<Vec<Value>, RuntimeError> {
    // Without it, the calls get `unavailable` errors.
    let Some(mut host) = entity.get_mut::<R>() else {
        return f(instance);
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
    let lent = Lent {
        host: std::mem::replace(&mut *host, stand_in),
        plugin: plugin.name.to_owned(),
        used,
    };
    // Given back also when the call traps; a panic of the host's ends the
    // app (Bevy's systems don't catch them). (The plugin's systems that
    // make calls run one at a time, as each takes `R`: nothing else
    // changes `used` meanwhile.)
    let (result, lent) = instance.with_editor(lent, f);
    *plugin.used.lock().expect("not poisoned") = lent.used;
    *spare = Some(Box::new(std::mem::replace(&mut *host, lent.host)));
    result
}
