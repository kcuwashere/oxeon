//! Runs a mod's systems: copies the data each system asks for into the
//! mod's memory, calls it, and copies back what it may change. Values go
//! through reflection, laid out as the compiler's [`Layout`]s say.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use bevy_ecs::prelude::*;
use bevy_reflect::structs::DynamicStruct;
use bevy_reflect::tuple_struct::DynamicTupleStruct;
use bevy_reflect::{PartialReflect, ReflectMut, ReflectRef, TypeInfo, TypeRegistry};
use oxeon_compiler::{Layout, SystemInfo};
use oxeon_runtime::{
    HostCall, LoadedModule, ModInstance, PROVISIONAL, Runtime, RuntimeError, Value,
};

use crate::ModLog;
use crate::components::{ComponentRef, insert_bytes, set_mod_resource};
use crate::failures::{CallFailure, ModFailureKind};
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
    pub layouts: HashMap<String, Layout>,
    /// The component types the mod's commands refer to, by index.
    pub command_components: Vec<String>,
    /// Those of them that are components, resolved when the mod loaded,
    /// so commands are checked without the world.
    pub components: HashMap<String, Result<ComponentRef, String>>,
    /// Those of them that are the game's messages, and their types.
    pub message_fns: HashMap<String, MessageFns>,
    pub message_types: HashMap<String, std::any::TypeId>,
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
    /// The game's [`crate::ModStatus`], updated as the health changes.
    pub status: crate::ModStatus,
}

/// A mod's instances: those free, and how many there are in all.
#[derive(Default)]
pub(crate) struct Pool {
    pub free: Vec<ModInstance>,
    pub made: usize,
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
}

impl LoadedMod {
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

    /// An instance for a call: a free one, or a new one.
    ///
    /// With [`LoadedMod::max_instances`] made and all busy, it waits for one
    /// to come back. That can't deadlock: a call holds one instance and
    /// waits for nothing else.
    pub fn take_instance(&self) -> Result<ModInstance, String> {
        let mut pool = self.pool.lock().expect("not poisoned");
        loop {
            if let Some(instance) = pool.free.pop() {
                return Ok(instance);
            }
            if pool.made < self.max_instances.max(1) {
                pool.made += 1;
                drop(pool);
                let made = self.runtime.instantiate(&self.module);
                if made.is_err() {
                    self.pool.lock().expect("not poisoned").made -= 1;
                    self.pool_free.notify_one();
                }
                return made.map_err(|e| e.to_string());
            }
            pool = self.pool_free.wait(pool).expect("not poisoned");
        }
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
            },
        );
    }

    /// The component a command names, resolved when the mod loaded.
    fn component(&self, name: &str) -> Result<&ComponentRef, String> {
        match self.components.get(name) {
            Some(Ok(c)) => Ok(c),
            Some(Err(e)) => Err(e.clone()),
            None => Err(format!("`{name}` isn't a component the mod's commands use")),
        }
    }
}

/// Checks that a value the mod passed (a component, resource or message)
/// is as big as its type: the mod gives the length itself.
pub(crate) fn check_size(name: &str, layout: &Layout, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() == layout.size as usize {
        Ok(())
    } else {
        Err(format!(
            "the mod passed {} bytes for `{name}`, which has {}",
            bytes.len(),
            layout.size
        ))
    }
}

pub(crate) fn align(buf: &mut Vec<u8>, to: usize) -> usize {
    let at = buf.len().div_ceil(to) * to;
    buf.resize(at, 0);
    at
}

/// Checks that each of a system's commands can be carried out, without
/// carrying any out: [`apply_commands`] then can't fail halfway.
pub(crate) fn check_commands(
    registry: &TypeRegistry,
    m: &LoadedMod,
    calls: &[HostCall],
) -> Result<(), String> {
    // Entities the system spawns don't exist yet: a stand-in for each.
    let mut spawned: HashMap<u64, Entity> = HashMap::new();
    for call in calls {
        match call {
            HostCall::Spawn(id) => {
                spawned.insert(*id, Entity::PLACEHOLDER);
            }
            HostCall::Insert {
                component, bytes, ..
            } => {
                let name = m
                    .command_components
                    .get(*component as usize)
                    .ok_or("a command names an unknown component")?;
                let layout = m
                    .layouts
                    .get(name)
                    .ok_or_else(|| format!("no layout for `{name}`"))?;
                check_size(name, layout, bytes)?;
                let mut bytes = bytes.clone();
                resolve_entities(&mut bytes, layout, &m.layouts, &spawned);
                if let ComponentRef::Host { type_id, .. } = m.component(name)? {
                    let registration = registry
                        .get(*type_id)
                        .ok_or_else(|| format!("`{name}` isn't registered"))?;
                    component_value(registration.type_info(), layout, &m.layouts, &bytes)?;
                }
            }
            HostCall::Write { ty, bytes } => {
                let name = m
                    .command_components
                    .get(*ty as usize)
                    .ok_or("a message of an unknown type")?;
                let layout = m
                    .layouts
                    .get(name)
                    .ok_or_else(|| format!("no layout for `{name}`"))?;
                check_size(name, layout, bytes)?;
                if let Some(fns) = m.message_fns.get(name) {
                    let type_id = *m
                        .message_types
                        .get(name)
                        .ok_or_else(|| format!("`{name}` isn't exposed as a message"))?;
                    let registration = registry
                        .get(type_id)
                        .ok_or_else(|| format!("`{name}` isn't registered"))?;
                    let mut bytes = bytes.clone();
                    resolve_entities(&mut bytes, layout, &m.layouts, &spawned);
                    let value =
                        component_value(registration.type_info(), layout, &m.layouts, &bytes)?;
                    if !(fns.check)(value.as_partial_reflect()) {
                        return Err(format!("couldn't build a `{name}` message"));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Runs the mod's `plugin` function, which adds its resources (its
/// `add_systems` calls were read from the source when it compiled).
pub(crate) fn run_plugin(world: &mut World, m: &LoadedMod) -> Result<(), CallFailure> {
    let mut instance = m.take_instance()?;
    instance.refuel().map_err(|e| e.to_string())?;
    instance.take_host_calls();
    let base = instance.global_i32("oxeon_data_base").unwrap_or(0);
    instance.set_global_i32("oxeon_heap", (base + 7) / 8 * 8);
    // `app` is never read: `App`'s methods are host calls.
    let result = instance.call("plugin", &[Value::I32(0)]);
    let calls = instance.take_host_calls();
    m.give_back(instance);
    let result = result.map_err(|e| failure(m, &e, &calls));
    // Its resources are checked before any is added.
    if result.is_ok() {
        for call in &calls {
            if let HostCall::InitResource { ty } | HostCall::InsertResource { ty, .. } = call {
                let name = m
                    .command_components
                    .get(*ty as usize)
                    .ok_or("a resource of an unknown type")?;
                let layout = m
                    .layouts
                    .get(name)
                    .ok_or_else(|| format!("no layout for `{name}`"))?;
                if let HostCall::InsertResource { bytes, .. } = call {
                    check_size(name, layout, bytes)?;
                }
            }
        }
    }
    for call in calls {
        let resource = |ty: u32| -> Result<(String, Layout), String> {
            let name = m
                .command_components
                .get(ty as usize)
                .ok_or("a resource of an unknown type")?;
            let layout = m
                .layouts
                .get(name)
                .ok_or_else(|| format!("no layout for `{name}`"))?;
            Ok((name.clone(), layout.clone()))
        };
        match call {
            HostCall::InitResource { ty } if result.is_ok() => {
                let (name, layout) = resource(ty)?;
                set_mod_resource(world, &m.path, &name, &layout, None)?;
            }
            HostCall::InsertResource { ty, bytes } if result.is_ok() => {
                let (name, layout) = resource(ty)?;
                check_size(&name, &layout, &bytes)?;
                set_mod_resource(world, &m.path, &name, &layout, Some(&bytes))?;
            }
            HostCall::Log { site, args } => {
                if let Some(line) = log_line(m, site, &args) {
                    world.write_message(line);
                }
            }
            _ => {}
        }
    }
    result.map(|_| ())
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
/// spawned are known by provisional ids until now.
pub(crate) fn apply_commands(
    world: &mut World,
    registry: &TypeRegistry,
    m: &LoadedMod,
    calls: Vec<HostCall>,
) -> Result<(), String> {
    let mut spawned: HashMap<u64, Entity> = HashMap::new();
    let resolve = |bits: u64, spawned: &HashMap<u64, Entity>, world: &World| -> Option<Entity> {
        let entity = if bits & PROVISIONAL != 0 {
            *spawned.get(&bits)?
        } else {
            Entity::try_from_bits(bits)?
        };
        world.get_entity(entity).is_ok().then_some(entity)
    };
    for call in calls {
        match call {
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
            } => {
                let name = m
                    .command_components
                    .get(component as usize)
                    .ok_or("a command names an unknown component")?;
                let layout = m
                    .layouts
                    .get(name)
                    .ok_or_else(|| format!("no layout for `{name}`"))?;
                check_size(name, layout, &bytes)?;
                resolve_entities(&mut bytes, layout, &m.layouts, &spawned);
                let component = m.component(name)?.clone();
                // A command for an entity that's gone does nothing, as in Bevy.
                let Some(e) = resolve(entity, &spawned, world) else {
                    continue;
                };
                match component {
                    ComponentRef::Host {
                        type_id, reflect, ..
                    } => {
                        let registration = registry
                            .get(type_id)
                            .ok_or_else(|| format!("`{name}` isn't registered"))?;
                        let value =
                            component_value(registration.type_info(), layout, &m.layouts, &bytes)?;
                        reflect.insert(
                            &mut world.entity_mut(e),
                            value.as_partial_reflect(),
                            registry,
                        );
                    }
                    ComponentRef::Mod { id, .. } => insert_bytes(world, e, id, &bytes),
                }
            }
            HostCall::Write { ty, mut bytes } => {
                let name = m
                    .command_components
                    .get(ty as usize)
                    .ok_or("a message of an unknown type")?;
                let layout = m
                    .layouts
                    .get(name)
                    .ok_or_else(|| format!("no layout for `{name}`"))?;
                check_size(name, layout, &bytes)?;
                resolve_entities(&mut bytes, layout, &m.layouts, &spawned);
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
                            component_value(registration.type_info(), layout, &m.layouts, &bytes)?;
                        if !(fns.write)(world, value.as_partial_reflect()) {
                            return Err(format!("couldn't build a `{name}` message"));
                        }
                    }
                    None => world
                        .get_resource_or_init::<ModMessages>()
                        .write(ModMessages::key(name, layout), bytes),
                }
            }
            HostCall::Despawn(bits) => {
                if let Some(e) = resolve(bits, &spawned, world) {
                    world.despawn(e);
                }
            }
            // Only `plugin` adds resources: systems have no `App`.
            HostCall::InitResource { .. } | HostCall::InsertResource { .. } => {}
            // Only a failed call panics or runs out of memory, and its
            // commands aren't applied.
            HostCall::Panic { .. } | HostCall::OutOfMemory { .. } | HostCall::Exit { .. } => {}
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
fn resolve_entities(
    bytes: &mut [u8],
    layout: &Layout,
    layouts: &HashMap<String, Layout>,
    spawned: &HashMap<u64, Entity>,
) {
    for f in &layout.fields {
        let at = f.offset as usize;
        if f.ty == "Entity" {
            let Some(slot) = bytes.get_mut(at..at + 8) else {
                continue;
            };
            let bits = u64::from_le_bytes(slot.try_into().expect("8 bytes"));
            if bits & PROVISIONAL != 0
                && let Some(e) = spawned.get(&bits)
            {
                slot.copy_from_slice(&e.to_bits().to_le_bytes());
            }
        } else if let Some(inner) = layouts.get(&f.ty)
            && let Some(slice) = bytes.get_mut(at..at + inner.size as usize)
        {
            resolve_entities(slice, inner, layouts, spawned);
        }
    }
}

/// Writes a message the mod logged to Bevy's log; the [`ModLog`] to send
/// for it.
pub(crate) fn log_line(m: &LoadedMod, site: u32, args: &[(u32, u64)]) -> Option<ModLog> {
    use oxeon_compiler::format::{Level, render};
    let site = m.log_sites.get(site as usize)?;
    // A log line each: `println!`'s newline is the line's end.
    let mut text = render(&site.pieces, args);
    if text.ends_with('\n') {
        text.pop();
    }
    let name = &m.path;
    match site.level {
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

/// Builds a component from the bytes a mod wrote, laid out as `layout`.
pub(crate) fn component_value(
    info: &'static TypeInfo,
    layout: &Layout,
    layouts: &HashMap<String, Layout>,
    bytes: &[u8],
) -> Result<Box<dyn PartialReflect>, String> {
    let field = |f: &oxeon_compiler::FieldLayout| -> Result<Box<dyn PartialReflect>, String> {
        let o = f.offset as usize;
        // A struct field (`Vec3` in `Transform`): built the same way.
        if let Some(inner) = layouts.get(&f.ty) {
            let nested = match info {
                TypeInfo::Struct(s) => s.field(&f.name).and_then(|f| f.type_info()),
                TypeInfo::TupleStruct(s) => f
                    .name
                    .parse()
                    .ok()
                    .and_then(|i| s.field_at(i))
                    .and_then(|f| f.type_info()),
                _ => None,
            }
            .ok_or_else(|| format!("`{}.{}` has no type information", layout.name, f.name))?;
            let sub = bytes
                .get(o..o + inner.size as usize)
                .ok_or("a component is cut short")?;
            return component_value(nested, inner, layouts, sub);
        }
        macro_rules! get {
            ($t:ty) => {{
                let size = std::mem::size_of::<$t>();
                let b = bytes.get(o..o + size).ok_or("a component is cut short")?;
                Box::new(<$t>::from_le_bytes(b.try_into().expect("sized slice")))
            }};
        }
        Ok(match f.ty.as_str() {
            "f32" => get!(f32),
            "f64" => get!(f64),
            "i8" => get!(i8),
            "i16" => get!(i16),
            "i32" => get!(i32),
            "i64" => get!(i64),
            "u8" => get!(u8),
            "u16" => get!(u16),
            "u32" => get!(u32),
            "u64" => get!(u64),
            "usize" => Box::new(u32::from_le_bytes(
                bytes
                    .get(o..o + 4)
                    .ok_or("a component is cut short")?
                    .try_into()
                    .expect("sized"),
            ) as usize),
            "isize" => Box::new(i32::from_le_bytes(
                bytes
                    .get(o..o + 4)
                    .ok_or("a component is cut short")?
                    .try_into()
                    .expect("sized"),
            ) as isize),
            "bool" => Box::new(*bytes.get(o).ok_or("a component is cut short")? != 0),
            "char" => Box::new(
                char::from_u32(u32::from_le_bytes(
                    bytes
                        .get(o..o + 4)
                        .ok_or("a component is cut short")?
                        .try_into()
                        .expect("sized"),
                ))
                .ok_or("invalid char")?,
            ),
            other => return Err(format!("can't build a `{other}` field")),
        })
    };
    match info {
        TypeInfo::Struct(_) => {
            let mut value = DynamicStruct::default();
            for f in &layout.fields {
                value.insert_boxed(f.name.clone(), field(f)?);
            }
            value.set_represented_type(Some(info));
            Ok(Box::new(value))
        }
        TypeInfo::TupleStruct(_) => {
            let mut value = DynamicTupleStruct::default();
            for f in &layout.fields {
                value.insert_boxed(field(f)?);
            }
            value.set_represented_type(Some(info));
            Ok(Box::new(value))
        }
        _ => Err(format!("`{}` isn't a struct", layout.name)),
    }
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

/// Serializes a component's fields into `out`, at the layout's offsets
/// (struct fields through their own layouts).
pub(crate) fn write_fields(
    value: &dyn PartialReflect,
    layout: &Layout,
    layouts: &HashMap<String, Layout>,
    out: &mut [u8],
) -> Result<(), String> {
    for f in &layout.fields {
        let v = field(value, &f.name)
            .ok_or_else(|| format!("`{}` has no field `{}`", layout.name, f.name))?;
        let o = f.offset as usize;
        if let Some(inner) = layouts.get(&f.ty) {
            write_fields(v, inner, layouts, &mut out[o..o + inner.size as usize])?;
            continue;
        }
        macro_rules! put {
            ($t:ty) => {{
                let x = v
                    .try_downcast_ref::<$t>()
                    .ok_or_else(|| format!("`{}.{}` isn't a `{}`", layout.name, f.name, f.ty))?;
                let bytes = x.to_le_bytes();
                out[o..o + bytes.len()].copy_from_slice(&bytes);
            }};
        }
        match f.ty.as_str() {
            "f32" => put!(f32),
            "f64" => put!(f64),
            "i8" => put!(i8),
            "i16" => put!(i16),
            "i32" => put!(i32),
            "i64" => put!(i64),
            "u8" => put!(u8),
            "u16" => put!(u16),
            "u32" => put!(u32),
            "u64" => put!(u64),
            // 32-bit in WebAssembly.
            "usize" => {
                let x = v.try_downcast_ref::<usize>().ok_or("not a usize")?;
                out[o..o + 4].copy_from_slice(&(*x as u32).to_le_bytes());
            }
            "isize" => {
                let x = v.try_downcast_ref::<isize>().ok_or("not an isize")?;
                out[o..o + 4].copy_from_slice(&(*x as i32).to_le_bytes());
            }
            "bool" => out[o] = u8::from(*v.try_downcast_ref::<bool>().ok_or("not a bool")?),
            "char" => {
                let c = v.try_downcast_ref::<char>().ok_or("not a char")?;
                out[o..o + 4].copy_from_slice(&(*c as u32).to_le_bytes());
            }
            other => return Err(format!("can't copy a `{other}` into a mod")),
        }
    }
    Ok(())
}

/// Checks the values in bytes laid out as `layout` that a type's own rules
/// limit (a `char` must be a Unicode scalar value), so [`read_fields`] with
/// them can't fail on a value.
pub(crate) fn check_values(
    layout: &Layout,
    layouts: &HashMap<String, Layout>,
    bytes: &[u8],
) -> Result<(), String> {
    for f in &layout.fields {
        let o = f.offset as usize;
        if let Some(inner) = layouts.get(&f.ty) {
            let sub = bytes
                .get(o..o + inner.size as usize)
                .ok_or("a component is cut short")?;
            check_values(inner, layouts, sub)?;
        } else if f.ty == "char" {
            let b = bytes.get(o..o + 4).ok_or("a component is cut short")?;
            let x = u32::from_le_bytes(b.try_into().expect("4 bytes"));
            char::from_u32(x).ok_or("invalid char")?;
        }
    }
    Ok(())
}

/// Updates a component's fields from the mod's memory.
pub(crate) fn read_fields(
    value: &mut dyn PartialReflect,
    layout: &Layout,
    layouts: &HashMap<String, Layout>,
    bytes: &[u8],
) -> Result<(), String> {
    for f in &layout.fields {
        let name = layout.name.clone();
        let v = field_mut(value, &f.name)
            .ok_or_else(|| format!("`{name}` has no field `{}`", f.name))?;
        let o = f.offset as usize;
        if let Some(inner) = layouts.get(&f.ty) {
            read_fields(v, inner, layouts, &bytes[o..o + inner.size as usize])?;
            continue;
        }
        macro_rules! get {
            ($t:ty) => {{
                let size = std::mem::size_of::<$t>();
                let x = <$t>::from_le_bytes(bytes[o..o + size].try_into().expect("sized slice"));
                *v.try_downcast_mut::<$t>()
                    .ok_or_else(|| format!("`{name}.{}` isn't a `{}`", f.name, f.ty))? = x;
            }};
        }
        match f.ty.as_str() {
            "f32" => get!(f32),
            "f64" => get!(f64),
            "i8" => get!(i8),
            "i16" => get!(i16),
            "i32" => get!(i32),
            "i64" => get!(i64),
            "u8" => get!(u8),
            "u16" => get!(u16),
            "u32" => get!(u32),
            "u64" => get!(u64),
            "usize" => {
                let x = u32::from_le_bytes(bytes[o..o + 4].try_into().expect("sized slice"));
                *v.try_downcast_mut::<usize>().ok_or("not a usize")? = x as usize;
            }
            "isize" => {
                let x = i32::from_le_bytes(bytes[o..o + 4].try_into().expect("sized slice"));
                *v.try_downcast_mut::<isize>().ok_or("not an isize")? = x as isize;
            }
            "bool" => *v.try_downcast_mut::<bool>().ok_or("not a bool")? = bytes[o] != 0,
            "char" => {
                let x = u32::from_le_bytes(bytes[o..o + 4].try_into().expect("sized slice"));
                *v.try_downcast_mut::<char>().ok_or("not a char")? =
                    char::from_u32(x).ok_or("invalid char")?;
            }
            other => return Err(format!("can't copy a `{other}` out of a mod")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::read_bytes;

    /// A loaded mod with a component `Pos { x: f32, y: f32 }`, and a
    /// world where it's registered.
    fn loaded() -> (LoadedMod, World) {
        let compiled = oxeon_compiler::compile_with_prelude(
            "#[derive(Component)]
struct Pos {
    x: f32,
    y: f32,
}

fn spawn(mut commands: Commands) {
    commands.spawn(Pos { x: 1.0, y: 2.0 });
}
",
            oxeon_compiler::bevy_prelude(),
        )
        .expect("compiles");
        let runtime = oxeon_runtime::Runtime::new(Default::default()).expect("a runtime");
        let module = runtime.load(&compiled.wasm).expect("loads");
        let layouts: HashMap<String, Layout> = compiled
            .layouts
            .iter()
            .map(|l| (l.name.clone(), l.clone()))
            .collect();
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
            components,
            message_fns: HashMap::new(),
            message_types: HashMap::new(),
            log_sites: compiled.log_sites,
            has_plugin: false,
            health: Mutex::new(Health::default()),
            fuel_per_frame: None,
            frame_fuel: Mutex::new((0, 0)),
            status: crate::ModStatus::default(),
        };
        (m, world)
    }

    fn insert(bytes: Vec<u8>) -> (World, Entity, Result<(), String>) {
        let (m, mut world) = loaded();
        let entity = world.spawn_empty().id();
        let component = m
            .command_components
            .iter()
            .position(|c| c == "Pos")
            .expect("`Pos` is used in a command") as u32;
        let result = apply_commands(
            &mut world,
            &TypeRegistry::default(),
            &m,
            vec![HostCall::Insert {
                entity: entity.to_bits(),
                component,
                bytes,
            }],
        );
        (world, entity, result)
    }

    /// A command that can't be carried out is found before any is: the
    /// spawn before it doesn't happen.
    #[test]
    fn commands_are_checked_before_any_is_applied() {
        let (m, world) = loaded();
        let component = m
            .command_components
            .iter()
            .position(|c| c == "Pos")
            .expect("`Pos` is used in a command") as u32;
        let before = world.entities().len();
        let spawned = PROVISIONAL | 1;
        let calls = vec![
            HostCall::Spawn(spawned),
            HostCall::Insert {
                entity: spawned,
                component,
                bytes: vec![0; 3],
            },
        ];
        let checked = check_commands(&TypeRegistry::default(), &m, &calls);
        assert_eq!(
            checked,
            Err("the mod passed 3 bytes for `Pos`, which has 8".to_owned())
        );
        assert_eq!(world.entities().len(), before);
        let mut good = calls.clone();
        good[1] = HostCall::Insert {
            entity: spawned,
            component,
            bytes: vec![0; 8],
        };
        let checked = check_commands(&TypeRegistry::default(), &m, &good);
        assert_eq!(checked, Ok(()));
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
    /// known to be valid: a `char` that isn't one is refused first.
    #[test]
    fn values_are_checked_before_writing() {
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
        };
        let outer = Layout {
            name: "Outer".to_owned(),
            size: 8,
            align: 4,
            fields: vec![field("n", "u32", 0), field("inner", "Inner", 4)],
        };
        let layouts = HashMap::from([("Inner".to_owned(), inner)]);
        let bytes = |c: u32| [7u32.to_le_bytes(), c.to_le_bytes()].concat();
        assert_eq!(check_values(&outer, &layouts, &bytes('x' as u32)), Ok(()));
        assert_eq!(
            check_values(&outer, &layouts, &bytes(0xD800)),
            Err("invalid char".to_owned())
        );
        assert_eq!(
            check_values(&outer, &layouts, &bytes(0x11_0000)),
            Err("invalid char".to_owned())
        );
        assert!(
            check_values(&outer, &layouts, &[0; 6]).is_err(),
            "cut short"
        );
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
                Err(format!("the mod passed {len} bytes for `Pos`, which has 8"))
            );
            assert_eq!(world.entity(entity).archetype().component_count(), 0);
        }
    }
}
