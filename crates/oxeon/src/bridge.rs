//! Runs a mod's systems: copies the data each system asks for into the
//! mod's memory, calls it, and copies back what it may change. Values go
//! through reflection, laid out as the compiler's [`Layout`]s say.

use std::any::TypeId;
use std::collections::HashMap;

use bevy_ecs::prelude::*;
use bevy_ecs::reflect::{AppTypeRegistry, ReflectComponent};
use bevy_reflect::structs::DynamicStruct;
use bevy_reflect::tuple_struct::DynamicTupleStruct;
use bevy_reflect::{PartialReflect, ReflectMut, ReflectRef, TypeInfo, TypeRegistry};
use bevy_time::Time;
use oxeon_compiler::{Layout, SystemInfo, SystemParam};
use oxeon_runtime::{HostCall, ModInstance, PROVISIONAL, Value};

use crate::bindings::OxeonBindings;

/// A compiled, running mod.
pub(crate) struct LoadedMod {
    pub path: String,
    pub instance: ModInstance,
    pub systems: Vec<SystemInfo>,
    pub layouts: HashMap<String, Layout>,
    /// The component types the mod's commands refer to, by index.
    pub command_components: Vec<String>,
    /// Startup systems have run.
    pub started: bool,
    /// Disabled after a failure (a trap, running out of fuel, ...).
    pub failed: bool,
}

/// One column of a query row.
enum Column {
    Entity {
        offset: usize,
    },
    Component {
        type_id: TypeId,
        reflect: ReflectComponent,
        layout: Layout,
        mutable: bool,
        offset: usize,
    },
}

/// A mutable query component to copy back after the call.
struct WriteBack {
    entity: Entity,
    type_id: TypeId,
    offset: usize,
    layout: Layout,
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
) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    // The data goes where the module says (after its stack); pointers
    // passed to the system are relative to that.
    let base = m.instance.global_i32("oxeon_data_base").unwrap_or(0) as usize;
    let mut buf: Vec<u8> = Vec::new();
    let mut args = Vec::new();
    let mut write_backs = Vec::new();

    for param in &system.params {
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
            SystemParam::Res { ty, .. } => {
                return Err(format!("the resource `{ty}` isn't available to mods yet"));
            }
            SystemParam::Commands => {
                // Commands go through the `oxeon` imports; the parameter
                // itself is a placeholder.
                let at = align(&mut buf, 8);
                buf.resize(at + 8, 0);
                args.push(Value::I32((base + at) as i32));
            }
            SystemParam::Query {
                row_size,
                components,
                with,
                without,
            } => {
                let reflect_of = |name: &String| -> Result<(TypeId, ReflectComponent), String> {
                    let type_id = *bindings
                        .components
                        .get(name)
                        .ok_or_else(|| format!("`{name}` isn't exposed to mods"))?;
                    let rc = registry
                        .get_type_data::<ReflectComponent>(type_id)
                        .ok_or_else(|| format!("`{name}` isn't reflected as a component"))?
                        .clone();
                    Ok((type_id, rc))
                };
                let mut parts = Vec::new();
                for c in components {
                    let offset = c.offset as usize;
                    if c.ty == "Entity" {
                        parts.push(Column::Entity { offset });
                        continue;
                    }
                    let (type_id, reflect) = reflect_of(&c.ty)?;
                    let layout = m
                        .layouts
                        .get(&c.ty)
                        .ok_or_else(|| format!("no layout for `{}`", c.ty))?
                        .clone();
                    parts.push(Column::Component {
                        type_id,
                        reflect,
                        layout,
                        mutable: c.mutable,
                        offset,
                    });
                }
                let with: Vec<ReflectComponent> = with
                    .iter()
                    .map(|n| reflect_of(n).map(|r| r.1))
                    .collect::<Result<_, _>>()?;
                let without: Vec<ReflectComponent> = without
                    .iter()
                    .map(|n| reflect_of(n).map(|r| r.1))
                    .collect::<Result<_, _>>()?;
                let mut all = world.query::<Entity>();
                let entities: Vec<Entity> = all
                    .iter(world)
                    .filter(|e| {
                        let e = world.entity(*e);
                        parts.iter().all(|p| match p {
                            Column::Entity { .. } => true,
                            Column::Component { reflect, .. } => reflect.contains(e),
                        }) && with.iter().all(|rc| rc.contains(e))
                            && !without.iter().any(|rc| rc.contains(e))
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
                                type_id,
                                reflect,
                                layout,
                                mutable,
                                offset,
                            } => {
                                let at = rows + i * row_size + offset;
                                let value = reflect
                                    .reflect(world.entity(*entity))
                                    .ok_or("a component disappeared")?;
                                write_fields(
                                    value.as_partial_reflect(),
                                    layout,
                                    &mut buf[at..at + layout.size as usize],
                                )?;
                                if *mutable {
                                    write_backs.push(WriteBack {
                                        entity: *entity,
                                        type_id: *type_id,
                                        offset: at,
                                        layout: layout.clone(),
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
    instance
        .call(&system.name, &args)
        .map_err(|e| e.to_string())?;

    for wb in write_backs {
        let bytes = instance
            .read_memory(base + wb.offset, wb.layout.size as usize)
            .map_err(|e| e.to_string())?;
        let rc = registry
            .get_type_data::<ReflectComponent>(wb.type_id)
            .ok_or("a component type disappeared")?;
        let mut entity = world.entity_mut(wb.entity);
        let mut value = rc
            .reflect_mut(&mut entity)
            .ok_or("a component disappeared")?;
        read_fields(value.as_partial_reflect_mut(), &wb.layout, &bytes)?;
    }
    let calls = instance.take_host_calls();
    apply_commands(world, &registry, bindings, m, calls)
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
            }
            HostCall::Insert {
                entity,
                component,
                bytes,
            } => {
                let name = m
                    .command_components
                    .get(component as usize)
                    .ok_or("a command names an unknown component")?;
                let type_id = *bindings
                    .components
                    .get(name)
                    .ok_or_else(|| format!("`{name}` isn't exposed to mods"))?;
                let layout = m
                    .layouts
                    .get(name)
                    .ok_or_else(|| format!("no layout for `{name}`"))?;
                let registration = registry
                    .get(type_id)
                    .ok_or_else(|| format!("`{name}` isn't registered"))?;
                let rc = registration
                    .data::<ReflectComponent>()
                    .ok_or_else(|| format!("`{name}` isn't reflected as a component"))?;
                let value = component_value(registration.type_info(), layout, &bytes)?;
                // A command for an entity that's gone does nothing, as in Bevy.
                if let Some(e) = resolve(entity, &spawned, world) {
                    rc.insert(
                        &mut world.entity_mut(e),
                        value.as_partial_reflect(),
                        registry,
                    );
                }
            }
            HostCall::Despawn(bits) => {
                if let Some(e) = resolve(bits, &spawned, world) {
                    world.despawn(e);
                }
            }
        }
    }
    Ok(())
}

/// Builds a component from the bytes a mod wrote, laid out as `layout`.
fn component_value(
    info: &'static TypeInfo,
    layout: &Layout,
    bytes: &[u8],
) -> Result<Box<dyn PartialReflect>, String> {
    let field = |f: &oxeon_compiler::FieldLayout| -> Result<Box<dyn PartialReflect>, String> {
        let o = f.offset as usize;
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

/// Serializes a component's fields into `out`, at the layout's offsets.
fn write_fields(value: &dyn PartialReflect, layout: &Layout, out: &mut [u8]) -> Result<(), String> {
    for f in &layout.fields {
        let v = field(value, &f.name)
            .ok_or_else(|| format!("`{}` has no field `{}`", layout.name, f.name))?;
        let o = f.offset as usize;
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
    bytes: &[u8],
) -> Result<(), String> {
    for f in &layout.fields {
        let name = layout.name.clone();
        let v = field_mut(value, &f.name)
            .ok_or_else(|| format!("`{name}` has no field `{}`", f.name))?;
        let o = f.offset as usize;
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
