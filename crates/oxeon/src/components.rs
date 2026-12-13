//! The components mods use: the game's, through reflection, or the mod's
//! own, stored as the mod's bytes.
//!
//! A struct a mod declares and uses as a component (in a query or a
//! command) becomes a dynamic Bevy component named `{mod path}::{Name}`,
//! laid out exactly as the mod lays it out, so its bytes are copied as they
//! are. Reloading a mod with the same layout reuses the component, so the
//! data survives hot reloads; a changed layout gets a new component.
//!
//! A dependency's type (`common@0.1::Score`, `oxeon_compiler::is_shared_type`)
//! is shared: every mod depending on that package uses one component, or
//! one resource, as plugins compiled into one Rust app would. Its layout,
//! all the way down, must be the same in each ([`SharedTypes`]).

use std::alloc::Layout as MemoryLayout;
use std::any::TypeId;
use std::borrow::Cow;
use std::ptr::NonNull;

use bevy_ecs::component::{ComponentCloneBehavior, ComponentDescriptor, ComponentId, StorageType};
use bevy_ecs::prelude::*;
use bevy_ecs::ptr::OwningPtr;
use bevy_ecs::reflect::ReflectComponent;
use bevy_reflect::{Reflect, TypeRegistry};
use oxeon_compiler::Layout;
use oxeon_compiler::layout::{LayoutRef, Layouts};

use crate::bindings::OxeonBindings;

/// Dynamic components registered for mods, by name, whether it's shared
/// (kept apart, so no mod's path can make a name of its own match a shared
/// one) and layout.
#[derive(Resource, Default)]
pub(crate) struct ModComponents(Vec<(String, bool, Layout, ComponentId)>);

#[cfg(test)]
impl ModComponents {
    /// The component registered as `name` (with any layout).
    pub fn id_of(&self, name: &str) -> ComponentId {
        self.0
            .iter()
            .find(|(n, ..)| n == name)
            .map(|(.., id)| *id)
            .expect("registered")
    }
}

/// A component a mod refers to by name.
#[derive(Clone)]
pub(crate) enum ComponentRef {
    /// One of the game's, exposed with `expose_to_mods`.
    Host {
        type_id: TypeId,
        reflect: ReflectComponent,
        id: Option<ComponentId>,
    },
    /// Declared by the mod.
    Mod { id: ComponentId, size: usize },
}

impl ComponentRef {
    /// Finds (or, for the mod's own, registers) the component `name`.
    pub fn resolve(
        world: &mut World,
        registry: &TypeRegistry,
        bindings: &OxeonBindings,
        mod_path: &str,
        layouts: &Layouts,
        name: &str,
    ) -> Result<ComponentRef, String> {
        if let Some(&type_id) = bindings.components.get(name) {
            let reflect = registry
                .get_type_data::<ReflectComponent>(type_id)
                .ok_or_else(|| format!("`{name}` isn't reflected as a component"))?
                .clone();
            let id = world.components().get_id(type_id);
            return Ok(ComponentRef::Host {
                type_id,
                reflect,
                id,
            });
        }
        let layout = layouts.get(name).ok_or_else(|| {
            format!("`{name}` isn't one of the game's components or a struct the mod declares")
        })?;
        own_type(name, layout)?;
        let id = mod_component(
            world,
            &qualified(mod_path, name),
            oxeon_compiler::is_shared_type(name),
            layout,
        )?;
        Ok(ComponentRef::Mod {
            id,
            size: layout.size(),
        })
    }
}

/// Refuses a mod's own type holding a `String` or a `Vec` (in a field, or
/// a field's field): Bevy keeps a mod's own components, resources and
/// messages as their bytes, and those would point into the mod's memory
/// of one call, gone after it.
pub(crate) fn own_type(name: &str, layout: LayoutRef<'_>) -> Result<(), String> {
    if layout.has_heap() {
        return Err(format!(
            "`{name}` holds a `String` or a `Vec`, which only the game's types can: a mod's own components, resources, messages and events hold numbers, `bool`, `char`, and structs, enums and `Option`s of those"
        ));
    }
    Ok(())
}

/// The dynamic component for a mod's struct, registering it the first time.
/// `shared` for a dependency's type ([`qualified`] leaves its name as it is).
pub(crate) fn mod_component(
    world: &mut World,
    name: &str,
    shared: bool,
    layout: LayoutRef<'_>,
) -> Result<ComponentId, String> {
    own_type(name, layout)?;
    let layout = layout.layout();
    world.init_resource::<ModComponents>();
    if let Some((.., id)) = world
        .resource::<ModComponents>()
        .0
        .iter()
        .find(|(n, s, l, _)| n == name && *s == shared && l == layout)
    {
        return Ok(*id);
    }
    let memory = MemoryLayout::from_size_align(layout.size as usize, layout.align.max(1) as usize)
        .map_err(|e| format!("`{name}` has an invalid layout: {e}"))?
        .pad_to_align();
    // SAFETY: the component is plain bytes (numbers, `bool`, `char`): no drop
    // function is needed, it's Send and Sync, and it has no relationships.
    let descriptor = unsafe {
        ComponentDescriptor::new_with_layout(
            Cow::Owned(name.to_owned()),
            StorageType::Table,
            memory,
            None,
            true,
            false,
            ComponentCloneBehavior::Default,
            None,
        )
    };
    let id = world.register_component_with_descriptor(descriptor);
    world
        .resource_mut::<ModComponents>()
        .0
        .push((name.to_owned(), shared, layout.clone(), id));
    Ok(id)
}

/// The memory layout a mod component was registered with (its size
/// rounded up to its alignment).
fn registered_layout(world: &World, id: ComponentId) -> MemoryLayout {
    world
        .components()
        .get_info(id)
        .expect("a mod component is registered before it's used")
        .layout()
}

/// A mod component's first `size` bytes on `entity`.
///
/// # Panics
///
/// If `size` is larger than the component.
pub(crate) fn read_bytes(
    world: &World,
    entity: Entity,
    id: ComponentId,
    size: usize,
) -> Option<Vec<u8>> {
    let registered = registered_layout(world, id).size();
    assert!(
        size <= registered,
        "reading {size} bytes of a {registered}-byte component"
    );
    let ptr = world.get_by_id(entity, id)?;
    // SAFETY: the component's storage holds `registered >= size` bytes, all
    // initialized: they're only ever written from initialized buffers
    // (zeroed ones, or copies of the mod's memory) by `insert_bytes` and
    // `write_bytes`, and Bevy copies them as they are.
    Some(unsafe { std::slice::from_raw_parts(ptr.as_ptr(), size) }.to_vec())
}

/// Overwrites the start of a mod component on `entity` with `bytes`
/// (marking it changed). `false` if the entity doesn't have it.
///
/// # Panics
///
/// If `bytes` is longer than the component.
pub(crate) fn write_bytes(
    world: &mut World,
    entity: Entity,
    id: ComponentId,
    bytes: &[u8],
) -> bool {
    let registered = registered_layout(world, id).size();
    assert!(
        bytes.len() <= registered,
        "writing {} bytes into a {registered}-byte component",
        bytes.len()
    );
    let Some(value) = world.get_mut_by_id(entity, id) else {
        return false;
    };
    // SAFETY: the component's storage holds `registered >= bytes.len()`
    // bytes, and it has no Rust type, so any bytes are a valid value.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), value.into_inner().as_ptr(), bytes.len());
    }
    true
}

/// Adds (or replaces) a mod component on `entity`: `bytes`, then zeros up
/// to the component's size.
///
/// # Panics
///
/// If `bytes` is longer than the component.
pub(crate) fn insert_bytes(world: &mut World, entity: Entity, id: ComponentId, bytes: &[u8]) {
    let layout = registered_layout(world, id);
    assert!(
        bytes.len() <= layout.size(),
        "inserting {} bytes as a {}-byte component",
        bytes.len(),
        layout.size()
    );
    if layout.size() == 0 {
        // Nothing to copy: an aligned, non-null pointer will do.
        let ptr = NonNull::new(std::ptr::without_provenance_mut::<u8>(layout.align()))
            .expect("an alignment isn't zero");
        // SAFETY: a zero-sized value needs no memory, only an aligned pointer.
        unsafe {
            world
                .entity_mut(entity)
                .insert_by_id(id, OwningPtr::new(ptr));
        }
        return;
    }
    // SAFETY: `layout` has a non-zero size.
    let ptr = NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) })
        .unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
    // SAFETY: the allocation holds `layout.size() >= bytes.len()` bytes, is
    // aligned for the component, and is fully initialized (zeroed, then
    // `bytes`). The component has no Rust type and no drop function, so any
    // bytes are a valid value; Bevy copies it out, and the allocation is
    // freed after.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.as_ptr(), bytes.len());
        world
            .entity_mut(entity)
            .insert_by_id(id, OwningPtr::new(ptr));
        std::alloc::dealloc(ptr.as_ptr(), layout);
    }
}

/// A component of a bundle a mod inserts: the game's, built, or the mod's
/// own, as its bytes.
pub(crate) enum BundlePart {
    Host {
        id: ComponentId,
        /// Of the component's own type (checked by `insert_bundle`).
        value: Box<dyn Reflect>,
        type_id: TypeId,
    },
    Mod {
        id: ComponentId,
        bytes: Vec<u8>,
    },
}

/// Adds (or replaces) `parts` on `entity` as one bundle, as Bevy inserts
/// a tuple: its lifecycle observers run once for them all, each seeing
/// every part in place.
///
/// # Panics
///
/// If a mod part's bytes are longer than its component, or a part's
/// value isn't of its component's type.
pub(crate) fn insert_bundle(world: &mut World, entity: Entity, parts: Vec<BundlePart>) {
    // Each value at an address of its own, which Bevy moves it out of.
    // (`dealloc` frees the memory after, not the value.)
    let mut ids = Vec::with_capacity(parts.len());
    let mut values: Vec<(NonNull<u8>, MemoryLayout)> = Vec::with_capacity(parts.len());
    for part in parts {
        match part {
            BundlePart::Host { id, value, type_id } => {
                assert_eq!(
                    value.as_any().type_id(),
                    type_id,
                    "a bundle's value isn't of its component's type"
                );
                let layout = MemoryLayout::for_value(&*value);
                // A `Box` of a value of this layout: freed with it below
                // (a zero-sized one has no allocation).
                let ptr =
                    NonNull::new(Box::into_raw(value).cast::<u8>()).expect("a box isn't null");
                ids.push(id);
                values.push((ptr, layout));
            }
            BundlePart::Mod { id, bytes } => {
                let layout = registered_layout(world, id);
                assert!(
                    bytes.len() <= layout.size(),
                    "inserting {} bytes as a {}-byte component",
                    bytes.len(),
                    layout.size()
                );
                let ptr = if layout.size() == 0 {
                    NonNull::new(std::ptr::without_provenance_mut::<u8>(layout.align()))
                        .expect("an alignment isn't zero")
                } else {
                    // SAFETY: `layout` has a non-zero size; the allocation
                    // holds `layout.size() >= bytes.len()` bytes, zeroed then
                    // `bytes`, and a mod's component has no Rust type, so
                    // any bytes are a valid value.
                    unsafe {
                        let ptr = NonNull::new(std::alloc::alloc_zeroed(layout))
                            .unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
                        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.as_ptr(), bytes.len());
                        ptr
                    }
                };
                ids.push(id);
                values.push((ptr, layout));
            }
        }
    }
    // SAFETY: each pointer holds a valid value of its component's type
    // (the game's checked above to be of its `TypeId`, whose component is
    // `id`; a mod's laid out as registered), owned here and moved out by
    // Bevy, so each allocation is only freed after, never dropped.
    unsafe {
        world
            .entity_mut(entity)
            .insert_by_ids(&ids, values.iter().map(|(ptr, _)| OwningPtr::new(*ptr)));
        for (ptr, layout) in values {
            if layout.size() != 0 {
                std::alloc::dealloc(ptr.as_ptr(), layout);
            }
        }
    }
}

/// Resources mods declare (`#[derive(Resource)]`), each a dynamic component
/// on an entity of its own, by qualified name. Only the mod that declares
/// one uses it.
#[derive(Resource, Default)]
pub(crate) struct ModResources(Vec<ModResource>);

pub(crate) struct ModResource {
    /// `{mod path}::{Name}`, or a shared one's name (`common@0.1::Score`).
    name: String,
    shared: bool,
    pub id: ComponentId,
    pub size: usize,
    pub entity: Entity,
}

fn resource_name(mod_path: &str, name: &str) -> String {
    qualified(mod_path, name)
}

/// The Bevy name of the mod `mod_path`'s own type `name` (as the compiler
/// names it, `crate::enemy::Speed`): `{mod path}::enemy::Speed`. A
/// dependency's shared type keeps its name (`common@0.1::Score`).
pub(crate) fn qualified(mod_path: &str, name: &str) -> String {
    if oxeon_compiler::is_shared_type(name) {
        return name.to_owned();
    }
    let path = name
        .strip_prefix(oxeon_compiler::OWN_PREFIX)
        .unwrap_or(name);
    format!("{mod_path}::{path}")
}

/// The mod's resource `name`, if it was added.
pub(crate) fn mod_resource<'w>(
    world: &'w World,
    mod_path: &str,
    name: &str,
) -> Option<&'w ModResource> {
    let qualified = resource_name(mod_path, name);
    let shared = oxeon_compiler::is_shared_type(name);
    world
        .get_resource::<ModResources>()?
        .0
        .iter()
        .find(|r| r.name == qualified && r.shared == shared && world.get_entity(r.entity).is_ok())
}

/// Adds the mod's resource `name` (`init_resource` when `bytes` is
/// `None`: all zeros, and an existing one is kept), or replaces it
/// (`insert_resource`). One with the same layout survives hot reloads.
pub(crate) fn set_mod_resource(
    world: &mut World,
    mod_path: &str,
    name: &str,
    layout: LayoutRef<'_>,
    bytes: Option<&[u8]>,
) -> Result<(), String> {
    own_type(name, layout)?;
    let qualified = resource_name(mod_path, name);
    let shared = oxeon_compiler::is_shared_type(name);
    // Named apart from a component of the same struct, which queries see.
    let id = mod_component(world, &format!("{qualified} (resource)"), shared, layout)?;
    world.init_resource::<ModResources>();
    let existing = world
        .resource::<ModResources>()
        .0
        .iter()
        .position(|r| r.name == qualified && r.shared == shared);
    if let Some(i) = existing {
        let (old_id, entity) = {
            let r = &world.resource::<ModResources>().0[i];
            (r.id, r.entity)
        };
        if old_id == id && world.get_entity(entity).is_ok() {
            if let Some(bytes) = bytes {
                write_bytes(world, entity, id, bytes);
            }
            return Ok(());
        }
        // Its layout changed (or it's gone): start again.
        if world.get_entity(entity).is_ok() {
            world.despawn(entity);
        }
        world.resource_mut::<ModResources>().0.remove(i);
    }
    let zeros = vec![0; layout.size()];
    let entity = world.spawn_empty().id();
    insert_bytes(world, entity, id, bytes.unwrap_or(&zeros));
    world.resource_mut::<ModResources>().0.push(ModResource {
        name: qualified,
        shared,
        id,
        size: layout.size(),
        entity,
    });
    Ok(())
}

/// Removes a mod's resources, when the mod is removed (or restarted): its
/// own, and the shared ones no other loaded mod uses ([`SharedTypes`]).
pub(crate) fn remove_mod_resources(world: &mut World, mod_path: &str) {
    let used: Vec<String> = world
        .get_resource::<SharedTypes>()
        .map(|s| s.used_by_others(mod_path))
        .unwrap_or_default();
    let Some(mut resources) = world.get_resource_mut::<ModResources>() else {
        return;
    };
    let prefix = format!("{mod_path}::");
    let mut gone = Vec::new();
    resources.0.retain(|r| {
        // (A shared one no mod uses any more, as when a reload drops the
        // dependency, goes too.)
        let keep = if r.shared {
            used.contains(&r.name)
        } else {
            !r.name.starts_with(&prefix)
        };
        if !keep {
            gone.push(r.entity);
        }
        keep
    });
    for entity in gone {
        if world.get_entity(entity).is_ok() {
            world.despawn(entity);
        }
    }
}

/// The dependencies' types the loaded mods share (`common@0.1::Score`):
/// each one's layout, all the way down, and the mods using it. A mod whose
/// copy is laid out otherwise is refused while another mod uses it, so
/// every mod reads and writes one value the same way.
#[derive(Resource, Default)]
pub(crate) struct SharedTypes(std::collections::HashMap<String, SharedType>);

pub(crate) struct SharedType {
    /// `ModMessages::key`: the name and every layout under it.
    key: String,
    /// The mods (by path) using it, the first first.
    users: Vec<String>,
}

impl SharedTypes {
    /// Checks the shared types in `layouts` (a module of the mod at
    /// `mod_path`) against those the other loaded mods use, then makes
    /// them the mod's (in place of an earlier version's).
    pub fn take(&mut self, mod_path: &str, layouts: &Layouts) -> Result<(), String> {
        let mine: Vec<(String, String)> = layouts
            .iter()
            .filter(|l| oxeon_compiler::is_shared_type(l.name()))
            .map(|l| {
                (
                    l.name().to_owned(),
                    crate::messages::ModMessages::key(l.name(), l),
                )
            })
            .collect();
        for (name, key) in &mine {
            if let Some(t) = self.0.get(name)
                && t.key != *key
                && let Some(other) = t.users.iter().find(|u| *u != mod_path)
            {
                let shown = oxeon_compiler::shown_type_names(name);
                let krate = name.split('@').next().unwrap_or(name);
                return Err(format!(
                    "`{shown}` is laid out differently than in the mod `{other}`, which uses it too: mods share `{krate}`'s types only when they're built with the same version of `{krate}` (`{}`)",
                    name.split("::").next().unwrap_or(name)
                ));
            }
        }
        self.release(mod_path);
        for (name, key) in mine {
            let t = self.0.entry(name).or_insert_with(|| SharedType {
                key: key.clone(),
                users: Vec::new(),
            });
            t.key = key;
            t.users.push(mod_path.to_owned());
        }
        Ok(())
    }

    /// The mod at `mod_path` no longer uses its shared types.
    pub fn release(&mut self, mod_path: &str) {
        self.0.retain(|_, t| {
            t.users.retain(|u| u != mod_path);
            !t.users.is_empty()
        });
    }

    /// The shared types a mod other than `mod_path` uses.
    fn used_by_others(&self, mod_path: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, t)| t.users.iter().any(|u| u != mod_path))
            .map(|(n, _)| n.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxeon_compiler::FieldLayout;

    fn component(world: &mut World, size: u32, align: u32) -> ComponentId {
        let layout = Layout {
            name: "T".to_owned(),
            size,
            align,
            // A byte, if it has room for one.
            fields: (size > 0)
                .then(|| FieldLayout {
                    name: "0".to_owned(),
                    ty: "u8".to_owned(),
                    offset: 0,
                })
                .into_iter()
                .collect(),
            ..Layout::default()
        };
        let layouts = Layouts::new([layout]).expect("valid");
        let layout = layouts.get("T").expect("there");
        mod_component(world, &format!("test::T{size}x{align}"), false, layout).expect("registers")
    }

    #[test]
    fn bytes_round_trip() {
        let mut world = World::new();
        let id = component(&mut world, 12, 4);
        let e = world.spawn_empty().id();
        let bytes: Vec<u8> = (1..=12).collect();
        insert_bytes(&mut world, e, id, &bytes);
        assert_eq!(read_bytes(&world, e, id, 12), Some(bytes));
        assert!(write_bytes(&mut world, e, id, &[9; 12]));
        assert_eq!(read_bytes(&world, e, id, 12), Some(vec![9; 12]));
    }

    #[test]
    fn a_short_insert_is_zero_filled() {
        let mut world = World::new();
        let id = component(&mut world, 8, 8);
        let e = world.spawn_empty().id();
        insert_bytes(&mut world, e, id, &[1, 2, 3]);
        assert_eq!(
            read_bytes(&world, e, id, 8),
            Some(vec![1, 2, 3, 0, 0, 0, 0, 0])
        );
        let ptr = world.get_by_id(e, id).expect("inserted").as_ptr();
        assert_eq!(ptr.align_offset(8), 0, "stored aligned");
    }

    #[test]
    fn a_zero_sized_component() {
        let mut world = World::new();
        let id = component(&mut world, 0, 1);
        let e = world.spawn_empty().id();
        insert_bytes(&mut world, e, id, &[]);
        assert_eq!(read_bytes(&world, e, id, 0), Some(vec![]));
    }

    #[test]
    #[should_panic(expected = "inserting 9 bytes as a 8-byte component")]
    fn inserting_too_much_panics() {
        let mut world = World::new();
        let id = component(&mut world, 8, 4);
        let e = world.spawn_empty().id();
        insert_bytes(&mut world, e, id, &[0; 9]);
    }

    #[test]
    #[should_panic(expected = "writing 9 bytes into a 8-byte component")]
    fn writing_too_much_panics() {
        let mut world = World::new();
        let id = component(&mut world, 8, 4);
        let e = world.spawn_empty().id();
        insert_bytes(&mut world, e, id, &[0; 8]);
        write_bytes(&mut world, e, id, &[0; 9]);
    }

    #[test]
    #[should_panic(expected = "reading 9 bytes of a 8-byte component")]
    fn reading_too_much_panics() {
        let mut world = World::new();
        let id = component(&mut world, 8, 4);
        let e = world.spawn_empty().id();
        insert_bytes(&mut world, e, id, &[0; 8]);
        read_bytes(&world, e, id, 9);
    }
}
