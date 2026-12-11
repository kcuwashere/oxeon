//! The editor's calls for its plugins (`oxeon_editor`, docs/EDITOR.md,
//! "Running in the editor"): only the editor's app gives them, with
//! [`serve`] and [`oxeon_runtime::RuntimeConfig::editor_calls`]. A
//! plugin's system or observer that imports them takes the resource that
//! answers mutably, so Bevy runs them one at a time and it needs no lock;
//! each call is made as the plugin whose code runs (its module's name).

use std::any::Any;

use bevy_app::App;
use bevy_ecs::component::{ComponentId, Mutable};
use bevy_ecs::prelude::*;
use bevy_ecs::world::FilteredEntityMut;
use oxeon_runtime::{EditorCall, ModInstance, RuntimeError, Value};

/// The most editor calls one call of a plugin's (a system's, an
/// observer's) may make: past it, each gets a `too_many_calls` error.
pub const MAX_CALLS_PER_CALL: usize = 64;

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
/// it, as the plugin; the stand-in is kept between calls (`Spare`).
pub(crate) type Run = fn(
    &mut FilteredEntityMut,
    &mut Spare,
    &str,
    &mut ModInstance,
    &mut dyn FnMut(&mut ModInstance) -> Result<Vec<Value>, RuntimeError>,
) -> Result<Vec<Value>, RuntimeError>;

/// What stands in for the resource while it's lent (an `R`), kept by the
/// system so it's made once.
pub(crate) type Spare = Option<Box<dyn Any + Send + Sync>>;

/// The resource, lent to one call of a plugin's: the calls it makes, as
/// it, counted.
struct Lent<R> {
    host: R,
    plugin: String,
    made: usize,
}

impl<R: EditorHost> EditorCall for Lent<R> {
    fn call(&mut self, request: &[u8]) -> Vec<u8> {
        self.made += 1;
        if self.made > MAX_CALLS_PER_CALL {
            return oxeon_runtime::editor_error(
                "too_many_calls",
                &format!(
                    "a plugin's system or observer may make {MAX_CALLS_PER_CALL} editor calls each time it runs"
                ),
            );
        }
        self.host.call(&self.plugin, request)
    }
}

fn run_with<R: EditorHost>(
    entity: &mut FilteredEntityMut,
    spare: &mut Spare,
    plugin: &str,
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
    let lent = Lent {
        host: std::mem::replace(&mut *host, stand_in),
        plugin: plugin.to_owned(),
        made: 0,
    };
    // Given back also when the call traps; a panic of the host's ends the
    // app (Bevy's systems don't catch them).
    let (result, lent) = instance.with_editor(lent, f);
    *spare = Some(Box::new(std::mem::replace(&mut *host, lent.host)));
    result
}
