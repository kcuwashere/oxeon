//! Runs a mod's systems: copies the data each system asks for into the
//! mod's memory, calls it, and copies back what it may change. Values go
//! through reflection, laid out as the compiler's [`Layout`]s say.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use bevy_ecs::prelude::*;
use bevy_reflect::enums::{DynamicEnum, DynamicVariant, VariantInfo};
use bevy_reflect::list::DynamicList;
use bevy_reflect::structs::DynamicStruct;
use bevy_reflect::tuple::DynamicTuple;
use bevy_reflect::tuple_struct::DynamicTupleStruct;
use bevy_reflect::{
    PartialReflect, Reflect, ReflectFromReflect, ReflectMut, ReflectRef, TypeInfo, TypeRegistry,
};
use oxeon_compiler::SystemInfo;
use oxeon_compiler::layout::{
    Field, FieldView, FieldViewMut, HeapParts, LayoutRef, Layouts, View, ViewMut,
};
use oxeon_runtime::{
    HostCall, LoadedModule, ModInstance, PROVISIONAL, Runtime, RuntimeError, Value,
};

use crate::ModLog;
use crate::components::{ComponentRef, insert_bytes, set_mod_resource};
use crate::failures::{CallFailure, ModFailureKind};
use crate::heap::{Heap, Memory, NoMemory};
use crate::messages::{MessageFns, ModMessages};

/// A compiled, running mod, shared by its systems (which may run at the
/// same time, on different threads).
pub(crate) struct LoadedMod {
    pub path: String,
    pub runtime: Runtime,
    pub module: LoadedModule,
    /// Instances ready for a call: one is taken for each call and given
    /// back after. They keep nothing between calls, so any will do.
    pub pool: Mutex<Pool>,
    /// Signalled when an instance is given back.
    pub pool_free: std::sync::Condvar,
    /// The most instances it may have ([`crate::OxeonPlugin::instances_per_mod`]):
    /// each has its own memory, up to the runtime's limit.
    pub max_instances: usize,
    pub systems: Vec<SystemInfo>,
    /// Its layouts and the bindings' it uses, checked when it loaded.
    pub layouts: Layouts,
    /// The component types the mod's commands refer to, by index.
    pub command_components: Vec<String>,
    /// The functions its systems observe entities with, by the index
    /// `oxeon.observe` gets, and (set as it loads) what each observes or
    /// why it can't observe an entity.
    pub observed: Vec<String>,
    pub observes: std::sync::OnceLock<Vec<Result<crate::events::Observes, String>>>,
    /// The observers it added to entities (`commands.entity(e).observe(..)`),
    /// despawned when it unloads (`None` after); some may be gone with
    /// their entity.
    pub entity_observers: Mutex<Option<Vec<Entity>>>,
    /// Those of them still there, and those its calls will add, counted
    /// against the limits on them.
    pub observer_counts: crate::events::SharedObserverCounts,
    /// What its closure observers captured, to drop in the mod: their
    /// observers went (`crate::captures::run_drops`).
    pub capture_drops: crate::captures::DropQueue,
    /// Its systems' `Local`s that have an `impl Drop`, dropped in the
    /// mod when it's unloaded or reloaded (`crate::captures::drop_locals`).
    pub locals: Mutex<Vec<crate::captures::SystemLocals>>,
    /// What the closures `plugin` added as systems captured
    /// (`app.add_systems(Update, move || ..)`), by system, as its run
    /// left them (or why they weren't kept): each system's first value,
    /// kept as its `Local`s are from there.
    pub system_captures: Mutex<HashMap<String, Result<crate::captures::Image, String>>>,
    /// What its resources own, kept by the host between calls.
    pub kept_bytes: crate::components::KeptBytes,
    /// The `Arc`s its kept values hold (closure observers' captures,
    /// `Local`s, closure systems' captures), shared between them.
    pub arcs: std::sync::Arc<crate::captures::ArcShared>,
    /// Those of them that are components, resolved when the mod loaded,
    /// so commands are checked without the world.
    pub components: HashMap<String, Result<ComponentRef, String>>,
    /// Those of them that are the game's messages, and their types.
    pub message_fns: HashMap<String, MessageFns>,
    pub message_types: HashMap<String, std::any::TypeId>,
    /// Those of them that are the game's events (it triggers them), with
    /// their types, or why not (named in the bindings, not exposed).
    pub event_fns: HashMap<String, Result<(std::any::TypeId, crate::events::EventFns), String>>,
    /// What each of the mod's logging calls says, by index.
    pub log_sites: Vec<oxeon_compiler::format::Site>,
    /// It has a compiled `plugin(app: &mut App)` function, run once before
    /// its `Startup` systems (for the resources it adds).
    pub has_plugin: bool,
    pub health: Mutex<Health>,
    /// The fuel all its calls in one frame may use together
    /// ([`crate::OxeonPlugin::fuel_per_frame`]), and what's left of it:
    /// (frame, fuel left).
    pub fuel_per_frame: Option<u64>,
    pub frame_fuel: Mutex<(u64, u64)>,
    /// The editor's calls it made this frame, and their time
    /// (`crate::editor`): its systems and observers share them.
    pub editor_frame: Mutex<crate::editor::FrameUse>,
    /// The game's [`crate::ModStatus`], updated as the health changes.
    pub status: crate::ModStatus,
    /// The asset types it loads (`AssetServer::load`), by name.
    pub asset_types: HashMap<String, std::any::TypeId>,
    /// The handles it holds, by id (kept across a hot reload).
    pub handles: std::sync::Arc<crate::handles::HandleTable>,
    /// The game's methods it calls, by the index it calls them with.
    pub methods: std::sync::Arc<[crate::methods::Resolved]>,
    /// What it may reach of the operating system: only a game's own
    /// module (`crate::LoadGameModule`) has any; a mod, never.
    pub os: Option<std::sync::Arc<oxeon_runtime::OsGrants>>,
}

/// Why a plugin's other calls don't run while one waits on the machine.
pub(crate) const BUSY: &str = "the plugin's instance is in a call waiting on the machine";

/// A mod's instances: those free, and how many there are in all.
#[derive(Default)]
pub(crate) struct Pool {
    pub free: Vec<ModInstance>,
    pub made: usize,
    /// Instances an editor plugin's suspended calls own (waiting on the
    /// machine between frames, `ModInstance::call_async`): never waited
    /// for here, as only the frame that waits would poll them.
    pub suspended: usize,
}

/// How a mod is doing, as its systems run.
#[derive(Default)]
pub(crate) struct Health {
    /// Disabled after a failure (see [`crate::ModFailurePolicy`]).
    pub disabled: bool,
    /// Systems a failure disabled.
    pub disabled_systems: HashSet<String>,
    /// The frame of its last failure: none of its systems that hadn't
    /// started runs for the rest of that frame.
    pub failed_in: Option<u64>,
    /// Its failures so far: each stopped a system, or the mod.
    pub failures: Vec<crate::ModFailure>,
    /// Events its observers missed while one of its calls waited on the
    /// machine (an editor plugin's).
    pub missed_events: u64,
    /// Runs skipped while another mod's waiting call wrote what they
    /// write ([`crate::ModHealth::held_off`]).
    pub held_off: u64,
}

impl LoadedMod {
    /// The layout named `name`.
    pub(crate) fn layout(&self, name: &str) -> Result<LayoutRef<'_>, String> {
        self.layouts
            .get(name)
            .ok_or_else(|| format!("no layout for `{name}`"))
    }

    /// The fuel a call in `frame` gets: its full `budget`, or what's left
    /// of the mod's fuel for the frame if that's less. What the call
    /// doesn't use goes back with [`LoadedMod::return_fuel`].
    pub fn draw_fuel(&self, frame: u64, budget: u64) -> u64 {
        let Some(per_frame) = self.fuel_per_frame else {
            return budget;
        };
        let mut f = self.frame_fuel.lock().expect("not poisoned");
        if f.0 != frame {
            *f = (frame, per_frame);
        }
        let drawn = budget.min(f.1);
        f.1 -= drawn;
        drawn
    }

    /// Gives back what a call in `frame` didn't use.
    pub fn return_fuel(&self, frame: u64, unused: u64) {
        if self.fuel_per_frame.is_none() {
            return;
        }
        let mut f = self.frame_fuel.lock().expect("not poisoned");
        if f.0 == frame {
            f.1 = f.1.saturating_add(unused);
        }
    }

    /// An instance for a call: a free one, or a new one. (`BUSY` while an
    /// editor plugin's only instance waits on the machine.)
    ///
    /// With [`LoadedMod::max_instances`] made and all busy, it waits for one
    /// to come back. That can't deadlock: a call holds one instance and
    /// waits for nothing else, and one that suspends (holding its instance
    /// across frames) wakes the waiters ([`LoadedMod::suspended`]), which
    /// then get `BUSY`.
    pub fn take_instance(&self) -> Result<ModInstance, String> {
        let mut pool = self.pool.lock().expect("not poisoned");
        loop {
            if let Some(instance) = pool.free.pop() {
                return Ok(instance);
            }
            if pool.suspended > 0 && pool.made >= self.max_instances.max(1) {
                return Err(BUSY.to_owned());
            }
            if pool.made < self.max_instances.max(1) {
                pool.made += 1;
                drop(pool);
                let made = self.instantiate();
                if made.is_err() {
                    self.pool.lock().expect("not poisoned").made -= 1;
                    self.pool_free.notify_one();
                }
                return made.map_err(|e| e.to_string());
            }
            pool = self.pool_free.wait(pool).expect("not poisoned");
        }
    }

    /// A new instance: a mod's, or a game's module's with its grants.
    fn instantiate(&self) -> Result<ModInstance, RuntimeError> {
        match &self.os {
            None => self.runtime.instantiate(&self.module),
            #[cfg(all(feature = "os", not(target_arch = "wasm32")))]
            Some(os) => self.runtime.instantiate_program(&self.module, os),
            #[cfg(not(all(feature = "os", not(target_arch = "wasm32"))))]
            Some(_) => Err(RuntimeError::Instantiate(
                "this build of the plugin can't give a module the operating system".to_owned(),
            )),
        }
    }

    /// An instance taken for a call that suspends between frames: not in
    /// the pool until [`LoadedMod::resumed`] gives it back.
    ///
    /// Wakes every call waiting for an instance: none comes back this
    /// frame, so they get `BUSY` (a skip) instead of blocking the frame
    /// the suspended call needs to resume in.
    pub fn suspended(&self) {
        self.pool.lock().expect("not poisoned").suspended += 1;
        self.pool_free.notify_all();
    }

    /// The suspended call ended (or was dropped, `instance` with it).
    pub fn resumed(&self, instance: Option<ModInstance>) {
        let mut pool = self.pool.lock().expect("not poisoned");
        pool.suspended -= 1;
        match instance {
            Some(i) => pool.free.push(i),
            None => pool.made -= 1,
        }
        drop(pool);
        self.pool_free.notify_one();
    }

    /// One of its calls waits on the machine (`suspended`): its other
    /// systems and observers don't run meanwhile.
    pub fn is_suspended(&self) -> bool {
        self.pool.lock().expect("not poisoned").suspended > 0
    }

    /// One of its observers missed its event, as one of its calls waited
    /// on the machine: counted in its [`crate::ModHealth`].
    pub fn missed_event(&self) {
        let mut health = self.health.lock().expect("not poisoned");
        health.missed_events += 1;
        self.publish(&health);
    }

    /// One of its systems or observers was skipped, as another mod's call
    /// waiting on the machine writes what it writes: counted in its
    /// [`crate::ModHealth`], so a plugin starving it shows.
    pub fn held_off(&self) {
        let mut health = self.health.lock().expect("not poisoned");
        health.held_off += 1;
        self.publish(&health);
    }

    pub fn give_back(&self, instance: ModInstance) {
        self.pool.lock().expect("not poisoned").free.push(instance);
        self.pool_free.notify_one();
    }

    /// Whether `system` runs now, in frame `frame`.
    pub fn may_run(&self, system: &str, frame: u64) -> bool {
        let health = self.health.lock().expect("not poisoned");
        !health.disabled
            && !health.disabled_systems.contains(system)
            && health.failed_in != Some(frame)
    }

    /// Shows `health` in the game's [`crate::ModStatus`].
    pub fn publish(&self, health: &Health) {
        let mut disabled_systems: Vec<String> = health.disabled_systems.iter().cloned().collect();
        disabled_systems.sort();
        self.status.set(
            &self.path,
            crate::ModHealth {
                running: !health.disabled,
                disabled_systems,
                failures: health.failures.clone(),
                missed_events: health.missed_events,
                held_off: health.held_off,
            },
        );
    }

    /// The component a command names, resolved when the mod loaded.
    pub(crate) fn component(&self, name: &str) -> Result<&ComponentRef, String> {
        match self.components.get(name) {
            Some(Ok(c)) => Ok(c),
            Some(Err(e)) => Err(e.clone()),
            None => Err(format!("`{name}` isn't a component the mod's commands use")),
        }
    }
}

/// Checks that a value the mod passed (a component, resource or message)
/// is as big as its type: the mod gives the length itself.
pub(crate) fn check_size(name: &str, layout: LayoutRef<'_>, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() == layout.size() {
        Ok(())
    } else {
        Err(format!(
            "the mod passed {} bytes for `{name}`, which has {}",
            bytes.len(),
            layout.size()
        ))
    }
}

/// `bytes`, a value the mod passed, read as `layout`: checked to be its
/// size (see [`check_size`]).
pub(crate) fn passed<'a, 'b>(
    name: &str,
    layout: LayoutRef<'a>,
    bytes: &'b mut [u8],
) -> Result<ViewMut<'a, 'b>, String> {
    check_size(name, layout, bytes)?;
    Ok(layout.view_mut(bytes).expect("checked its size"))
}

pub(crate) fn align(buf: &mut Vec<u8>, to: usize) -> usize {
    let at = buf.len().div_ceil(to) * to;
    buf.resize(at, 0);
    at
}

/// Checks that each of a system's commands can be carried out, without
/// carrying any out: [`apply_commands`] then can't fail halfway. What the
/// values they pass point to is read from `mem` (to be recorded for
/// [`apply_commands`], which runs after the call gave its instance back).
pub(crate) fn check_commands(
    registry: &TypeRegistry,
    m: &LoadedMod,
    calls: &[HostCall],
    mem: &mut dyn Memory,
) -> Result<crate::components::OwnedImages, String> {
    let owned = check_each_command(registry, m, calls, mem)?;
    // What the components owning memory it spawns or inserts take, within
    // the room the mod's kept values have: reserved now, as a mod's
    // systems run at once (each `OwnedValue` as it applies, or given back
    // when the returned `OwnedImages` is dropped).
    let cap = crate::components::KeptBytes::cap(m.runtime.config().max_memory_bytes);
    let owned = m.kept_bytes.reserve(owned, cap)?;
    // Last, as it reserves room for them: the observers it adds, within
    // the limits on them. (Given back as they apply, or by
    // [`release_observers`] if the call fails after all.)
    crate::events::reserve_observers(&m.observer_counts, &observed_entities(calls))?;
    Ok(owned)
}

/// The room each of `calls`' `observe`s takes, in order: its entity and
/// what its closure captures.
fn observed_entities(calls: &[HostCall]) -> Vec<crate::events::Room> {
    calls
        .iter()
        .filter_map(|c| match c {
            HostCall::Observe {
                entity,
                captures,
                relocs,
                arcs,
                ..
            } => Some(crate::events::Room {
                key: *entity,
                bytes: captures
                    .len()
                    .saturating_add(relocs.len().saturating_mul(4))
                    .saturating_add(arcs.len().saturating_mul(8)),
            }),
            _ => None,
        })
        .collect()
}

/// The observer `info` of an entity that `observe` names, and the size
/// of what it captures (0 for a function's).
pub(crate) fn entity_observer(
    m: &LoadedMod,
    observer: u32,
) -> Result<(&SystemInfo, usize), String> {
    let name = m
        .observed
        .get(observer as usize)
        .ok_or("a command names an unknown observer")?;
    let info = m
        .systems
        .iter()
        .find(|s| s.name == *name && s.schedule.as_deref() == Some(oxeon_compiler::ENTITY_OBSERVER))
        .ok_or_else(|| format!("`{name}` isn't compiled as an observer"))?;
    let size = match info.params.first() {
        Some(oxeon_compiler::SystemParam::Captures { size, .. }) => *size as usize,
        _ => 0,
    };
    Ok((info, size))
}

/// Gives back the room [`check_commands`] reserved for `calls`' observers,
/// when they won't be applied.
pub(crate) fn release_observers(m: &LoadedMod, calls: &[HostCall]) {
    drop(crate::events::Reserved {
        counts: m.observer_counts.clone(),
        rooms: observed_entities(calls).into(),
    });
}

/// [`check_commands`], but for the room: the values of the components
/// owning memory that `calls` spawn or insert, copied whole, in order.
fn check_each_command(
    registry: &TypeRegistry,
    m: &LoadedMod,
    calls: &[HostCall],
    mem: &mut dyn Memory,
) -> Result<Vec<crate::captures::Image>, String> {
    let cap = crate::components::KeptBytes::cap(m.runtime.config().max_memory_bytes);
    let mut owned = Vec::new();
    let mut room = 0usize;
    // Entities the system spawns don't exist yet: a stand-in for each.
    let mut spawned: HashMap<u64, Entity> = HashMap::new();
    // The bundle being inserted: its entity and components so far.
    let mut bundle: Option<(u64, Vec<&str>)> = None;
    for call in calls {
        let joins = match call {
            HostCall::Insert { entity, joins, .. } => {
                *joins && bundle.as_ref().is_some_and(|(e, _)| e == entity)
            }
            _ => false,
        };
        if !joins {
            bundle = None;
        }
        match call {
            HostCall::Spawn(id) => {
                spawned.insert(*id, Entity::PLACEHOLDER);
            }
            HostCall::Observe {
                observer, captures, ..
            } => {
                match m.observes.get().and_then(|o| o.get(*observer as usize)) {
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e.clone()),
                    None => return Err("a command names an unknown observer".to_owned()),
                }
                // What a closure captures is its closure value, all of
                // it (made up, in a module not compiled here).
                let (info, size) = entity_observer(m, *observer)?;
                let plain = match info.params.first() {
                    Some(oxeon_compiler::SystemParam::Captures { heap, .. }) => heap.is_plain(),
                    _ => true,
                };
                if captures.len() < size || (plain && captures.len() != size) {
                    return Err(format!(
                        "`{}` captures {size} bytes, but the command gives {}",
                        info.name,
                        captures.len()
                    ));
                }
            }
            HostCall::Insert {
                entity,
                component,
                bytes: given,
                ..
            } => {
                let name = m
                    .command_components
                    .get(*component as usize)
                    .ok_or("a command names an unknown component")?;
                // Bevy panics at a bundle holding a component twice.
                let (_, names) = bundle.get_or_insert_with(|| (*entity, Vec::new()));
                if names.contains(&name.as_str()) {
                    return Err(format!("a bundle has `{name}` twice"));
                }
                names.push(name);
                let layout = m.layout(name)?;
                let mut bytes = given.clone();
                let mut value = passed(name, layout, &mut bytes)?;
                resolve_entities(&mut value, &spawned);
                if let ComponentRef::Mod {
                    owned: Some(shape),
                    size,
                    ..
                } = m.component(name)?
                {
                    // Copied whole, within the room for them all: from the
                    // bytes as given, as the entities it spawns are named
                    // when it applies (`take_owned`).
                    let image = owned_image(shape, given, *size, mem, cap)?;
                    room = room.saturating_add(image.room());
                    if room > cap {
                        return Err(crate::components::KeptBytes::too_much(cap));
                    }
                    owned.push(image);
                }
                if let ComponentRef::Host { type_id, .. } = m.component(name)? {
                    let registration = registry
                        .get(*type_id)
                        .ok_or_else(|| format!("`{name}` isn't registered"))?;
                    let value = component_value(registration.type_info(), value.as_view(), mem)?;
                    // (Inserting one that can't be built would panic.)
                    if registration
                        .data::<ReflectFromReflect>()
                        .and_then(|f| f.from_reflect(value.as_partial_reflect()))
                        .is_none()
                    {
                        return Err(format!("couldn't build a `{name}`"));
                    }
                }
            }
            HostCall::Write { ty, bytes } => {
                let name = m
                    .command_components
                    .get(*ty as usize)
                    .ok_or("a message of an unknown type")?;
                let layout = m.layout(name)?;
                let mut bytes = bytes.clone();
                let mut passed = passed(name, layout, &mut bytes)?;
                if let Some(fns) = m.message_fns.get(name) {
                    let type_id = *m
                        .message_types
                        .get(name)
                        .ok_or_else(|| format!("`{name}` isn't exposed as a message"))?;
                    let registration = registry
                        .get(type_id)
                        .ok_or_else(|| format!("`{name}` isn't registered"))?;
                    resolve_entities(&mut passed, &spawned);
                    let value = component_value(registration.type_info(), passed.as_view(), mem)?;
                    if !(fns.check)(value.as_partial_reflect()) {
                        return Err(format!("couldn't build a `{name}` message"));
                    }
                } else if let Some(image) = sent_image(name, layout, &bytes, mem, cap)? {
                    room = room.saturating_add(image.room());
                    if room > cap {
                        return Err(crate::components::KeptBytes::too_much(cap));
                    }
                    owned.push(image);
                }
            }
            HostCall::Trigger { ty, bytes } => {
                let name = m
                    .command_components
                    .get(*ty as usize)
                    .ok_or("an event of an unknown type")?;
                let layout = m.layout(name)?;
                let mut bytes = bytes.clone();
                let mut passed = passed(name, layout, &mut bytes)?;
                match m.event_fns.get(name) {
                    Some(Err(e)) => return Err(e.clone()),
                    Some(&Ok((type_id, fns))) => {
                        if !fns.mods_trigger {
                            return Err(format!(
                                "`{name}` is triggered only by the host: mods observe it"
                            ));
                        }
                        let registration = registry
                            .get(type_id)
                            .ok_or_else(|| format!("`{name}` isn't registered"))?;
                        resolve_entities(&mut passed, &spawned);
                        let value =
                            component_value(registration.type_info(), passed.as_view(), mem)?;
                        if !(fns.check)(value.as_partial_reflect()) {
                            return Err(format!("couldn't build a `{name}` event"));
                        }
                    }
                    None if m.message_types.contains_key(name)
                        || matches!(
                            m.components.get(name),
                            Some(Ok(ComponentRef::Host { .. }))
                        ) =>
                    {
                        return Err(format!(
                            "`{name}` isn't an event type the game gives mods (`expose_event_to_mods`)"
                        ));
                    }
                    None => {
                        if let Some(image) = sent_image(name, layout, &bytes, mem, cap)? {
                            room = room.saturating_add(image.room());
                            if room > cap {
                                return Err(crate::components::KeptBytes::too_much(cap));
                            }
                            owned.push(image);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(owned)
}

/// A mod's own message or event `name` owning memory (a `String`, a
/// `Vec`), its value `given` (the rest read through `mem`): copied whole
/// as the host keeps it until every reader or observer has it, each
/// `String` checked to be UTF-8. `None` for one owning none (its bytes
/// cross as they are).
fn sent_image(
    name: &str,
    layout: LayoutRef<'_>,
    given: &[u8],
    mem: &mut dyn Memory,
    cap: usize,
) -> Result<Option<crate::captures::Image>, String> {
    if !layout.has_heap() {
        return Ok(None);
    }
    let shape = crate::captures::layout_shape(layout);
    let image = owned_image(&shape, given, layout.size(), mem, cap)?;
    crate::messages::check_text(layout, &image).map_err(|e| format!("`{name}`: {e}"))?;
    Ok(Some(image))
}

/// The value a mod's own message or event `layout` takes as it applies:
/// its bytes, or for one owning memory the copy [`check_commands`] made
/// (the next of `owned`), with the entities the call spawned named in it.
fn sent(
    layout: LayoutRef<'_>,
    bytes: Vec<u8>,
    owned: &mut crate::components::OwnedImages,
    spawned: &HashMap<u64, Entity>,
) -> Result<crate::messages::Sent, String> {
    if !layout.has_heap() {
        return Ok(crate::messages::Sent::Plain(bytes));
    }
    Ok(crate::messages::Sent::Owned(take_owned(
        owned, layout, spawned,
    )?))
}

/// The next of the values [`check_commands`] copied for the components
/// owning memory a call inserts (in order), now the component's, with
/// the entities the call spawned named in it (`spawned`, as
/// [`resolve_entities`] names them in the bytes given).
fn take_owned(
    owned: &mut crate::components::OwnedImages,
    layout: LayoutRef<'_>,
    spawned: &HashMap<u64, Entity>,
) -> Result<crate::components::OwnedValue, String> {
    let mut value = owned
        .next()
        .ok_or("a component owning memory wasn't copied when the call returned")?;
    if let Some(mut root) = layout.view_mut(&mut value.image_mut().bytes) {
        resolve_entities(&mut root, spawned);
    }
    Ok(value)
}

/// Whether the mod's `component` (by its index in its commands) owns
/// memory.
fn is_owned(m: &LoadedMod, component: u32) -> bool {
    m.command_components
        .get(component as usize)
        .and_then(|name| m.component(name).ok())
        .is_some_and(|c| matches!(c, ComponentRef::Mod { owned: Some(_), .. }))
}

/// A component owning memory, its value `bytes` (of `size`, the rest
/// read through `mem`), copied whole as the host keeps it.
fn owned_image(
    shape: &oxeon_compiler::HeapShape,
    bytes: &[u8],
    size: usize,
    mem: &mut dyn Memory,
    cap: usize,
) -> Result<crate::captures::Image, String> {
    let root = bytes
        .get(..size)
        .ok_or("a command gives a component fewer bytes than it holds")?;
    crate::captures::save_within(shape, root.to_vec(), mem, cap, &|| {
        crate::components::KeptBytes::too_much(cap)
    })
}

/// Where the host puts a call's data: the module's `oxeon_data_base`
/// (0 without one), within the mod's memory (`limit`). A tampered
/// module's, negative or past it, is refused, so the host's sums with it
/// can't overflow.
pub(crate) fn data_base(instance: &mut ModInstance, limit: usize) -> Result<usize, String> {
    data_base_in(instance.global_i32("oxeon_data_base"), limit)
}

fn data_base_in(global: Option<i32>, limit: usize) -> Result<usize, String> {
    let Some(base) = global else {
        return Ok(0);
    };
    usize::try_from(base)
        .ok()
        .filter(|&b| b <= limit)
        .ok_or_else(|| format!("the module's data starts at {base}, outside its memory"))
}

/// Runs the mod's `plugin` function, which adds its resources (its
/// `add_systems` calls were read from the source when it compiled).
pub(crate) fn run_plugin(world: &mut World, m: &LoadedMod) -> Result<(), CallFailure> {
    let mut instance = m.take_instance()?;
    instance.refuel().map_err(|e| e.to_string())?;
    instance.take_host_calls();
    let base = match data_base(&mut instance, m.runtime.config().max_memory_bytes) {
        Ok(base) => base,
        Err(e) => {
            m.give_back(instance);
            return Err(CallFailure::from(e));
        }
    };
    instance.reset_heap((base.div_ceil(8) * 8) as i32);
    // `app` is never read: `App`'s methods are host calls.
    let result = instance.call("plugin", &[Value::I32(0)]);
    let calls = instance.take_host_calls();
    let mut result = result.map_err(|e| failure(m, &e, &calls));
    // The resources it inserts that own memory, copied whole with it
    // while the call's memory is still there.
    let mut kept = HashMap::new();
    if result.is_ok()
        && let Err(e) = keep_inserted(world, m, &calls, &mut instance, &mut kept)
    {
        result = Err(CallFailure::from(e));
    }
    if result.is_ok() {
        keep_system_captures(world, m, &mut instance);
    }
    m.give_back(instance);
    // Bevy's `App` gives no `Commands`: a mod triggers events from its
    // systems and observers, where the limits on triggers apply.
    if result.is_ok() && calls.iter().any(|c| matches!(c, HostCall::Trigger { .. })) {
        result = Err(CallFailure::from(
            "`plugin` triggers an event: trigger it from a system or an observer, which take `Commands`".to_owned(),
        ));
    }
    // Its resources are checked before any is added.
    if result.is_ok() {
        for call in &calls {
            if let HostCall::InitResource { ty } | HostCall::InsertResource { ty, .. } = call {
                let name = m
                    .command_components
                    .get(*ty as usize)
                    .ok_or("a resource of an unknown type")?;
                let layout = m.layout(name)?;
                if let HostCall::InsertResource { bytes, .. } = call {
                    check_size(name, layout, bytes)?;
                }
            }
        }
    }
    // (Counted again after, also when one fails to be added.)
    let added = add_resources(world, m, calls, &mut kept, result.is_ok());
    // What its resources own, as they were added (an `init_resource` of
    // one whose type changed starts empty).
    m.kept_bytes.count(world, &m.path);
    added?;
    result.map(|_| ())
}

/// Copies what each closure `plugin` added as a system captured, with
/// what it owns, while the call's memory is still there: its value is
/// where the module's `{closure@id} captures` global says, after a state
/// word the call set to 1 (0: the `add_systems` adding it didn't run).
fn keep_system_captures(world: &World, m: &LoadedMod, instance: &mut ModInstance) {
    use crate::heap::Memory as _;
    let memory = m.runtime.config().max_memory_bytes;
    let cap = crate::components::KeptBytes::cap(memory);
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut kept = HashMap::new();
    // One step budget for all their walks.
    let _walks = crate::captures::CallWalks::begin(cap);
    // What they own together, against the mod's cap: once past it, the
    // rest aren't copied either.
    let mut total = 0usize;
    let mut over = false;
    // The `Arc`s they hold, shared between them (no other call of the
    // mod runs yet).
    let mut arcs = m.arcs.enter().ok();
    for info in m.systems.iter() {
        let Some(oxeon_compiler::SystemParam::Captures { size, heap, .. }) = info.params.first()
        else {
            continue;
        };
        if info.schedule.as_deref() == Some(oxeon_compiler::ENTITY_OBSERVER) {
            continue;
        }
        let Some(global) = info
            .name
            .strip_suffix(" system")
            .map(|n| format!("{n} captures"))
        else {
            kept.insert(
                info.name.clone(),
                Err("it isn't named as a closure system".to_owned()),
            );
            continue;
        };
        if over {
            kept.insert(
                info.name.clone(),
                Err(crate::components::KeptBytes::too_much(cap)),
            );
            continue;
        }
        let left = cap - total;
        let image = (|| {
            let Some(at) = instance.global_i32(&global) else {
                // (A closure capturing nothing has no slot when its
                // `add_systems` wasn't compiled.)
                return match *size {
                    0 => Ok(crate::captures::Image::default()),
                    _ => Err("its captures weren't given".to_owned()),
                };
            };
            let mut mem = crate::heap::Live::new(instance, memory, &m.handles, &registry);
            let state = mem.read((at as u32).wrapping_sub(8), 4)?;
            if state != [1, 0, 0, 0] {
                return Err(
                    "the `add_systems` adding it didn't run in `plugin`, so it has no captures"
                        .to_owned(),
                );
            }
            let root = mem.read(at as u32, *size as usize)?;
            let too_much = || crate::components::KeptBytes::too_much(cap);
            match &mut arcs {
                Some(arcs) if heap.holds_arc() => crate::captures::save_sharing(
                    heap,
                    root,
                    &mut mem,
                    left,
                    &too_much,
                    arcs.saving(),
                ),
                _ => crate::captures::save_within(heap, root, &mut mem, left, &too_much),
            }
        })();
        match &image {
            Ok(image) if image.room() <= left => total += image.room(),
            Ok(_) => over = true,
            Err(e) => over |= *e == crate::components::KeptBytes::too_much(cap),
        }
        let image = match image {
            Ok(_) if over => Err(crate::components::KeptBytes::too_much(cap)),
            image => image,
        };
        kept.insert(info.name.clone(), image);
    }
    // The blocks they point to, within what's left of the cap.
    if let Some(mut arcs) = arcs {
        let mut mem = crate::heap::Live::new(instance, memory, &m.handles, &registry);
        let too_much = || crate::components::KeptBytes::too_much(cap);
        let left = cap.saturating_sub(total);
        let read = arcs
            .read_blocks(&mut mem, left, &too_much)
            .and_then(|room| m.kept_bytes.set(&[(arcs.room_name(), room)], cap).map(drop));
        match read {
            Ok(()) => {
                let new: Vec<&[(u32, u32)]> = kept
                    .values()
                    .filter_map(|i| i.as_ref().ok().map(|i| &i.arcs[..]))
                    .collect();
                arcs.commit(&new, &[]);
                arcs.done();
            }
            // (Those holding one aren't kept.)
            Err(e) => {
                for image in kept.values_mut() {
                    if image.as_ref().is_ok_and(|i| !i.arcs.is_empty()) {
                        *image = Err(e.clone());
                    }
                }
            }
        }
    }
    *m.system_captures.lock().unwrap_or_else(|e| e.into_inner()) = kept;
}

/// Adds the resources `plugin`'s `calls` add, if it `ran` well, and
/// writes its logs.
fn add_resources(
    world: &mut World,
    m: &LoadedMod,
    calls: Vec<HostCall>,
    kept: &mut HashMap<usize, crate::captures::Image>,
    ran: bool,
) -> Result<(), String> {
    for (i, call) in calls.into_iter().enumerate() {
        let resource = |ty: u32| -> Result<(String, LayoutRef<'_>), String> {
            let name = m
                .command_components
                .get(ty as usize)
                .ok_or("a resource of an unknown type")?;
            Ok((name.clone(), m.layout(name)?))
        };
        match call {
            HostCall::InitResource { ty } if ran => {
                let (name, layout) = resource(ty)?;
                set_mod_resource(world, &m.path, &name, layout, None)?;
            }
            HostCall::InsertResource { ty, bytes } if ran => {
                let (name, layout) = resource(ty)?;
                check_size(&name, layout, &bytes)?;
                let value = match kept.remove(&i) {
                    Some(image) => image,
                    // A later insert of its type replaces it: that one
                    // was copied ([`keep_inserted`]).
                    None if layout.has_heap() => continue,
                    None => crate::captures::Image::plain(bytes),
                };
                set_mod_resource(world, &m.path, &name, layout, Some(value))?;
            }
            HostCall::Log { site, args } => {
                if let Some(line) = log_line(m, site, &args) {
                    world.write_message(line);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Copies whole the resources owning memory (a `String`, a `Vec`) that
/// `plugin`'s `calls` insert, into `kept` by the call's index, and
/// checks what they take against the cap ([`KeptBytes`](crate::components::KeptBytes)).
///
/// Only the last insert of each type is copied (it replaces the others,
/// as Bevy's `insert_resource` does; [`add_resources`] skips those), all
/// through one read budget, and each copy has only the room the copies
/// before it left: however many inserts a tampered module records, and
/// wherever their values point, the host copies no more than the cap.
fn keep_inserted(
    world: &World,
    m: &LoadedMod,
    calls: &[HostCall],
    instance: &mut ModInstance,
    kept: &mut HashMap<usize, crate::captures::Image>,
) -> Result<(), String> {
    let memory = m.runtime.config().max_memory_bytes;
    let cap = crate::components::KeptBytes::cap(memory);
    m.kept_bytes.count(world, &m.path);
    let registry = world.resource::<AppTypeRegistry>().read();
    // The last insert of each type, by name.
    let mut last = HashMap::new();
    for (i, call) in calls.iter().enumerate() {
        if let HostCall::InsertResource { ty, .. } = call
            && let Some(name) = m.command_components.get(*ty as usize)
        {
            last.insert(name, i);
        }
    }
    let mut mem = crate::heap::Live::new(instance, memory, &m.handles, &registry);
    let mut rooms = Vec::new();
    let mut total = 0usize;
    // One step budget for all their walks.
    let _walks = crate::captures::CallWalks::begin(cap);
    for (i, call) in calls.iter().enumerate() {
        let HostCall::InsertResource { ty, bytes } = call else {
            continue;
        };
        let name = m
            .command_components
            .get(*ty as usize)
            .ok_or("a resource of an unknown type")?;
        let layout = m.layout(name)?;
        crate::components::own_resource_type(name, layout)?;
        if !layout.has_heap() {
            continue;
        }
        check_size(name, layout, bytes)?;
        if last.get(name) != Some(&i) {
            continue;
        }
        let shape = crate::captures::layout_shape(layout);
        let image =
            crate::captures::save_within(&shape, bytes.clone(), &mut mem, cap - total, &|| {
                crate::components::KeptBytes::too_much(cap)
            })?;
        total += image.room();
        rooms.push((
            crate::components::resource_name(&m.path, name),
            image.room(),
        ));
        kept.insert(i, image);
    }
    // (Counted once they're added: `run_plugin` counts the world's again.)
    m.kept_bytes.check(&rooms, cap)
}

/// Why a call failed: its panic's message (`panicked at mods/x.ox:3:5:
/// ..`), if it panicked, or the trap.
pub(crate) fn failure(m: &LoadedMod, error: &RuntimeError, calls: &[HostCall]) -> CallFailure {
    if let Some(code) = HostCall::exit_in(calls) {
        return CallFailure {
            kind: ModFailureKind::Host,
            message: format!("a mod can't end the game: it called `std::process::exit({code})`"),
        };
    }
    let panic = HostCall::panic_in(calls)
        .and_then(|(site, args)| Some(((m.log_sites).get(site as usize)?, args)));
    if let Some((site, args)) = panic {
        return CallFailure {
            kind: ModFailureKind::Panic,
            message: oxeon_compiler::format::render(&site.pieces, args),
        };
    }
    let kind = match error {
        RuntimeError::OutOfFuel => ModFailureKind::OutOfFuel,
        RuntimeError::TimedOut(_) => ModFailureKind::TimedOut,
        RuntimeError::OutOfMemory(_) => ModFailureKind::OutOfMemory,
        RuntimeError::Trap(_) => ModFailureKind::Trap,
        _ => ModFailureKind::Host,
    };
    CallFailure {
        kind,
        message: error.to_string(),
    }
}

/// Applies a system's commands in order, after it returned. Entities it
/// spawned are known by provisional ids until now. `depth` is how deep in
/// mods' triggers the system ran ([`crate::events::ModTriggers`]).
/// A component of a bundle a mod inserts, built from the `bytes` it
/// passed, as [`apply_commands`] inserts one alone.
#[allow(clippy::too_many_arguments)]
fn bundle_part(
    world: &mut World,
    registry: &TypeRegistry,
    m: &LoadedMod,
    component: u32,
    bytes: &mut [u8],
    spawned: &HashMap<u64, Entity>,
    mem: &mut dyn Memory,
    owned: &mut crate::components::OwnedImages,
) -> Result<crate::components::BundlePart, String> {
    use crate::components::BundlePart;
    let name = m
        .command_components
        .get(component as usize)
        .ok_or("a command names an unknown component")?;
    let layout = m.layout(name)?;
    let mut value = passed(name, layout, bytes)?;
    resolve_entities(&mut value, spawned);
    Ok(match m.component(name)?.clone() {
        ComponentRef::Host {
            type_id, reflect, ..
        } => {
            let registration = registry
                .get(type_id)
                .ok_or_else(|| format!("`{name}` isn't registered"))?;
            let value = component_value(registration.type_info(), value.as_view(), mem)?;
            // (`check_commands` built one already.)
            let value = registration
                .data::<ReflectFromReflect>()
                .and_then(|f| f.from_reflect(value.as_partial_reflect()))
                .ok_or_else(|| format!("couldn't build a `{name}`"))?;
            BundlePart::Host {
                id: reflect.register_component(world),
                value,
                type_id,
            }
        }
        ComponentRef::Mod {
            id, owned: Some(_), ..
        } => BundlePart::Owned {
            id,
            value: take_owned(owned, layout, spawned)?,
        },
        ComponentRef::Mod { id, .. } => BundlePart::Mod {
            id,
            bytes: bytes.to_vec(),
        },
    })
}

pub(crate) fn apply_commands(
    world: &mut World,
    registry: &TypeRegistry,
    m: &std::sync::Arc<LoadedMod>,
    calls: Vec<HostCall>,
    mem: &mut dyn Memory,
    mut owned: crate::components::OwnedImages,
    depth: u32,
) -> Result<(), String> {
    // (`owned`: the values `check_commands` copied for its components
    // owning memory, each the component's as it applies; the rest stop
    // counting when it's dropped.)
    // The room `check_commands` reserved for its observers, each given
    // back as its `observe` applies (the rest if the call stops early).
    let mut reserved = crate::events::Reserved {
        counts: m.observer_counts.clone(),
        rooms: observed_entities(&calls).into(),
    };
    let mut calls = calls;
    // Bevy's own entities are as good as gone to a mod (`reach.rs`).
    let engine = crate::reach::engine_components(world, registry);
    if let Err(e) = refuse_child_of_cycles(world, m, &calls)
        .and_then(|()| crate::reach::refuse_out_of_reach(world, m, &calls, &engine, mem))
    {
        // Not applied: the closures its `observe`s would keep are dropped.
        crate::captures::drop_unapplied(m, &mut calls);
        return Err(e);
    }
    let mut calls = calls.into_iter().peekable();
    let result = apply_each(
        world,
        registry,
        m,
        &mut calls,
        mem,
        &mut owned,
        depth,
        &mut reserved,
        &engine,
    );
    if result.is_err() {
        // Those it didn't get to aren't applied either.
        let mut rest: Vec<HostCall> = calls.collect();
        crate::captures::drop_unapplied(m, &mut rest);
    }
    result
}

/// Applies `calls` in order, for [`apply_commands`]: on `Err`, those
/// after the one that failed are left in `calls`.
#[allow(clippy::too_many_arguments)]
fn apply_each(
    world: &mut World,
    registry: &TypeRegistry,
    m: &std::sync::Arc<LoadedMod>,
    calls: &mut std::iter::Peekable<std::vec::IntoIter<HostCall>>,
    mem: &mut dyn Memory,
    owned: &mut crate::components::OwnedImages,
    depth: u32,
    reserved: &mut crate::events::Reserved,
    engine: &[bevy_ecs::component::ComponentId],
) -> Result<(), String> {
    let mut spawned: HashMap<u64, Entity> = HashMap::new();
    let resolve = |bits: u64, spawned: &HashMap<u64, Entity>, world: &World| -> Option<Entity> {
        let entity = if bits & PROVISIONAL != 0 {
            *spawned.get(&bits)?
        } else {
            Entity::try_from_bits(bits)?
        };
        (world.get_entity(entity).is_ok() && !crate::reach::is_engine(world, entity, engine))
            .then_some(entity)
    };
    while let Some(call) = calls.next() {
        match call {
            // (Loaded when the call returned: see `load_assets`.)
            HostCall::LoadAsset { .. } => {}
            HostCall::Spawn(id) => {
                let entity = world.spawn_empty().id();
                spawned.insert(id, entity);
                world.resource_scope(|world, mut spawns: Mut<crate::ModSpawns>| {
                    spawns.add(|e| world.get_entity(e).is_ok(), &m.path, entity);
                });
            }
            HostCall::Insert {
                entity,
                component,
                mut bytes,
                ..
            } => {
                // The rest of its bundle: the inserts joining it.
                let mut rest = Vec::new();
                while let Some(HostCall::Insert {
                    entity: next,
                    joins: true,
                    ..
                }) = calls.peek()
                    && *next == entity
                {
                    let Some(HostCall::Insert {
                        component, bytes, ..
                    }) = calls.next()
                    else {
                        unreachable!("peeked");
                    };
                    rest.push((component, bytes));
                }
                // A command for an entity that's gone does nothing, as in
                // Bevy: its values owning memory are dropped.
                let Some(e) = resolve(entity, &spawned, world) else {
                    for c in std::iter::once(component).chain(rest.iter().map(|(c, _)| *c)) {
                        if is_owned(m, c) {
                            owned.next();
                        }
                    }
                    continue;
                };
                // Put under another entity: marked as it'll be there just
                // before the insert (once its values are built, so a failed
                // command leaves no mark), so no observer sees it otherwise.
                let parent = std::iter::once((component, &bytes))
                    .chain(rest.iter().map(|(c, b)| (*c, b)))
                    .find(|(c, _)| crate::reach::is_child_of(m, *c))
                    .and_then(|(_, b)| b.get(..8))
                    .map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
                    .and_then(|bits| resolve(bits, &spawned, world));
                let premark = |world: &mut World| {
                    if let Some(parent) = parent {
                        crate::reach::premark(world, e, parent);
                    }
                };
                if rest.is_empty() {
                    let name = m
                        .command_components
                        .get(component as usize)
                        .ok_or("a command names an unknown component")?;
                    let layout = m.layout(name)?;
                    let mut value = passed(name, layout, &mut bytes)?;
                    resolve_entities(&mut value, &spawned);
                    match m.component(name)?.clone() {
                        ComponentRef::Host {
                            type_id, reflect, ..
                        } => {
                            let registration = registry
                                .get(type_id)
                                .ok_or_else(|| format!("`{name}` isn't registered"))?;
                            let value =
                                component_value(registration.type_info(), value.as_view(), mem)?;
                            premark(world);
                            reflect.insert(
                                &mut world.entity_mut(e),
                                value.as_partial_reflect(),
                                registry,
                            );
                        }
                        ComponentRef::Mod {
                            id, owned: Some(_), ..
                        } => {
                            let value = take_owned(owned, layout, &spawned)?;
                            premark(world);
                            crate::components::insert_owned(world, e, id, value);
                        }
                        ComponentRef::Mod { id, .. } => {
                            premark(world);
                            insert_bytes(world, e, id, &bytes);
                        }
                    }
                    continue;
                }
                let mut parts = Vec::with_capacity(1 + rest.len());
                for (component, mut bytes) in std::iter::once((component, bytes)).chain(rest) {
                    parts.push(bundle_part(
                        world, registry, m, component, &mut bytes, &spawned, mem, owned,
                    )?);
                }
                premark(world);
                crate::components::insert_bundle(world, e, parts);
            }
            HostCall::Write { ty, mut bytes } => {
                let name = m
                    .command_components
                    .get(ty as usize)
                    .ok_or("a message of an unknown type")?;
                let layout = m.layout(name)?;
                let mut value = passed(name, layout, &mut bytes)?;
                resolve_entities(&mut value, &spawned);
                match m.message_types.get(name) {
                    Some(&type_id) => {
                        let fns = *m
                            .message_fns
                            .get(name)
                            .ok_or_else(|| format!("`{name}` isn't exposed as a message"))?;
                        let registration = registry
                            .get(type_id)
                            .ok_or_else(|| format!("`{name}` isn't registered"))?;
                        let value =
                            component_value(registration.type_info(), value.as_view(), mem)?;
                        if !(fns.write)(world, value.as_partial_reflect()) {
                            return Err(format!("couldn't build a `{name}` message"));
                        }
                    }
                    None => {
                        let message = sent(layout, bytes, owned, &spawned)?;
                        world
                            .get_resource_or_init::<ModMessages>()
                            .write(ModMessages::key(name, layout), message);
                    }
                }
            }
            HostCall::Trigger { ty, mut bytes } => {
                let name = m
                    .command_components
                    .get(ty as usize)
                    .ok_or("an event of an unknown type")?;
                let layout = m.layout(name)?;
                let mut value = passed(name, layout, &mut bytes)?;
                resolve_entities(&mut value, &spawned);
                // Its observers run now, one level deeper.
                let outer = world
                    .get_resource_mut::<crate::events::ModTriggers>()
                    .map(|mut t| std::mem::replace(&mut t.depth, depth + 1));
                let triggered = match m.event_fns.get(name) {
                    Some(Err(e)) => Err(e.clone()),
                    Some(&Ok((type_id, fns))) => (|| {
                        // Bevy's observers, the game's among them, act on
                        // its entities (an `EntityEvent`'s target): each
                        // must be in the world.
                        if let Some(field) = stale_entity(&mut value, world) {
                            return Err(format!(
                                "`{name}`'s `{field}` isn't in the world (despawned, or `Entity::PLACEHOLDER`): a mod triggers the game's events at live entities"
                            ));
                        }
                        let registration = registry
                            .get(type_id)
                            .ok_or_else(|| format!("`{name}` isn't registered"))?;
                        let value =
                            component_value(registration.type_info(), value.as_view(), mem)?;
                        if !(fns.trigger)(world, value.as_partial_reflect()) {
                            return Err(format!("couldn't build a `{name}` event"));
                        }
                        Ok(())
                    })(),
                    None => sent(layout, bytes, owned, &spawned).map(|value| {
                        world.trigger(crate::events::ModEvent {
                            key: ModMessages::key(name, layout),
                            value,
                        });
                    }),
                };
                // What its observers queued (the game's observers' triggers
                // among them) applies now, still one level deeper, as Bevy
                // flushes after each command: a loop through the game's
                // observers nests as deep as one within mods.
                world.flush();
                if let (Some(outer), Some(mut t)) = (
                    outer,
                    world.get_resource_mut::<crate::events::ModTriggers>(),
                ) {
                    t.depth = outer;
                }
                triggered?;
            }
            HostCall::Despawn(bits) => {
                if let Some(e) = resolve(bits, &spawned, world) {
                    world.despawn(e);
                }
            }
            HostCall::Observe {
                entity,
                observer,
                captures,
                relocs,
                arcs,
            } => {
                let image = crate::captures::Image {
                    bytes: captures,
                    relocs,
                    arcs,
                };
                // (Its room, reserved by `check_commands`: given back
                // here, and taken for its observer if one is spawned.)
                let room = reserved.rooms.pop_front().unwrap_or(crate::events::Room {
                    key: entity,
                    bytes: image.room(),
                });
                // Not applied: its room goes back, and the closure value
                // is dropped (as Bevy drops a failed command's).
                let give_back = |image| {
                    crate::events::give_back(&m.observer_counts, room);
                    crate::captures::drop_unkept(m, observer, image);
                };
                // Checked by `check_commands`.
                let Some(Ok(observes)) = m.observes.get().and_then(|o| o.get(observer as usize))
                else {
                    give_back(image);
                    return Err(
                        "a command names an observer that can't observe an entity".to_owned()
                    );
                };
                let Some(e) = resolve(entity, &spawned, world) else {
                    give_back(image);
                    continue;
                };
                let info = match entity_observer(m, observer) {
                    Ok((info, _)) => info,
                    Err(err) => {
                        give_back(image);
                        return Err(err);
                    }
                };
                {
                    let mut observing = m.entity_observers.lock().unwrap();
                    // Unloaded since the call: its observers are gone,
                    // and none is added.
                    let Some(observing) = observing.as_mut() else {
                        give_back(image);
                        continue;
                    };
                    // (Those despawned with their entities are left out
                    // now and then, so the list stays near the limit's
                    // size.)
                    if observing.len() >= crate::events::MAX_ENTITY_OBSERVERS {
                        observing.retain(|o| world.get_entity(*o).is_ok());
                    }
                }
                // A closure's captures, kept by its observer (and dropped
                // in the mod when it goes, if they do anything on drop).
                let kept = match info.params.first() {
                    Some(oxeon_compiler::SystemParam::Captures { drop, .. }) => {
                        Some(crate::captures::Kept::new(
                            image,
                            m.observer_counts.clone(),
                            drop.clone().map(|d| (d, m.capture_drops.clone())),
                            m.arcs.clone(),
                        ))
                    }
                    _ => None,
                };
                let observer =
                    world.resource_scope(|world, bindings: Mut<crate::OxeonBindings>| {
                        observes.observer(world, &bindings, m, info, kept)
                    });
                let slot = crate::events::take_reserved(&m.observer_counts, room, e);
                let id = world.spawn((observer.with_entity(e), slot)).id();
                if let Some(observing) = m.entity_observers.lock().unwrap().as_mut() {
                    observing.push(id);
                }
            }
            // Only `plugin` adds resources: systems have no `App`.
            HostCall::InitResource { .. } | HostCall::InsertResource { .. } => {}
            // Only a failed call panics or runs out of memory, and its
            // commands aren't applied.
            HostCall::Panic { .. }
            | HostCall::PanicHooked
            | HostCall::Backtrace(_)
            | HostCall::OutOfMemory { .. }
            | HostCall::Exit { .. }
            | HostCall::Abort => {}
            HostCall::Log { site, mut args } => {
                // Entities spawned by this system, by their real ids.
                let entity = oxeon_compiler::format::ArgKind::Entity.code();
                for (kind, bits) in &mut args {
                    if *kind == entity
                        && *bits & PROVISIONAL != 0
                        && let Some(e) = spawned.get(bits)
                    {
                        *bits = e.to_bits();
                    }
                }
                if let Some(line) = log_line(m, site, &args) {
                    world.write_message(line);
                }
            }
        }
    }
    Ok(())
}

/// Entities this system spawned, in a value's `Entity` fields, by their
/// real ids (the mod only knew provisional ones).
fn resolve_entities(value: &mut ViewMut<'_, '_>, spawned: &HashMap<u64, Entity>) {
    for f in value.layout().fields() {
        let FieldViewMut::Struct(mut inner) = value.field(f) else {
            continue;
        };
        if f.type_name() != "Entity" {
            resolve_entities(&mut inner, spawned);
            continue;
        }
        let Some(slot) = inner.bytes().get_mut(..8) else {
            continue;
        };
        let bits = u64::from_le_bytes(slot.try_into().expect("8 bytes"));
        if bits & PROVISIONAL != 0
            && let Some(e) = spawned.get(&bits)
        {
            slot.copy_from_slice(&e.to_bits().to_le_bytes());
        }
    }
}

/// The first `Entity` in `value` (by its field's path) that isn't in
/// `world`, after [`resolve_entities`]: one despawned, or never spawned
/// (`Entity::PLACEHOLDER`).
fn stale_entity(value: &mut ViewMut<'_, '_>, world: &World) -> Option<String> {
    for f in value.layout().fields() {
        let FieldViewMut::Struct(mut inner) = value.field(f) else {
            continue;
        };
        if f.type_name() != "Entity" {
            if let Some(path) = stale_entity(&mut inner, world) {
                return Some(format!("{}.{path}", f.name()));
            }
            continue;
        }
        let Some(slot) = inner.bytes().get(..8) else {
            continue;
        };
        let bits = u64::from_le_bytes(slot.try_into().expect("8 bytes"));
        let live = bits & PROVISIONAL == 0
            && Entity::try_from_bits(bits).is_some_and(|e| world.get_entity(e).is_ok());
        if !live {
            return Some(f.name().to_owned());
        }
    }
    None
}

/// Writes a message the mod logged to Bevy's log; the [`ModLog`] to send
/// for it.
pub(crate) fn log_line(m: &LoadedMod, site: u32, args: &[(u32, u64)]) -> Option<ModLog> {
    use oxeon_compiler::format::{Level, render};
    let site = m.log_sites.get(site as usize)?;
    // A log line each: `println!`'s newline is the line's end.
    let mut text = render(&site.pieces, args);
    // A game's own `println!` and `eprintln!` print, as a Rust game's do.
    // An editor plugin's (`plugin` bounds) are logged with its name like
    // any mod's: the editor's standard output carries its answers, which a
    // plugin's raw print could forge, and its terminal takes escapes.
    let game_prints = m.os.as_ref().is_some_and(|os| os.plugin.is_none())
        && matches!(site.level, Level::Print | Level::EPrint);
    if game_prints {
        use std::io::Write;
        let _ = if site.level == Level::Print {
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes()).and_then(|_| out.flush())
        } else {
            std::io::stderr().lock().write_all(text.as_bytes())
        };
    }
    if text.ends_with('\n') {
        text.pop();
    }
    let name = &m.path;
    match site.level {
        _ if game_prints => {}
        Level::Trace => bevy_log::trace!("[{name}] {text}"),
        Level::Debug => bevy_log::debug!("[{name}] {text}"),
        Level::Info | Level::Print => bevy_log::info!("[{name}] {text}"),
        Level::Warn => bevy_log::warn!("[{name}] {text}"),
        Level::Error
        | Level::EPrint
        | Level::Panic
        | Level::Failure
        | Level::Format
        | Level::Write
        | Level::Assert
        | Level::AssertEq
        | Level::AssertNe => {
            bevy_log::error!("[{name}] {text}")
        }
    }
    Some(ModLog {
        name: name.clone(),
        level: site.level,
        text,
    })
}

/// Builds a component (or any of the game's values) from the bytes a mod
/// wrote: a dynamic struct, tuple struct or enum of the type `info`
/// describes, its fields that are structs or enums built the same way.
///
/// What its `String`s and `Vec`s hold is read from `mem`.
pub(crate) fn component_value(
    info: &'static TypeInfo,
    value: View<'_, '_>,
    mem: &mut dyn Memory,
) -> Result<Box<dyn PartialReflect>, String> {
    let layout = value.layout();
    if layout.is_enum() {
        return enum_value(info, value, mem);
    }
    match info {
        TypeInfo::Struct(s) => {
            let mut built = DynamicStruct::default();
            for (f, bytes) in value.fields() {
                let nested = s.field(f.name()).and_then(|f| f.type_info());
                built.insert_boxed(
                    f.name().to_owned(),
                    field_value(nested, layout, f.name(), bytes, mem)?,
                );
            }
            built.set_represented_type(Some(info));
            Ok(Box::new(built))
        }
        TypeInfo::TupleStruct(s) => {
            let mut built = DynamicTupleStruct::default();
            for (f, bytes) in value.fields() {
                let nested = f
                    .name()
                    .parse()
                    .ok()
                    .and_then(|i| s.field_at(i))
                    .and_then(|f| f.type_info());
                built.insert_boxed(field_value(nested, layout, f.name(), bytes, mem)?);
            }
            built.set_represented_type(Some(info));
            Ok(Box::new(built))
        }
        _ => Err(format!("`{}` isn't a struct", layout.name())),
    }
}

/// An enum's value, as [`component_value`]: the variant its tag names,
/// with its fields.
fn enum_value(
    info: &'static TypeInfo,
    value: View<'_, '_>,
    mem: &mut dyn Memory,
) -> Result<Box<dyn PartialReflect>, String> {
    let layout = value.layout();
    let TypeInfo::Enum(e) = info else {
        return Err(format!("`{}` isn't an enum in the game", layout.name()));
    };
    let (variant, fields) = value
        .variant_fields()
        .ok_or_else(|| format!("`{}` holds a tag no variant has", layout.name()))?;
    let game_variant = e.variant(variant.name()).ok_or_else(|| {
        format!(
            "the game's `{}` has no variant `{}`",
            layout.name(),
            variant.name()
        )
    })?;
    let built = match game_variant {
        VariantInfo::Unit(_) => DynamicVariant::Unit,
        VariantInfo::Tuple(t) => {
            let mut tuple = DynamicTuple::default();
            for (i, (f, bytes)) in fields.enumerate() {
                let nested = t.field_at(i).and_then(|f| f.type_info());
                tuple.insert_boxed(field_value(nested, layout, f.name(), bytes, mem)?);
            }
            DynamicVariant::Tuple(tuple)
        }
        VariantInfo::Struct(s) => {
            let mut built = DynamicStruct::default();
            for (f, bytes) in fields {
                let nested = s.field(f.name()).and_then(|f| f.type_info());
                built.insert_boxed(
                    f.name().to_owned(),
                    field_value(nested, layout, f.name(), bytes, mem)?,
                );
            }
            DynamicVariant::Struct(built)
        }
    };
    let mut built = DynamicEnum::new(variant.name(), built);
    built.set_represented_type(Some(info));
    Ok(Box::new(built))
}

/// What each element of a `Vec` read from a mod counts against what may be
/// read, besides its bytes: about what the host's value for it takes.
pub(crate) const ELEMENT_COST: usize = 16;

/// A field's value, as [`component_value`]; `info` is its type's, if the
/// game's type has the field (named `name` in `owner`).
fn field_value(
    info: Option<&'static TypeInfo>,
    owner: LayoutRef<'_>,
    name: &str,
    bytes: FieldView<'_, '_>,
    mem: &mut dyn Memory,
) -> Result<Box<dyn PartialReflect>, String> {
    let info = || info.ok_or_else(|| format!("`{}.{name}` has no type information", owner.name()));
    match bytes {
        FieldView::Scalar(s, b) => match info().ok().map(TypeInfo::type_path) {
            Some(path) if crate::bindings::non_zero(path).is_some() => {
                crate::values::read_non_zero(s, b, path)
                    .map_err(|e| format!("`{}.{name}`: {e}", owner.name()))
            }
            _ => crate::values::read(s, b),
        },
        FieldView::Struct(inner) if is_entity(info()?) => entity(inner)
            .map(|e| Box::new(e) as Box<dyn PartialReflect>)
            .map_err(|e| format!("`{}.{name}`: {e}", owner.name())),
        FieldView::Struct(inner) | FieldView::Enum(inner) => component_value(info()?, inner, mem),
        FieldView::Handle(id, _) => mem
            .handle(id, info()?)
            .map_err(|e| format!("`{}.{name}`: {e}", owner.name())),
        FieldView::String(parts) => {
            let bytes = if parts.len == 0 {
                Vec::new()
            } else {
                mem.read(parts.ptr, parts.len as usize)?
            };
            let text = String::from_utf8(bytes)
                .map_err(|_| format!("`{}.{name}` isn't UTF-8", owner.name()))?;
            if info().is_ok_and(|i| i.type_path() == crate::bindings::SMOL_STR) {
                return Ok(Box::new(smol_str::SmolStr::from(text)));
            }
            Ok(Box::new(text))
        }
        FieldView::Vec(parts, elem) => {
            let info = info()?;
            let TypeInfo::List(list) = info else {
                return Err(format!(
                    "`{}.{name}` isn't a `Vec` in the game",
                    owner.name()
                ));
            };
            if elem.nests_too_deep() && parts.len > 0 {
                let what = format!("`{}.{name}`", owner.name());
                return Err(elem.too_deep(&what));
            }
            let stride = elem.size();
            let len = parts.len as usize;
            // The host builds a value for each element: charged so, what
            // the host makes stays within a few times the mod's memory.
            mem.charge(len.saturating_mul(ELEMENT_COST))?;
            let bytes = match len.checked_mul(stride) {
                Some(0) => Vec::new(),
                Some(n) => mem.read(parts.ptr, n)?,
                None => return Err(format!("`{}.{name}` is longer than memory", owner.name())),
            };
            let item = list.item_info();
            let mut built = DynamicList::default();
            for i in 0..len {
                let at = i * stride;
                let view = elem.view(&bytes[at..]).expect("read for each element");
                built.push_box(field_value(item, owner, name, view, mem)?);
            }
            built.set_represented_type(Some(info));
            Ok(Box::new(built))
        }
    }
}

/// A method's arguments, from the struct of them a mod laid out: each
/// field's value, as a value of its `infos` (in order).
pub(crate) fn argument_values(
    infos: &[&'static TypeInfo],
    value: View<'_, '_>,
    mem: &mut dyn Memory,
) -> Result<Vec<Box<dyn PartialReflect>>, String> {
    let layout = value.layout();
    value
        .fields()
        .zip(infos)
        .map(|((f, bytes), info)| field_value(Some(info), layout, f.name(), bytes, mem))
        .collect()
}

/// Refuses a call whose `ChildOf`s would make an entity its own ancestor
/// (A under B, B under A): Bevy doesn't check, and a cycle hangs the
/// game's UI layout and transform propagation. Checked before any command
/// is applied, so the call changes nothing. (Bevy removes a `ChildOf`
/// naming the entity itself or one that's gone, with a warning.)
fn refuse_child_of_cycles(world: &World, m: &LoadedMod, calls: &[HostCall]) -> Result<(), String> {
    use bevy_ecs::hierarchy::ChildOf;
    // Each entity's parent as the call's `ChildOf`s leave it, by bits
    // (a provisional id for an entity the call spawned).
    let mut parents: HashMap<u64, u64> = HashMap::new();
    let parent_of = |bits: u64, parents: &HashMap<u64, u64>| -> Option<u64> {
        if let Some(&p) = parents.get(&bits) {
            return Some(p);
        }
        if bits & PROVISIONAL != 0 {
            return None;
        }
        let e = Entity::try_from_bits(bits)?;
        Some(world.get::<ChildOf>(e)?.parent().to_bits())
    };
    for call in calls {
        let HostCall::Insert {
            entity,
            component,
            bytes,
            ..
        } = call
        else {
            continue;
        };
        let Some(name) = m.command_components.get(*component as usize) else {
            continue;
        };
        let Ok(ComponentRef::Host { type_id, .. }) = m.component(name) else {
            continue;
        };
        if *type_id != std::any::TypeId::of::<ChildOf>() {
            continue;
        }
        let Some(parent) = bytes.get(..8) else {
            continue;
        };
        let parent = u64::from_le_bytes(parent.try_into().expect("8 bytes"));
        if parent == *entity {
            // Bevy removes it.
            continue;
        }
        // The parent's chain: reaching the child is a cycle. (`seen` ends
        // a cycle the game made itself.)
        let mut seen = HashSet::new();
        let mut at = Some(parent);
        while let Some(bits) = at {
            if bits == *entity {
                return Err(format!(
                    "a `ChildOf` would make {} its own ancestor: Bevy's hierarchy can't hold a cycle",
                    describe(*entity, parent)
                ));
            }
            if !seen.insert(bits) {
                break;
            }
            at = parent_of(bits, &parents);
        }
        parents.insert(*entity, parent);
    }
    Ok(())
}

/// `{child} (under {parent})`, by Bevy's names for them (a provisional id
/// as `a new entity`).
fn describe(child: u64, parent: u64) -> String {
    let name = |bits: u64| {
        if bits & PROVISIONAL != 0 {
            "a new entity".to_owned()
        } else {
            Entity::try_from_bits(bits).map_or_else(|| format!("{bits:#x}"), |e| format!("{e}"))
        }
    };
    format!("entity {} (put under {})", name(child), name(parent))
}

/// Whether the game's field is an `Entity` (a mod's `Entity { bits }`).
fn is_entity(info: &TypeInfo) -> bool {
    info.type_id() == std::any::TypeId::of::<Entity>()
}

/// The entity a mod's `Entity` names: one of the world's ids (a new
/// entity's provisional id is resolved before, see [`resolve_entities`]).
fn entity(value: View<'_, '_>) -> Result<Entity, String> {
    let bits = value
        .bytes()
        .get(..8)
        .map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
        .ok_or("an `Entity` holds 8 bytes")?;
    if bits & PROVISIONAL != 0 {
        return Err("an entity spawned by another call, before it was applied".to_owned());
    }
    Entity::try_from_bits(bits).ok_or_else(|| "not an entity".to_owned())
}

fn field<'a>(value: &'a dyn PartialReflect, name: &str) -> Option<&'a dyn PartialReflect> {
    match value.reflect_ref() {
        ReflectRef::Struct(s) => s.field(name),
        ReflectRef::TupleStruct(t) => t.field(name.parse().ok()?),
        _ => None,
    }
}

fn field_mut<'a>(
    value: &'a mut dyn PartialReflect,
    name: &str,
) -> Option<&'a mut dyn PartialReflect> {
    match value.reflect_mut() {
        ReflectMut::Struct(s) => s.field_mut(name),
        ReflectMut::TupleStruct(t) => t.field_mut(name.parse().ok()?),
        _ => None,
    }
}

/// A variant's field (the `i`th, named `name`) of an enum's value.
fn variant_field<'a>(
    e: &'a dyn bevy_reflect::enums::Enum,
    tuple: bool,
    i: usize,
    name: &str,
) -> Option<&'a dyn PartialReflect> {
    if tuple { e.field_at(i) } else { e.field(name) }
}

/// Serializes a value's fields into `out`, at the layout's offsets
/// (struct and enum fields through their own layouts; an enum as its
/// variant's tag and fields). What its `String`s and `Vec`s hold goes into
/// `heap`.
pub(crate) fn write_fields(
    value: &dyn PartialReflect,
    out: &mut ViewMut<'_, '_>,
    heap: &mut Heap<'_>,
) -> Result<(), String> {
    let layout = out.layout();
    if layout.is_enum() {
        let ReflectRef::Enum(e) = value.reflect_ref() else {
            return Err(format!("the game's `{}` isn't an enum", layout.name()));
        };
        let variant = layout.variant(e.variant_name()).ok_or_else(|| {
            format!(
                "`{}` has no variant `{}` in mods",
                layout.name(),
                e.variant_name()
            )
        })?;
        out.set_variant(variant);
        for (i, f) in variant.fields().enumerate() {
            let v = variant_field(e, variant.is_tuple(), i, f.name()).ok_or_else(|| {
                format!(
                    "`{}::{}` has no field `{}`",
                    layout.name(),
                    variant.name(),
                    f.name()
                )
            })?;
            write_view(v, out.field(f), heap, &|| {
                format!("{}.{}", layout.name(), f.name())
            })?;
        }
        return Ok(());
    }
    for f in layout.fields() {
        let v = field(value, f.name())
            .ok_or_else(|| format!("`{}` has no field `{}`", layout.name(), f.name()))?;
        write_view(v, out.field(f), heap, &|| {
            format!("{}.{}", layout.name(), f.name())
        })?;
    }
    Ok(())
}

/// Writes `v` into a field's (or a `Vec` element's) bytes; `what` names
/// it, for errors.
fn write_view(
    v: &dyn PartialReflect,
    out: FieldViewMut<'_, '_>,
    heap: &mut Heap<'_>,
    what: &dyn Fn() -> String,
) -> Result<(), String> {
    match out {
        FieldViewMut::Struct(mut inner) if let Some(e) = v.try_downcast_ref::<Entity>() => {
            inner
                .bytes()
                .get_mut(..8)
                .ok_or_else(|| format!("`{}` isn't an `Entity`", what()))?
                .copy_from_slice(&e.to_bits().to_le_bytes());
            Ok(())
        }
        FieldViewMut::Struct(mut inner) | FieldViewMut::Enum(mut inner) => {
            write_fields(v, &mut inner, heap)
        }
        FieldViewMut::Scalar(s, bytes) => crate::values::write(s, v, bytes)
            .ok_or_else(|| format!("`{}` isn't a `{}`", what(), s.name())),
        FieldViewMut::Handle(bytes, _) => {
            let id = heap
                .handle_id(v)
                .map_err(|e| format!("`{}`: {e}", what()))?;
            bytes.copy_from_slice(&id.to_le_bytes());
            Ok(())
        }
        FieldViewMut::String(bytes) => {
            let text = v
                .try_downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| {
                    v.try_downcast_ref::<smol_str::SmolStr>()
                        .map(|s| s.as_str())
                })
                .ok_or_else(|| format!("`{}` isn't a `String`", what()))?;
            let parts = if text.is_empty() {
                HeapParts::default()
            } else {
                let (ptr, at) = heap.alloc(text.len(), 1)?;
                heap.buf[at..at + text.len()].copy_from_slice(text.as_bytes());
                let len = u32::try_from(text.len()).map_err(|_| "too long")?;
                HeapParts { ptr, len, cap: len }
            };
            parts.write(bytes);
            Ok(())
        }
        FieldViewMut::Vec(bytes, elem) => {
            let ReflectRef::List(list) = v.reflect_ref() else {
                return Err(format!("`{}` isn't a `Vec`", what()));
            };
            if elem.nests_too_deep() && !list.is_empty() {
                return Err(elem.too_deep(&what()));
            }
            let len = list.len();
            let stride = elem.size();
            let parts = if len == 0 {
                HeapParts::default()
            } else {
                let total = len.checked_mul(stride).ok_or("too long")?;
                let (ptr, at) = heap.alloc(total, 8)?;
                let mut one = vec![0u8; stride];
                for (i, item) in list.iter().enumerate() {
                    one.fill(0);
                    let view = elem.view_mut(&mut one).expect("its size");
                    write_view(item, view, heap, what)?;
                    heap.buf[at + i * stride..at + (i + 1) * stride].copy_from_slice(&one);
                }
                let len = u32::try_from(len).map_err(|_| "too long")?;
                HeapParts { ptr, len, cap: len }
            };
            parts.write(bytes);
            Ok(())
        }
    }
}

/// Checks the values in bytes that a type's own rules limit (a `char` must
/// be a Unicode scalar value, an enum's tag one of its variants, which the
/// game's type `info` has too), so [`read_fields`] with them can't fail on
/// a value.
pub(crate) fn check_values(info: &'static TypeInfo, value: View<'_, '_>) -> Result<(), String> {
    let layout = value.layout();
    let check = |nested: Option<&'static TypeInfo>, f: Field<'_>, bytes| match bytes {
        FieldView::Struct(inner) if nested.is_some_and(is_entity) => entity(inner)
            .map(|_| ())
            .map_err(|e| format!("`{}.{}`: {e}", layout.name(), f.name())),
        FieldView::Struct(inner) | FieldView::Enum(inner) => {
            let nested = nested.ok_or_else(|| {
                format!("`{}.{}` has no type information", layout.name(), f.name())
            })?;
            check_values(nested, inner)
        }
        FieldView::Scalar(oxeon_compiler::layout::Scalar::Char, b) => {
            let x = u32::from_le_bytes(b.try_into().expect("4 bytes"));
            char::from_u32(x)
                .map(|_| ())
                .ok_or_else(|| "invalid char".to_owned())
        }
        FieldView::Scalar(s, b) => match nested.map(TypeInfo::type_path) {
            Some(path) if crate::bindings::non_zero(path).is_some() => {
                crate::values::read_non_zero(s, b, path)
                    .map(|_| ())
                    .map_err(|e| format!("`{}.{}`: {e}", layout.name(), f.name()))
            }
            _ => Ok(()),
        },
        // (What they hold is checked when it's read.)
        FieldView::String(_) | FieldView::Vec(..) | FieldView::Handle(..) => Ok(()),
    };
    if !layout.is_enum() {
        for (f, bytes) in value.fields() {
            let nested = match info {
                TypeInfo::Struct(s) => s.field(f.name()).and_then(|f| f.type_info()),
                TypeInfo::TupleStruct(s) => f
                    .name()
                    .parse()
                    .ok()
                    .and_then(|i| s.field_at(i))
                    .and_then(|f| f.type_info()),
                _ => None,
            };
            check(nested, f, bytes)?;
        }
        return Ok(());
    }
    let (variant, fields) = value
        .variant_fields()
        .ok_or_else(|| format!("`{}` holds a tag no variant has", layout.name()))?;
    let game_variant = match info {
        TypeInfo::Enum(e) => e.variant(variant.name()),
        _ => None,
    }
    .ok_or_else(|| {
        format!(
            "the game's `{}` has no variant `{}`",
            layout.name(),
            variant.name()
        )
    })?;
    for (i, (f, bytes)) in fields.enumerate() {
        let nested = match game_variant {
            VariantInfo::Unit(_) => None,
            VariantInfo::Tuple(t) => t.field_at(i).and_then(|f| f.type_info()),
            VariantInfo::Struct(s) => s.field(f.name()).and_then(|f| f.type_info()),
        };
        check(nested, f, bytes)?;
    }
    Ok(())
}

/// Updates a value's fields from the mod's memory. An enum the mod left
/// in the same variant is updated field by field; one it changed to
/// another variant is replaced, built as [`component_value`] builds one.
/// A `String`, a `Vec`, and an enum holding one are replaced by the next
/// of `patches`, made by [`patches`] from the same bytes.
pub(crate) fn read_fields(
    value: &mut dyn PartialReflect,
    from: View<'_, '_>,
    patches: &mut dyn Iterator<Item = Box<dyn Reflect>>,
) -> Result<(), String> {
    let layout = from.layout();
    if layout.is_enum() {
        let (variant, fields) = from
            .variant_fields()
            .ok_or_else(|| format!("`{}` holds a tag no variant has", layout.name()))?;
        let same = matches!(value.reflect_ref(), ReflectRef::Enum(e) if e.variant_name() == variant.name());
        if !same {
            let info = value
                .get_represented_type_info()
                .ok_or_else(|| format!("`{}` has no type information", layout.name()))?;
            let new = component_value(info, from, &mut NoMemory)?;
            return value
                .try_apply(new.as_ref())
                .map_err(|e| format!("`{}`: {e}", layout.name()));
        }
        let ReflectMut::Enum(e) = value.reflect_mut() else {
            unreachable!("checked above");
        };
        for (i, (f, bytes)) in fields.enumerate() {
            let v = if variant.is_tuple() {
                e.field_at_mut(i)
            } else {
                e.field_mut(f.name())
            }
            .ok_or_else(|| {
                format!(
                    "`{}::{}` has no field `{}`",
                    layout.name(),
                    variant.name(),
                    f.name()
                )
            })?;
            read_field(v, layout, f, bytes, patches)?;
        }
        return Ok(());
    }
    for (f, bytes) in from.fields() {
        let v = field_mut(value, f.name())
            .ok_or_else(|| format!("`{}` has no field `{}`", layout.name(), f.name()))?;
        read_field(v, layout, f, bytes, patches)?;
    }
    Ok(())
}

/// Whether a value of `layout` written back takes patches: it holds a
/// `String`, a `Vec` or a handle.
pub(crate) fn takes_patches(layout: LayoutRef<'_>) -> bool {
    layout.has_heap() || layout.has_handles()
}

/// Whether a field is replaced whole by a patch (see [`read_fields`]).
fn patched(bytes: &FieldView<'_, '_>) -> bool {
    match bytes {
        FieldView::String(_) | FieldView::Vec(..) | FieldView::Handle(..) => true,
        FieldView::Enum(inner) => takes_patches(inner.layout()),
        FieldView::Struct(_) | FieldView::Scalar(..) => false,
    }
}

fn read_field(
    v: &mut dyn PartialReflect,
    layout: LayoutRef<'_>,
    f: Field<'_>,
    bytes: FieldView<'_, '_>,
    patches: &mut dyn Iterator<Item = Box<dyn Reflect>>,
) -> Result<(), String> {
    if patched(&bytes) {
        let patch = patches
            .next()
            .ok_or_else(|| format!("no new value for `{}.{}`", layout.name(), f.name()))?;
        return v
            .try_as_reflect_mut()
            .ok_or_else(|| format!("`{}.{}` isn't a Rust value", layout.name(), f.name()))?
            .set(patch)
            .map_err(|_| format!("`{}.{}` is of another type", layout.name(), f.name()));
    }
    match bytes {
        FieldView::Struct(inner) if let Some(e) = v.try_downcast_mut::<Entity>() => {
            *e = entity(inner).map_err(|e| format!("`{}.{}`: {e}", layout.name(), f.name()))?;
            Ok(())
        }
        FieldView::Struct(inner) | FieldView::Enum(inner) => read_fields(v, inner, patches),
        FieldView::Scalar(s, b) => crate::values::read_into(s, b, v).map_err(|e| {
            format!(
                "`{}.{}` isn't a `{}`: {e}",
                layout.name(),
                f.name(),
                f.type_name()
            )
        }),
        FieldView::String(_) | FieldView::Vec(..) | FieldView::Handle(..) => {
            unreachable!("patched")
        }
    }
}

/// The patches [`read_fields`] takes for `from`, whose value
/// [`component_value`] built as `value`: each field it replaces whole, as
/// the game's own type (`ReflectFromReflect`), in the order it meets them.
/// Made before anything is written, so writing can't fail halfway.
pub(crate) fn patches(
    from: View<'_, '_>,
    value: &dyn PartialReflect,
    registry: &TypeRegistry,
    out: &mut Vec<Box<dyn Reflect>>,
) -> Result<(), String> {
    let layout = from.layout();
    // (A patched enum's whole value is one patch; one that isn't holds
    // none.)
    for (f, bytes) in from.fields() {
        if !patched(&bytes)
            && !matches!(bytes, FieldView::Struct(inner) if takes_patches(inner.layout()))
        {
            continue;
        }
        let v = field(value, f.name())
            .ok_or_else(|| format!("`{}` has no field `{}`", layout.name(), f.name()))?;
        match bytes {
            FieldView::Struct(inner) => patches(inner, v, registry, out)?,
            // A handle is the game's own value already (`Memory::handle`).
            FieldView::Handle(..) => out.push(
                v.reflect_clone()
                    .map_err(|e| format!("couldn't copy `{}.{}`: {e}", layout.name(), f.name()))?,
            ),
            _ => {
                let info = v.get_represented_type_info().ok_or_else(|| {
                    format!("`{}.{}` has no type information", layout.name(), f.name())
                })?;
                let from_reflect = registry
                    .get_type_data::<ReflectFromReflect>(info.type_id())
                    .ok_or_else(|| {
                        format!(
                            "`{}` isn't registered with `ReflectFromReflect`",
                            info.type_path()
                        )
                    })?;
                let built = from_reflect
                    .from_reflect(v)
                    .ok_or_else(|| format!("couldn't build `{}.{}`", layout.name(), f.name()))?;
                out.push(built);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::read_bytes;
    use oxeon_compiler::Layout;

    /// A loaded mod with a component `Pos { x: f32, y: f32 }`, and a
    /// world where it's registered.
    fn loaded() -> (std::sync::Arc<LoadedMod>, World) {
        loaded_from(
            "#[derive(Component)]
struct Pos {
    x: f32,
    y: f32,
}

fn spawn(mut commands: Commands) {
    commands.spawn(Pos { x: 1.0, y: 2.0 });
}
",
        )
    }

    /// [`loaded`], for the mod `source`.
    fn loaded_from(source: &str) -> (std::sync::Arc<LoadedMod>, World) {
        let compiled = oxeon_compiler::compile_with_prelude(source, oxeon_compiler::bevy_prelude())
            .expect("compiles");
        let runtime = oxeon_runtime::Runtime::new(Default::default()).expect("a runtime");
        let module = runtime.load(&compiled.wasm).expect("loads");
        let layouts = Layouts::new(compiled.layouts.iter().cloned()).expect("valid layouts");
        let mut world = World::new();
        world.init_resource::<crate::ModSpawns>();
        let components = compiled
            .command_components
            .iter()
            .map(|name| {
                let c = ComponentRef::resolve(
                    &mut world,
                    &TypeRegistry::default(),
                    &crate::bindings::OxeonBindings::default(),
                    "test.ox",
                    &layouts,
                    name,
                );
                (name.clone(), c)
            })
            .collect();
        let m = LoadedMod {
            path: "test.ox".to_owned(),
            runtime,
            module,
            pool: Mutex::new(Pool::default()),
            pool_free: std::sync::Condvar::new(),
            max_instances: 1,
            systems: compiled.systems,
            layouts,
            command_components: compiled.command_components,
            observed: compiled.observed,
            observes: std::sync::OnceLock::new(),
            entity_observers: Mutex::new(Some(Vec::new())),
            observer_counts: Default::default(),
            capture_drops: Default::default(),
            locals: Default::default(),
            system_captures: Default::default(),
            kept_bytes: Default::default(),
            arcs: crate::captures::ArcShared::new(Default::default()),
            components,
            message_fns: HashMap::new(),
            message_types: HashMap::new(),
            event_fns: HashMap::new(),
            log_sites: compiled.log_sites,
            has_plugin: false,
            health: Mutex::new(Health::default()),
            fuel_per_frame: None,
            frame_fuel: Mutex::new((0, 0)),
            editor_frame: Mutex::default(),
            status: crate::ModStatus::default(),
            asset_types: HashMap::new(),
            handles: std::sync::Arc::default(),
            methods: Vec::new().into(),
            os: None,
        };
        (std::sync::Arc::new(m), world)
    }

    /// A call waiting for the one instance while the call holding it
    /// suspends (an editor plugin's two systems Bevy runs in parallel)
    /// gets `BUSY`, not a wait no frame can end: the instance comes back
    /// only when the suspended call is polled, in a later frame.
    #[test]
    fn a_call_waiting_for_an_instance_gets_busy_when_its_holder_suspends() {
        let (m, _world) = loaded();
        let held = m.take_instance().expect("the one instance");
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = std::sync::Arc::clone(&m);
        std::thread::spawn(move || {
            tx.send(waiter.take_instance().map(|_| ())).ok();
        });
        // The waiter blocks: none free, none suspended.
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        m.suspended();
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the waiter was woken");
        assert_eq!(got, Err(BUSY.to_owned()));
        m.resumed(Some(held));
        assert!(m.take_instance().is_ok());
    }

    fn insert(bytes: Vec<u8>) -> (World, Entity, Result<(), String>) {
        let (m, mut world) = loaded();
        let entity = world.spawn_empty().id();
        let component = m
            .command_components
            .iter()
            .position(|c| c == "crate::Pos")
            .expect("`Pos` is used in a command") as u32;
        let result = apply_commands(
            &mut world,
            &TypeRegistry::default(),
            &m,
            vec![HostCall::Insert {
                entity: entity.to_bits(),
                component,
                bytes,
                joins: false,
            }],
            &mut NoMemory,
            Default::default(),
            0,
        );
        (world, entity, result)
    }

    /// `JOINS_BUNDLE` a guest forges joins only the insert right before it
    /// at the same entity: on a first insert it starts a bundle, at another
    /// entity or after a spawn it's an insert of its own. Each bundle runs
    /// an `Add` observer of both components once.
    #[test]
    fn a_forged_joins_bundle_joins_only_the_insert_before_it() {
        #[derive(Resource, Default)]
        struct Adds(u32);
        let insert = |entity: u64, component: u32, joins: bool| HostCall::Insert {
            entity,
            component,
            bytes: vec![0; 4],
            joins,
        };
        let run = |calls: &dyn Fn(u64, u64, u32, u32) -> Vec<HostCall>| {
            let (m, mut world) = loaded_from(
                "#[derive(Component)]
struct A {
    a: u32,
}

#[derive(Component)]
struct B {
    b: u32,
}

fn spawn(mut commands: Commands) {
    commands.spawn((A { a: 1 }, B { b: 2 }));
}
",
            );
            let index = |name: &str| {
                m.command_components
                    .iter()
                    .position(|c| c == name)
                    .expect("used in a command") as u32
            };
            let id = |name: &str| match m.component(name) {
                Ok(ComponentRef::Mod { id, .. }) => *id,
                _ => panic!("`{name}` is the mod's"),
            };
            let (a, b) = (index("crate::A"), index("crate::B"));
            let ids = [id("crate::A"), id("crate::B")];
            world.init_resource::<Adds>();
            world.spawn(
                Observer::new(|_: On<Add<()>>, mut adds: ResMut<Adds>| adds.0 += 1)
                    .with_components(ids),
            );
            world.flush();
            let e1 = world.spawn_empty().id().to_bits();
            let e2 = world.spawn_empty().id().to_bits();
            let calls = calls(e1, e2, a, b);
            let registry = TypeRegistry::default();
            let owned = check_commands(&registry, &m, &calls, &mut NoMemory)?;
            apply_commands(&mut world, &registry, &m, calls, &mut NoMemory, owned, 0)?;
            world.flush();
            Ok::<u32, String>(world.resource::<Adds>().0)
        };
        // On the first insert: a bundle starts there.
        assert_eq!(
            run(&|e1, _, a, b| vec![insert(e1, a, true), insert(e1, b, true)]),
            Ok(1)
        );
        // At another entity: each alone, and `A` twice isn't a duplicate.
        assert_eq!(
            run(&|e1, e2, a, _| vec![insert(e1, a, false), insert(e2, a, true)]),
            Ok(2)
        );
        // After a spawn: alone too.
        assert_eq!(
            run(&|e1, _, a, b| vec![
                insert(e1, a, false),
                HostCall::Spawn(PROVISIONAL | 1),
                insert(e1, b, true),
            ]),
            Ok(2)
        );
        // A real bundle at the spawned entity: once.
        assert_eq!(
            run(&|_, _, a, b| vec![
                HostCall::Spawn(PROVISIONAL | 1),
                insert(PROVISIONAL | 1, a, false),
                insert(PROVISIONAL | 1, b, true),
            ]),
            Ok(1)
        );
        // The same component twice in one bundle: the call is refused.
        assert_eq!(
            run(&|e1, _, a, _| vec![insert(e1, a, false), insert(e1, a, true)]),
            Err("a bundle has `crate::A` twice".to_owned())
        );
    }

    /// A command that can't be carried out is found before any is: the
    /// spawn before it doesn't happen.
    #[test]
    fn commands_are_checked_before_any_is_applied() {
        let (m, world) = loaded();
        let component = m
            .command_components
            .iter()
            .position(|c| c == "crate::Pos")
            .expect("`Pos` is used in a command") as u32;
        let before = world.entities().len();
        let spawned = PROVISIONAL | 1;
        let calls = vec![
            HostCall::Spawn(spawned),
            HostCall::Insert {
                entity: spawned,
                component,
                bytes: vec![0; 3],
                joins: false,
            },
        ];
        let checked =
            check_commands(&TypeRegistry::default(), &m, &calls, &mut NoMemory).map(|_| ());
        assert_eq!(
            checked,
            Err("the mod passed 3 bytes for `crate::Pos`, which has 8".to_owned())
        );
        assert_eq!(world.entities().len(), before);
        let mut good = calls.clone();
        good[1] = HostCall::Insert {
            entity: spawned,
            component,
            bytes: vec![0; 8],
            joins: false,
        };
        let checked =
            check_commands(&TypeRegistry::default(), &m, &good, &mut NoMemory).map(|_| ());
        assert_eq!(checked, Ok(()));
    }

    /// A tampered module's `plugin` recording many inserts of a resource
    /// owning memory, all pointing at one large buffer: only the last is
    /// copied (it replaces the others, as in Bevy), and copies of several
    /// types together stop at the cap as they're made, so the host copies
    /// no more than the cap.
    #[test]
    fn many_inserts_of_one_large_buffer_are_copied_once() {
        let (m, mut world) = loaded_from(
            "#[derive(Resource)]
struct Big { text: String }

#[derive(Resource)]
struct Other { text: String }

pub fn plugin(app: &mut App) {
    app.insert_resource(Big { text: String::new() });
    app.insert_resource(Other { text: String::new() });
}
",
        );
        world.init_resource::<AppTypeRegistry>();
        let ty = |name: &str| {
            m.command_components
                .iter()
                .position(|c| c == name)
                .expect("inserted") as u32
        };
        let (big, other) = (ty("crate::Big"), ty("crate::Other"));
        let mut instance = m.take_instance().expect("an instance");
        let (at, len) = (1u32 << 20, 10u32 << 20);
        instance
            .write_memory(at as usize, &vec![b'x'; len as usize])
            .unwrap();
        let insert = |ty: u32| {
            let mut bytes = Vec::new();
            for w in [at, len, len] {
                bytes.extend(w.to_le_bytes());
            }
            HostCall::InsertResource { ty, bytes }
        };
        let calls: Vec<HostCall> = (0..100).map(|_| insert(big)).collect();
        let mut kept = HashMap::new();
        keep_inserted(&world, &m, &calls, &mut instance, &mut kept).unwrap();
        assert_eq!(kept.keys().copied().collect::<Vec<_>>(), [99]);
        assert_eq!(kept[&99].bytes.len(), 12 + len as usize);
        // 10 MiB of each of two types: refused as the second is copied.
        let mut kept = HashMap::new();
        let calls = [insert(big), insert(other), insert(big)];
        let e = keep_inserted(&world, &m, &calls, &mut instance, &mut kept).unwrap_err();
        assert!(e.contains("16 MiB"), "{e}");
        m.give_back(instance);
    }

    /// A tampered module's `oxeon_data_base`, negative or past its
    /// memory, is refused (the host's sums with it would overflow).
    #[test]
    fn a_tampered_data_base_is_refused() {
        assert_eq!(data_base_in(None, 1 << 20), Ok(0));
        assert_eq!(data_base_in(Some(4096), 1 << 20), Ok(4096));
        for bad in [-8, i32::MIN, (1 << 20) + 1] {
            let e = data_base_in(Some(bad), 1 << 20).unwrap_err();
            assert!(e.contains("outside its memory"), "{e}");
        }
    }

    /// A mod never has more instances than its limit: a call that finds
    /// them all busy waits for one to come back.
    #[test]
    fn a_mods_instances_are_capped() {
        let (m, _world) = loaded();
        assert_eq!(m.max_instances, 1);
        let m = std::sync::Arc::new(m);
        let first = m.take_instance().expect("an instance");
        let (sent, got) = std::sync::mpsc::channel();
        let waiter = {
            let m = m.clone();
            std::thread::spawn(move || {
                let second = m.take_instance().expect("an instance");
                sent.send(()).unwrap();
                m.give_back(second);
            })
        };
        // It waits while the only instance is out.
        assert!(
            got.recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        m.give_back(first);
        got.recv_timeout(std::time::Duration::from_secs(5))
            .expect("it gets the instance back");
        waiter.join().unwrap();
        assert_eq!(m.pool.lock().unwrap().made, 1);
    }

    /// A changed component is written in place only once its values are
    /// known to be valid: a `char` that isn't one, or an enum's tag that
    /// names no variant (or one the game's type doesn't have), is refused
    /// first.
    #[test]
    fn values_are_checked_before_writing() {
        use bevy_reflect::{Reflect, Typed};
        #[derive(Reflect)]
        struct Inner {
            c: char,
        }
        #[derive(Reflect)]
        enum Mode {
            Off,
            On(char),
        }
        #[derive(Reflect)]
        struct Outer {
            n: u32,
            inner: Inner,
            mode: Mode,
        }
        let field = |name: &str, ty: &str, offset| oxeon_compiler::FieldLayout {
            name: name.to_owned(),
            ty: ty.to_owned(),
            offset,
        };
        let inner = Layout {
            name: "Inner".to_owned(),
            size: 4,
            align: 4,
            fields: vec![field("c", "char", 0)],
            ..Layout::default()
        };
        let variant = |name: &str, fields| oxeon_compiler::VariantLayout {
            name: name.to_owned(),
            fields,
        };
        let mode = Layout {
            name: "Mode".to_owned(),
            size: 8,
            align: 4,
            variants: vec![
                variant("Off", vec![]),
                variant("On", vec![field("0", "char", 4)]),
                // A variant the game's `Mode` doesn't have.
                variant("Lost", vec![]),
            ],
            ..Layout::default()
        };
        let outer = Layout {
            name: "Outer".to_owned(),
            size: 16,
            align: 4,
            fields: vec![
                field("n", "u32", 0),
                field("inner", "Inner", 4),
                field("mode", "Mode", 8),
            ],
            ..Layout::default()
        };
        let layouts = Layouts::new([inner, mode, outer]).unwrap();
        let outer = layouts.get("Outer").unwrap();
        let check = |b: &[u8]| check_values(Outer::type_info(), outer.view(b).unwrap());
        let bytes = |c: u32, tag: u32, d: u32| {
            [7u32, c, tag, d]
                .iter()
                .flat_map(|x| x.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        assert_eq!(check(&bytes('x' as u32, 0, 0)), Ok(()));
        assert_eq!(check(&bytes('x' as u32, 1, 'y' as u32)), Ok(()));
        let invalid = Err("invalid char".to_owned());
        assert_eq!(check(&bytes(0xD800, 0, 0)), invalid);
        assert_eq!(check(&bytes(0x11_0000, 0, 0)), invalid);
        assert_eq!(check(&bytes('x' as u32, 1, 0xD800)), invalid);
        let err = check(&bytes('x' as u32, 3, 0)).unwrap_err();
        assert!(err.contains("a tag no variant has"), "{err}");
        let err = check(&bytes('x' as u32, 2, 0)).unwrap_err();
        assert!(err.contains("has no variant `Lost`"), "{err}");
        assert!(outer.view(&[0; 6]).is_none(), "cut short");
    }

    /// `String`s and `Vec`s are written as their contents in the call's
    /// data, and read back from what they point to, checked: within the
    /// mod's memory, no more in all than it holds, and UTF-8.
    #[test]
    fn strings_and_vecs_are_copied_and_read_checked() {
        use bevy_reflect::{FromReflect, Reflect, Typed};
        #[derive(Reflect, Debug, PartialEq, Clone)]
        struct Bag {
            name: String,
            nums: Vec<u32>,
            words: Vec<String>,
        }
        let field = |name: &str, ty: &str, offset| oxeon_compiler::FieldLayout {
            name: name.to_owned(),
            ty: ty.to_owned(),
            offset,
        };
        let layouts = Layouts::new([Layout {
            name: "Bag".to_owned(),
            size: 36,
            align: 4,
            fields: vec![
                field("name", "String", 0),
                field("nums", "Vec<u32>", 12),
                field("words", "Vec<String>", 24),
            ],
            ..Layout::default()
        }])
        .unwrap();
        let bag = layouts.get("Bag").unwrap();
        let value = Bag {
            name: "hé".to_owned(),
            nums: vec![1, 2, 3],
            words: vec![String::new(), "ab".to_owned()],
        };
        // Into a call's data, at addresses from 1000.
        let mut data = Vec::new();
        let mut out = vec![0u8; 36];
        let mut heap = Heap::new(&mut data, 1000, 1 << 20);
        write_fields(&value, &mut bag.view_mut(&mut out).unwrap(), &mut heap).unwrap();
        let parts = |at: usize| {
            let w = |i: usize| u32::from_le_bytes(out[at + i..at + i + 4].try_into().unwrap());
            (w(0), w(4), w(8))
        };
        let (name_ptr, name_len, _) = parts(0);
        assert_eq!(name_len, 3);
        assert_eq!(&data[name_ptr as usize - 1000..][..3], "hé".as_bytes());
        let (nums_ptr, nums_len, nums_cap) = parts(12);
        assert_eq!((nums_len, nums_cap, nums_ptr % 8), (3, 3, 0));
        // And back.
        let read = |out: &[u8], data: &[u8], left: usize| {
            let mut mem = crate::heap::Bytes {
                base: 1000,
                bytes: data.to_vec(),
                left,
            };
            component_value(Bag::type_info(), bag.view(out).unwrap(), &mut mem)
                .map(|v| Bag::from_reflect(v.as_partial_reflect()).expect("a `Bag`"))
        };
        assert_eq!(read(&out, &data, usize::MAX), Ok(value.clone()));
        // An empty one is `Vec::new()`'s: no address.
        let mut empty = vec![0u8; 36];
        let none = Bag {
            name: String::new(),
            nums: vec![],
            words: vec![],
        };
        let mut no_data = Vec::new();
        let mut heap = Heap::new(&mut no_data, 1000, 1 << 20);
        write_fields(&none, &mut bag.view_mut(&mut empty).unwrap(), &mut heap).unwrap();
        assert!(no_data.is_empty() && empty.iter().all(|b| *b == 0));
        assert_eq!(read(&empty, &[], 0), Ok(none));
        // Refused: not UTF-8, past the memory, more than it holds.
        let mut bad = data.clone();
        bad[name_ptr as usize - 1000] = 0xFF;
        let err = read(&out, &bad, usize::MAX).unwrap_err();
        assert!(err.contains("`Bag.name` isn't UTF-8"), "{err}");
        let mut past = out.clone();
        past[12..16].copy_from_slice(&5000u32.to_le_bytes());
        let err = read(&past, &data, usize::MAX).unwrap_err();
        assert!(err.contains("past the mod's memory"), "{err}");
        let err = read(&out, &data, 8).unwrap_err();
        assert!(err.contains("more than its memory holds"), "{err}");
        let mut long = out.clone();
        long[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        let err = read(&long, &data, 1 << 20).unwrap_err();
        assert!(err.contains("more than its memory holds"), "{err}");
        // A call's data no larger than the mod's memory.
        let mut small = Vec::new();
        let mut heap = Heap::new(&mut small, 1000, 1002);
        let err =
            write_fields(&value, &mut bag.view_mut(&mut out).unwrap(), &mut heap).unwrap_err();
        assert!(err.contains("more than the mod's memory can hold"), "{err}");
    }

    /// A type holding itself through a `Vec` (as Bevy's `FontSource`)
    /// crosses both ways, its `Vec`s nesting up to `MAX_NESTING` deep;
    /// deeper fails, from the game or the mod, as do a `Vec` pointing at
    /// itself (however deep the mod's memory would let it go) and a length
    /// longer than the memory: errors, not a stack overflow.
    #[test]
    fn a_type_holding_itself_crosses_checked() {
        use bevy_reflect::{FromReflect, Reflect, Typed};
        use oxeon_compiler::layout::MAX_NESTING;
        #[derive(Reflect, Debug, PartialEq, Clone)]
        struct Tree {
            kids: Vec<Tree>,
        }
        let nested = |depth: usize| {
            let mut t = Tree { kids: Vec::new() };
            for _ in 0..depth {
                t = Tree { kids: vec![t] };
            }
            t
        };
        let layouts = Layouts::new([Layout {
            name: "Tree".to_owned(),
            size: 12,
            align: 4,
            fields: vec![oxeon_compiler::FieldLayout {
                name: "kids".to_owned(),
                ty: "Vec<Tree>".to_owned(),
                offset: 0,
            }],
            ..Layout::default()
        }])
        .unwrap();
        let tree = layouts.get("Tree").unwrap();
        let write = |value: &Tree| {
            let mut data = Vec::new();
            let mut out = vec![0u8; 12];
            let mut heap = Heap::new(&mut data, 1000, 1 << 20);
            write_fields(value, &mut tree.view_mut(&mut out).unwrap(), &mut heap)
                .map(|()| (out, data))
        };
        let read = |out: &[u8], data: Vec<u8>| {
            let mut mem = crate::heap::Bytes {
                base: 1000,
                bytes: data,
                left: 1 << 20,
            };
            component_value(Tree::type_info(), tree.view(out).unwrap(), &mut mem)
                .map(|v| Tree::from_reflect(v.as_partial_reflect()).expect("a `Tree`"))
        };
        let wide = Tree {
            kids: vec![nested(2), Tree { kids: Vec::new() }, nested(1)],
        };
        for value in [wide, nested(MAX_NESTING)] {
            let (out, data) = write(&value).unwrap();
            assert_eq!(read(&out, data), Ok(value));
        }
        // From the game: too deep to write (`nested(MAX_NESTING)`'s
        // innermost `kids` is empty).
        let err = write(&nested(MAX_NESTING + 1)).unwrap_err();
        assert!(err.contains("nests `Vec`s more than 16 deep"), "{err}");
        // From the mod: a `Vec` whose one element is itself.
        let mut looped = vec![0u8; 12];
        let parts = |ptr: u32, len: u32| {
            let mut b = vec![0u8; 12];
            HeapParts { ptr, len, cap: len }.write(&mut b);
            b
        };
        looped.copy_from_slice(&parts(1000, 1));
        let err = read(&looped, looped.clone()).unwrap_err();
        assert!(err.contains("nests `Vec`s more than 16 deep"), "{err}");
        // A length past what the mod's memory holds.
        let long = parts(1000, u32::MAX);
        let err = read(&long, parts(1000, 1)).unwrap_err();
        assert!(err.contains("more than its memory holds"), "{err}");
        let err = read(&parts(1000, 2), parts(1000, 1)).unwrap_err();
        assert!(err.contains("past the mod's memory"), "{err}");
    }

    #[test]
    fn a_value_of_the_right_size_is_inserted() {
        let bytes = [1.0f32.to_le_bytes(), 2.0f32.to_le_bytes()].concat();
        let (world, entity, result) = insert(bytes.clone());
        assert_eq!(result, Ok(()));
        let id = world
            .resource::<crate::components::ModComponents>()
            .id_of("test.ox::Pos");
        assert_eq!(read_bytes(&world, entity, id, 8), Some(bytes));
    }

    #[test]
    fn a_value_of_the_wrong_size_is_an_error() {
        for len in [0, 3, 9, 1 << 16] {
            let (world, entity, result) = insert(vec![7; len]);
            assert_eq!(
                result,
                Err(format!(
                    "the mod passed {len} bytes for `crate::Pos`, which has 8"
                ))
            );
            assert_eq!(world.entity(entity).archetype().component_count(), 0);
        }
    }
}
