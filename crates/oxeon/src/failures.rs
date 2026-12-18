//! What happens when a mod's call fails: the game decides, with a
//! [`ModFailurePolicy`]. A failed call changes nothing in the game (what
//! it wrote, its commands and messages are dropped), and what failed never
//! runs again: there are no retries.

use std::sync::Arc;

use bevy_ecs::prelude::*;

/// What went wrong in a mod's call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModFailureKind {
    /// It panicked: `panic!`, `unwrap` on `None`, an index out of range, ...
    Panic,
    /// A system returned `Err`.
    Error,
    /// It ran too long, or asked the game for too much: it used up its fuel
    /// ([`RuntimeConfig::fuel_per_instance`](oxeon_runtime::RuntimeConfig)).
    OutOfFuel,
    /// It ran longer than its time limit
    /// ([`RuntimeConfig::call_time_limit`](oxeon_runtime::RuntimeConfig)).
    TimedOut,
    /// It allocated more memory than it may have
    /// ([`RuntimeConfig::max_memory_bytes`](oxeon_runtime::RuntimeConfig)).
    OutOfMemory,
    /// Another trap: dividing by zero, a stack overflow, ...
    Trap,
    /// The game couldn't do what it asked: a command for an entity or
    /// component that's gone, a value of the wrong size, a capability
    /// that isn't allowed.
    Host,
}

/// What the game does about a failure. Whatever it is, the failed call
/// changed nothing, what failed never runs again, and the mod's other
/// systems don't run for the rest of the frame (they may count on what
/// the failed one didn't do).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureAction {
    /// Panic in the game, with the mod's message, as a Bevy system that
    /// panics does: the game stops there (unless it catches the panic).
    Panic,
    /// Stop running the mod.
    DisableMod,
    /// Stop running the system that failed; from the next frame, the
    /// mod's others run on. (For `plugin`, the whole mod stops: nothing
    /// runs without it.)
    DisableSystem,
}

/// A failed call of a mod's system (or `plugin`), and what was done about
/// it: sent as [`ModReport::Failed`](crate::ModReport::Failed).
#[derive(Clone, Debug, PartialEq)]
pub struct ModFailure {
    /// The mod: its asset path, or the name it was loaded with.
    pub name: String,
    /// The system that failed, or `plugin`.
    pub system: String,
    pub kind: ModFailureKind,
    /// Why, in Rust's words: `panicked at mods/regen.ox:12:9: index out of
    /// bounds: the len is 2 but the index is 5`, `attempt to divide by
    /// zero`, the mod's own error, ...
    pub error: String,
    pub action: FailureAction,
}

/// The game's own choice, for [`ModFailurePolicy::Custom`]: it gets the
/// failure (with `action` what [`ModFailurePolicy::Strict`] would do).
pub type FailureHandler = Arc<dyn Fn(&ModFailure) -> FailureAction + Send + Sync>;

/// What the game does when a mod's call fails. A resource: set it with
/// [`OxeonPlugin::failure_policy`](crate::OxeonPlugin::failure_policy), or
/// change it as the game runs.
///
/// The default, [`Strict`](Self::Strict), never lets a mod run on after a
/// failure: a panic stops the game as a panic in its own Rust code would,
/// and any other failure stops the mod. A mod that kept running after
/// part of it failed could leave the game's data in a state no version of
/// it meant to.
#[derive(Resource, Clone, Default)]
pub enum ModFailurePolicy {
    /// A panic (`panic!`, `unwrap` on `None`, an index out of range,
    /// dividing by zero, ...) panics the game, with the mod's message, as
    /// a panic in a Bevy system does; any other failure (an `Err`,
    /// running out of fuel or memory, ...) disables the mod. The default.
    #[default]
    Strict,
    /// The same action for every failure: `Always(DisableMod)` keeps the
    /// game running whatever mods do.
    Always(FailureAction),
    /// The game decides each time: by the mod, the system, the kind of
    /// failure, ...
    ///
    /// ```ignore
    /// ModFailurePolicy::Custom(Arc::new(|f: &ModFailure| match f.kind {
    ///     ModFailureKind::Panic => FailureAction::Panic,
    ///     _ => FailureAction::DisableMod,
    /// }))
    /// ```
    Custom(FailureHandler),
}

impl std::fmt::Debug for ModFailurePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModFailurePolicy::Strict => f.write_str("Strict"),
            ModFailurePolicy::Always(a) => f.debug_tuple("Always").field(a).finish(),
            ModFailurePolicy::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

impl ModFailurePolicy {
    /// What [`Strict`](Self::Strict) does about a failure of this kind.
    pub fn strict(kind: ModFailureKind) -> FailureAction {
        match kind {
            ModFailureKind::Panic | ModFailureKind::Trap => FailureAction::Panic,
            _ => FailureAction::DisableMod,
        }
    }

    /// What to do about `failure`.
    pub fn decide(&self, failure: &ModFailure) -> FailureAction {
        match self {
            ModFailurePolicy::Strict => Self::strict(failure.kind),
            ModFailurePolicy::Always(action) => *action,
            ModFailurePolicy::Custom(handler) => handler(failure),
        }
    }
}

/// A mod's panic, carried into the game as a Rust panic
/// ([`FailureAction::Panic`]): the panic's payload, so the game handles it
/// as any other panic. `std::panic::catch_unwind` around the code that runs
/// the mods (`app.update()`) gets it back, and a panic hook sees it:
///
/// ```ignore
/// let result = std::panic::catch_unwind(AssertUnwindSafe(|| app.update()));
/// if let Err(payload) = result
///     && let Some(panic) = payload.downcast_ref::<ModPanic>()
/// {
///     eprintln!("{} failed: {}", panic.failure.name, panic.failure.error);
/// }
/// ```
///
/// As after any panic in a Bevy system, the app can't run another frame
/// (Bevy loses the schedule that was running), so catching it is for
/// reporting the failure and saving before the game exits: the world is
/// whole when the panic arrives, and [`ModStatus`] says which mod failed.
/// A game that must keep running whatever mods do uses
/// `ModFailurePolicy::Always(FailureAction::DisableMod)` instead.
///
/// Its `Display` is the whole message: `mod mods/x.ox: `tick` panicked at
/// mods/x.ox:3:5: ..`. [`OxeonPlugin`](crate::OxeonPlugin) adds a panic hook
/// that shows it so (the standard one only shows text payloads), and
/// passes other panics to the hook before it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModPanic {
    pub failure: ModFailure,
}

impl std::fmt::Display for ModPanic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ModFailure {
            name,
            system,
            error,
            ..
        } = &self.failure;
        write!(f, "mod {name}: `{system}` failed: {error}")
    }
}

impl std::error::Error for ModPanic {}

/// Shows a [`ModPanic`] in the panic message, once per process; other
/// panics go to the hook that was there before.
pub(crate) fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            match info.payload().downcast_ref::<ModPanic>() {
                Some(panic) => {
                    let thread = std::thread::current();
                    let name = thread.name().unwrap_or("<unnamed>");
                    eprintln!("thread '{name}' panicked: {panic}");
                }
                None => previous(info),
            }
        }));
    });
}

/// Why a call failed, before the policy decides.
#[derive(Debug)]
pub(crate) struct CallFailure {
    pub kind: ModFailureKind,
    pub message: String,
}

impl From<String> for CallFailure {
    fn from(message: String) -> Self {
        CallFailure {
            kind: ModFailureKind::Host,
            message,
        }
    }
}

impl From<&str> for CallFailure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// How each loaded mod is doing, by name: a resource the game can check at
/// any time (the [`ModReport`](crate::ModReport) messages say when it
/// changes). It's up to date the moment a failure is recorded, even while
/// mod systems run on other threads, and after a mod's panic stopped the
/// frame.
#[derive(Resource, Default, Debug, Clone)]
pub struct ModStatus {
    mods: Arc<std::sync::Mutex<std::collections::BTreeMap<String, ModHealth>>>,
}

/// How one mod is doing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModHealth {
    /// Its systems run (some may be disabled).
    pub running: bool,
    /// Systems a failure disabled, while the mod runs.
    pub disabled_systems: Vec<String>,
    /// Its failures since it (re)loaded, in order: each stopped a system
    /// or the mod.
    pub failures: Vec<ModFailure>,
    /// Events its observers missed (an editor plugin's): they don't run
    /// while one of its calls waits on the machine, as its instance is
    /// that call's.
    pub missed_events: u64,
    /// Runs of its systems and observers skipped because another mod's
    /// call waiting on the machine (an editor plugin's) writes what they
    /// write: they wait for it to end, so its write isn't refused.
    pub held_off: u64,
}

impl ModHealth {
    /// Running, with every system.
    pub fn is_healthy(&self) -> bool {
        self.running && self.disabled_systems.is_empty()
    }
}

impl ModStatus {
    /// The mod named `name` (its asset path, or the name it was loaded
    /// with), if it's loaded.
    pub fn get(&self, name: &str) -> Option<ModHealth> {
        self.lock().get(name).cloned()
    }

    /// Every loaded mod, by name.
    pub fn iter(&self) -> impl Iterator<Item = (String, ModHealth)> + use<> {
        let mods: Vec<(String, ModHealth)> = self
            .lock()
            .iter()
            .map(|(n, h)| (n.clone(), h.clone()))
            .collect();
        mods.into_iter()
    }

    /// Every loaded mod runs with all its systems.
    pub fn all_healthy(&self) -> bool {
        self.lock().values().all(ModHealth::is_healthy)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<String, ModHealth>> {
        // A panic while it's held is a bug in Oxeon; the map is still whole.
        self.mods.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn set(&self, name: &str, health: ModHealth) {
        self.lock().insert(name.to_owned(), health);
    }

    pub(crate) fn remove(&self, name: &str) {
        self.lock().remove(name);
    }
}
