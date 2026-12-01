//! Runs a mod's systems: copies the data each system asks for into the
//! mod's memory, calls it, and copies back what it may change. Values go
//! through reflection, laid out as the compiler's [`Layout`]s say.

use std::collections::HashMap;

use bevy_ecs::change_detection::Tick;
use bevy_ecs::component::ComponentId;
use bevy_ecs::prelude::*;
use bevy_ecs::reflect::{AppTypeRegistry, ReflectComponent};
use bevy_reflect::structs::DynamicStruct;
use bevy_reflect::tuple_struct::DynamicTupleStruct;
use bevy_reflect::{PartialReflect, ReflectMut, ReflectRef, TypeInfo, TypeRegistry};
use bevy_time::Time;
use oxeon_compiler::{Layout, SystemInfo, SystemParam};
use oxeon_runtime::{HostCall, ModInstance, PROVISIONAL, RuntimeError, Value};

use crate::ModLog;
use crate::bindings::OxeonBindings;
use crate::components::{
    ComponentRef, insert_bytes, mod_resource, read_bytes, set_mod_resource, write_bytes,
};
use crate::failures::{CallFailure, ModFailureKind};
use crate::messages::{Cursor, MessageFnsMap, ModMessages};

/// A compiled, running mod.
pub(crate) struct LoadedMod {
    pub path: String,
    pub instance: ModInstance,
    pub systems: Vec<SystemInfo>,
    pub layouts: HashMap<String, Layout>,
    /// The component types the mod's commands refer to, by index.
    pub command_components: Vec<String>,
    /// What each of the mod's logging calls says, by index.
    pub log_sites: Vec<oxeon_compiler::format::Site>,
    /// It has a compiled `plugin(app: &mut App)` function, run once before
    /// its `Startup` systems (for the resources it adds).
    pub has_plugin: bool,
    /// When each system last ran, for `Changed` and `Added` filters.
    pub last_run: HashMap<String, Tick>,
    /// Each message reader's position in the game's messages, by system
    /// and parameter.
    pub cursors: HashMap<(String, usize), Cursor>,
    /// Each message reader's last seen mod message, by system and parameter.
    pub messages_seen: HashMap<(String, usize), u64>,
    /// Startup systems have run.
    pub started: bool,
    /// Disabled after a failure (see [`crate::ModFailurePolicy`]).
    pub disabled: bool,
    /// Systems a failure disabled.
    pub disabled_systems: std::collections::HashSet<String>,
    /// Its failures so far: each stopped a system, or the mod.
    pub failures: Vec<crate::ModFailure>,
}

/// One column of a query row.
enum Column {
    Entity {
        offset: usize,
    },
    Component {
        component: ComponentRef,
        layout: Layout,
        mutable: bool,
        offset: usize,
    },
}

/// A mutable component (or resource) to copy back after the call, if the
/// system changed it.
struct WriteBack {
    entity: Entity,
    component: ComponentRef,
    offset: usize,
    layout: Layout,
    /// The bytes before the call: unchanged values aren't written back, so
    /// they aren't marked as changed.
    before: Vec<u8>,
}

/// Checks that a value the mod passed (a component, resource or message)
/// is as big as its type: the mod gives the length itself.
fn check_size(name: &str, layout: &Layout, bytes: &[u8]) -> Result<(), String> {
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

fn align(buf: &mut Vec<u8>, to: usize) -> usize {
    let at = buf.len().div_ceil(to) * to;
    buf.resize(at, 0);
    at
}

pub(crate) fn run_system(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &mut LoadedMod,
    system: &SystemInfo,
) -> Result<(), CallFailure> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    // The data goes where the module says (after its stack); pointers
    // passed to the system are relative to that.
    let base = m.instance.global_i32("oxeon_data_base").unwrap_or(0) as usize;
    let mut buf: Vec<u8> = Vec::new();
    let mut args = Vec::new();
    let mut write_backs = Vec::new();
    // Each run gets its own change tick, as Bevy systems do.
    world.increment_change_tick();
    let this_run = world.change_tick();
    let last_run = m
        .last_run
        .get(&system.name)
        .copied()
        .unwrap_or(Tick::new(0));

    for (index, param) in system.params.iter().enumerate() {
        match param {
            SystemParam::Res { ty, .. } if ty == "Time" => {
                let time = world
                    .get_resource::<Time>()
                    .ok_or("the game has no `Time` resource (add Bevy's `TimePlugin`)")?;
                let (delta, elapsed) = (time.delta_secs(), time.elapsed_secs());
                let layout = m
                    .layouts
                    .get("Time")
                    .ok_or("the mod has no `Time` layout")?;
                let at = align(&mut buf, 8);
                buf.resize(at + layout.size as usize, 0);
                for field in &layout.fields {
                    let value = match field.name.as_str() {
                        "delta" => delta,
                        "elapsed" => elapsed,
                        _ => 0.0,
                    };
                    let o = at + field.offset as usize;
                    buf[o..o + 4].copy_from_slice(&value.to_le_bytes());
                }
                args.push(Value::I32((base + at) as i32));
            }
            SystemParam::Res { ty, mutable } if !bindings.components.contains_key(ty) => {
                // One the mod declares.
                let r = mod_resource(world, &m.path, ty).ok_or_else(|| {
                    format!(
                        "the mod's resource `{ty}` hasn't been added: add `app.init_resource::<{ty}>()` or `app.insert_resource({ty} {{ .. }})` to `plugin`"
                    )
                })?;
                let (id, size, entity) = (r.id, r.size, r.entity);
                let layout = m
                    .layouts
                    .get(ty)
                    .ok_or_else(|| format!("no layout for `{ty}`"))?
                    .clone();
                let bytes = read_bytes(world, entity, id, size)
                    .ok_or_else(|| format!("the `{ty}` resource disappeared"))?;
                let at = align(&mut buf, 8);
                buf.extend_from_slice(&bytes);
                if *mutable {
                    write_backs.push(WriteBack {
                        entity,
                        component: ComponentRef::Mod { id, size },
                        offset: at,
                        before: bytes,
                        layout,
                    });
                }
                args.push(Value::I32((base + at) as i32));
            }
            SystemParam::Res { ty, mutable } => {
                // Other resources are exposed like components: in Bevy, a
                // resource is a component on its own entity.
                let type_id = *bindings
                    .components
                    .get(ty)
                    .ok_or_else(|| format!("the resource `{ty}` isn't exposed to mods"))?;
                let rc = registry
                    .get_type_data::<ReflectComponent>(type_id)
                    .ok_or_else(|| format!("`{ty}` isn't reflected as a resource"))?;
                let entity = world
                    .components()
                    .get_id(type_id)
                    .and_then(|id| world.resource_entities().get(id))
                    .ok_or_else(|| format!("the game has no `{ty}` resource"))?;
                let layout = m
                    .layouts
                    .get(ty)
                    .ok_or_else(|| format!("no layout for `{ty}`"))?
                    .clone();
                let at = align(&mut buf, 8);
                buf.resize(at + layout.size as usize, 0);
                let value = rc
                    .reflect(world.entity(entity))
                    .ok_or_else(|| format!("the `{ty}` resource disappeared"))?;
                write_fields(
                    value.as_partial_reflect(),
                    &layout,
                    &m.layouts,
                    &mut buf[at..at + layout.size as usize],
                )?;
                if *mutable {
                    write_backs.push(WriteBack {
                        entity,
                        component: ComponentRef::Host {
                            type_id,
                            reflect: rc.clone(),
                            id: None,
                        },
                        offset: at,
                        before: buf[at..at + layout.size as usize].to_vec(),
                        layout,
                    });
                }
                args.push(Value::I32((base + at) as i32));
            }
            SystemParam::Messages { ty, row_size } => {
                let layout = m
                    .layouts
                    .get(ty)
                    .ok_or_else(|| format!("no layout for `{ty}`"))?
                    .clone();
                let key = (system.name.clone(), index);
                let size = layout.size as usize;
                // Each message as the mod lays it out.
                let messages: Vec<Vec<u8>> = if let Some(&type_id) = bindings.messages.get(ty) {
                    let fns = *world
                        .resource::<MessageFnsMap>()
                        .0
                        .get(&type_id)
                        .ok_or_else(|| format!("`{ty}` isn't exposed as a message"))?;
                    let cursor = m.cursors.entry(key).or_insert_with(fns.new_cursor);
                    let mut out = Vec::new();
                    for value in (fns.read)(world, cursor) {
                        let mut bytes = vec![0; size];
                        write_fields(value.as_ref(), &layout, &m.layouts, &mut bytes)?;
                        out.push(bytes);
                    }
                    out
                } else {
                    let last = m.messages_seen.get(&key).copied().unwrap_or(0);
                    let (out, newest) = world
                        .get_resource_or_init::<ModMessages>()
                        .read_since(&ModMessages::key(ty, &layout), last);
                    m.messages_seen.insert(key, newest);
                    out
                };
                let rows = align(&mut buf, 8);
                let row_size = *row_size as usize;
                buf.resize(rows + row_size * messages.len(), 0);
                for (i, bytes) in messages.iter().enumerate() {
                    let at = rows + i * row_size;
                    buf[at..at + size].copy_from_slice(bytes);
                }
                args.push(Value::I32((base + rows) as i32));
                args.push(Value::I32(messages.len() as i32));
            }
            SystemParam::Commands | SystemParam::MessageWriter { .. } => {
                // Commands and messages go through the `oxeon` imports; the
                // parameter itself is a placeholder.
                let at = align(&mut buf, 8);
                buf.resize(at + 8, 0);
                args.push(Value::I32((base + at) as i32));
            }
            SystemParam::Query {
                row_size,
                components,
                with,
                without,
                changed,
                added,
            } => {
                let mod_path = m.path.clone();
                let resolve = |world: &mut World, name: &String| {
                    ComponentRef::resolve(world, &registry, bindings, &mod_path, &m.layouts, name)
                };
                let mut parts = Vec::new();
                for c in components {
                    let offset = c.offset as usize;
                    if c.ty == "Entity" {
                        parts.push(Column::Entity { offset });
                        continue;
                    }
                    let component = resolve(world, &c.ty)?;
                    let layout = m
                        .layouts
                        .get(&c.ty)
                        .ok_or_else(|| format!("no layout for `{}`", c.ty))?
                        .clone();
                    parts.push(Column::Component {
                        component,
                        layout,
                        mutable: c.mutable,
                        offset,
                    });
                }
                let resolve_all =
                    |world: &mut World, names: &Vec<String>| -> Result<Vec<ComponentRef>, String> {
                        names.iter().map(|n| resolve(world, n)).collect()
                    };
                let with = resolve_all(world, with)?;
                let without = resolve_all(world, without)?;
                // `Changed<T>` / `Added<T>`: compared with this system's last run.
                let ids = |refs: Vec<ComponentRef>,
                           names: &Vec<String>|
                 -> Result<Vec<ComponentId>, String> {
                    refs.iter()
                        .zip(names)
                        .map(|(r, n)| {
                            r.id()
                                .ok_or_else(|| format!("`{n}` isn't a registered component"))
                        })
                        .collect()
                };
                let changed = ids(resolve_all(world, changed)?, changed)?;
                let added = ids(resolve_all(world, added)?, added)?;
                let mut all = world.query::<Entity>();
                let entities: Vec<Entity> = all
                    .iter(world)
                    .filter(|e| {
                        let e = world.entity(*e);
                        let ticks = |id: &ComponentId| e.get_change_ticks_by_id(*id);
                        parts.iter().all(|p| match p {
                            Column::Entity { .. } => true,
                            Column::Component { component, .. } => component.contains(e),
                        }) && with.iter().all(|c| c.contains(e))
                            && !without.iter().any(|c| c.contains(e))
                            && changed.iter().all(|id| {
                                ticks(id).is_some_and(|t| t.is_changed(last_run, this_run))
                            })
                            && added
                                .iter()
                                .all(|id| ticks(id).is_some_and(|t| t.is_added(last_run, this_run)))
                    })
                    .collect();
                let rows = align(&mut buf, 8);
                let row_size = *row_size as usize;
                buf.resize(rows + row_size * entities.len(), 0);
                for (i, entity) in entities.iter().enumerate() {
                    for part in &parts {
                        match part {
                            Column::Entity { offset } => {
                                let at = rows + i * row_size + offset;
                                buf[at..at + 8].copy_from_slice(&entity.to_bits().to_le_bytes());
                            }
                            Column::Component {
                                component,
                                layout,
                                mutable,
                                offset,
                            } => {
                                let at = rows + i * row_size + offset;
                                let size = layout.size as usize;
                                match component {
                                    ComponentRef::Host { reflect, .. } => {
                                        let value = reflect
                                            .reflect(world.entity(*entity))
                                            .ok_or("a component disappeared")?;
                                        write_fields(
                                            value.as_partial_reflect(),
                                            layout,
                                            &m.layouts,
                                            &mut buf[at..at + size],
                                        )?;
                                    }
                                    ComponentRef::Mod { id, size } => {
                                        let bytes = read_bytes(world, *entity, *id, *size)
                                            .ok_or("a component disappeared")?;
                                        buf[at..at + size].copy_from_slice(&bytes);
                                    }
                                }
                                if *mutable {
                                    write_backs.push(WriteBack {
                                        entity: *entity,
                                        component: component.clone(),
                                        offset: at,
                                        layout: layout.clone(),
                                        before: buf[at..at + size].to_vec(),
                                    });
                                }
                            }
                        }
                    }
                }
                args.push(Value::I32((base + rows) as i32));
                args.push(Value::I32(entities.len() as i32));
            }
        }
    }

    let instance = &mut m.instance;
    if !buf.is_empty() {
        instance
            .write_memory(base, &buf)
            .map_err(|e| e.to_string())?;
    }
    instance.refuel().map_err(|e| e.to_string())?;
    // Commands left over from a call that failed are never applied.
    instance.take_host_calls();
    // The call's heap starts after the data: everything a previous call
    // allocated is free again.
    let heap = (base + buf.len()).div_ceil(8) * 8;
    instance.set_global_i32("oxeon_heap", heap as i32);
    if let Err(e) = instance.call(&system.name, &args) {
        // What it logged before failing explains the failure, so it's
        // still shown; its other commands are dropped.
        let calls = instance.take_host_calls();
        for call in &calls {
            if let HostCall::Log { site, args } = call {
                log(world, m, *site, args);
            }
        }
        return Err(failure(m, &e, &calls));
    }

    let calls = instance.take_host_calls();
    // A system that returned `Err` changes nothing, as a panic doesn't:
    // only what it logged is shown.
    let error = HostCall::panic_in(&calls)
        .and_then(|(site, args)| Some((m.log_sites.get(site as usize)?, args)))
        .filter(|(site, _)| site.level == oxeon_compiler::format::Level::Failure)
        .map(|(site, args)| oxeon_compiler::format::render(&site.pieces, args));
    if let Some(message) = error {
        for call in &calls {
            if let HostCall::Log { site, args } = call {
                log(world, m, *site, args);
            }
        }
        return Err(CallFailure {
            kind: ModFailureKind::Error,
            message,
        });
    }

    // Everything the call does is checked before any of it is applied, so
    // one that fails here changes nothing either.
    let mut writes = Vec::new();
    for wb in write_backs {
        let bytes = instance
            .read_memory(base + wb.offset, wb.layout.size as usize)
            .map_err(|e| e.to_string())?;
        if bytes == wb.before {
            continue;
        }
        match wb.component {
            ComponentRef::Host { reflect, .. } => {
                let current = world
                    .get_entity(wb.entity)
                    .ok()
                    .and_then(|e| reflect.reflect(e))
                    .ok_or("a component disappeared")?;
                let mut value = current
                    .reflect_clone()
                    .map_err(|e| e.to_string())?
                    .into_partial_reflect();
                read_fields(value.as_mut(), &wb.layout, &m.layouts, &bytes)?;
                writes.push(Write::Host {
                    entity: wb.entity,
                    reflect,
                    value,
                });
            }
            ComponentRef::Mod { id, .. } => {
                if !world.get_entity(wb.entity).is_ok_and(|e| e.contains_id(id)) {
                    return Err("a component disappeared".into());
                }
                writes.push(Write::Mod {
                    entity: wb.entity,
                    id,
                    bytes,
                });
            }
        }
    }
    check_commands(world, &registry, bindings, m, &calls)?;
    for write in writes {
        match write {
            Write::Host {
                entity,
                reflect,
                value,
            } => {
                let mut entity = world.entity_mut(entity);
                let mut target = reflect
                    .reflect_mut(&mut entity)
                    .ok_or("a component disappeared")?;
                target
                    .try_apply(value.as_ref())
                    .map_err(|e| e.to_string())?;
            }
            Write::Mod { entity, id, bytes } => {
                if !write_bytes(world, entity, id, &bytes) {
                    return Err("a component disappeared".into());
                }
            }
        }
    }
    apply_commands(world, &registry, bindings, m, calls)?;
    m.last_run.insert(system.name.clone(), this_run);
    Ok(())
}

/// A component value a system changed, checked and ready to write back.
enum Write {
    Host {
        entity: Entity,
        reflect: ReflectComponent,
        value: Box<dyn PartialReflect>,
    },
    Mod {
        entity: Entity,
        id: ComponentId,
        bytes: Vec<u8>,
    },
}

/// Checks that each of a system's commands can be carried out, without
/// carrying any out: [`apply_commands`] then can't fail halfway.
fn check_commands(
    world: &mut World,
    registry: &TypeRegistry,
    bindings: &OxeonBindings,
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
                let component =
                    ComponentRef::resolve(world, registry, bindings, &m.path, &m.layouts, name)?;
                if let ComponentRef::Host { type_id, .. } = component {
                    let registration = registry
                        .get(type_id)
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
                if let Some(&type_id) = bindings.messages.get(name) {
                    let fns = *world
                        .resource::<MessageFnsMap>()
                        .0
                        .get(&type_id)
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
pub(crate) fn run_plugin(world: &mut World, m: &mut LoadedMod) -> Result<(), CallFailure> {
    let instance = &mut m.instance;
    instance.refuel().map_err(|e| e.to_string())?;
    instance.take_host_calls();
    let base = instance.global_i32("oxeon_data_base").unwrap_or(0);
    instance.set_global_i32("oxeon_heap", (base + 7) / 8 * 8);
    // `app` is never read: `App`'s methods are host calls.
    let result = instance.call("plugin", &[Value::I32(0)]);
    let calls = instance.take_host_calls();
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
            HostCall::Log { site, args } => log(world, m, site, &args),
            _ => {}
        }
    }
    result.map(|_| ())
}

/// Why a call failed: its panic's message (`panicked at mods/x.ox:3:5:
/// ..`), if it panicked, or the trap.
fn failure(m: &LoadedMod, error: &RuntimeError, calls: &[HostCall]) -> CallFailure {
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
fn apply_commands(
    world: &mut World,
    registry: &TypeRegistry,
    bindings: &OxeonBindings,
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
                let component =
                    ComponentRef::resolve(world, registry, bindings, &m.path, &m.layouts, name)?;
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
                match bindings.messages.get(name) {
                    Some(&type_id) => {
                        let fns = *world
                            .resource::<MessageFnsMap>()
                            .0
                            .get(&type_id)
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
                log(world, m, site, &args)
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

/// Writes a message the mod logged to Bevy's log, and as a [`ModLog`].
fn log(world: &mut World, m: &LoadedMod, site: u32, args: &[(u32, u64)]) {
    use oxeon_compiler::format::{Level, render};
    let Some(site) = m.log_sites.get(site as usize) else {
        return;
    };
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
    world.write_message(ModLog {
        name: name.clone(),
        level: site.level,
        text,
    });
}

/// Builds a component from the bytes a mod wrote, laid out as `layout`.
fn component_value(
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
fn write_fields(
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

/// Updates a component's fields from the mod's memory.
fn read_fields(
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

    /// A loaded mod with a component `Pos { x: f32, y: f32 }`.
    fn loaded() -> LoadedMod {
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
        let instance = runtime
            .load(&compiled.wasm)
            .and_then(|module| runtime.instantiate(&module))
            .expect("instantiates");
        LoadedMod {
            path: "test.ox".to_owned(),
            instance,
            systems: compiled.systems,
            layouts: compiled
                .layouts
                .iter()
                .map(|l| (l.name.clone(), l.clone()))
                .collect(),
            command_components: compiled.command_components,
            log_sites: compiled.log_sites,
            has_plugin: false,
            last_run: HashMap::new(),
            cursors: HashMap::new(),
            messages_seen: HashMap::new(),
            started: false,
            disabled: false,
            disabled_systems: Default::default(),
            failures: Vec::new(),
        }
    }

    fn insert(bytes: Vec<u8>) -> (World, Entity, Result<(), String>) {
        let m = loaded();
        let mut world = World::new();
        let entity = world.spawn_empty().id();
        let component = m
            .command_components
            .iter()
            .position(|c| c == "Pos")
            .expect("`Pos` is used in a command") as u32;
        let result = apply_commands(
            &mut world,
            &TypeRegistry::default(),
            &OxeonBindings::default(),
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
        let m = loaded();
        let mut world = World::new();
        world.init_resource::<crate::ModSpawns>();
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
        let checked = check_commands(
            &mut world,
            &TypeRegistry::default(),
            &OxeonBindings::default(),
            &m,
            &calls,
        );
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
        let checked = check_commands(
            &mut world,
            &TypeRegistry::default(),
            &OxeonBindings::default(),
            &m,
            &good,
        );
        assert_eq!(checked, Ok(()));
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
