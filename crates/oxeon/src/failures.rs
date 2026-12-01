//! What happens when a mod's call fails: the game decides, with a
//! [`ModFailurePolicy`]. A failed call changes nothing in the game (its
//! component writes and commands are dropped), and the mod keeps no state
//! between calls, so skipping one is always safe.

use std::sync::Arc;

use bevy_ecs::prelude::*;

/// What went wrong in a mod's call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModFailureKind {
    /// It panicked: `panic!`, `unwrap` on `None`, an index out of range, ...
    Panic,
    /// A system returned `Err`.
    Error,
    /// It ran too long: it used up its fuel
    /// ([`RuntimeConfig::fuel_per_instance`](oxeon_runtime::RuntimeConfig)).
    OutOfFuel,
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
/// changed nothing, and the mod's other systems don't run for the rest of
/// the frame (they may count on what the failed one didn't do).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureAction {
    /// Nothing more: the mod runs again next frame, the failed system
    /// included. (A failed `plugin` runs again next frame, with the mod's
    /// `Startup` systems.)
    Skip,
    /// Stop running the system that failed; the mod's others keep running.
    /// (For `plugin`, the whole mod stops: nothing runs without it.)
    DisableSystem,
    /// Stop running the mod.
    DisableMod,
    /// Panic in the game, with the mod's message, as a Bevy system that
    /// panics does: the game stops there (unless it catches the panic).
    Panic,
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
    /// How many times in a row this system has failed, this time included.
    pub in_a_row: u32,
    /// How many times it has failed since the mod (re)loaded.
    pub total: u32,
    pub action: FailureAction,
}

/// The game's own choice, for [`ModFailurePolicy::Custom`]: it gets the
/// failure (with `action` still [`FailureAction::Skip`]).
pub type FailureHandler = Arc<dyn Fn(&ModFailure) -> FailureAction + Send + Sync>;

/// What the game does when a mod's call fails. A resource: set it with
/// [`OxeonPlugin::failure_policy`](crate::OxeonPlugin::failure_policy), or
/// change it as the game runs.
///
/// The default, [`Strict`](Self::Strict), never lets a mod run on after a
/// failure: a panic stops the game as a panic in its own Rust code would,
/// and any other failure stops the mod. A mod that kept running after
/// part of it failed could leave the game's data in a state no version of
/// it meant to. Choose another policy for mods whose systems don't depend
/// on each other, or to keep the game running whatever mods do.
#[derive(Resource, Clone, Default)]
pub enum ModFailurePolicy {
    /// A panic (`panic!`, `unwrap` on `None`, an index out of range,
    /// dividing by zero, ...) panics the game, with the mod's message, as
    /// a panic in a Bevy system does; any other failure (an `Err`,
    /// running out of fuel or memory, ...) disables the mod. The default.
    #[default]
    Strict,
    /// The same action for every failure.
    Always(FailureAction),
    /// Skips failed calls, until a system fails this many times in a row:
    /// then it's disabled, and the mod's other systems run on.
    DisableSystemAfter(u32),
    /// The game decides each time: by the mod, the system, the kind of
    /// failure, how often it failed, ...
    ///
    /// ```ignore
    /// ModFailurePolicy::Custom(Arc::new(|f: &ModFailure| match f.kind {
    ///     ModFailureKind::OutOfFuel => FailureAction::DisableMod,
    ///     _ if f.in_a_row >= 10 => FailureAction::DisableSystem,
    ///     _ => FailureAction::Skip,
    /// }))
    /// ```
    Custom(FailureHandler),
}

impl std::fmt::Debug for ModFailurePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModFailurePolicy::Strict => f.write_str("Strict"),
            ModFailurePolicy::Always(a) => f.debug_tuple("Always").field(a).finish(),
            ModFailurePolicy::DisableSystemAfter(n) => {
                f.debug_tuple("DisableSystemAfter").field(n).finish()
            }
            ModFailurePolicy::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

impl ModFailurePolicy {
    /// What to do about `failure`.
    pub fn decide(&self, failure: &ModFailure) -> FailureAction {
        match self {
            ModFailurePolicy::Strict => match failure.kind {
                ModFailureKind::Panic | ModFailureKind::Trap => FailureAction::Panic,
                _ => FailureAction::DisableMod,
            },
            ModFailurePolicy::Always(action) => *action,
            ModFailurePolicy::DisableSystemAfter(n) if failure.in_a_row >= (*n).max(1) => {
                FailureAction::DisableSystem
            }
            ModFailurePolicy::DisableSystemAfter(_) => FailureAction::Skip,
            ModFailurePolicy::Custom(handler) => handler(failure),
        }
    }
}

/// Runs a mod, or one of its systems, again after a failure disabled it,
/// from where it was. Its failure counts start again.
#[derive(bevy_ecs::message::Message, Clone, Debug)]
pub struct EnableMod {
    /// The mod: its asset path, or the name it was loaded with.
    pub name: String,
    /// One system to enable again; `None` enables the mod and all its
    /// systems.
    pub system: Option<String>,
}

/// Starts a mod over, as if it had just loaded: it's enabled with all its
/// systems, and its `plugin` and `Startup` systems run again. What it
/// spawned and its resources stay, unless
/// [`OxeonPlugin::restart_on_reload`](crate::OxeonPlugin::restart_on_reload)
/// is on, which removes them first.
#[derive(bevy_ecs::message::Message, Clone, Debug)]
pub struct RestartMod {
    pub name: String,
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

/// A mod's failures so far, by system (`plugin` included).
#[derive(Default)]
pub(crate) struct FailureCounts {
    /// Failures in a row, and in all.
    pub counts: std::collections::HashMap<String, (u32, u32)>,
    /// Systems a failure disabled.
    pub disabled: std::collections::HashSet<String>,
    /// The latest failure.
    pub last: Option<ModFailure>,
    /// When each system's failures were last logged, and how many weren't
    /// since.
    pub logged: std::collections::HashMap<String, (Option<std::time::Duration>, u32)>,
}

impl FailureCounts {
    /// Counts a failure of `system`: in a row, and in all.
    pub fn failed(&mut self, system: &str) -> (u32, u32) {
        let c = self.counts.entry(system.to_owned()).or_default();
        c.0 += 1;
        c.1 += 1;
        *c
    }

    /// `system` ran without failing.
    pub fn succeeded(&mut self, system: &str) {
        if let Some(c) = self.counts.get_mut(system) {
            c.0 = 0;
        }
    }
}

/// How each loaded mod is doing, by name: a resource the game can check at
/// any time (the [`ModReport`](crate::ModReport) messages say when it
/// changes). Updated every frame, after the mods run.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct ModStatus {
    mods: std::collections::BTreeMap<String, ModHealth>,
}

/// How one mod is doing.
#[derive(Debug, Clone, PartialEq)]
pub struct ModHealth {
    /// Its systems run (some may be disabled).
    pub running: bool,
    /// Systems a failure disabled, while the mod runs.
    pub disabled_systems: Vec<String>,
    /// Failed calls since it (re)loaded.
    pub failures: u32,
    /// Its latest failure.
    pub last_failure: Option<ModFailure>,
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
    pub fn get(&self, name: &str) -> Option<&ModHealth> {
        self.mods.get(name)
    }

    /// Every loaded mod, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &ModHealth)> {
        self.mods.iter().map(|(n, h)| (n.as_str(), h))
    }

    /// Every loaded mod runs with all its systems.
    pub fn all_healthy(&self) -> bool {
        self.mods.values().all(ModHealth::is_healthy)
    }

    pub(crate) fn set(&mut self, mods: std::collections::BTreeMap<String, ModHealth>) {
        self.mods = mods;
    }
}
