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
use crate::captures::Image;

/// Dynamic components registered for mods, by name, whether it's shared
/// (kept apart, so no mod's path can make a name of its own match a shared
/// one) and layout; then those kept by the host with what they own, with
/// the whole shape of what they own and what they hold: a resource's an
/// [`Image`], a component's an [`OwnedValue`].
#[derive(Resource, Default)]
pub(crate) struct ModComponents(
    Vec<(String, bool, Layout, ComponentId)>,
    Vec<(ComponentId, oxeon_compiler::HeapShape, Kept)>,
);

/// What a kept component holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kept {
    /// A resource's value: an [`Image`].
    Resource,
    /// A component's value on an entity: an [`OwnedValue`].
    Component,
}

impl ModComponents {
    /// Whether `id` is a resource of a mod's that owns memory, kept as an
    /// [`Image`] ([`mod_resource_component`]), not as its bytes.
    pub fn is_kept(&self, id: ComponentId) -> bool {
        self.kept(id).is_some_and(|(_, k)| k == Kept::Resource)
    }

    /// Whether `id` is a component of a mod's that owns memory, kept as an
    /// [`OwnedValue`] ([`mod_component`]), not as its bytes.
    pub fn is_owned(&self, id: ComponentId) -> bool {
        self.kept(id).is_some_and(|(_, k)| k == Kept::Component)
    }

    /// The shape of what the kept resource or component `id` owns, and
    /// which it is.
    fn kept(&self, id: ComponentId) -> Option<(&oxeon_compiler::HeapShape, Kept)> {
        self.1
            .iter()
            .find(|(k, ..)| *k == id)
            .map(|(_, s, kind)| (s, *kind))
    }
}

/// A mod's component owning memory (a `String`, a `Vec`) on an entity:
/// the host's copy of its value with what it owns, as an [`Image`], its
/// room counted in the mod's [`KeptBytes`] while it's there. Dropped with
/// the component (despawned, removed, replaced), it stops counting.
#[derive(Debug)]
pub(crate) struct OwnedValue {
    image: Image,
    rooms: KeptBytes,
}

impl OwnedValue {
    pub fn image(&self) -> &Image {
        &self.image
    }

    /// The value, to change in place what doesn't change its room (the
    /// entities it names).
    pub fn image_mut(&mut self) -> &mut Image {
        &mut self.image
    }

    /// Replaces the value, whose room the caller counted
    /// ([`KeptBytes::set_with`]).
    pub fn replace_counted(&mut self, image: Image) {
        self.image = image;
    }
}

impl Drop for OwnedValue {
    fn drop(&mut self) {
        self.rooms.add_components(-(self.image.room() as isize));
    }
}

/// The values a call's commands insert into components owning memory,
/// copied when it returned, in the order they're inserted: their room
/// counted in the mod's [`KeptBytes`] from then on ([`KeptBytes::reserve`]),
/// so systems of one mod running at once can't take more than the cap
/// together. Each becomes an [`OwnedValue`] as it applies
/// ([`OwnedImages::next`]); those left when this is dropped (a call
/// failing after its check, commands not applied) stop counting.
#[derive(Default)]
pub(crate) struct OwnedImages {
    images: std::collections::VecDeque<Image>,
    rooms: Option<KeptBytes>,
}

impl OwnedImages {
    /// The next value, now the component's: its room stays counted
    /// until the [`OwnedValue`] is dropped.
    pub fn next(&mut self) -> Option<OwnedValue> {
        let image = self.images.pop_front()?;
        Some(OwnedValue {
            image,
            rooms: self.rooms.clone()?,
        })
    }
}

impl Drop for OwnedImages {
    fn drop(&mut self) {
        if let Some(rooms) = &self.rooms {
            let left = self
                .images
                .iter()
                .fold(0usize, |a, i| a.saturating_add(i.room()));
            rooms.add_components(-(left as isize));
        }
    }
}

/// How [`KeptBytes::local_name`] starts (no resource's name does).
const LOCAL: &str = "{local}";

/// What the mod's components owning memory take, all together
/// ([`OwnedValue`]), is counted under this name, with its messages and
/// events owning memory while the host holds them
/// ([`crate::messages::Sent`]).
const COMPONENTS: &str = "{components}";

/// The bytes a mod's resources own, as the host keeps them between calls
/// (each one's [`Image::room`], by its qualified name), counted against
/// [`KeptBytes::cap`]: systems of one mod run at the same time, so the
/// count is shared. A reload starts it again from the resources kept.
/// Systems' `Local`s are counted with them (by [`KeptBytes::local_name`]),
/// and its components owning memory, all together ([`OwnedValue`]): those
/// outlive a reload, so a mod's count does too ([`KeptBytes::of_mod`]).
#[derive(Default, Debug, Clone)]
pub(crate) struct KeptBytes(
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, usize>>>,
);

/// Each mod's [`KeptBytes`], by path: the same count for each version of
/// a mod, as its components owning memory stay through reloads.
#[derive(Resource, Default)]
pub(crate) struct ModKeptBytes(std::collections::HashMap<String, KeptBytes>);

impl ModKeptBytes {
    /// The count of the mod `mod_path`, if it has one.
    pub fn get(&self, mod_path: &str) -> Option<&KeptBytes> {
        self.0.get(mod_path)
    }
}

impl KeptBytes {
    /// The count of the mod `mod_path` (a new one the first time).
    pub fn of_mod(world: &mut World, mod_path: &str) -> KeptBytes {
        world
            .get_resource_or_init::<ModKeptBytes>()
            .0
            .entry(mod_path.to_owned())
            .or_default()
            .clone()
    }

    /// What everything counted takes now.
    pub fn total(&self) -> usize {
        let counted = self.0.lock().unwrap_or_else(|e| e.into_inner());
        counted.values().fold(0, |a, n| a.saturating_add(*n))
    }

    /// Drops the count of the mod `mod_path`, unloaded, when none of its
    /// components owning memory is left (nor reserved): a mod loaded
    /// under that path again starts a new one.
    pub fn forget_mod(world: &mut World, mod_path: &str) {
        let Some(mut all) = world.get_resource_mut::<ModKeptBytes>() else {
            return;
        };
        let unused = all.0.get(mod_path).is_some_and(|k| {
            let counted = k.0.lock().unwrap_or_else(|e| e.into_inner());
            counted.get(COMPONENTS).copied().unwrap_or(0) == 0
        });
        if unused {
            all.0.remove(mod_path);
        }
    }

    /// Counts `delta` more bytes for the mod's components owning memory
    /// (fewer if negative).
    fn add_components(&self, delta: isize) {
        let mut counted = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let n = counted.entry(COMPONENTS.to_owned()).or_default();
        // (Not while unwinding: this runs in drops, and a second panic
        // would abort.)
        debug_assert!(
            std::thread::panicking() || n.checked_add_signed(delta).is_some(),
            "components owning memory uncounted past 0 ({n} {delta:+})"
        );
        *n = n.saturating_add_signed(delta);
    }

    /// Counts `images`, the values a call's commands insert into
    /// components owning memory, all or none: `Err` if they'd take more
    /// than `cap` with what everything takes now (the reservations of
    /// the mod's other systems' calls not applied yet among them).
    pub fn reserve(&self, images: Vec<Image>, cap: usize) -> Result<OwnedImages, String> {
        if images.is_empty() {
            return Ok(OwnedImages::default());
        }
        let more = images
            .iter()
            .fold(0usize, |a, i| a.saturating_add(i.room()));
        let mut counted = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let total = counted.values().fold(more, |a, r| a.saturating_add(*r));
        if total > cap {
            return Err(Self::too_much(cap));
        }
        let n = counted.entry(COMPONENTS.to_owned()).or_default();
        *n = n.saturating_add(more);
        Ok(OwnedImages {
            images: images.into(),
            rooms: Some(self.clone()),
        })
    }

    /// The most a mod's resources may own together: 16 MiB, or the mod's
    /// memory if that's smaller (each call holds them all).
    pub fn cap(memory: usize) -> usize {
        MAX_KEPT_RESOURCE_BYTES.min(memory)
    }

    /// `Err` if the mod's resources would own more than `cap` together
    /// with `rooms` (by qualified name) replacing what those take now.
    pub fn check(&self, rooms: &[(String, usize)], cap: usize) -> Result<(), String> {
        let counted = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self::check_in(&counted, rooms, cap)
    }

    fn check_in(
        counted: &std::collections::HashMap<String, usize>,
        rooms: &[(String, usize)],
        cap: usize,
    ) -> Result<(), String> {
        let others = counted
            .iter()
            .filter(|(n, _)| !rooms.iter().any(|(r, _)| r == *n))
            .map(|(_, r)| *r);
        let total = rooms
            .iter()
            .map(|(_, r)| *r)
            .chain(others)
            .fold(0, usize::saturating_add);
        if total > cap {
            return Err(Self::too_much(cap));
        }
        Ok(())
    }

    /// Counts the resources `rooms` names as taking those rooms, all or
    /// none: `Err` if they'd take more than `cap` with the others. What
    /// they took before is returned, for [`KeptBytes::restore`] if the
    /// copies aren't kept after all. (Checked and counted at once, as
    /// systems of one mod run at the same time.)
    pub fn set(&self, rooms: &[(String, usize)], cap: usize) -> Result<Counted, String> {
        self.set_with(rooms, 0, cap)
    }

    /// [`KeptBytes::set`], with the mod's components owning memory taking
    /// `components` bytes more (fewer if negative: the values a call
    /// changed, each by what it takes now less what it took).
    pub fn set_with(
        &self,
        rooms: &[(String, usize)],
        components: isize,
        cap: usize,
    ) -> Result<Counted, String> {
        let mut counted = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = counted.get(COMPONENTS).copied().unwrap_or(0);
        let mut rooms = rooms.to_vec();
        if components != 0 {
            rooms.push((COMPONENTS.to_owned(), now.saturating_add_signed(components)));
        }
        Self::check_in(&counted, &rooms, cap)?;
        Ok(Counted(
            rooms
                .iter()
                .filter(|(name, _)| name != COMPONENTS)
                .map(|(name, room)| (name.clone(), counted.insert(name.clone(), *room)))
                .collect(),
            {
                let n = counted.entry(COMPONENTS.to_owned()).or_default();
                *n = n.saturating_add_signed(components);
                components
            },
        ))
    }

    /// Counts again what [`KeptBytes::set`] replaced.
    pub fn restore(&self, before: Counted) {
        let mut counted = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for (name, room) in before.0 {
            match room {
                Some(room) => counted.insert(name, room),
                None => counted.remove(&name),
            };
        }
        let n = counted.entry(COMPONENTS.to_owned()).or_default();
        *n = n.saturating_add_signed(-before.1);
    }

    /// Why a resource can't keep what it owns.
    pub fn too_much(cap: usize) -> String {
        let cap = if cap.is_multiple_of(1 << 20) {
            format!("{} MiB", cap >> 20)
        } else {
            format!("{cap} bytes")
        };
        format!(
            "the mod's resources, components, messages, events and systems' `Local`s would own more than {cap} of `String`s and `Vec`s together, which the host keeps between calls"
        )
    }

    /// The name a system's `Local` is counted under: the system's
    /// `runner` (one per Bevy system) and the parameter.
    pub fn local_name(runner: u64, param: usize) -> String {
        format!("{LOCAL}{runner}:{param}")
    }

    /// Stops counting what `names` took (a system's `Local`s, gone with
    /// it).
    pub fn forget(&self, names: impl IntoIterator<Item = String>) {
        let mut counted = self.0.lock().unwrap_or_else(|e| e.into_inner());
        for name in names {
            counted.remove(&name);
        }
    }

    /// Counts again what the resources of `mod_path` the world holds own
    /// (after a reload, which kept them, or a plugin call adding them),
    /// with the systems' `Local`s and the components as counted.
    pub fn count(&self, world: &World, mod_path: &str) {
        let mut rooms = self.0.lock().unwrap_or_else(|e| e.into_inner());
        rooms.retain(|name, _| {
            name.starts_with(LOCAL)
                || name == COMPONENTS
                || name.starts_with(crate::captures::ArcStore::ROOM_NAME)
        });
        let Some(resources) = world.get_resource::<ModResources>() else {
            return;
        };
        let prefix = format!("{mod_path}::");
        for r in &resources.0 {
            if !r.shared
                && r.name.starts_with(&prefix)
                && let Some(image) = read_image(world, r.entity, r.id)
            {
                rooms.insert(r.name.clone(), image.room());
            }
        }
    }
}

/// What resources took before [`KeptBytes::set`] counted them anew, and
/// the bytes it counted the components as taking more.
#[must_use]
pub(crate) struct Counted(Vec<(String, Option<usize>)>, isize);

/// What a resource's component name ends with, apart from a component of
/// the same struct, which queries see.
const RESOURCE_SUFFIX: &str = " (resource)";

/// The most bytes a mod's resources may own all together, kept by the
/// host between calls ([`KeptBytes`]), when the mod's memory is larger.
pub const MAX_KEPT_RESOURCE_BYTES: usize = 16 << 20;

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
    /// Declared by the mod. One owning memory (`owned`, the shape of what
    /// it owns) holds an [`OwnedValue`], not its bytes.
    Mod {
        id: ComponentId,
        size: usize,
        owned: Option<std::sync::Arc<oxeon_compiler::HeapShape>>,
    },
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
        own_component_type(name, layout)?;
        let id = mod_component(
            world,
            &qualified(mod_path, name),
            oxeon_compiler::is_shared_type(name),
            layout,
        )?;
        Ok(ComponentRef::Mod {
            id,
            size: layout.size(),
            owned: layout
                .has_heap()
                .then(|| std::sync::Arc::new(crate::captures::layout_shape(layout))),
        })
    }
}

/// Refuses a shared component (a dependency's, [`SharedTypes`]) holding a
/// `String` or a `Vec`: those hold plain data.
pub(crate) fn own_component_type(name: &str, layout: LayoutRef<'_>) -> Result<(), String> {
    if layout.has_heap() && oxeon_compiler::is_shared_type(name) {
        return Err(format!(
            "`{name}` is a component mods share, and holds a `String` or a `Vec`: a shared component holds numbers, `bool`, `char`, and structs, enums and `Option`s of those (a mod's own components may hold `String`s and `Vec`s)"
        ));
    }
    Ok(())
}

/// Refuses a shared resource (a dependency's, [`SharedTypes`]) holding a
/// `String` or a `Vec`: those hold plain data.
pub(crate) fn own_resource_type(name: &str, layout: LayoutRef<'_>) -> Result<(), String> {
    if layout.has_heap() && oxeon_compiler::is_shared_type(name) {
        return Err(format!(
            "`{name}` is a resource mods share, and holds a `String` or a `Vec`: a shared resource holds numbers, `bool`, `char`, and structs, enums and `Option`s of those (a mod's own resources may hold `String`s and `Vec`s)"
        ));
    }
    Ok(())
}

/// The dynamic component for a mod's struct, registering it the first time.
/// `shared` for a dependency's type ([`qualified`] leaves its name as it is).
/// One owning memory (a `String`, a `Vec`) holds the host's copy of the
/// value, an [`OwnedValue`]: each call gets it placed in its memory, and
/// one taking it `&mut` gives it back.
pub(crate) fn mod_component(
    world: &mut World,
    name: &str,
    shared: bool,
    layout: LayoutRef<'_>,
) -> Result<ComponentId, String> {
    // (`name` is qualified: a shared one's is its own.)
    if shared {
        own_component_type(name, layout)?;
    }
    let kept = layout.has_heap().then_some(Kept::Component);
    register(world, name, shared, layout, kept)
}

/// The dynamic component holding a mod's resource `name` (`{qualified}
/// (resource)`), registering it the first time. One whose type owns
/// memory (a `String`, a `Vec`) holds the host's copy of the value, an
/// [`Image`], which [`read_image`] and [`write_image`] reach: each call
/// gets it placed in its memory, and one taking it `ResMut` gives it back.
pub(crate) fn mod_resource_component(
    world: &mut World,
    name: &str,
    shared: bool,
    layout: LayoutRef<'_>,
) -> Result<ComponentId, String> {
    own_resource_type(name, layout)?;
    let name = format!("{name}{RESOURCE_SUFFIX}");
    register(
        world,
        &name,
        shared,
        layout,
        layout.has_heap().then_some(Kept::Resource),
    )
}

/// An [`Image`] in a component's storage, dropped with it.
///
/// # Safety
///
/// `ptr` holds an `Image` (the component was registered by [`register`]
/// with `kept`).
unsafe fn drop_image(ptr: OwningPtr<'_>) {
    // SAFETY: as the caller promises.
    unsafe { ptr.drop_as::<Image>() }
}

/// An [`OwnedValue`] in a component's storage, dropped with it.
///
/// # Safety
///
/// `ptr` holds an `OwnedValue` (the component was registered by
/// [`register`] with [`Kept::Component`]).
unsafe fn drop_owned(ptr: OwningPtr<'_>) {
    // SAFETY: as the caller promises.
    unsafe { ptr.drop_as::<OwnedValue>() }
}

fn register(
    world: &mut World,
    name: &str,
    shared: bool,
    layout: LayoutRef<'_>,
    kept: Option<Kept>,
) -> Result<ComponentId, String> {
    // `kept` and, for a kept one, the whole shape of what it owns are
    // part of the key: the top-level layout names nested types only, so
    // one holding an `Image` and one of plain bytes can share it (a nested
    // struct that stopped or started owning memory), as can two whose
    // nested types own different things (`Vec<Item>`, `Item` changed),
    // and the old copy must never be read as the new type.
    let shape = kept.map(|k| (crate::captures::layout_shape(layout), k));
    let layout = layout.layout();
    world.init_resource::<ModComponents>();
    let components = world.resource::<ModComponents>();
    if let Some((.., id)) = components.0.iter().find(|(n, s, l, id)| {
        n == name
            && *s == shared
            && l == layout
            && components.kept(*id) == shape.as_ref().map(|(s, k)| (s, *k))
    }) {
        return Ok(*id);
    }
    if let Some((shape, kind)) = shape {
        // SAFETY: the component holds an `Image` or an `OwnedValue` (Send
        // and Sync), which `drop_image` or `drop_owned` drops; it isn't
        // cloned (its bytes would be freed twice), and it has no
        // relationships.
        let (memory, drop): (_, unsafe fn(OwningPtr<'_>)) = match kind {
            Kept::Resource => (MemoryLayout::new::<Image>(), drop_image),
            Kept::Component => (MemoryLayout::new::<OwnedValue>(), drop_owned),
        };
        let descriptor = unsafe {
            ComponentDescriptor::new_with_layout(
                Cow::Owned(name.to_owned()),
                StorageType::Table,
                memory,
                Some(drop),
                true,
                false,
                ComponentCloneBehavior::Ignore,
                None,
            )
        };
        let id = world.register_component_with_descriptor(descriptor);
        let mut components = world.resource_mut::<ModComponents>();
        components
            .0
            .push((name.to_owned(), shared, layout.clone(), id));
        components.1.push((id, shape, kind));
        return Ok(id);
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

/// Whether `id` is kept by the host, a resource's [`Image`] or a
/// component's [`OwnedValue`]: never read or written as bytes.
fn is_kept(world: &World, id: ComponentId) -> bool {
    world
        .get_resource::<ModComponents>()
        .is_some_and(|c| c.kept(id).is_some())
}

fn is_kept_resource(world: &World, id: ComponentId) -> bool {
    world
        .get_resource::<ModComponents>()
        .is_some_and(|c| c.is_kept(id))
}

/// Adds (or replaces) the mod component `id`, one owning memory, on
/// `entity`: `value`.
///
/// # Panics
///
/// If `id` isn't a component owning memory.
pub(crate) fn insert_owned(world: &mut World, entity: Entity, id: ComponentId, value: OwnedValue) {
    assert!(
        world
            .get_resource::<ModComponents>()
            .is_some_and(|c| c.is_owned(id)),
        "inserting a value owning memory as a component that doesn't"
    );
    OwningPtr::make(value, |ptr| {
        // SAFETY: `ptr` holds an `OwnedValue`, which the component holds.
        unsafe {
            world.entity_mut(entity).insert_by_id(id, ptr);
        }
    });
}

/// A mod's component owning memory ([`mod_component`]): its value on
/// `entity`.
pub(crate) fn read_owned(world: &World, entity: Entity, id: ComponentId) -> Option<&Image> {
    if !world
        .get_resource::<ModComponents>()
        .is_some_and(|c| c.is_owned(id))
    {
        return None;
    }
    let ptr = world.get_by_id(entity, id)?;
    // SAFETY: a component owning memory holds an `OwnedValue`.
    Some(unsafe { ptr.deref::<OwnedValue>() }.image())
}

/// Sets the mod `mod_path`'s component owning memory `id` on `entity` to
/// `image` (adding it if the entity hasn't one), marking it changed: the
/// host's own write (reflection, a save loaded), counted as a mod's
/// system's is. `Err`, with nothing changed, if the mod's values would
/// then own more than `cap` together, or the entity is gone.
pub(crate) fn set_owned(
    world: &mut World,
    entity: Entity,
    id: ComponentId,
    image: Image,
    mod_path: &str,
    cap: usize,
) -> Result<(), String> {
    let rooms = KeptBytes::of_mod(world, mod_path);
    match read_owned(world, entity, id).map(Image::room) {
        Some(old) => {
            let more = (image.room() as isize).saturating_sub(old as isize);
            // (Counted from now on: the value replaces the old one below.)
            let _ = rooms.set_with(&[], more, cap)?;
            let value = world
                .get_mut_by_id(entity, id)
                .expect("the component was just read");
            // SAFETY: a component owning memory holds an `OwnedValue`.
            unsafe { value.into_inner().deref_mut::<OwnedValue>() }.replace_counted(image);
        }
        None => {
            if world.get_entity(entity).is_err() {
                return Err("the entity is gone".to_owned());
            }
            let mut images = rooms.reserve(vec![image], cap)?;
            let value = images.next().expect("the image just reserved");
            insert_owned(world, entity, id, value);
        }
    }
    Ok(())
}

/// Sets the mod `mod_path`'s resource owning memory `name` (laid out as
/// `layout`) to `image`, adding it if the mod hasn't: as [`set_owned`].
pub(crate) fn set_kept_resource(
    world: &mut World,
    mod_path: &str,
    name: &str,
    layout: LayoutRef<'_>,
    image: Image,
    cap: usize,
) -> Result<(), String> {
    let rooms = KeptBytes::of_mod(world, mod_path);
    let counted = rooms.set(&[(resource_name(mod_path, name), image.room())], cap)?;
    if let Err(e) = set_mod_resource(world, mod_path, name, layout, Some(image)) {
        rooms.restore(counted);
        return Err(e);
    }
    Ok(())
}

/// A kept resource's value ([`mod_resource_component`]) on `entity`.
pub(crate) fn read_image(world: &World, entity: Entity, id: ComponentId) -> Option<&Image> {
    if !is_kept_resource(world, id) {
        return None;
    }
    let ptr = world.get_by_id(entity, id)?;
    // SAFETY: a kept resource's component holds an `Image`.
    Some(unsafe { ptr.deref::<Image>() })
}

/// Replaces a kept resource's value on `entity` (marking it changed), or
/// adds it. `false` if `id` isn't a kept resource.
pub(crate) fn write_image(
    world: &mut World,
    entity: Entity,
    id: ComponentId,
    image: Image,
) -> bool {
    if !is_kept_resource(world, id) {
        return false;
    }
    if let Some(value) = world.get_mut_by_id(entity, id) {
        // SAFETY: a kept resource's component holds an `Image`.
        *unsafe { value.into_inner().deref_mut::<Image>() } = image;
        return true;
    }
    OwningPtr::make(image, |ptr| {
        // SAFETY: `ptr` holds an `Image`, which the component holds.
        unsafe {
            world.entity_mut(entity).insert_by_id(id, ptr);
        }
    });
    true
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
    if is_kept(world, id) {
        return None;
    }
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
    if is_kept(world, id) {
        return false;
    }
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
    assert!(!is_kept(world, id), "inserting bytes as a kept resource");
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
    /// The mod's own, owning memory.
    Owned {
        id: ComponentId,
        value: OwnedValue,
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
            BundlePart::Owned { id, value } => {
                assert!(
                    world
                        .get_resource::<ModComponents>()
                        .is_some_and(|c| c.is_owned(id)),
                    "inserting a value owning memory as a component that doesn't"
                );
                let ptr = NonNull::new(Box::into_raw(Box::new(value)).cast::<u8>())
                    .expect("a box isn't null");
                ids.push(id);
                values.push((ptr, MemoryLayout::new::<OwnedValue>()));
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

pub(crate) fn resource_name(mod_path: &str, name: &str) -> String {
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
    bytes: Option<Image>,
) -> Result<(), String> {
    let qualified = resource_name(mod_path, name);
    let shared = oxeon_compiler::is_shared_type(name);
    // Named apart from a component of the same struct, which queries see.
    let id = mod_resource_component(world, &qualified, shared, layout)?;
    let kept = layout.has_heap();
    if !kept && bytes.as_ref().is_some_and(|b| !b.relocs.is_empty()) {
        return Err(format!("`{name}` holds pointers but no `String` or `Vec`"));
    }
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
                if kept {
                    write_image(world, entity, id, bytes);
                } else {
                    write_bytes(world, entity, id, &bytes.bytes);
                }
            }
            return Ok(());
        }
        // Its layout changed (or it's gone): start again.
        if world.get_entity(entity).is_ok() {
            world.despawn(entity);
        }
        world.resource_mut::<ModResources>().0.remove(i);
    }
    // (All zeros is the `Default` of a type deriving it: an empty
    // `String` or `Vec` holds no memory.)
    let value = bytes.unwrap_or_else(|| Image::plain(vec![0; layout.size()]));
    let entity = world.spawn_empty().id();
    if kept {
        write_image(world, entity, id, value);
    } else {
        insert_bytes(world, entity, id, &value.bytes);
    }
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
/// own, and the shared ones no other mod uses ([`SharedTypes`]).
pub(crate) fn remove_mod_resources(world: &mut World, mod_path: &str) {
    let used: Vec<String> = world
        .get_resource::<SharedTypes>()
        .map(|s| s.used_by_others(mod_path))
        .unwrap_or_default();
    let prefix = format!("{mod_path}::");
    remove_resources_where(world, |r| {
        if r.shared {
            !used.contains(&r.name)
        } else {
            r.name.starts_with(&prefix)
        }
    });
}

/// Removes the shared resources among `names` that no mod uses any more
/// ([`SharedTypes`]): as when a reload drops the dependency.
pub(crate) fn remove_unused_shared_resources(world: &mut World, names: &[String]) {
    let used: Vec<String> = world
        .get_resource::<SharedTypes>()
        .map(|s| s.used_by_others(""))
        .unwrap_or_default();
    remove_resources_where(world, |r| {
        r.shared && names.contains(&r.name) && !used.contains(&r.name)
    });
}

fn remove_resources_where(world: &mut World, gone: impl Fn(&ModResource) -> bool) {
    let Some(mut resources) = world.get_resource_mut::<ModResources>() else {
        return;
    };
    let mut entities = Vec::new();
    resources.0.retain(|r| {
        let remove = gone(r);
        if remove {
            entities.push(r.entity);
        }
        !remove
    });
    for e in entities {
        if world.get_entity(e).is_ok() {
            world.despawn(e);
        }
    }
}

/// The dependencies' types mods share (`common@0.1#..::Score`): what each
/// installed mod uses, and what each compiled version waiting to be
/// installed will, each type with its [`ModMessages::key`] (its layout all
/// the way down). A mod whose copy is laid out otherwise than another
/// mod's (installed or waiting) is refused, so every mod reads and writes
/// one value the same way.
///
/// It follows what's installed: a version is [`reserve`](Self::reserve)d
/// when it compiles, and the [`Reservation`] becomes the mod's when it's
/// installed ([`Reservation::install`]); one dropped first (a failure after
/// it, an install superseded or never applied) gives its types back.
///
/// [`ModMessages::key`]: crate::messages::ModMessages::key
#[derive(Resource, Default, Clone)]
pub(crate) struct SharedTypes(std::sync::Arc<std::sync::Mutex<Registry>>);

/// Shared type names with their keys.
type Uses = Vec<(String, String)>;

#[derive(Default)]
pub(crate) struct Registry {
    /// By mod path: what its installed version uses.
    installed: std::collections::HashMap<String, Uses>,
    /// By reservation: a compiled version's mod path, and what it uses.
    waiting: std::collections::HashMap<u64, (String, Uses)>,
    next: u64,
}

impl Registry {
    /// Who uses `name` (installed or waiting), with its key: mod paths.
    fn users<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        let installed = self.installed.iter();
        let waiting = self.waiting.values().map(|(p, u)| (p, u));
        installed.chain(waiting).flat_map(move |(path, uses)| {
            uses.iter()
                .filter(move |(n, _)| n == name)
                .map(move |(_, key)| (path.as_str(), key.as_str()))
        })
    }
}

/// A compiled version's shared types, held for it until it's installed
/// ([`Reservation::install`]) or dropped.
pub(crate) struct Reservation {
    registry: std::sync::Arc<std::sync::Mutex<Registry>>,
    ticket: Option<u64>,
}

impl SharedTypes {
    fn lock(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Checks the shared types in `layouts` (a module of the mod at
    /// `mod_path`) against those the other mods use or will, then holds
    /// them for this version until it's installed.
    pub fn reserve(&self, mod_path: &str, layouts: &Layouts) -> Result<Reservation, String> {
        let mine: Uses = layouts
            .iter()
            .filter(|l| oxeon_compiler::is_shared_type(l.name()))
            .map(|l| {
                (
                    l.name().to_owned(),
                    crate::messages::ModMessages::key(l.name(), l),
                )
            })
            .collect();
        let mut registry = self.lock();
        for (name, key) in &mine {
            if let Some((other, _)) = registry
                .users(name)
                .find(|(path, k)| *path != mod_path && k != key)
            {
                let shown = oxeon_compiler::shown_type_names(name);
                let krate = shown.split("::").next().unwrap_or(&shown);
                let shared = name.split("::").next().unwrap_or(name);
                let version = shared.split('#').next().unwrap_or(shared);
                return Err(format!(
                    "`{shown}` is laid out differently than in the mod `{other}`, which uses it too: mods share `{krate}`'s types only when they're built with the same version of `{krate}` (`{version}`) from the same place"
                ));
            }
        }
        let ticket = registry.next;
        registry.next += 1;
        registry.waiting.insert(ticket, (mod_path.to_owned(), mine));
        Ok(Reservation {
            registry: self.0.clone(),
            ticket: Some(ticket),
        })
    }

    /// The installed mod at `mod_path` is gone.
    pub fn remove(&self, mod_path: &str) {
        self.lock().installed.remove(mod_path);
    }

    /// The shared types a mod other than `mod_path` uses, installed or
    /// waiting.
    fn used_by_others(&self, mod_path: &str) -> Vec<String> {
        let registry = self.lock();
        let installed = registry.installed.iter();
        let waiting = registry.waiting.values().map(|(p, u)| (p, u));
        let mut names: Vec<String> = installed
            .chain(waiting)
            .filter(|(p, _)| *p != mod_path)
            .flat_map(|(_, uses)| uses.iter().map(|(n, _)| n.clone()))
            .collect();
        names.sort();
        names.dedup();
        names
    }
}

impl Reservation {
    /// Its version is installed: its types become the mod's, in place of
    /// the previous version's. The shared types that version used and
    /// this one doesn't.
    pub fn install(mut self) -> Vec<String> {
        let ticket = self.ticket.take().expect("installed once");
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        let Some((path, uses)) = registry.waiting.remove(&ticket) else {
            return Vec::new();
        };
        let old = registry.installed.insert(path, uses.clone());
        old.unwrap_or_default()
            .into_iter()
            .filter(|(n, _)| !uses.iter().any(|(m, _)| m == n))
            .map(|(n, _)| n)
            .collect()
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(ticket) = self.ticket {
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            registry.waiting.remove(&ticket);
        }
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

    /// A module's layouts with the shared `common@0.1::P`, its one field
    /// named `field`; none with `None`.
    fn shared(field: Option<&str>) -> Layouts {
        Layouts::new(field.map(|f| Layout {
            name: "common@0.1::P".to_owned(),
            size: 4,
            align: 4,
            fields: vec![FieldLayout {
                name: f.to_owned(),
                ty: "u32".to_owned(),
                offset: 0,
            }],
            ..Layout::default()
        }))
        .expect("valid")
    }

    /// The registry follows what's installed: a version that compiled and
    /// was dropped before it was installed (a failure after its check, or
    /// an install superseded by a newer version or never applied) holds
    /// nothing; one installed holds its types until its mod is removed or
    /// a version without them is installed.
    #[test]
    fn shared_types_follow_what_is_installed() {
        let types = SharedTypes::default();
        // Compiled, then a failure: given back.
        let a = types.reserve("a", &shared(Some("x"))).expect("first");
        assert!(types.reserve("b", &shared(Some("y"))).is_err());
        drop(a);
        let b = types.reserve("b", &shared(Some("y"))).expect("given back");
        drop(b);
        // Installed: held, also against a waiting version of another mod.
        let a = types.reserve("a", &shared(Some("x"))).expect("first");
        assert_eq!(a.install(), Vec::<String>::new());
        let e = types.reserve("b", &shared(Some("y"))).err().expect("held");
        assert!(e.contains("in the mod `a`"), "{e}");
        // `a`'s own next version may change it.
        let a2 = types.reserve("a", &shared(Some("y"))).expect("its own");
        // Superseded before it's installed: `a`'s installed one holds.
        let a3 = types.reserve("a", &shared(None)).expect("without it");
        drop(a2);
        assert!(types.reserve("b", &shared(Some("y"))).is_err());
        // The version without it installed: given back, and named so its
        // resource can go.
        assert_eq!(a3.install(), ["common@0.1::P"]);
        let b = types.reserve("b", &shared(Some("y"))).expect("given back");
        // Waiting, it holds too.
        assert!(types.reserve("c", &shared(Some("x"))).is_err());
        assert_eq!(types.used_by_others("a"), ["common@0.1::P"]);
        b.install();
        types.remove("b");
        assert!(types.used_by_others("").is_empty());
        types
            .reserve("c", &shared(Some("x")))
            .expect("gone with `b`");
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

    /// A mod's own resource may own memory (kept as an image); a shared one
    /// (#500, a dependency's) may not: mods share plain data only.
    #[test]
    fn a_shared_resource_owning_memory_is_refused() {
        let holding = |name: &str| Layout {
            name: name.to_owned(),
            size: 12,
            align: 4,
            fields: vec![FieldLayout {
                name: "text".to_owned(),
                ty: "String".to_owned(),
                offset: 0,
            }],
            ..Layout::default()
        };
        let layouts = Layouts::new([holding("common@0.1::Log"), holding("Notes")]).expect("valid");
        let mut world = World::new();
        let shared = layouts.get("common@0.1::Log").expect("there");
        let err = mod_resource_component(&mut world, "common@0.1::Log", true, shared)
            .expect_err("refused");
        assert!(err.contains("is a resource mods share"), "{err}");
        let own = layouts.get("Notes").expect("there");
        let id = mod_resource_component(&mut world, "m::Notes", false, own).expect("kept");
        assert!(is_kept(&world, id));
    }

    /// The same for a component: a mod's own may own memory, a shared one
    /// may not. Its value counts against the mod's room while it's there.
    #[test]
    fn a_shared_component_owning_memory_is_refused() {
        let holding = |name: &str| Layout {
            name: name.to_owned(),
            size: 12,
            align: 4,
            fields: vec![FieldLayout {
                name: "text".to_owned(),
                ty: "String".to_owned(),
                offset: 0,
            }],
            ..Layout::default()
        };
        let layouts =
            Layouts::new([holding("common@0.1::Tag"), holding("crate::Name")]).expect("valid");
        let mut world = World::new();
        let shared = layouts.get("common@0.1::Tag").expect("there");
        let err = mod_component(&mut world, "common@0.1::Tag", true, shared).expect_err("refused");
        assert!(err.contains("is a component mods share"), "{err}");
        let own = layouts.get("crate::Name").expect("there");
        let id = mod_component(&mut world, "m::Name", false, own).expect("kept");
        assert!(world.resource::<ModComponents>().is_owned(id));
        assert!(!world.resource::<ModComponents>().is_kept(id));
        // Never read or written as bytes.
        let rooms = KeptBytes::default();
        let e = world.spawn_empty().id();
        let plain = |n: usize| vec![Image::plain(vec![0; n])];
        let mut reserved = rooms.reserve(plain(12), 24).expect("room");
        insert_owned(&mut world, e, id, reserved.next().expect("one"));
        assert_eq!(read_bytes(&world, e, id, 12), None);
        assert!(!write_bytes(&mut world, e, id, &[0; 12]));
        assert!(rooms.reserve(plain(13), 24).is_err());
        // Reserved, then not applied: given back.
        drop(rooms.reserve(plain(12), 24).expect("room"));
        world.despawn(e);
        assert!(rooms.reserve(plain(24), 24).is_ok());
    }
}
