//! A mod's systems as Bevy systems: each is built at runtime with Bevy's
//! system builders, with the data its parameters name as its access, so
//! Bevy's scheduler runs it in parallel with every system (the game's, other
//! mods', its own mod's) whose data it doesn't conflict with.
//!
//! A call copies its parameters' data into a mod instance, runs, and checks
//! what it changed and the commands it gave before any of it takes effect:
//!
//! - Writes to components and resources are applied at once, as a Rust
//!   system's are. While a system runs, it alone has the components it
//!   writes, and nothing can be spawned or despawned, so a checked write
//!   can't fail.
//! - Commands, messages and log lines go into one Bevy command, applied at
//!   the next sync point. They were checked when the call returned, and a
//!   command for an entity that's gone by then does nothing (as in Bevy),
//!   so they're applied all together.
//!
//! A failed call changes nothing, and the [`ModFailurePolicy`] decides what
//! happens next.

use std::collections::HashMap;
use std::sync::Arc;

use bevy_ecs::change_detection::Tick;
use bevy_ecs::component::ComponentId;
use bevy_ecs::intern::Interned;
use bevy_ecs::prelude::*;
use bevy_ecs::reflect::AppTypeRegistry;
use bevy_ecs::schedule::{ScheduleLabel, SystemSet};
use bevy_ecs::system::{ParamBuilder, QueryParamBuilder, SystemChangeTick};
use bevy_ecs::world::{FilteredEntityMut, FilteredEntityRef};
use bevy_reflect::{PartialReflect, Reflect, TypeRegistry};
use bevy_time::Time;
use oxeon_compiler::layout::{FieldViewMut, LayoutRef, OwnedLayout, Scalar};
use oxeon_compiler::{ENTITY_OBSERVER, OBSERVER, SystemInfo, SystemParam};
use oxeon_runtime::{HostCall, Value};

use crate::bindings::OxeonBindings;
use crate::bridge::{self, LoadedMod, align, read_fields, write_fields};
use crate::components::{ComponentRef, mod_resource};
use crate::editor::EditorHook;
use crate::events::{ModEvent, ModTriggers};
use crate::failures::{CallFailure, ModFailureKind};
use crate::heap::{Heap, Live, Memory, Snapshot};
use crate::messages::{Cursor, MessageFns, ModMessages};
use crate::methods::{self, ModMethod, Snapshots};
use crate::{FailureAction, ModFailure, ModFailurePolicy, ModPanic, ModReport};
use bevy_asset::AssetServer;

/// Every mod system, in whichever schedule it's in: a game orders the
/// mods as a whole against its own systems with it, such as
/// `app.configure_sets(Update, ModSystems.after(Movement))`.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ModSystems;

/// One mod's systems, by the mod's name: removed together when it reloads.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ModSet(pub String);

/// One mod system, by the mod's name and its own: what `before` and
/// `after` between a mod's systems refer to.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ModSystemSet(pub String, pub String);

/// The frame, counted in `First`: a failure ends its mod's frame.
#[derive(Resource, Default)]
pub(crate) struct ModFrame(pub u64);

/// The schedules a mod's systems can be in (other than `Startup`, whose
/// systems run when the mod loads).
pub(crate) fn schedule(name: &str) -> Option<Interned<dyn ScheduleLabel>> {
    use bevy_app::{
        FixedPostUpdate, FixedPreUpdate, FixedUpdate, Last, PostUpdate, PreUpdate, Update,
    };
    Some(match name {
        "PreUpdate" => PreUpdate.intern(),
        "Update" => Update.intern(),
        "PostUpdate" => PostUpdate.intern(),
        "FixedPreUpdate" => FixedPreUpdate.intern(),
        "FixedUpdate" => FixedUpdate.intern(),
        "FixedPostUpdate" => FixedPostUpdate.intern(),
        "Last" => Last.intern(),
        _ => return None,
    })
}

/// One column of a query row.
enum Column {
    Entity {
        offset: usize,
    },
    Component {
        component: ComponentRef,
        layout: OwnedLayout,
        mutable: bool,
        offset: usize,
    },
}

/// How a system parameter's data is found, worked out when the mod loads.
enum Param {
    /// `Res<Time>`.
    Time { layout: Option<OwnedLayout> },
    /// A query's rows, or a resource (its entity's one row, passed as a
    /// pointer to the value).
    Rows {
        query: usize,
        row_size: usize,
        columns: Vec<Column>,
        changed: Vec<ComponentId>,
        added: Vec<ComponentId>,
        resource: Option<String>,
    },
    /// The game's messages: read from its `Messages<M>` resource.
    HostMessages {
        query: usize,
        id: ComponentId,
        fns: MessageFns,
        layout: OwnedLayout,
        row_size: usize,
    },
    /// Messages mods declare.
    ModMessages {
        key: String,
        layout: OwnedLayout,
        row_size: usize,
    },
    /// `On<E>`: the event the observer runs for, passed as a pointer to it.
    Event { layout: OwnedLayout },
    /// `On<Add<T>>` and Bevy's other lifecycle events: the entity they're
    /// about, the event's only field (`Add { entity, .. }` in the mod).
    Lifecycle,
    /// `Commands` and `MessageWriter`: a pointer the system doesn't use.
    Placeholder,
    /// What a closure observer captures: a pointer to a copy of the
    /// observer's [`SystemState::captures`], a closure value of `size`
    /// bytes holding pointers as `heap` says.
    Captures {
        size: usize,
        heap: oxeon_compiler::HeapShape,
    },
    /// The mod's own resource `ty` owning memory (a `String`, a `Vec`):
    /// a pointer to the host's copy, placed in the call's data
    /// ([`crate::captures::Image::place`]). Taken `ResMut`, the value as
    /// the call left it is copied whole again
    /// ([`crate::captures::save_within`]) and kept, if the call checks.
    Kept {
        query: usize,
        id: ComponentId,
        size: usize,
        shape: oxeon_compiler::HeapShape,
        mutable: bool,
        ty: String,
    },
    /// `Local<T>`: a pointer to the system's own value, kept in
    /// [`SystemState::locals`] (by the parameter's index) as a closure
    /// observer's captures are, its first one written by the export
    /// `default`. `drop`, if `T` has an `impl Drop`, drops it in the mod
    /// when the system goes (`captures::drop_locals`).
    Local {
        size: usize,
        heap: oxeon_compiler::HeapShape,
        default: String,
        drop: Option<String>,
    },
    /// What the game can't give it: the call fails, saying why.
    Missing(String),
}

/// The access one of a system's queries needs.
#[derive(Default, Clone)]
struct QuerySpec {
    reads: Vec<ComponentId>,
    writes: Vec<ComponentId>,
    with: Vec<ComponentId>,
    without: Vec<ComponentId>,
    /// Other mods' entities aren't this one's to see: `Without<Owned>` or
    /// `With<its marker>` (`crate::reach`).
    owned: Option<(ComponentId, ComponentId)>,
}

/// The first two of a system's queries that Bevy refuses together, as
/// its access check does: one changes a component the other reads or
/// changes, and no `With`/`Without` keeps them apart. One query refusing
/// itself (a component read and changed) is `(i, i)`.
fn conflicting(specs: &[QuerySpec]) -> Option<(usize, usize)> {
    let touches = |x: &QuerySpec, y: &QuerySpec| {
        x.writes
            .iter()
            .any(|id| y.writes.contains(id) || y.reads.contains(id))
    };
    for (j, b) in specs.iter().enumerate() {
        let itself = b
            .writes
            .iter()
            .enumerate()
            .any(|(k, id)| b.reads.contains(id) || b.writes[..k].contains(id));
        if itself {
            return Some((j, j));
        }
        for (i, a) in specs[..j].iter().enumerate() {
            let disjoint = a.with.iter().any(|id| b.without.contains(id))
                || b.with.iter().any(|id| a.without.contains(id));
            if (touches(a, b) || touches(b, a)) && !disjoint {
                return Some((i, j));
            }
        }
    }
    None
}

/// A mutable component (or resource) to copy back after the call, if the
/// system changed it.
/// Unchanged values aren't written back, so they aren't marked as changed:
/// the call's data before it ran is still in the buffer it was copied from.
struct WriteBack {
    query: usize,
    entity: Entity,
    /// Its parameter (`Param::Rows`), and its column there.
    param: usize,
    column: usize,
    offset: usize,
}

impl WriteBack {
    /// Its component and layout, from the system's parameters.
    fn column<'p>(&self, params: &'p [Param]) -> (&'p ComponentRef, LayoutRef<'p>) {
        match &params[self.param] {
            Param::Rows { columns, .. } => match &columns[self.column] {
                Column::Component {
                    component, layout, ..
                } => (component, layout.get()),
                Column::Entity { .. } => unreachable!("a write-back's column is a component"),
            },
            _ => unreachable!("a write-back's parameter is a query"),
        }
    }
}

/// What a call's end writes, its closure's captures and its `Local`s
/// (by parameter), once every check passed.
type Checked<'a> = (
    Vec<Write<'a>>,
    Option<crate::captures::Image>,
    Vec<(usize, crate::captures::Image)>,
);

/// A checked write, ready to apply.
enum Write<'a> {
    /// The game's component: its changed bytes, read into it in place.
    Host {
        query: usize,
        entity: Entity,
        reflect: &'a bevy_ecs::reflect::ReflectComponent,
        layout: LayoutRef<'a>,
        bytes: Vec<u8>,
        /// Its `String`s and `Vec`s (and enums holding them), built as the
        /// game's types (see `bridge::patches`).
        patches: Vec<Box<dyn bevy_reflect::Reflect>>,
    },
    Mod {
        query: usize,
        entity: Entity,
        id: ComponentId,
        bytes: Vec<u8>,
    },
    /// A resource of the mod's owning memory: its new value.
    Kept {
        query: usize,
        entity: Entity,
        id: ComponentId,
        image: crate::captures::Image,
    },
    /// A component of the mod's owning memory: its new value (its room
    /// counted already).
    Owned {
        query: usize,
        entity: Entity,
        id: ComponentId,
        image: crate::captures::Image,
    },
}

/// The component `name`, registered so it has an id.
pub(crate) fn registered(
    world: &mut World,
    registry: &TypeRegistry,
    bindings: &OxeonBindings,
    m: &LoadedMod,
    name: &str,
) -> Result<(ComponentRef, ComponentId), String> {
    let component = ComponentRef::resolve(world, registry, bindings, &m.path, &m.layouts, name)?;
    Ok(match component {
        ComponentRef::Host {
            type_id,
            reflect,
            id,
        } => {
            let id = id.unwrap_or_else(|| reflect.register_component(world));
            (
                ComponentRef::Host {
                    type_id,
                    reflect,
                    id: Some(id),
                },
                id,
            )
        }
        ComponentRef::Mod { id, size, owned } => (ComponentRef::Mod { id, size, owned }, id),
    })
}

/// Works out where each of `system`'s parameters gets its data, and the
/// queries that reach it.
fn plan(
    world: &mut World,
    registry: &TypeRegistry,
    bindings: &OxeonBindings,
    m: &LoadedMod,
    system: &SystemInfo,
) -> (Vec<Param>, Vec<QuerySpec>, Vec<Receiver>) {
    let mut params = Vec::new();
    let mut queries: Vec<QuerySpec> = Vec::new();
    let mut receivers: Vec<Receiver> = Vec::new();
    let layout = |ty: &str| m.layout(ty).map(LayoutRef::to_owned);
    // Bevy's own entities (resources', observers', windows'), which no
    // mod query lists.
    let engine = crate::reach::register_engine_components(world, registry);
    // The resources whose methods the mod calls (one of each).
    let mut with_methods: HashMap<&str, &Arc<ModMethod>> = HashMap::new();
    for r in m.methods.iter() {
        with_methods
            .entry(r.method.receiver.as_str())
            .or_insert(&r.method);
    }
    for (index, param) in system.params.iter().enumerate() {
        let planned = (|| -> Result<Param, String> {
            Ok(match param {
                // As Bevy has it: `On<E>` is an observer's input, first.
                SystemParam::On { ty, .. }
                    if !matches!(system.schedule.as_deref(), Some(OBSERVER | ENTITY_OBSERVER)) =>
                {
                    return Err(format!(
                        "`On<{ty}>` is an observer's parameter: add `{0}` with `app.add_observer({0})`",
                        system.name
                    ));
                }
                SystemParam::Captures { .. } if index != 0 => {
                    return Err("a closure's captures go first".to_owned());
                }
                // A closure observer's captures, before its `On<E>`.
                SystemParam::Captures { size, heap, .. }
                    if system.schedule.as_deref() == Some(ENTITY_OBSERVER) =>
                {
                    Param::Captures {
                        size: *size as usize,
                        heap: heap.clone(),
                    }
                }
                SystemParam::Captures { .. } if system.schedule.as_deref() == Some(OBSERVER) => {
                    return Err("an observer `add_observer` adds isn't a closure".to_owned());
                }
                // A closure system's (`app.add_systems(Update, move ||
                // ..)`): kept as its `Local`s are, from the value `plugin`
                // gave (`Runner::new`), so no export starts them.
                SystemParam::Captures { size, heap, drop } => Param::Local {
                    size: *size as usize,
                    heap: heap.clone(),
                    default: String::new(),
                    drop: drop.clone(),
                },
                SystemParam::On { ty, .. }
                    if index
                        != usize::from(matches!(
                            system.params.first(),
                            Some(SystemParam::Captures { .. })
                        )) =>
                {
                    return Err(format!(
                        "an observer takes `On<{ty}>` as its first parameter"
                    ));
                }
                SystemParam::On {
                    lifecycle: true, ..
                } => Param::Lifecycle,
                SystemParam::Local {
                    size,
                    heap,
                    default,
                    drop,
                } => Param::Local {
                    size: *size as usize,
                    heap: heap.clone(),
                    default: default.clone(),
                    drop: drop.clone(),
                },
                SystemParam::On { ty, .. } => Param::Event {
                    layout: layout(ty)?,
                },
                // A resource of the game's with methods, not exposed as
                // data: read for the copy its methods run on.
                SystemParam::Res { ty, .. }
                    if !bindings.components.contains_key(ty)
                        && let Some(method) = with_methods.get(ty.as_str()) =>
                {
                    let id = (method.component_id)(world);
                    queries.push(QuerySpec {
                        reads: vec![id],
                        with: vec![id],
                        ..Default::default()
                    });
                    receivers.push(Receiver {
                        query: queries.len() - 1,
                        method: Arc::clone(method),
                        mutable: false,
                    });
                    Param::Placeholder
                }
                // Bevy's `AssetServer`: its `load` is a host call, so the
                // mod gets nothing for it.
                SystemParam::Res { ty, .. }
                    if ty == "AssetServer" && !bindings.components.contains_key(ty) =>
                {
                    Param::Placeholder
                }
                SystemParam::Res { ty, .. } if ty == "Time" => Param::Time {
                    layout: m.layouts.get("Time").map(LayoutRef::to_owned),
                },
                SystemParam::Res { ty, mutable } if !bindings.components.contains_key(ty) => {
                    // One the mod declares.
                    let r = mod_resource(world, &m.path, ty).ok_or_else(|| {
                        format!(
                            "the mod's resource `{ty}` hasn't been added: add `app.init_resource::<{ty}>()` or `app.insert_resource({ty} {{ .. }})` to `plugin`"
                        )
                    })?;
                    let (id, size) = (r.id, r.size);
                    // Found by name. A reload moves it to the new layout
                    // (`reflect::register`), so this only guards the
                    // copies below against a mismatch that slipped past.
                    let layout = layout(ty)?;
                    if size != layout.get().size() {
                        return Err(format!(
                            "the resource `{ty}` was added by an earlier version of the mod, with a different layout: add it again in `plugin` (`app.init_resource::<{ty}>()` or `app.insert_resource(..)`)"
                        ));
                    }
                    let mut spec = QuerySpec {
                        with: vec![id],
                        ..Default::default()
                    };
                    if *mutable {
                        spec.writes.push(id);
                    } else {
                        spec.reads.push(id);
                    }
                    queries.push(spec);
                    if layout.get().has_heap() {
                        // Kept by the host as a copy with what it owns.
                        if !world
                            .get_resource::<crate::components::ModComponents>()
                            .is_some_and(|c| c.is_kept(id))
                        {
                            return Err(format!(
                                "the resource `{ty}` was added by an earlier version of the mod, with a different layout: add it again in `plugin` (`app.init_resource::<{ty}>()` or `app.insert_resource(..)`)"
                            ));
                        }
                        let shape = crate::captures::layout_shape(layout.get());
                        Param::Kept {
                            query: queries.len() - 1,
                            id,
                            size,
                            shape,
                            mutable: *mutable,
                            ty: ty.clone(),
                        }
                    } else {
                        // A kept one holds an `Image`, not the value's
                        // bytes: never copied as plain bytes.
                        if world
                            .get_resource::<crate::components::ModComponents>()
                            .is_some_and(|c| c.is_kept(id))
                        {
                            return Err(format!(
                                "the resource `{ty}` was added by an earlier version of the mod, with a different layout: add it again in `plugin` (`app.init_resource::<{ty}>()` or `app.insert_resource(..)`)"
                            ));
                        }
                        Param::Rows {
                            query: queries.len() - 1,
                            row_size: size,
                            columns: vec![Column::Component {
                                component: ComponentRef::Mod {
                                    id,
                                    size,
                                    owned: None,
                                },
                                layout,
                                mutable: *mutable,
                                offset: 0,
                            }],
                            changed: Vec::new(),
                            added: Vec::new(),
                            resource: Some(ty.clone()),
                        }
                    }
                }
                SystemParam::Res { ty, mutable } => {
                    // The game's resources are components on their own
                    // entities, exposed like components.
                    let (component, id) = registered(world, registry, bindings, m, ty)
                        .map_err(|_| format!("the resource `{ty}` isn't exposed to mods"))?;
                    // Only a resource: `Res<T>` of an exposed component
                    // (tampered metadata, as code generation refuses it)
                    // would otherwise reach every entity with it, the
                    // host's and other mods' included, with none of a
                    // query's filters.
                    if let ComponentRef::Host { type_id, .. } = &component
                        && registry
                            .get_type_data::<bevy_ecs::reflect::ReflectResource>(*type_id)
                            .is_none()
                    {
                        return Err(format!(
                            "`{ty}` is one of the game's components, not a resource: `Res<{ty}>` can't take it (query it with `Query<&{ty}>`)"
                        ));
                    }
                    let layout = layout(ty)?;
                    // As Bevy's own `Res<T>`: the resource's entity only.
                    let mut spec = QuerySpec {
                        with: vec![id, bevy_ecs::resource::IS_RESOURCE],
                        ..Default::default()
                    };
                    if *mutable {
                        spec.writes.push(id);
                    } else {
                        spec.reads.push(id);
                    }
                    queries.push(spec);
                    Param::Rows {
                        query: queries.len() - 1,
                        row_size: layout.get().size(),
                        columns: vec![Column::Component {
                            component,
                            layout,
                            mutable: *mutable,
                            offset: 0,
                        }],
                        changed: Vec::new(),
                        added: Vec::new(),
                        resource: Some(ty.clone()),
                    }
                }
                SystemParam::Messages { ty, row_size } => {
                    let layout = layout(ty)?;
                    if layout.get().size() > *row_size as usize {
                        return Err(format!("`{ty}`'s messages are larger than their rows"));
                    }
                    match (m.message_fns.get(ty), bindings.messages.contains_key(ty)) {
                        (Some(fns), true) => {
                            let id = (fns.resource)(world)
                                .ok_or_else(|| format!("the game hasn't added `{ty}` messages"))?;
                            queries.push(QuerySpec {
                                reads: vec![id],
                                with: vec![id],
                                ..Default::default()
                            });
                            Param::HostMessages {
                                query: queries.len() - 1,
                                id,
                                fns: *fns,
                                layout,
                                row_size: *row_size as usize,
                            }
                        }
                        _ => Param::ModMessages {
                            key: ModMessages::key(ty, layout.get()),
                            layout,
                            row_size: *row_size as usize,
                        },
                    }
                }
                SystemParam::Commands | SystemParam::MessageWriter { .. } => Param::Placeholder,
                SystemParam::Query {
                    row_size,
                    components,
                    with,
                    without,
                    changed,
                    added,
                } => {
                    let mut spec = QuerySpec::default();
                    let mut columns = Vec::new();
                    for c in components {
                        let offset = c.offset as usize;
                        // Each column within the row, so copying it can't
                        // reach past the rows the call's data holds.
                        let size = if c.ty == "Entity" {
                            8
                        } else {
                            m.layout(&c.ty)?.size()
                        };
                        if offset + size > *row_size as usize {
                            return Err(format!("the query reads `{}` past its rows", c.ty));
                        }
                        if c.ty == "Entity" {
                            columns.push(Column::Entity { offset });
                            continue;
                        }
                        let (component, id) = registered(world, registry, bindings, m, &c.ty)?;
                        // As rustc refuses `&mut` of an immutable component
                        // (`ChildOf`): Bevy can't change one in place.
                        if c.mutable
                            && world
                                .components()
                                .get_info(id)
                                .is_some_and(|info| !info.mutable())
                        {
                            return Err(format!(
                                "`{}` is immutable: a query can't take `&mut {}` (insert a new one instead)",
                                c.ty, c.ty
                            ));
                        }
                        spec.with.push(id);
                        if c.mutable {
                            spec.writes.push(id);
                        } else {
                            spec.reads.push(id);
                        }
                        columns.push(Column::Component {
                            component,
                            layout: layout(&c.ty)?,
                            mutable: c.mutable,
                            offset,
                        });
                    }
                    let mut ids = |names: &Vec<String>| -> Result<Vec<ComponentId>, String> {
                        names
                            .iter()
                            .map(|n| registered(world, registry, bindings, m, n).map(|(_, id)| id))
                            .collect()
                    };
                    spec.with.extend(ids(with)?);
                    spec.without.extend(ids(without)?);
                    // `Changed<T>`/`Added<T>` read `T`'s change ticks.
                    let changed = ids(changed)?;
                    let added = ids(added)?;
                    // The host's own entities aren't the mod's to see.
                    spec.without
                        .extend(world.components().component_id::<crate::HiddenFromMods>());
                    // Nor Bevy's (resources', observers', windows').
                    spec.without.extend(engine.iter().copied());
                    // Nor other mods' (their panels): one archetype filter.
                    spec.owned = crate::reach::query_filter(world, &m.path);
                    for id in changed.iter().chain(&added) {
                        spec.with.push(*id);
                        if !spec.writes.contains(id) {
                            spec.reads.push(*id);
                        }
                    }
                    queries.push(spec);
                    Param::Rows {
                        query: queries.len() - 1,
                        row_size: *row_size as usize,
                        columns,
                        changed,
                        added,
                        resource: None,
                    }
                }
            })
        })();
        // One exposed as data too: its query gives the copy. Taken by
        // `ResMut`, the mod may change it before calling a method, which
        // would then see it as it was: such a call fails, saying so.
        if let (SystemParam::Res { ty, mutable }, Ok(Param::Rows { query, .. })) = (param, &planned)
            && let Some(method) = with_methods.get(ty.as_str())
        {
            receivers.push(Receiver {
                query: *query,
                method: Arc::clone(method),
                mutable: *mutable,
            });
        }
        params.push(planned.unwrap_or_else(Param::Missing));
    }
    (params, queries, receivers)
}

/// A resource the system takes whose methods the mod calls: the query
/// that reaches it, and one of its methods (for its copy).
struct Receiver {
    query: usize,
    method: Arc<ModMethod>,
    /// Exposed as data and taken by `ResMut`: its methods can't be called.
    mutable: bool,
}

/// What a system keeps between its runs.
#[derive(Default)]
struct SystemState {
    /// Each message reader's position in the game's messages, by
    /// parameter.
    cursors: HashMap<usize, Cursor>,
    /// Each message reader's last seen mod message, by parameter.
    seen: HashMap<usize, u64>,
    /// The copies of the resources the mod's methods run on, by receiver,
    /// and when each resource last changed: kept until it changes.
    snapshots: HashMap<usize, (Tick, methods::Snapshot)>,
    /// What stands in for the editor's core while a call has it
    /// (`crate::editor`).
    editor_spare: crate::editor::Spare,
    /// A closure observer's copy of what it captures (its closure value,
    /// with what it owns): passed to each call, and kept as the call left
    /// it. Dropped with the observer.
    captures: Option<crate::captures::Kept>,
    /// Its `Local`s.
    locals: Locals,
}

/// A system's `Local`s, by parameter, as the host keeps them between
/// calls (from the first, which starts them from `T::default()`; a
/// reload makes the system anew, so they start again), counted with the
/// mod's resources ([`crate::components::KeptBytes`]) until the system
/// goes.
/// Those with an `impl Drop` are dropped in the mod when the system goes
/// (its mod unloaded or reloaded: `captures::drop_locals`, or Bevy
/// dropping the system), as Bevy drops a system's state.
#[derive(Default)]
struct Locals {
    /// Shared with the mod's list (`LoadedMod::locals`) when one has an
    /// `impl Drop`.
    values: Arc<std::sync::Mutex<crate::captures::LocalSet>>,
    /// Each droppable one's parameter and export, in parameter order.
    drops: Arc<[(usize, String)]>,
    /// Why a closure system's captures weren't kept, if they weren't.
    missing: Option<String>,
    /// The mod, and the system's number among all systems (what its
    /// `Local`s are counted under).
    owner: Option<(Arc<LoadedMod>, u64)>,
}

impl Locals {
    fn lock(&self) -> std::sync::MutexGuard<'_, crate::captures::LocalSet> {
        self.values.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Locals {
    fn drop(&mut self) {
        if let Some((m, runner)) = &self.owner {
            let mut set = self.lock();
            // (Those with an `impl Drop` not dropped yet: in the mod,
            // with its other drops.)
            if !set.gone && !self.drops.is_empty() {
                crate::captures::queue_local_drops(m, *runner, &self.drops, &mut set);
            }
            m.kept_bytes.forget(
                set.values
                    .keys()
                    .map(|&p| crate::components::KeptBytes::local_name(*runner, p)),
            );
            // Those without one go with the system, their `Arc`s too.
            let in_call = set.in_call;
            for (_, image) in set.values.drain() {
                if in_call {
                    m.arcs.let_go_lent(image);
                } else {
                    m.arcs.let_go(&image);
                }
            }
        }
    }
}

/// One call of a system, with what Bevy gave it.
struct Call<'a, 'w, 's, 'q, 'r> {
    m: &'a LoadedMod,
    system: &'a SystemInfo,
    params: &'a [Param],
    receivers: &'a [Receiver],
    state: &'a mut SystemState,
    ticks: &'a SystemChangeTick,
    queries: &'a mut [Query<'w, 's, FilteredEntityMut<'q, 'r>>],
    time: Option<&'a Time>,
    mod_messages: Option<&'a ModMessages>,
    registry: &'a TypeRegistry,
    assets: Option<&'a AssetServer>,
    /// An observer's event.
    event: Option<Fired<'a>>,
    frame: u64,
    /// The count of mods' triggers, and how deep in them it runs.
    triggers: Option<(&'a ModTriggers, u32)>,
    /// Where the editor's calls go, for a plugin that makes them.
    editor: Option<(usize, EditorHook)>,
}

/// A component's bytes, from a mod component.
fn mod_bytes(entity: &FilteredEntityRef, id: ComponentId, size: usize) -> Option<Vec<u8>> {
    let ptr = entity.get_by_id(id)?;
    // SAFETY: `size` is the size of the layout the component was
    // registered with (`mod_component` matches name and layout; a mod
    // resource keeps the size it was added with), so it holds at least
    // `size` bytes, all initialized: they're only ever written from
    // initialized buffers.
    Some(unsafe { std::slice::from_raw_parts(ptr.as_ptr(), size) }.to_vec())
}

/// Why a call failed, and what it logged before.
type Failed = (CallFailure, Vec<HostCall>);

/// What a call ran into: its commands and log lines, checked.
type Ran = Result<(Vec<HostCall>, Snapshot), Failed>;

/// The future of an editor plugin's call that waits on the machine
/// (`ModInstance::into_call`): polled once a frame, in its system's own
/// slot, until it gives the instance back with the call's result.
type CallFuture = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = (
                    oxeon_runtime::ModInstance,
                    Result<Vec<Value>, oxeon_runtime::RuntimeError>,
                ),
            > + Send,
    >,
>;

/// A call made ready: its data in the instance, and what its end needs
/// to check and copy back. Owned, so a call waiting on the machine keeps
/// it from one frame to another.
struct Prepared {
    base: usize,
    /// The call's data, as it was before it ran.
    buf: Vec<u8>,
    args: Vec<Value>,
    write_backs: Vec<WriteBack>,
    /// Where a closure observer's captures are in the call's data, and
    /// their parameter.
    captures_at: Option<(usize, usize)>,
    /// The resources owning memory it takes `ResMut`, as placed: where,
    /// their parameter, and their entity.
    kept_at: Vec<(usize, usize, Entity)>,
    /// Where its `Local`s are in the call's data, and their parameter.
    locals_at: Vec<(usize, usize)>,
    /// Its hold on the mod's `Arc`s, if its captures or `Local`s may
    /// hold one: from placing them until they're saved back.
    arcs: Option<crate::captures::ArcCall>,
    fuel: u64,
    budget: u64,
    limit: usize,
    /// The frame and the tick it started in: what it copies back must
    /// not have changed since.
    frame: u64,
    started: Tick,
    /// Whether the editor delivered its events when it started (an
    /// observer of them): each later poll is answered as then
    /// ([`crate::editor::EditorHost::delivering`]).
    delivering: Option<bool>,
}

/// A call waiting on the machine between frames, and what its end
/// needs. Dropped before then (the plugin unloaded, the system gone),
/// the call goes with it (`Suspended`).
struct Pending {
    call: Suspended,
    prepared: Prepared,
    /// Where the editor's core is lent to it for each poll.
    door: oxeon_runtime::EditorDoor,
    /// What it writes, shown to other mods' systems until it ends.
    _writes: PendingWrite,
    /// When it may wait until, all frames together (`PluginBounds::
    /// call_wait`): dropped then, it fails with `TimedOut`.
    ends: Option<std::time::Instant>,
    /// Marks the system's `Local`s as lent to it while it waits.
    _in_call: InCall,
    /// How deep in mods' triggers it started: its end counts its triggers
    /// there, and applies its commands one deeper, whichever frame it
    /// ends in.
    depth: u32,
}

/// A waiting call's hold on its system's `Local`s
/// ([`crate::captures::LocalSet::in_call`]), let go with the call.
struct InCall(Arc<std::sync::Mutex<crate::captures::LocalSet>>);

impl InCall {
    fn new(values: &Arc<std::sync::Mutex<crate::captures::LocalSet>>) -> InCall {
        values.lock().unwrap_or_else(|e| e.into_inner()).in_call = true;
        InCall(values.clone())
    }
}

impl Drop for InCall {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).in_call = false;
    }
}

/// How long a call of `m`'s may stay suspended across frames, its waits
/// together ([`oxeon_runtime::PluginBounds::call_wait`]): `None` for a mod
/// that isn't an editor plugin with the machine's grants.
fn call_wait(m: &LoadedMod) -> Option<std::time::Duration> {
    m.os.as_ref()?.plugin.as_ref().map(|b| b.call_wait)
}

/// The components calls waiting on the machine write back when they
/// end, by mod: another mod's system writing one of them doesn't run
/// meanwhile, so the waiting call's write isn't refused for it (see
/// [`Call::stale`]). With them, the systems' calls waiting with a bound
/// ([`WaitingSystems`]: one resource, so a game gets no extra entity).
#[derive(Resource, Clone, Default)]
pub(crate) struct PendingWrites(Arc<std::sync::Mutex<Vec<WaitingWrites>>>, WaitingSystems);

/// The editor's core as lent to a plugin's calls.
type Lent = Option<Box<dyn oxeon_runtime::EditorCall>>;

/// One waiting call's writes: its id, its mod, the components.
type WaitingWrites = (u64, String, Vec<ComponentId>);

/// One call's entry in [`PendingWrites`], taken out when dropped.
struct PendingWrite(PendingWrites, u64);

impl Drop for PendingWrite {
    fn drop(&mut self) {
        let mut all = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|(id, ..)| *id != self.1);
    }
}

impl PendingWrites {
    fn add(&self, path: &str, writes: Vec<ComponentId>) -> PendingWrite {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.push((id, path.to_owned(), writes));
        PendingWrite(self.clone(), id)
    }

    /// Another mod's call waiting on the machine writes one of `writes`.
    fn conflicts(&self, path: &str, writes: &[ComponentId]) -> bool {
        let all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.iter()
            .any(|(_, p, w)| p != path && w.iter().any(|id| writes.contains(id)))
    }
}

/// Starts the `Local`s of a system's first call (none of `locals` yet):
/// for each, calls its export writing `T::default()` in `instance`, out
/// of the frame's fuel, and keeps the value it wrote with what it owns,
/// counted with the mod's resources. A failure (a `Default` that
/// panics) fails the call, and the next starts them again.
fn start_locals(
    m: &LoadedMod,
    params: &[Param],
    locals: &mut Locals,
    instance: &mut oxeon_runtime::ModInstance,
    frame: u64,
    registry: &TypeRegistry,
    mut arcs: Option<&mut crate::captures::ArcCall>,
) -> Result<(), Failed> {
    let host = |e: String| (CallFailure::from(e), Vec::new());
    let Some((_, runner)) = &locals.owner else {
        return Ok(());
    };
    let runner = *runner;
    // One step budget for all the walks of the `Local`s it starts, and of
    // the `Arc` blocks they hold.
    let _walks = crate::captures::CallWalks::begin(crate::components::KeptBytes::cap(
        m.runtime.config().max_memory_bytes,
    ));
    for (index, param) in params.iter().enumerate() {
        let Param::Local {
            size,
            heap,
            default,
            ..
        } = param
        else {
            continue;
        };
        if locals.lock().values.contains_key(&index) {
            continue;
        }
        if locals.lock().gone {
            return Err(host("its mod was unloaded".into()));
        }
        // A closure system's captures, which `plugin` gives.
        if default.is_empty() {
            return Err(host(format!(
                "the closure's captures weren't kept: {}",
                locals
                    .missing
                    .as_deref()
                    .unwrap_or("its `add_systems` didn't run in `plugin`")
            )));
        }
        let limit = m.runtime.config().max_memory_bytes;
        let base = bridge::data_base(instance, limit).map_err(host)?;
        if base.checked_add(*size).is_none_or(|end| end > limit) {
            return Err(host("a `Local` is larger than the mod's memory".into()));
        }
        let budget = instance.fuel_budget();
        let fuel = m.draw_fuel(frame, budget);
        if fuel == 0 {
            return Err(frame_out(m, Vec::new()));
        }
        instance
            .refuel_with(fuel)
            .map_err(|e| host(e.to_string()))?;
        instance.take_host_calls();
        // The value goes at the data's start, what it owns after it.
        instance.reset_heap(((base + size).div_ceil(8) * 8) as i32);
        let result = instance.call(default, &[Value::I32(base as i32)]);
        m.return_fuel(frame, instance.remaining_fuel().min(fuel));
        let calls = instance.take_host_calls();
        if let Err(e) = result {
            if matches!(e, oxeon_runtime::RuntimeError::OutOfFuel) && fuel < budget {
                return Err(frame_out(m, calls));
            }
            return Err((bridge::failure(m, &e, &calls), calls));
        }
        let cap = crate::components::KeptBytes::cap(limit);
        let mut mem = Live::new(instance, limit, &m.handles, registry);
        let too_much = || crate::components::KeptBytes::too_much(cap);
        let image = (|| {
            let root = mem.read(base as u32, *size)?;
            crate::captures::save_kept(heap, root, &mut mem, cap, &too_much, arcs.as_deref_mut())
        })()
        .map_err(host)?;
        let name = crate::components::KeptBytes::local_name(runner, index);
        let mut rooms = vec![(name, image.room())];
        // The `Arc`s it holds (an `Arc<T>`'s `Default`), kept with it.
        if let Some(arcs) = arcs.as_deref_mut().filter(|_| !image.arcs.is_empty()) {
            let room = arcs.read_blocks(&mut mem, cap, &too_much).map_err(host)?;
            rooms.push((arcs.room_name(), room));
        }
        // (Counted from here on: `Locals`' drop forgets it.)
        let _ = m.kept_bytes.set(&rooms, cap).map_err(host)?;
        if let Some(arcs) = arcs.as_deref_mut() {
            arcs.commit(&[&image.arcs], &[]);
        }
        locals.lock().values.insert(index, image);
    }
    Ok(())
}

/// The failure of a call that ran out of the mod's fuel for the frame.
fn frame_out(m: &LoadedMod, calls: Vec<HostCall>) -> Failed {
    let per_frame = m.fuel_per_frame.unwrap_or(0);
    (
        CallFailure {
            kind: ModFailureKind::OutOfFuel,
            message: format!(
                "the mod used up its fuel for this frame ({per_frame}, `OxeonPlugin::fuel_per_frame`)"
            ),
        },
        calls,
    )
}

/// [`EditorCall`](oxeon_runtime::EditorCall) for what the editor lends a
/// call, boxed.
struct Boxed(Box<dyn oxeon_runtime::EditorCall>);

impl oxeon_runtime::EditorCall for Boxed {
    fn call(&mut self, request: &[u8]) -> Vec<u8> {
        self.0.call(request)
    }
}

impl Call<'_, '_, '_, '_, '_> {
    /// Makes the call ready in `instance`: its data, fuel, heap and
    /// methods.
    fn prepare(&mut self, instance: &mut oxeon_runtime::ModInstance) -> Result<Prepared, Failed> {
        let (m, params, receivers, ticks, time, mod_messages, registry, event, frame) = (
            self.m,
            self.params,
            self.receivers,
            self.ticks,
            self.time,
            self.mod_messages,
            self.registry,
            self.event,
            self.frame,
        );
        let state = &mut *self.state;
        let queries = &mut *self.queries;
        let host = |e: String| (CallFailure::from(e), Vec::new());
        // The data goes where the module says (after its stack); pointers
        // passed to the system are relative to that.
        // What the call's data may take: no more than the mod's memory.
        let limit = m.runtime.config().max_memory_bytes;
        let base = bridge::data_base(instance, limit).map_err(host)?;
        let mut buf: Vec<u8> = Vec::new();
        let mut args = Vec::new();
        let mut write_backs = Vec::new();
        // Where a closure observer's captures are in the call's data.
        let mut captures_at = None;
        // The resources owning memory it takes `ResMut`, as placed.
        let mut kept_at = Vec::new();
        // Its `Local`s, as placed: the first call starts them.
        let mut locals_at = Vec::new();
        // Its captures and `Local`s holding `Arc`s: the mod's other calls
        // holding them wait until this one saved them back.
        let holds_arcs = params.iter().any(|p| match p {
            Param::Captures { heap, .. } | Param::Local { heap, .. } => heap.holds_arc(),
            _ => false,
        });
        let mut arcs = if holds_arcs {
            Some(m.arcs.enter().map_err(host)?)
        } else {
            None
        };
        start_locals(
            m,
            params,
            &mut state.locals,
            instance,
            frame,
            registry,
            arcs.as_mut(),
        )?;
        let (last_run, this_run) = (ticks.last_run(), ticks.this_run());

        for (index, param) in params.iter().enumerate() {
            match param {
                Param::Missing(why) => return Err(host(why.clone())),
                Param::Time { layout } => {
                    let time = time.ok_or_else(|| {
                        host("the game has no `Time` resource (add Bevy's `TimePlugin`)".into())
                    })?;
                    let layout = layout
                        .as_ref()
                        .ok_or_else(|| host("the mod has no `Time` layout".into()))?
                        .get();
                    let (delta, elapsed) = (time.delta_secs(), time.elapsed_secs());
                    let at = align(&mut buf, 8);
                    buf.resize(at + layout.size(), 0);
                    let mut out = layout.view_mut(&mut buf[at..]).expect("sized above");
                    for field in layout.fields() {
                        let value = match field.name() {
                            "delta" => delta,
                            "elapsed" => elapsed,
                            _ => 0.0,
                        };
                        if let FieldViewMut::Scalar(Scalar::F32, b) = out.field(field) {
                            b.copy_from_slice(&value.to_le_bytes());
                        }
                    }
                    args.push(Value::I32((base + at) as i32));
                }
                Param::Event { layout } => {
                    let layout = layout.get();
                    let at = match event {
                        Some(Fired::Event(event)) => {
                            let mut bytes = vec![0; layout.size()];
                            let mut out = layout.view_mut(&mut bytes).expect("its size");
                            let mut heap =
                                Heap::new(&mut buf, base, limit).with_handles(&m.handles, registry);
                            write_fields(event, &mut out, &mut heap).map_err(host)?;
                            let at = align(&mut buf, layout.align().max(1));
                            if at + bytes.len() > limit {
                                return Err(host(
                                    "the event is larger than the mod's memory".into(),
                                ));
                            }
                            buf.extend_from_slice(&bytes);
                            at
                        }
                        // In its place, what it owns after it.
                        Some(Fired::Own(sent)) => {
                            let at = align(&mut buf, layout.align().clamp(1, 8));
                            if at + layout.size() > limit {
                                return Err(host(
                                    "the event is larger than the mod's memory".into(),
                                ));
                            }
                            buf.resize(at + layout.size(), 0);
                            sent.place(&mut buf, at, layout.size(), base, limit)
                                .map_err(host)?;
                            at
                        }
                        _ => return Err(host("an observer called without its event".into())),
                    };
                    args.push(Value::I32((base + at) as i32));
                }
                Param::Lifecycle => {
                    let Some(Fired::Lifecycle(entity)) = event else {
                        return Err(host("an observer called without its entity".into()));
                    };
                    let at = align(&mut buf, 8);
                    if at + 8 > limit {
                        return Err(host("the event is larger than the mod's memory".into()));
                    }
                    buf.extend_from_slice(&entity.to_bits().to_le_bytes());
                    args.push(Value::I32((base + at) as i32));
                }
                Param::Placeholder => {
                    let at = align(&mut buf, 8);
                    buf.resize(at + 8, 0);
                    args.push(Value::I32((base + at) as i32));
                }
                Param::Captures { size, heap } => {
                    // (The `observe` that made the observer gave its
                    // closure value's bytes: checked against the
                    // closure's size there.)
                    let image = state.captures.as_ref().map(|k| &k.image);
                    let bytes = image.map_or(0, |i| i.bytes.len());
                    if bytes < *size || (heap.is_plain() && bytes != *size) {
                        return Err(host(format!(
                            "the observer keeps {bytes} bytes of captures, but its closure takes {size}"
                        )));
                    }
                    let at = align(&mut buf, 8);
                    if at + bytes > limit {
                        return Err(host("the captures are larger than the mod's memory".into()));
                    }
                    if let Some(image) = image {
                        match &mut arcs {
                            Some(arcs) => arcs.place(image, &mut buf, base),
                            None => image.place(&mut buf, base),
                        }
                        .map_err(host)?;
                    }
                    captures_at = Some((at, index));
                    args.push(Value::I32((base + at) as i32));
                }
                Param::Local { size, heap, .. } => {
                    let set = state.locals.lock();
                    let image = set
                        .values
                        .get(&index)
                        .ok_or_else(|| host("a `Local` that wasn't started".into()))?;
                    let bytes = image.bytes.len();
                    if bytes < *size || (heap.is_plain() && bytes != *size) {
                        return Err(host(format!(
                            "the system keeps {bytes} bytes for a `Local` of {size}"
                        )));
                    }
                    let at = align(&mut buf, 8);
                    if at + bytes > limit {
                        return Err(host("a `Local` is larger than the mod's memory".into()));
                    }
                    match &mut arcs {
                        Some(arcs) => arcs.place(image, &mut buf, base),
                        None => image.place(&mut buf, base),
                    }
                    .map_err(host)?;
                    locals_at.push((at, index));
                    args.push(Value::I32((base + at) as i32));
                }
                Param::Kept {
                    query,
                    id,
                    size,
                    mutable,
                    ty,
                    ..
                } => {
                    let found = queries[*query]
                        .iter()
                        .next()
                        .ok_or_else(|| host(format!("the game has no `{ty}` resource")))?;
                    let ptr = found
                        .get_by_id(*id)
                        .ok_or_else(|| host(format!("the game has no `{ty}` resource")))?;
                    // SAFETY: a kept resource's component holds an `Image`
                    // (checked by `ModComponents::is_kept` when planned).
                    let image = unsafe { ptr.deref::<crate::captures::Image>() };
                    let at = align(&mut buf, 8);
                    if image.bytes.len() < *size {
                        return Err(host(format!(
                            "the resource `{ty}` is smaller than its layout"
                        )));
                    }
                    if at + image.bytes.len() > limit {
                        return Err(host(format!(
                            "the resource `{ty}` is larger than the mod's memory"
                        )));
                    }
                    image.place(&mut buf, base).map_err(host)?;
                    if *mutable {
                        kept_at.push((at, index, found.id()));
                    }
                    args.push(Value::I32((base + at) as i32));
                }
                Param::ModMessages {
                    key,
                    layout,
                    row_size,
                } => {
                    let last = state.seen.get(&index).copied().unwrap_or(0);
                    let (messages, newest) =
                        mod_messages.map_or((Vec::new(), last), |q| q.read_since(key, last));
                    state.seen.insert(index, newest);
                    // Each in its row, what it owns after the rows.
                    let size = layout.get().size();
                    let rows = align(&mut buf, 8);
                    grow(&mut buf, rows, *row_size, messages.len(), limit).map_err(host)?;
                    for (i, message) in messages.iter().enumerate() {
                        message
                            .place(&mut buf, rows + i * row_size, size, base, limit)
                            .map_err(host)?;
                    }
                    args.push(Value::I32((base + rows) as i32));
                    args.push(Value::I32(messages.len() as i32));
                }
                Param::HostMessages {
                    query,
                    id,
                    fns,
                    layout,
                    row_size,
                } => {
                    let cursor = state.cursors.entry(index).or_insert_with(fns.new_cursor);
                    let mut messages = Vec::new();
                    if let Some(entity) = queries[*query].iter().next()
                        && let Some(ptr) = entity.get_by_id(*id)
                    {
                        // SAFETY: `id` is the component id of this message
                        // type's `Messages<M>` resource.
                        for value in unsafe { (fns.read)(ptr, cursor) } {
                            let layout = layout.get();
                            let mut bytes = vec![0; layout.size()];
                            let mut out = layout.view_mut(&mut bytes).expect("its size");
                            let mut heap =
                                Heap::new(&mut buf, base, limit).with_handles(&m.handles, registry);
                            write_fields(value.as_ref(), &mut out, &mut heap).map_err(host)?;
                            messages.push(bytes);
                        }
                    }
                    push_rows(
                        &mut buf,
                        &mut args,
                        base,
                        *row_size,
                        layout.get().size(),
                        &messages,
                        limit,
                    )
                    .map_err(host)?;
                }
                Param::Rows {
                    query,
                    row_size,
                    columns,
                    changed,
                    added,
                    resource,
                } => {
                    // One pass over the query: the matching rows, kept.
                    let found: Vec<FilteredEntityRef> = queries[*query]
                        .iter()
                        .filter(|e| {
                            changed.iter().all(|id| {
                                e.get_change_ticks_by_id(*id)
                                    .is_some_and(|t| t.is_changed(last_run, this_run))
                            }) && added.iter().all(|id| {
                                e.get_change_ticks_by_id(*id)
                                    .is_some_and(|t| t.is_added(last_run, this_run))
                            })
                        })
                        .collect();
                    if let Some(ty) = resource {
                        if found.is_empty() {
                            return Err(host(format!("the game has no `{ty}` resource")));
                        }
                        // A resource is one entity: more would be rows of
                        // a component, which `Res` mustn't reach.
                        if found.len() > 1 {
                            return Err(host(format!("`{ty}` isn't a resource")));
                        }
                    }
                    let rows = align(&mut buf, 8);
                    grow(&mut buf, rows, *row_size, found.len(), limit).map_err(host)?;
                    for (i, e) in found.iter().enumerate() {
                        let entity = &e.id();
                        for (c, column) in columns.iter().enumerate() {
                            match column {
                                Column::Entity { offset } => {
                                    let at = rows + i * row_size + offset;
                                    buf.get_mut(at..at + 8)
                                        .ok_or_else(|| host("a column past its row".into()))?
                                        .copy_from_slice(&entity.to_bits().to_le_bytes());
                                }
                                Column::Component {
                                    component,
                                    layout,
                                    mutable,
                                    offset,
                                } => {
                                    let at = rows + i * row_size + offset;
                                    let layout = layout.get();
                                    if buf.len() < at + layout.size() {
                                        return Err(host("a column past its row".into()));
                                    }
                                    match component {
                                        ComponentRef::Host { reflect, .. } => {
                                            let value = reflect.reflect(*e).ok_or_else(|| {
                                                host("a component disappeared".into())
                                            })?;
                                            // Written aside: its `String`s
                                            // and `Vec`s go after the data.
                                            let mut bytes = vec![0; layout.size()];
                                            let mut out =
                                                layout.view_mut(&mut bytes).expect("its size");
                                            let mut heap = Heap::new(&mut buf, base, limit)
                                                .with_handles(&m.handles, registry);
                                            write_fields(
                                                value.as_partial_reflect(),
                                                &mut out,
                                                &mut heap,
                                            )
                                            .map_err(host)?;
                                            buf[at..at + bytes.len()].copy_from_slice(&bytes);
                                        }
                                        ComponentRef::Mod {
                                            id,
                                            size,
                                            owned: Some(_),
                                        } => {
                                            let ptr = e.get_by_id(*id).ok_or_else(|| {
                                                host("a component disappeared".into())
                                            })?;
                                            // SAFETY: a component owning
                                            // memory holds an `OwnedValue`
                                            // (checked when planned).
                                            let image = unsafe {
                                                ptr.deref::<crate::components::OwnedValue>()
                                            }
                                            .image();
                                            if image.bytes.len() < *size || *size > layout.size() {
                                                return Err(host(format!(
                                                    "`{}` is smaller than its layout",
                                                    layout.name()
                                                )));
                                            }
                                            // Placed whole after the rows,
                                            // its value then copied into
                                            // the row (pointing after it).
                                            let from = align(&mut buf, 8);
                                            if from + image.bytes.len() > limit {
                                                return Err(host(format!(
                                                    "`{}` is larger than the mod's memory",
                                                    layout.name()
                                                )));
                                            }
                                            image.place(&mut buf, base).map_err(host)?;
                                            buf.copy_within(from..from + *size, at);
                                        }
                                        ComponentRef::Mod { id, size, .. } => {
                                            let bytes =
                                                mod_bytes(e, *id, *size).ok_or_else(|| {
                                                    host("a component disappeared".into())
                                                })?;
                                            buf[at..at + layout.size()]
                                                .get_mut(..*size)
                                                .ok_or_else(|| {
                                                    host(
                                                        "a component larger than its layout".into(),
                                                    )
                                                })?
                                                .copy_from_slice(&bytes);
                                        }
                                    }
                                    if *mutable {
                                        write_backs.push(WriteBack {
                                            query: *query,
                                            entity: *entity,
                                            param: index,
                                            column: c,
                                            offset: at,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    args.push(Value::I32((base + rows) as i32));
                    if resource.is_none() {
                        args.push(Value::I32(found.len() as i32));
                    }
                }
            }
        }

        if !buf.is_empty() {
            instance
                .write_memory(base, &buf)
                .map_err(|e| host(e.to_string()))?;
        }
        // The call's fuel comes out of the mod's fuel for the frame.
        let budget = instance.fuel_budget();
        let fuel = m.draw_fuel(frame, budget);
        if fuel == 0 {
            return Err(frame_out(m, Vec::new()));
        }
        instance
            .refuel_with(fuel)
            .map_err(|e| host(e.to_string()))?;
        // Commands left over from a call that failed are never applied.
        instance.take_host_calls();
        // The call's heap starts after the data: everything a previous call
        // allocated is free again.
        let heap = (base + buf.len()).div_ceil(8) * 8;
        instance.reset_heap(heap as i32);
        // The game's methods, on copies of their resources.
        if !m.methods.is_empty() {
            let mut snapshots = Snapshots::new();
            for (i, r) in receivers.iter().enumerate() {
                if r.mutable {
                    snapshots.insert(
                        r.method.receiver_type,
                        Err(format!(
                            "runs on `{0}` as the system started, but the system takes `ResMut<{0}>` and may have changed it: take `Res<{0}>` to call `{0}`'s methods",
                            r.method.receiver
                        )),
                    );
                    continue;
                }
                let e = queries[r.query].iter().next().ok_or_else(|| {
                    host(format!("the game has no `{}` resource", r.method.receiver))
                })?;
                let (tick, copy) =
                    (r.method.snapshot)(&e, state.snapshots.get(&i)).ok_or_else(|| {
                        host(format!("the game has no `{}` resource", r.method.receiver))
                    })?;
                state.snapshots.insert(i, (tick, copy.clone()));
                snapshots.insert(r.method.receiver_type, Ok(copy));
            }
            instance.set_methods(Some(methods::calls(m.methods.clone(), snapshots, limit)));
        }
        Ok(Prepared {
            delivering: None,
            base,
            buf,
            args,
            write_backs,
            captures_at,
            kept_at,
            locals_at,
            arcs,
            fuel,
            budget,
            limit,
            frame,
            started: this_run,
        })
    }

    /// Lends the editor's core (for a plugin that makes its calls) to `f`,
    /// as the plugin: `f` gets it, or `None` (its calls then get
    /// `unavailable`), and gives it back.
    fn lend_editor(&mut self, delivering: &mut Option<bool>, f: &mut dyn FnMut(Lent) -> Lent) {
        let (m, frame) = (self.m, self.frame);
        let queries = &mut *self.queries;
        match self
            .editor
            .and_then(|(q, hook)| Some((queries[q].iter_mut().next()?, hook)))
        {
            Some((mut core, hook)) => (hook.run)(
                &mut core,
                &mut self.state.editor_spare,
                crate::editor::Plugin {
                    name: &m.path,
                    used: &m.editor_frame,
                    frame,
                    delivering,
                },
                f,
            ),
            None => {
                f(None);
            }
        }
    }

    /// Runs the prepared call to its end, now.
    fn call_now(
        &mut self,
        instance: &mut oxeon_runtime::ModInstance,
        prepared: &Prepared,
    ) -> Result<Vec<Value>, oxeon_runtime::RuntimeError> {
        let name = &self.system.name;
        let mut result = None;
        self.lend_editor(&mut None, &mut |lent| match lent {
            // A plugin's calls to the editor, made as the plugin, while
            // this call runs.
            Some(editor) => {
                let (r, back) =
                    instance.with_editor(Boxed(editor), |i| i.call(name, &prepared.args));
                result = Some(r);
                Some(back.0)
            }
            None => {
                result = Some(instance.call(name, &prepared.args));
                None
            }
        });
        result.expect("`f` was called")
    }

    /// Polls a call waiting on the machine once, with the editor's core
    /// lent to it through its door for the poll, as it was when the call
    /// started (`delivering`).
    fn poll(
        &mut self,
        future: &mut CallFuture,
        door: &oxeon_runtime::EditorDoor,
        delivering: &mut Option<bool>,
    ) -> std::task::Poll<(
        oxeon_runtime::ModInstance,
        Result<Vec<Value>, oxeon_runtime::RuntimeError>,
    )> {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let mut out = std::task::Poll::Pending;
        let lock = || door.lock().unwrap_or_else(|e| e.into_inner());
        self.lend_editor(delivering, &mut |lent| {
            *lock() = lent;
            out = future.as_mut().poll(&mut cx);
            lock().take()
        });
        out
    }

    /// Whether what `query`'s `entity` holds as `id` changed since the call
    /// started (a call that waited on the machine across frames): its
    /// write over it is refused, and the call changes nothing. `Err` says
    /// what changed, or that the entity is gone.
    fn stale(
        ticks: &SystemChangeTick,
        queries: &[Query<FilteredEntityMut>],
        started: Tick,
        (query, entity, id): (usize, Entity, Option<ComponentId>),
        name: &str,
    ) -> Result<(), String> {
        let now = ticks.this_run();
        if started == now {
            return Ok(());
        }
        let waited = "while the call waited on the machine";
        let e = queries[query]
            .get(entity)
            .map_err(|_| format!("`{name}`'s entity is gone {waited}: the call changes nothing"))?;
        let Some(id) = id else { return Ok(()) };
        match e.get_change_ticks_by_id(id) {
            Some(t) if !t.is_changed(started, now) => Ok(()),
            _ => Err(format!(
                "`{name}` changed {waited}: the call's change to it is refused, and the call changes nothing"
            )),
        }
    }

    /// Checks what the call did and applies it: the call's end.
    fn finish(
        &mut self,
        prepared: Prepared,
        result: Result<Vec<Value>, oxeon_runtime::RuntimeError>,
        instance: &mut oxeon_runtime::ModInstance,
    ) -> Ran {
        let (m, params, registry, assets, triggers, ticks) = (
            self.m,
            self.params,
            self.registry,
            self.assets,
            self.triggers,
            self.ticks,
        );
        let state = &mut *self.state;
        let queries = &mut *self.queries;
        let Prepared {
            base,
            buf,
            write_backs,
            captures_at,
            kept_at,
            locals_at,
            mut arcs,
            fuel,
            budget,
            limit,
            frame,
            started,
            ..
        } = prepared;
        instance.set_methods(None);
        // One step budget for all the walks copying what the call left
        // (observers' and its own captures, kept resources, `Local`s,
        // `Arc` blocks, components owning memory), within what a call
        // may keep: the mod's cap, and the captures' rooms.
        let _walks = crate::captures::CallWalks::begin(
            crate::components::KeptBytes::cap(m.runtime.config().max_memory_bytes)
                .saturating_add(2 * crate::events::MAX_CAPTURE_BYTES),
        );
        // (Never more than it drew.)
        m.return_fuel(frame, instance.remaining_fuel().min(fuel));
        if let Err(e) = result {
            // A method that panicked may have left its copy of the resource
            // half-changed (through interior mutability): the next call
            // copies the resource again.
            state.snapshots.clear();
            let calls = instance.take_host_calls();
            if matches!(e, oxeon_runtime::RuntimeError::OutOfFuel) && fuel < budget {
                return Err(frame_out(m, calls));
            }
            return Err((bridge::failure(m, &e, &calls), calls));
        }
        let calls = instance.take_host_calls();
        // A system that returned `Err` changes nothing, as a panic doesn't.
        let error = HostCall::panic_in(&calls)
            .and_then(|(site, args)| Some((m.log_sites.get(site as usize)?, args)))
            .filter(|(site, _)| site.level == oxeon_compiler::format::Level::Failure)
            .map(|(site, args)| oxeon_compiler::format::render(&site.pieces, args));
        if let Some(message) = error {
            return Err((
                CallFailure {
                    kind: ModFailureKind::Error,
                    message,
                },
                calls,
            ));
        }

        // Everything the call does is checked before any of it is applied,
        // so one that fails here changes nothing either.
        // What values point to is read through `mem`: checked, and no more
        // in all than the mod's memory holds.
        let mut mem = Live::new(instance, limit, &m.handles, registry);
        // What the closures it observes entities with capture, copied
        // whole while the call's memory is still there.
        let mut calls = calls;
        // (Held for those holding `Arc`s too, if its own values didn't.)
        if arcs.is_none() && crate::captures::observes_arcs(m, &calls) {
            match m.arcs.enter() {
                Ok(call) => arcs = Some(call),
                // The call has run by now (an editor call it made took
                // effect): a failure, not a skip, so it isn't hidden.
                Err(e) if e == bridge::BUSY => {
                    return Err((
                        "its work was dropped: another call of the mod waiting on the machine holds the `Arc`s its observers capture".into(),
                        calls,
                    ));
                }
                Err(e) => return Err((e.into(), calls)),
            }
        }
        if let Err(e) = crate::captures::save_observed(m, &mut calls, &mut mem, arcs.as_mut()) {
            // Those it copied whole are dropped, as the commands keeping
            // them won't apply (those holding `Arc`s, never kept, go).
            crate::captures::forget_arcs(&mut calls);
            crate::captures::drop_unapplied(m, &mut calls);
            return Err((e.into(), calls));
        }
        let mut loads = Vec::new();
        let checked = (|| -> Result<Checked, String> {
            // Assets first: the values may hold their handles. (Checked
            // before any starts; those the call adds are dropped below if
            // a later check fails.)
            loads = load_assets(m, assets, &calls)?;
            let mut writes = Vec::new();
            // The call's data as it left it, read once.
            let after = if write_backs.is_empty() {
                Vec::new()
            } else {
                mem.instance()
                    .read_memory(base, buf.len())
                    .map_err(|e| e.to_string())?
            };
            // The closure's captures as the call left them, kept for
            // its next call (once the call's commands check).
            let captures = match captures_at.map(|(at, p)| (at, &params[p])) {
                Some((at, Param::Captures { size, heap })) => {
                    let root = mem.read((base + at) as u32, *size)?;
                    Some(crate::captures::save_captures(
                        heap,
                        root,
                        &mut mem,
                        arcs.as_mut(),
                    )?)
                }
                _ => None,
            };
            // The resources owning memory, as the call left them: copied
            // whole, within the room the mod's resources have.
            let memory = m.runtime.config().max_memory_bytes;
            let cap = crate::components::KeptBytes::cap(memory);
            let mut rooms = Vec::new();
            for &(at, p, entity) in &kept_at {
                let Param::Kept {
                    query,
                    id,
                    size,
                    shape,
                    ty,
                    ..
                } = &params[p]
                else {
                    unreachable!("a kept resource's parameter")
                };
                let (query, id) = (*query, *id);
                let root = mem.read((base + at) as u32, *size)?;
                let image = crate::captures::save_within(shape, root, &mut mem, cap, &|| {
                    crate::components::KeptBytes::too_much(cap)
                })?;
                rooms.push((crate::components::resource_name(&m.path, ty), image.room()));
                // (Unchanged, it isn't written: it would count as changed.)
                let current = queries[query].get(entity).ok().and_then(|e| {
                    // SAFETY: as when it was placed.
                    e.get_by_id(id)
                        .map(|p| unsafe { p.deref::<crate::captures::Image>() } == &image)
                });
                if current != Some(true) {
                    Self::stale(ticks, queries, started, (query, entity, Some(id)), ty)?;
                    writes.push(Write::Kept {
                        query,
                        entity,
                        id,
                        image,
                    });
                }
            }
            // Its `Local`s as it left them, counted with the resources.
            let mut locals = Vec::new();
            for &(at, p) in &locals_at {
                let Param::Local { size, heap, .. } = &params[p] else {
                    unreachable!("a `Local`'s parameter")
                };
                let root = mem.read((base + at) as u32, *size)?;
                let image = crate::captures::save_kept(
                    heap,
                    root,
                    &mut mem,
                    cap,
                    &|| crate::components::KeptBytes::too_much(cap),
                    arcs.as_mut(),
                )?;
                if let Some((_, runner)) = &state.locals.owner {
                    rooms.push((
                        crate::components::KeptBytes::local_name(*runner, p),
                        image.room(),
                    ));
                }
                locals.push((p, image));
            }
            // The `Arc`s they hold, read once each, with the room they
            // take, counted with the resources.
            if let Some(arcs) = arcs.as_mut() {
                let room = arcs.read_blocks(&mut mem, cap, &|| {
                    crate::components::KeptBytes::too_much(cap)
                })?;
                rooms.push((arcs.room_name(), room));
            }
            // (Counted last, below, once every other check passed: a
            // call failing after this keeps the old copies.)
            // What its components owning memory take more (or fewer).
            let mut owned_more: isize = 0;
            for wb in write_backs {
                let (component, layout) = wb.column(params);
                let range = wb.offset..wb.offset + layout.size();
                let bytes = &after[range.clone()];
                // (A `String`'s or `Vec`'s contents may have changed in
                // place: those are compared below. A handle's id is the
                // handle.)
                if bytes == &buf[range] && !layout.has_heap() {
                    continue;
                }
                let bytes = bytes.to_vec();
                match component {
                    ComponentRef::Host {
                        reflect,
                        type_id,
                        id,
                    } => {
                        // Its fields were read through this layout when the
                        // call started, so only their values can be wrong.
                        let info = registry
                            .get(*type_id)
                            .ok_or_else(|| format!("`{}` isn't registered", layout.name()))?
                            .type_info();
                        let view = layout.view(&bytes).expect("its size");
                        bridge::check_values(info, view)?;
                        let mut patches = Vec::new();
                        if bridge::takes_patches(layout) {
                            // The whole value, contents read: unchanged
                            // values aren't written (they'd count as
                            // changed).
                            let value = bridge::component_value(info, view, &mut mem)?;
                            let current = queries[wb.query]
                                .get(wb.entity)
                                .ok()
                                .and_then(|e| reflect.reflect(e));
                            if current.is_some_and(|c| {
                                c.as_partial_reflect().reflect_partial_eq(value.as_ref())
                                    == Some(true)
                            }) {
                                continue;
                            }
                            bridge::patches(view, value.as_ref(), registry, &mut patches)?;
                        }
                        let at = (wb.query, wb.entity, *id);
                        Self::stale(ticks, queries, started, at, layout.name())?;
                        writes.push(Write::Host {
                            query: wb.query,
                            entity: wb.entity,
                            reflect,
                            layout,
                            bytes,
                            patches,
                        });
                    }
                    ComponentRef::Mod {
                        id,
                        size,
                        owned: Some(shape),
                    } => {
                        // As the call left it, copied whole with what it
                        // owns, within the room the mod's kept values have.
                        let root = bytes.get(..*size).ok_or_else(|| {
                            format!("`{}` is larger than its layout", layout.name())
                        })?;
                        let image = crate::captures::save_within(
                            shape,
                            root.to_vec(),
                            &mut mem,
                            cap,
                            &|| crate::components::KeptBytes::too_much(cap),
                        )?;
                        // What it takes now, and whether it's the same.
                        let current = queries[wb.query].get(wb.entity).ok().and_then(|e| {
                            e.get_by_id(*id).map(|p| {
                                // SAFETY: as when it was placed.
                                let v = unsafe { p.deref::<crate::components::OwnedValue>() };
                                (v.image().room(), v.image() == &image)
                            })
                        });
                        // (Unchanged, it isn't written: it would count as
                        // changed.)
                        let Some((room, false)) = current else {
                            continue;
                        };
                        let at = (wb.query, wb.entity, Some(*id));
                        Self::stale(ticks, queries, started, at, layout.name())?;
                        owned_more = owned_more
                            .saturating_add(image.room() as isize)
                            .saturating_sub(room as isize);
                        writes.push(Write::Owned {
                            query: wb.query,
                            entity: wb.entity,
                            id: *id,
                            image,
                        });
                    }
                    ComponentRef::Mod { id, size, .. } => {
                        // The copy below writes this many bytes into the
                        // component, which holds `size`.
                        if bytes.len() > *size {
                            return Err(format!(
                                "`{}` is {} bytes in the mod but {size} in the game",
                                layout.name(),
                                bytes.len()
                            ));
                        }
                        let at = (wb.query, wb.entity, Some(*id));
                        Self::stale(ticks, queries, started, at, layout.name())?;
                        writes.push(Write::Mod {
                            query: wb.query,
                            entity: wb.entity,
                            id: *id,
                            bytes,
                        });
                    }
                }
            }
            mem.record = true;
            mem.snapshot.owned = bridge::check_commands(registry, m, &calls, &mut mem)?;
            // Last, as it counts them: its triggers, within the limits on
            // mods' triggers.
            let n = calls
                .iter()
                .filter(|c| matches!(c, HostCall::Trigger { .. }))
                .count();
            if let Some((triggers, depth)) = triggers
                && let Err(e) = triggers.take(u32::try_from(n).unwrap_or(u32::MAX), depth)
            {
                // Not applied: the room `check_commands` reserved for its
                // observers goes back.
                bridge::release_observers(m, &calls);
                return Err(e);
            }
            // Nor anything else that could set off observers, that deep.
            if let Some((_, depth)) = triggers
                && depth >= crate::events::MAX_TRIGGER_DEPTH
                && calls.iter().any(|c| {
                    matches!(
                        c,
                        HostCall::Spawn(_)
                            | HostCall::Insert { .. }
                            | HostCall::Despawn(_)
                            | HostCall::Observe { .. }
                            | HostCall::InitResource { .. }
                            | HostCall::InsertResource { .. }
                    )
                })
            {
                bridge::release_observers(m, &calls);
                return Err(format!(
                    "changes entities from observers nested {} deep: an observer whose commands set off what it observes never ends",
                    crate::events::MAX_TRIGGER_DEPTH
                ));
            }
            // Last, as they take room: the resources owning memory, as
            // the call left them, within the room the mod's resources
            // have, and the captures, within the mod's room for them.
            let counted = match m.kept_bytes.set_with(&rooms, owned_more, cap) {
                Ok(counted) => counted,
                Err(e) => {
                    bridge::release_observers(m, &calls);
                    return Err(e);
                }
            };
            if let (Some(image), Some(kept)) = (&captures, state.captures.as_mut())
                && let Err(e) = kept.resize(image.room())
            {
                m.kept_bytes.restore(counted);
                bridge::release_observers(m, &calls);
                return Err(e);
            }
            Ok((writes, captures, locals))
        })();
        let snapshot = std::mem::take(&mut mem.snapshot);
        let writes =
            match checked {
                Ok((writes, captures, locals)) => {
                    if let Some(kept) = state.captures.as_mut() {
                        if let Some(image) = captures {
                            kept.image = image;
                        }
                        // Its end decides what the captures are now. (A call
                        // that waited and failed, or was dropped, leaves them
                        // lent: the image is the one it started from, so
                        // they're let go without `Drop` when the observer
                        // goes.)
                        kept.in_call = false;
                    }
                    let mut set = state.locals.lock();
                    // Its `Arc`s as it left them: those of the values kept
                    // hold them (its `observe`s' too, whether or not they
                    // apply: one that doesn't drops its closure).
                    if let Some(mut arcs) = arcs.take() {
                        let mut new: Vec<&[(u32, u32)]> = Vec::new();
                        let mut dropped: Vec<&[(u32, u32)]> = Vec::new();
                        if captures_at.is_some()
                            && let Some(kept) = &state.captures
                        {
                            new.push(&kept.image.arcs);
                        }
                        for (_, image) in &locals {
                            if set.gone {
                                dropped.push(&image.arcs);
                            } else {
                                new.push(&image.arcs);
                            }
                        }
                        for call in &calls {
                            if let HostCall::Observe { arcs: held, .. } = call {
                                new.push(held);
                            }
                        }
                        arcs.commit(&new, &dropped);
                        arcs.done();
                    }
                    if set.gone {
                        // (A call that waited on the machine while its mod
                        // was unloaded, which dropped its `Local`s: what it
                        // left them as goes.)
                        if let Some((_, runner)) = &state.locals.owner {
                            m.kept_bytes.forget(locals.iter().map(|(p, _)| {
                                crate::components::KeptBytes::local_name(*runner, *p)
                            }));
                        }
                    } else {
                        set.values.extend(locals);
                    }
                    drop(set);
                    writes
                }
                Err(e) => {
                    // (Another system of the mod, running at the same time, may
                    // have loaded the same path after this call added it, and
                    // found it already there: its values holding the id then
                    // fail as holding a handle the mod wasn't given, and its
                    // next call loads the path again. Rare, and no worse.)
                    m.handles.forget(&loads);
                    crate::captures::forget_arcs(&mut calls);
                    crate::captures::drop_unapplied(m, &mut calls);
                    return Err((e.into(), calls));
                }
            };
        // Nothing can fail from here: the system has these components to
        // itself while it runs, and no entity comes or goes meanwhile.
        for write in writes {
            match write {
                Write::Host {
                    query,
                    entity,
                    reflect,
                    layout,
                    bytes,
                    patches,
                } => {
                    if let Ok(mut e) = queries[query].get_mut(entity)
                        && let Some(mut target) = reflect.reflect_mut(&mut e)
                    {
                        // Checked above: the fields match, the values are
                        // valid and the patches built, so this can't stop
                        // halfway.
                        let _ = read_fields(
                            target.as_partial_reflect_mut(),
                            layout.view(&bytes).expect("its size"),
                            &mut patches.into_iter(),
                        );
                    }
                }
                Write::Kept {
                    query,
                    entity,
                    id,
                    image,
                } => {
                    if let Ok(mut e) = queries[query].get_mut(entity)
                        && let Some(value) = e.get_mut_by_id(id)
                    {
                        // SAFETY: a kept resource's component holds an
                        // `Image` (checked when the system was planned).
                        *unsafe { value.into_inner().deref_mut::<crate::captures::Image>() } =
                            image;
                    }
                }
                Write::Owned {
                    query,
                    entity,
                    id,
                    image,
                } => {
                    if let Ok(mut e) = queries[query].get_mut(entity)
                        && let Some(value) = e.get_mut_by_id(id)
                    {
                        // SAFETY: a component owning memory holds an
                        // `OwnedValue` (checked when the system was
                        // planned).
                        unsafe {
                            value
                                .into_inner()
                                .deref_mut::<crate::components::OwnedValue>()
                        }
                        .replace_counted(image);
                    }
                }
                Write::Mod {
                    query,
                    entity,
                    id,
                    bytes,
                } => {
                    if let Ok(mut e) = queries[query].get_mut(entity)
                        && let Some(value) = e.get_mut_by_id(id)
                    {
                        // SAFETY: the component holds at least `bytes.len()`
                        // bytes (registered from this layout), and it has no
                        // Rust type, so any bytes are a valid value.
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                bytes.as_ptr(),
                                value.into_inner().as_ptr(),
                                bytes.len(),
                            );
                        }
                    }
                }
            }
        }
        Ok((calls, snapshot))
    }
}

/// Grows the call's data to hold `count` rows of `row_size` bytes from
/// `rows`, refusing more than the mod's memory (`limit`) can hold: the
/// sizes come from the module, made up in one that wasn't compiled here.
fn grow(
    buf: &mut Vec<u8>,
    rows: usize,
    row_size: usize,
    count: usize,
    limit: usize,
) -> Result<(), String> {
    let len = row_size
        .checked_mul(count)
        .and_then(|n| n.checked_add(rows))
        .filter(|len| *len <= limit)
        .ok_or_else(|| {
            format!(
                "the call's data ({count} rows of {row_size} bytes) is more than the mod's memory can hold ({limit} bytes)"
            )
        })?;
    buf.resize(len, 0);
    Ok(())
}

/// Copies messages into the call's data as rows; their pointer and count
/// are the arguments.
#[allow(clippy::too_many_arguments)]
fn push_rows(
    buf: &mut Vec<u8>,
    args: &mut Vec<Value>,
    base: usize,
    row_size: usize,
    size: usize,
    messages: &[Vec<u8>],
    limit: usize,
) -> Result<(), String> {
    let rows = align(buf, 8);
    grow(buf, rows, row_size, messages.len(), limit)?;
    for (i, bytes) in messages.iter().enumerate() {
        let at = rows + i * row_size;
        buf[at..at + size].copy_from_slice(bytes);
    }
    args.push(Value::I32((base + rows) as i32));
    args.push(Value::I32(messages.len() as i32));
    Ok(())
}

/// Records a failure and what the policy does about it. `Err` with the
/// panic to raise, for [`FailureAction::Panic`]; otherwise the failure to
/// report.
pub(crate) fn decide(
    m: &LoadedMod,
    system: &str,
    e: CallFailure,
    policy: &ModFailurePolicy,
    frame: u64,
) -> Result<ModFailure, ModPanic> {
    let mut failure = ModFailure {
        name: m.path.clone(),
        system: system.to_owned(),
        kind: e.kind,
        error: match e.kind {
            ModFailureKind::Host => oxeon_compiler::shown_type_names(&e.message),
            _ => e.message,
        },
        action: ModFailurePolicy::strict(e.kind),
    };
    failure.action = policy.decide(&failure);
    // `plugin` failing stops the mod: nothing runs without it.
    if system == "plugin" && failure.action == FailureAction::DisableSystem {
        failure.action = FailureAction::DisableMod;
    }
    let mut health = m.health.lock().expect("not poisoned");
    health.failures.push(failure.clone());
    health.failed_in = Some(frame);
    let (path, error) = (&m.path, &failure.error);
    match failure.action {
        FailureAction::Panic => {
            health.disabled = true;
            m.publish(&health);
            return Err(ModPanic { failure });
        }
        FailureAction::DisableSystem => {
            health.disabled_systems.insert(system.to_owned());
            bevy_log::error!("{path}: `{system}` failed, so it's disabled: {error}");
        }
        FailureAction::DisableMod => {
            health.disabled = true;
            bevy_log::error!("{path}: `{system}` failed, so the mod is disabled: {error}");
        }
    }
    m.publish(&health);
    Ok(failure)
}

/// A mod's system or observer, with what it keeps between calls: called
/// with the parameters Bevy gives the Bevy system built for it.
struct Runner {
    m: Arc<LoadedMod>,
    system: SystemInfo,
    params: Vec<Param>,
    receivers: Vec<Receiver>,
    state: SystemState,
    /// The query reaching what answers the editor's calls, for a plugin
    /// that makes them (`crate::editor`).
    editor: Option<(usize, EditorHook)>,
    /// Its call waiting on the machine, polled each frame until it ends
    /// (shared with [`WaitingSystems`], which drops it past its bound).
    pending: Arc<std::sync::Mutex<Option<Pending>>>,
    /// The components it writes (not what answers the editor's calls,
    /// lent for each poll), and the shared list of those that calls
    /// waiting on the machine write.
    writes: Vec<ComponentId>,
    pending_writes: PendingWrites,
    waiting: WaitingSystems,
}

impl Runner {
    /// Its call waits on the machine.
    fn waits(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
}

/// Systems' calls waiting on the machine with a bound (`Pending::ends`):
/// each frame, [`resume_observers`] drops those past it, failing with
/// `TimedOut`, even when their own schedule doesn't run (a `FixedUpdate`
/// system while time is paused, a state's schedule left): otherwise the
/// plugin's other systems, and other mods' writing what it writes,
/// wouldn't run until it unloads.
#[derive(Clone, Default)]
pub(crate) struct WaitingSystems(Arc<std::sync::Mutex<Vec<WaitingSystem>>>);

struct WaitingSystem {
    ends: std::time::Instant,
    pending: std::sync::Weak<std::sync::Mutex<Option<Pending>>>,
    m: std::sync::Weak<LoadedMod>,
    system: String,
}

/// The failure of a call waiting on the machine past its bound.
fn waited_too_long(m: &LoadedMod) -> CallFailure {
    let limit = call_wait(m).unwrap_or_default();
    CallFailure {
        kind: crate::ModFailureKind::TimedOut,
        message: format!("the call waited on the machine longer than {limit:?}"),
    }
}

/// Drops the systems' calls waiting past their bound ([`WaitingSystems`]),
/// each reported as its own poll would have (unless the system was
/// disabled meanwhile), and forgets those that ended.
fn drop_overdue(world: &mut World) {
    let Some(waiting) = world.get_resource::<PendingWrites>().map(|p| p.1.clone()) else {
        return;
    };
    let now = std::time::Instant::now();
    let mut overdue = Vec::new();
    // Taken out, so no slot is locked under the list's lock (a call
    // going pending locks its slot, then the list).
    let mut all = std::mem::take(&mut *waiting.0.lock().unwrap_or_else(|e| e.into_inner()));
    all.retain(|w| {
        let Some(slot) = w.pending.upgrade() else {
            return false;
        };
        let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
        // Ended, or another call since (its own entry).
        if !slot.as_ref().is_some_and(|p| p.ends == Some(w.ends)) {
            return false;
        }
        if now < w.ends {
            return true;
        }
        // Dropped: its child killed, its instance and writes let go.
        *slot = None;
        overdue.extend(w.m.upgrade().map(|m| (m, w.system.clone())));
        false
    });
    // Those added meanwhile (none: this runs with the world to itself) after.
    let mut list = waiting.0.lock().unwrap_or_else(|e| e.into_inner());
    all.append(&mut list);
    *list = all;
    drop(list);
    if overdue.is_empty() {
        return;
    }
    let policy = world.resource::<ModFailurePolicy>().clone();
    let frame = world.resource::<ModFrame>().0;
    for (m, system) in overdue {
        if !m.may_run(&system, frame) {
            continue;
        }
        match decide(&m, &system, waited_too_long(&m), &policy, frame) {
            Ok(failure) => {
                world.write_message(ModReport::Failed(failure));
            }
            Err(panic) => std::panic::panic_any(panic),
        }
    }
}

/// An editor plugin's call that waits on the machine, while it does: its
/// instance is the future's, out of the pool (`LoadedMod::suspended`).
/// (In a `Mutex` only so the system is `Sync`: it's reached through
/// `&mut`, never locked.)
struct Suspended(Arc<LoadedMod>, Option<std::sync::Mutex<CallFuture>>);

impl Suspended {
    fn future(&mut self) -> &mut CallFuture {
        let future = self.1.as_mut().expect("polled until it ends");
        future.get_mut().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        // Dropped before its end: the call unwinds (its wait cancelled,
        // the child killed), and its instance goes.
        if let Some(future) = self.1.take() {
            drop(future);
            self.0.resumed(None);
        }
    }
}

/// `instance`'s call of `name` as a future that waits on the machine
/// without holding the frame (an editor plugin's instance,
/// `ModInstance::is_async`); otherwise the instance, given back.
fn into_call(
    instance: oxeon_runtime::ModInstance,
    name: &str,
    args: &[Value],
) -> Result<CallFuture, oxeon_runtime::ModInstance> {
    #[cfg(feature = "os")]
    if instance.is_async() {
        return Ok(Box::pin(instance.into_call(name.to_owned(), args.to_vec())));
    }
    let _ = (name, args);
    Err(instance)
}

/// What Bevy gives each call of a mod's system or observer.
struct Given<'a, 'w, 's, 'q, 'r> {
    ticks: &'a SystemChangeTick,
    queries: &'a mut [Query<'w, 's, FilteredEntityMut<'q, 'r>>],
    time: Option<&'a Time>,
    mod_messages: Option<&'a ModMessages>,
    assets: Option<&'a AssetServer>,
    policy: &'a ModFailurePolicy,
    frame: u64,
    registry: &'a AppTypeRegistry,
    triggers: Option<&'a ModTriggers>,
}

impl Runner {
    /// Plans `system`'s parameters; the builders of the queries they need.
    fn new(
        world: &mut World,
        bindings: &OxeonBindings,
        m: &Arc<LoadedMod>,
        system: &SystemInfo,
    ) -> (Runner, Vec<QuerySpec>) {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let (mut params, mut specs, mut receivers) =
            plan(world, &registry.read(), bindings, m, system);
        // A plugin's calls to the editor: it takes what answers them
        // mutably, so Bevy runs such systems one at a time.
        let editor = match world.get_resource::<EditorHook>() {
            Some(&hook) if m.module.calls_editor() => {
                specs.push(QuerySpec {
                    writes: vec![hook.id],
                    ..QuerySpec::default()
                });
                Some((specs.len() - 1, hook))
            }
            _ => None,
        };
        // Bevy panics on queries of one system that conflict (B0001).
        // Code generation refuses such a system first; should one get
        // here anyway, it gets no access and each call fails, saying why.
        // (The fixed parameters `mod_system!` adds, `Res<Time>` and the
        // like, need no comparing: mods can't name the host's own types,
        // `ResMut<Time>` is a copy and `ResMut<AssetServer>` nothing, and
        // every mod query has `Without<IsResource>` (`reach`'s engine
        // components); `ui.rs` `the_hosts_own_params_cant_conflict`.)
        let mut editor = editor;
        if let Some((a, b)) = conflicting(&specs) {
            params = vec![Param::Missing(format!(
                "its parameters conflict (queries {a} and {b} reach the same data, one changing it): Bevy refuses such a system (error[B0001])"
            ))];
            specs.clear();
            receivers.clear();
            editor = None;
        }
        let hook = editor.map(|(_, hook)| hook.id);
        let mut writes: Vec<ComponentId> = specs
            .iter()
            .flat_map(|s| s.writes.iter().copied())
            .filter(|id| Some(*id) != hook)
            .collect();
        writes.sort_unstable();
        writes.dedup();
        // Each Bevy system its own number, for its `Local`s.
        static RUNNERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mut state = SystemState::default();
        let number = RUNNERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.locals.owner = Some((m.clone(), number));
        // A closure system: its captures as `plugin` left them, kept as a
        // `Local` (parameter 0) from its first call on.
        if let Some(SystemParam::Captures { .. }) = system.params.first()
            && system.schedule.as_deref() != Some(ENTITY_OBSERVER)
        {
            // (Taken if it holds `Arc`s: the `Local` holds them now, as
            // the system holds the closure in Rust.)
            let given = {
                let mut all = m.system_captures.lock().unwrap_or_else(|e| e.into_inner());
                match all.get(&system.name) {
                    Some(Ok(image)) if !image.arcs.is_empty() => all.remove(&system.name),
                    given => given.cloned(),
                }
            };
            let limit = m.runtime.config().max_memory_bytes;
            let cap = crate::components::KeptBytes::cap(limit);
            let kept = given
                .unwrap_or_else(|| Err("`plugin` didn't add it".to_owned()))
                .and_then(|image| {
                    let name = crate::components::KeptBytes::local_name(number, 0);
                    match m.kept_bytes.set(&[(name, image.room())], cap) {
                        Ok(_) => Ok(image),
                        Err(why) => {
                            // Not kept: the `Arc`s it holds are let go
                            // (their other holders' counts stay right).
                            m.arcs.let_go(&image);
                            Err(why)
                        }
                    }
                });
            match kept {
                Ok(image) => {
                    state.locals.lock().values.insert(0, image);
                }
                Err(why) => state.locals.missing = Some(why),
            }
        }
        // Its `Local`s with an `impl Drop`, which the mod drops when
        // the system goes.
        let drops: Vec<(usize, String)> = params
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match p {
                Param::Local {
                    drop: Some(export), ..
                } => Some((i, export.clone())),
                _ => None,
            })
            .collect();
        if !drops.is_empty() {
            state.locals.drops = drops.into();
            m.locals.lock().unwrap_or_else(|e| e.into_inner()).push(
                crate::captures::SystemLocals {
                    runner: number,
                    values: Arc::downgrade(&state.locals.values),
                    drops: state.locals.drops.clone(),
                },
            );
        }
        let runner = Runner {
            m: m.clone(),
            system: system.clone(),
            params,
            receivers,
            state,
            editor,
            pending: Arc::default(),
            writes,
            pending_writes: world.get_resource_or_init::<PendingWrites>().clone(),
            waiting: world.resource::<PendingWrites>().1.clone(),
        };
        (runner, specs)
    }

    /// One call: its commands go to `commands`, a failure to the policy.
    /// An editor plugin's system whose call waits on the machine keeps it
    /// (`pending`), and polls it here each frame until it ends: its
    /// commands and changes then apply, and its failure is reported.
    fn call(&mut self, given: Given, commands: &mut Commands, event: Option<Fired>) {
        let Runner {
            m,
            system,
            params,
            receivers,
            state,
            editor,
            pending,
            writes,
            pending_writes,
            waiting,
        } = self;
        let slot = Arc::clone(pending);
        let mut pending = slot.lock().unwrap_or_else(|e| e.into_inner());
        let pending = &mut *pending;
        let frame = given.frame;
        let registry = given.registry.read();
        // How deep in mods' triggers it runs: a waiting call's as it
        // started (polled from `resume_observers` or its system's slot,
        // outside any trigger).
        let depth = match pending {
            Some(p) => p.depth,
            None => given.triggers.map_or(0, |t| t.depth),
        };
        let mut call = Call {
            m,
            system,
            params,
            receivers,
            state,
            ticks: given.ticks,
            queries: given.queries,
            time: given.time,
            mod_messages: given.mod_messages,
            registry: &registry,
            assets: given.assets,
            event,
            frame,
            triggers: given.triggers.map(|t| (t, depth)),
            editor: *editor,
        };
        let observes = event.is_some();
        let done = |ran: Ran, commands: &mut Commands| {
            // Another call of the mod waiting on the machine took the
            // pool or the mod's `Arcs` after `is_suspended` let this one
            // by: it's skipped as it would have been (its work, if it
            // ran, dropped whole; nothing counted as a failure).
            if let Err((e, _)) = &ran
                && is_busy(e)
            {
                if observes {
                    m.missed_event();
                }
                return;
            }
            report(m, &system.name, ran, commands, given.policy, frame, depth)
        };
        if let Some(p) = pending {
            // Disabled meanwhile by the failure policy (a plugin's unload
            // or reload drops it too): the call goes, its child killed.
            if !m.may_run(&system.name, frame) {
                *pending = None;
                return;
            }
            // Waiting past its bound across frames: it goes too, failing
            // as a call running too long does.
            if let Some(ends) = p.ends
                && std::time::Instant::now() >= ends
            {
                *pending = None;
                return done(Err((waited_too_long(m), Vec::new())), commands);
            }
            // (An observer's is polled by `resume_observers`, each frame.)
            let Pending {
                call: suspended,
                prepared,
                door,
                ..
            } = p;
            let std::task::Poll::Ready((mut instance, result)) =
                call.poll(suspended.future(), door, &mut prepared.delivering)
            else {
                return;
            };
            let Pending {
                call: mut suspended,
                prepared,
                ..
            } = pending.take().expect("there");
            suspended.1 = None;
            let ran = call.finish(prepared, result, &mut instance);
            m.resumed(Some(instance));
            return done(ran, commands);
        }
        if !m.may_run(&system.name, frame) {
            return;
        }
        // While one of the plugin's calls waits on the machine, its other
        // systems and observers don't run (their events are missed, and
        // counted), nor other mods' systems writing what it writes.
        let suspended = m.is_suspended();
        if suspended || pending_writes.conflicts(&m.path, writes) {
            if event.is_some() {
                m.missed_event();
            }
            // Held off by another mod's call: counted, so a plugin that
            // keeps suspending can't starve it unseen.
            if !suspended {
                m.held_off();
            }
            return;
        }
        let mut instance = match m.take_instance() {
            Ok(instance) => instance,
            Err(e) => return done(Err((e.into(), Vec::new())), commands),
        };
        let mut prepared = match call.prepare(&mut instance) {
            Ok(prepared) => prepared,
            Err(e) => {
                m.give_back(instance);
                return done(Err(e), commands);
            }
        };
        // An observer's call suspends as a system's does: its event is
        // in the call's data, and `resume_observers` polls it each frame
        // (`Observing`).
        let door = instance.editor_door();
        let started = into_call(instance, &system.name, &prepared.args);
        let ran = match started {
            Err(mut instance) => {
                let result = call.call_now(&mut instance, &prepared);
                let ran = call.finish(prepared, result, &mut instance);
                m.give_back(instance);
                ran
            }
            Ok(future) => {
                let started_at = std::time::Instant::now();
                m.suspended();
                let mut suspended = Suspended(m.clone(), Some(std::sync::Mutex::new(future)));
                match call.poll(suspended.future(), &door, &mut prepared.delivering) {
                    std::task::Poll::Ready((mut instance, result)) => {
                        suspended.1 = None;
                        let ran = call.finish(prepared, result, &mut instance);
                        m.resumed(Some(instance));
                        ran
                    }
                    std::task::Poll::Pending => {
                        // Holding the mod's `Arc`s, it keeps them until it
                        // ends: the mod's other calls don't run meanwhile.
                        if let Some(arcs) = &prepared.arcs {
                            arcs.waits();
                        }
                        let ends = call_wait(m).map(|w| started_at + w);
                        if let Some(ends) = ends {
                            waiting.0.lock().unwrap_or_else(|e| e.into_inner()).push(
                                WaitingSystem {
                                    ends,
                                    pending: Arc::downgrade(&slot),
                                    m: Arc::downgrade(m),
                                    system: system.name.clone(),
                                },
                            );
                        }
                        *pending = Some(Pending {
                            call: suspended,
                            prepared,
                            door,
                            _writes: pending_writes.add(&m.path, writes.clone()),
                            ends,
                            _in_call: InCall::new(&call.state.locals.values),
                            depth,
                        });
                        // A closure observer's captures are lent to it
                        // too: dropped before it ends, they're let go
                        // (`Kept::in_call`).
                        if let Some(kept) = call.state.captures.as_mut() {
                            kept.in_call = true;
                        }
                        return;
                    }
                }
            }
        };
        done(ran, commands);
    }
}

/// A call that couldn't start, or keep what it did, because another call
/// of its mod waits on the machine ([`bridge::BUSY`]): a skip, not a
/// failure.
fn is_busy(e: &crate::failures::CallFailure) -> bool {
    e.kind == crate::ModFailureKind::Host && e.message == bridge::BUSY
}

/// What a call ran into, as its system's: its commands queued, its
/// failure to the policy.
fn report(
    m: &Arc<LoadedMod>,
    name: &str,
    ran: Ran,
    commands: &mut Commands,
    policy: &ModFailurePolicy,
    frame: u64,
    depth: u32,
) {
    match ran {
        Ok((calls, mut snapshot)) => {
            let m = m.clone();
            let name = name.to_owned();
            commands.queue(move |world: &mut World| {
                apply(world, &m, &name, calls, &mut snapshot, depth)
            });
        }
        Err((e, calls)) => {
            // What it logged before failing explains the failure, so
            // it's still shown; its other commands are dropped.
            let lines: Vec<_> = calls
                .iter()
                .filter_map(|call| match call {
                    HostCall::Log { site, args } => bridge::log_line(m, *site, args),
                    _ => None,
                })
                .collect();
            if !lines.is_empty() {
                commands.queue(move |world: &mut World| {
                    world.write_message_batch(lines);
                });
            }
            match decide(m, name, e, policy, frame) {
                Ok(failure) => {
                    commands.queue(move |world: &mut World| {
                        world.write_message(ModReport::Failed(failure));
                    });
                }
                // As a panic in the game's own system would: Bevy
                // carries it out of `app.update()`.
                Err(panic) => std::panic::panic_any(panic),
            }
        }
    }
}

/// The parameters of every mod system's Bevy system, after its input:
/// the queries its parameters need, then what any call may use.
macro_rules! mod_system {
    ($world:expr, $specs:expr, |$($input:ident: $ty:ty)?| $given:ident, $commands:ident => $body:expr) => {
        (
            ParamBuilder,
            $specs
                .into_iter()
                .map(|spec: QuerySpec| {
                    QueryParamBuilder::new_box(move |b: &mut QueryBuilder<FilteredEntityMut>| {
                        for id in &spec.reads {
                            b.ref_id(*id);
                        }
                        for id in &spec.writes {
                            b.mut_id(*id);
                        }
                        for id in &spec.with {
                            b.with_id(*id);
                        }
                        for id in &spec.without {
                            b.without_id(*id);
                        }
                        if let Some((owned, mine)) = spec.owned {
                            b.or(|b| {
                                b.without_id(owned);
                                b.with_id(mine);
                            });
                        }
                    })
                })
                .collect::<Vec<_>>(),
            ParamBuilder,
            ParamBuilder,
            ParamBuilder,
            ParamBuilder,
            ParamBuilder,
            ParamBuilder,
            ParamBuilder,
            ParamBuilder,
        )
            .build_state($world)
            .build_any_system(
                move |$($input: $ty,)?
                      ticks: SystemChangeTick,
                      mut queries: Vec<Query<FilteredEntityMut>>,
                      time: Option<Res<Time>>,
                      mod_messages: Option<Res<ModMessages>>,
                      asset_server: Option<Res<AssetServer>>,
                      policy: Res<ModFailurePolicy>,
                      frame: Res<ModFrame>,
                      registry: Res<AppTypeRegistry>,
                      triggers: Option<Res<ModTriggers>>,
                      mut $commands: Commands| {
                    let $given = Given {
                        ticks: &ticks,
                        queries: &mut queries,
                        time: time.as_deref(),
                        mod_messages: mod_messages.as_deref(),
                        assets: asset_server.as_deref(),
                        policy: &policy,
                        frame: frame.0,
                        registry: &registry,
                        triggers: triggers.as_deref(),
                    };
                    $body
                },
            )
    };
}

/// The mod's system `system` as a Bevy system, for `world`.
pub(crate) fn build(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &Arc<LoadedMod>,
    system: &SystemInfo,
) -> impl System<In = (), Out = ()> + use<> {
    let (mut runner, specs) = Runner::new(world, bindings, m, system);
    mod_system!(world, specs, | | given, commands => runner.call(given, &mut commands, None))
}

/// What an observer runs for: the game's event, or the entity a
/// lifecycle event is about.
#[derive(Clone, Copy)]
pub(crate) enum Fired<'a> {
    Event(&'a dyn PartialReflect),
    Lifecycle(Entity),
    /// A mod's own event, laid out as the observer's (their key says so).
    Own(&'a crate::messages::Sent),
}

/// A mod's observer: its `Runner`, shared with what polls its call
/// while it waits on the machine (an editor plugin's), and its queries'
/// access, to build that.
struct Observing {
    runner: Arc<std::sync::Mutex<Runner>>,
    specs: Vec<QuerySpec>,
}

impl Observing {
    fn new(runner: Runner, specs: &[QuerySpec]) -> Observing {
        Observing {
            runner: Arc::new(std::sync::Mutex::new(runner)),
            specs: specs.to_vec(),
        }
    }

    /// One call, for an event. A call that waits on the machine goes on
    /// in the frames after (`resume_observers`): Bevy's trigger returns
    /// now. Meanwhile the observer's events are missed, and counted, as
    /// the plugin's other observers' are.
    fn call(&self, given: Given, commands: &mut Commands, fired: Fired) {
        let mut runner = self.runner.lock().unwrap_or_else(|e| e.into_inner());
        if runner.waits() {
            runner.m.missed_event();
            return;
        }
        runner.call(given, commands, Some(fired));
        if runner.waits() {
            let (runner, specs) = (Arc::downgrade(&self.runner), self.specs.clone());
            commands.queue(move |world: &mut World| resume_later(world, runner, specs));
        }
    }
}

/// Observers' calls waiting on the machine: for each, a Bevy system with
/// the observer's queries that polls it, run by [`resume_observers`].
/// Each says whether its call still waits.
#[derive(Resource, Default)]
struct WaitingObservers(Vec<WaitingObserver>);

/// An observer's poll, and the observer (its call dropped if the poll
/// can't run).
struct WaitingObserver {
    poll: Box<dyn System<In = (), Out = bool>>,
    runner: std::sync::Weak<std::sync::Mutex<Runner>>,
}

/// Adds the poll of `runner`'s waiting call to [`WaitingObservers`]: a
/// Bevy system with the observer's queries (`specs`), which polls the
/// call as a system's own is polled, and ends when the call does, or when
/// the observer is gone (unloaded, reloaded, despawned: its call dropped
/// with it, its wait ended).
fn resume_later(
    world: &mut World,
    runner: std::sync::Weak<std::sync::Mutex<Runner>>,
    specs: Vec<QuerySpec>,
) {
    let observer = runner.clone();
    let system = mod_system!(world, specs, | | given, commands => {
        let Some(runner) = runner.upgrade() else {
            return false;
        };
        let mut runner = runner.lock().unwrap_or_else(|e| e.into_inner());
        if !runner.waits() {
            return false;
        }
        runner.call(given, &mut commands, None);
        runner.waits()
    });
    let mut poll: Box<dyn System<In = (), Out = bool>> = Box::new(system);
    poll.initialize(world);
    world
        .get_resource_or_init::<WaitingObservers>()
        .0
        .push(WaitingObserver {
            poll,
            runner: observer,
        });
}

/// Polls the calls of mods' observers that wait on the machine, once a
/// frame (in `First`, after mods load, so an unloaded mod's are gone):
/// one that ends then applies its changes and commands here, so the
/// frame's systems see them, as they see what an observer did before
/// them.
pub fn resume_observers(world: &mut World) {
    // Systems' calls past their bound go first, polled or not.
    drop_overdue(world);
    let Some(mut waiting) = world
        .get_resource_mut::<WaitingObservers>()
        .map(|mut w| std::mem::take(&mut w.0))
    else {
        return;
    };
    waiting.retain_mut(|w| match w.poll.run((), world) {
        Ok(waits) => waits,
        // Its poll can't run (only a missing resource does that): the
        // call goes, as one past its bound does, and the plugin's
        // suspension ends with it.
        Err(_) => {
            if let Some(runner) = w.runner.upgrade() {
                let runner = runner.lock().unwrap_or_else(|e| e.into_inner());
                *runner.pending.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            false
        }
    });
    // Those that started waiting meanwhile (in commands applied here) after.
    let mut w = world.resource_mut::<WaitingObservers>();
    waiting.append(&mut w.0);
    w.0 = waiting;
}

/// The mod's observer `system` (added with `app.add_observer`) as a Bevy
/// observer of the game's event `E`, for `world`. It runs when Bevy runs
/// observers for a triggered `E`, as a Rust observer would: what it
/// changes through its queries at once, its commands at the next flush.
pub(crate) fn observer<E: Event + Reflect>(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &Arc<LoadedMod>,
    system: &SystemInfo,
    captures: Option<crate::captures::Kept>,
) -> Observer {
    let (mut runner, specs) = Runner::new(world, bindings, m, system);
    runner.state.captures = captures;
    let observing = Observing::new(runner, &specs);
    let system = mod_system!(world, specs, |on: On<E>| given, commands => {
        observing.call(given, &mut commands, Fired::Event(on.event().as_partial_reflect()))
    });
    Observer::new(system)
}

/// The mod's observer `system` of a mod's own event, the one `key`
/// names ([`crate::messages::ModMessages::key`]): a Bevy observer of
/// every [`ModEvent`], running the mod's for those with its key.
pub(crate) fn own_observer(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &Arc<LoadedMod>,
    system: &SystemInfo,
    key: String,
    captures: Option<crate::captures::Kept>,
) -> Observer {
    let (mut runner, specs) = Runner::new(world, bindings, m, system);
    runner.state.captures = captures;
    let observing = Observing::new(runner, &specs);
    let system = mod_system!(world, specs, |on: On<ModEvent>| given, commands => {
        if on.event().key == key {
            observing.call(given, &mut commands, Fired::Own(&on.event().value));
        }
    });
    Observer::new(system)
}

/// The mod's observer `system` of Bevy's lifecycle event `P` (`Add<()>`,
/// ..) as a Bevy observer, for `world`: [`Observer::with_components`]
/// gives the components it's about, as `On<Add<T>>` does in Rust.
pub(crate) fn lifecycle_observer<P: EventPattern<Event: EntityEvent>>(
    world: &mut World,
    bindings: &OxeonBindings,
    m: &Arc<LoadedMod>,
    system: &SystemInfo,
    captures: Option<crate::captures::Kept>,
) -> Observer {
    let (mut runner, specs) = Runner::new(world, bindings, m, system);
    runner.state.captures = captures;
    let observing = Observing::new(runner, &specs);
    let system = mod_system!(world, specs, |on: On<P>| given, commands => {
        observing.call(given, &mut commands, Fired::Lifecycle(on.event().event_target()))
    });
    Observer::new(system)
}

/// Starts loading what the call asked for with `AssetServer::load`, and
/// records the handles under the ids the mod holds; the ids new to its
/// table. Done as the call returns, so the values it wrote can hold them;
/// each load checked (path, type, room in the table) before any starts.
fn load_assets(
    m: &LoadedMod,
    assets: Option<&AssetServer>,
    calls: &[HostCall],
) -> Result<Vec<u64>, String> {
    // Every load is checked before any starts, so a call refused here
    // loads nothing.
    let mut loads = Vec::new();
    for call in calls {
        let HostCall::LoadAsset { ty, id, path } = call else {
            continue;
        };
        let name = m
            .command_components
            .get(*ty as usize)
            .ok_or("an asset of an unknown type")?;
        let asset = *m.asset_types.get(name).ok_or_else(|| {
            format!("`{name}` isn't an asset type the game's types hold handles to")
        })?;
        let path = std::str::from_utf8(path).map_err(|_| "an asset path that isn't UTF-8")?;
        let parsed = bevy_asset::AssetPath::try_parse(path)
            .map_err(|e| format!("`{path}` isn't an asset path: {e}"))?;
        // A mod reaches the game's own assets only: nothing outside its
        // asset folders (whatever `AssetPlugin::unapproved_path_mode` the
        // game chose), and no other source (`http://..`).
        if parsed.is_unapproved() {
            return Err(format!("`{path}` is outside the game's assets"));
        }
        if !matches!(parsed.source(), bevy_asset::io::AssetSourceId::Default) {
            return Err(format!(
                "`{path}` names an asset source: mods load from the game's assets"
            ));
        }
        loads.push((asset, *id, path, parsed.into_owned()));
    }
    if loads.is_empty() {
        return Ok(Vec::new());
    }
    let server = assets.ok_or("the game has no `AssetServer` (`AssetPlugin`)")?;
    m.handles.room_for(loads.iter().map(|(_, id, ..)| *id))?;
    // Those new to the mod's table: dropped again if the call fails.
    let mut new = Vec::new();
    for (asset, id, path, parsed) in loads {
        let handle = server.load_builder().load_erased(asset, parsed);
        match m.handles.loaded(id, path, &handle) {
            Ok(true) => new.push(id),
            Ok(false) => {}
            Err(e) => {
                m.handles.forget(&new);
                return Err(e);
            }
        }
    }
    Ok(new)
}

/// Applies a call's commands, messages and log lines, at a sync point.
fn apply(
    world: &mut World,
    m: &Arc<LoadedMod>,
    system: &str,
    calls: Vec<HostCall>,
    snapshot: &mut Snapshot,
    depth: u32,
) {
    if m.module.calls_editor()
        && let Some(hook) = world.get_resource::<crate::editor::EditorHook>().copied()
    {
        (hook.apply)(world);
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    // What its commands set off (observers of what they insert, remove or
    // trigger: a mod's, or the game's whose commands set off a mod's)
    // runs one level deeper, so a loop through lifecycle observers is
    // bounded as one through triggers is (see `Call::run`).
    let outer = world
        .get_resource_mut::<ModTriggers>()
        .map(|mut t| std::mem::replace(&mut t.depth, depth + 1));
    let owned = std::mem::take(&mut snapshot.owned);
    let result = bridge::apply_commands(world, &registry.read(), m, calls, snapshot, owned, depth);
    if let (Some(outer), Some(mut t)) = (outer, world.get_resource_mut::<ModTriggers>()) {
        t.depth = outer;
    }
    // The captures of the closure observers its commands despawned are
    // dropped now, as Bevy drops a closure with its observer.
    crate::captures::run_drops(world, m);
    // Checked when the call returned, so this only fails if something the
    // checks don't cover went wrong: reported like any failure.
    if let Err(e) = result {
        let policy = world.resource::<ModFailurePolicy>().clone();
        let frame = world.resource::<ModFrame>().0;
        match decide(m, system, e.into(), &policy, frame) {
            Ok(failure) => {
                world.write_message(ModReport::Failed(failure));
            }
            Err(panic) => std::panic::panic_any(panic),
        }
    }
}

#[cfg(test)]
mod tests {
    /// A call that finds the mod's `Arc`s held by one waiting on the
    /// machine (having passed `is_suspended` before that one suspended)
    /// gets `BUSY` from `enter`, mapped as `prepare` and `finish` map it:
    /// a skip, not a failure for the policy. Other failures aren't.
    #[test]
    fn arcs_held_by_a_waiting_call_skip_others() {
        use crate::failures::CallFailure;
        let shared = crate::captures::ArcShared::new(Default::default());
        let waiting = shared.enter().expect("free");
        waiting.waits();
        let e = CallFailure::from(shared.enter().map(|_| ()).unwrap_err());
        assert!(super::is_busy(&e), "{}", e.message);
        assert!(!super::is_busy(&CallFailure {
            kind: crate::ModFailureKind::Panic,
            message: super::bridge::BUSY.to_owned(),
        }));
        assert!(!super::is_busy(&CallFailure::from("other".to_owned())));
        // Ended, the next call holds them.
        drop(waiting);
        assert!(shared.enter().is_ok());
    }

    /// Rows the module claims are refused past the mod's memory, before
    /// the host makes room for them.
    #[test]
    fn rows_past_the_mods_memory_are_refused() {
        let mut buf = Vec::new();
        assert!(super::grow(&mut buf, 8, 16, 4, 1 << 20).is_ok());
        assert_eq!(buf.len(), 8 + 64);
        let err = super::grow(&mut buf, 8, u32::MAX as usize, 2, 64 << 20).unwrap_err();
        assert!(err.contains("more than the mod's memory can hold"), "{err}");
        assert!(super::grow(&mut buf, 8, usize::MAX, 2, usize::MAX).is_err());
        assert_eq!(buf.len(), 8 + 64);
    }

    /// Queries Bevy refuses together are found as its access check finds
    /// them; disjoint ones (`With<A>` against `Without<A>`) and readers
    /// aren't.
    #[test]
    fn conflicting_queries_are_found() {
        use super::{QuerySpec, conflicting};
        use bevy_ecs::component::ComponentId;
        let (t, a) = (ComponentId::new(1), ComponentId::new(2));
        let spec = |reads: &[ComponentId],
                    writes: &[ComponentId],
                    with: &[ComponentId],
                    without: &[ComponentId]| {
            QuerySpec {
                reads: reads.to_vec(),
                writes: writes.to_vec(),
                with: [reads, writes, with].concat(),
                without: without.to_vec(),
                owned: None,
            }
        };
        let write = spec(&[], &[t], &[], &[]);
        let read = spec(&[t], &[], &[], &[]);
        assert_eq!(
            conflicting(&[spec(&[a], &[], &[], &[]), write, spec(&[], &[t], &[], &[])]),
            Some((1, 2))
        );
        assert_eq!(
            conflicting(&[read, spec(&[], &[t], &[], &[])]),
            Some((0, 1))
        );
        assert_eq!(conflicting(&[spec(&[t], &[t], &[], &[])]), Some((0, 0)));
        assert_eq!(
            conflicting(&[spec(&[t], &[], &[], &[]), spec(&[t], &[], &[], &[])]),
            None
        );
        assert_eq!(
            conflicting(&[spec(&[], &[t], &[a], &[]), spec(&[], &[t], &[], &[a])]),
            None
        );
    }
}
