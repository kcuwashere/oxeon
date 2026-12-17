//! Reflection for the types mods declare: what they are, and their values
//! as Bevy reflection sees them.
//!
//! A mod's components and resources are dynamic Bevy components: plain
//! bytes, laid out as the mod lays them out, with no Rust type behind
//! them. [`ModTypes`] (a resource) describes each one: its mod, name,
//! derives, docs, fields with their types and offsets, and its Bevy
//! [`ComponentId`]. [`ModType::reflect`] reads a value as a
//! [`DynamicStruct`] (or [`DynamicTupleStruct`]), and [`ModType::apply`]
//! writes one back, so inspectors, editors and saving can work through Bevy
//! reflection as they do for Rust types. A `String` field reads as a
//! `String`, a `Vec` as a [`DynamicList`]: a value owning memory, which
//! the host keeps as an [`Image`], is rebuilt from what's written
//! ([`rebuild`]) and counted against the mod's cap as the mod's own
//! writes are, so an edit past it is refused and changes nothing.
//!
//! ```ignore
//! let types = world.resource::<ModTypes>();
//! for ty in types.iter().filter(|t| t.kind == ModTypeKind::Component) {
//!     println!("{} ({} bytes)", ty.qualified_name(), ty.size);
//! }
//! ```

use std::collections::HashMap;

use bevy_ecs::component::ComponentId;
use bevy_ecs::prelude::*;
use bevy_reflect::enums::{DynamicEnum, DynamicVariant};
use bevy_reflect::list::DynamicList;
use bevy_reflect::structs::DynamicStruct;
use bevy_reflect::tuple::DynamicTuple;
use bevy_reflect::tuple_struct::DynamicTupleStruct;
use bevy_reflect::{PartialReflect, ReflectRef};
use oxeon_compiler::TypeInfo;
use oxeon_compiler::layout::{
    Field, FieldView, FieldViewMut, HEAP_PARTS, HeapParts, LayoutRef, Layouts, View, ViewMut,
};

use crate::captures::Image;
use crate::components::{
    KeptBytes, mod_component, mod_resource, read_bytes, read_image, read_owned, set_kept_resource,
    set_owned, write_bytes,
};

/// Every type the loaded mods declare, by mod.
#[derive(Resource, Default)]
pub struct ModTypes {
    types: Vec<ModType>,
    /// Each mod's struct layouts by name, its own and the ones it uses
    /// (`Vec3`), for fields that are structs.
    layouts: HashMap<String, Layouts>,
    /// The most each mod's values owning memory may own together
    /// ([`KeptBytes::cap`]).
    caps: HashMap<String, usize>,
}

/// What a mod's type is for, from its derives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModTypeKind {
    /// `#[derive(Component)]`
    Component,
    /// `#[derive(Resource)]`
    Resource,
    /// `#[derive(Message)]`
    Message,
    /// A struct used inside the others.
    Plain,
}

/// A struct a mod declares.
#[derive(Debug, Clone)]
pub struct ModType {
    /// The mod it's from: its asset path, or the name it was loaded with.
    pub mod_path: String,
    /// Its name in the mod, with inline modules: `Health`, `enemy::Speed`.
    pub path: String,
    pub kind: ModTypeKind,
    /// Everything it derives (`Component`, `Clone`, `Debug`, ...).
    pub derives: Vec<String>,
    pub doc: Option<String>,
    /// Bytes, as the mod lays it out.
    pub size: usize,
    pub align: usize,
    pub fields: Vec<ModField>,
    /// Its Bevy component, for components and resources (a mod resource is
    /// a component on an entity of its own).
    pub component: Option<ComponentId>,
    /// Field names are `0`, `1`, ...
    pub tuple: bool,
    name: String,
}

/// A field of a mod's type.
#[derive(Debug, Clone, PartialEq)]
pub struct ModField {
    /// Its name, or its index (`0`) in a tuple struct.
    pub name: String,
    pub ty: FieldType,
    /// Where it starts, in bytes.
    pub offset: usize,
    pub doc: Option<String>,
    /// Names it had before (`#[oxeon(was = "old")]`): values saved or held
    /// under them move to it.
    pub aliases: Vec<String>,
}

/// A field's type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldType {
    Bool,
    Char,
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
    F32,
    F64,
    /// A struct, by name: the mod's own, by its path from `crate::`
    /// (`crate::enemy::Speed`), or one it uses (`Vec3`).
    Struct(String),
    /// An enum, by name: the mod's own (`crate::Phase`), one it uses, or
    /// an `Option` (`Option<Vec2>`).
    Enum(String),
}

impl FieldType {
    /// The field type `ty` names, with `layouts` (its mod's) telling
    /// structs from enums.
    fn parse(ty: &str, layouts: &Layouts) -> FieldType {
        match ty {
            "bool" => FieldType::Bool,
            "char" => FieldType::Char,
            "i8" => FieldType::I8,
            "i16" => FieldType::I16,
            "i32" => FieldType::I32,
            "i64" => FieldType::I64,
            "isize" => FieldType::Isize,
            "u8" => FieldType::U8,
            "u16" => FieldType::U16,
            "u32" => FieldType::U32,
            "u64" => FieldType::U64,
            "usize" => FieldType::Usize,
            "f32" => FieldType::F32,
            "f64" => FieldType::F64,
            other if layouts.get(other).is_some_and(|l| l.is_enum()) => {
                FieldType::Enum(other.to_owned())
            }
            other => FieldType::Struct(other.to_owned()),
        }
    }

    /// Its name, as the host knows it (the mod's own types from
    /// `crate::`).
    pub fn name(&self) -> &str {
        match self {
            FieldType::Bool => "bool",
            FieldType::Char => "char",
            FieldType::I8 => "i8",
            FieldType::I16 => "i16",
            FieldType::I32 => "i32",
            FieldType::I64 => "i64",
            FieldType::Isize => "isize",
            FieldType::U8 => "u8",
            FieldType::U16 => "u16",
            FieldType::U32 => "u32",
            FieldType::U64 => "u64",
            FieldType::Usize => "usize",
            FieldType::F32 => "f32",
            FieldType::F64 => "f64",
            FieldType::Struct(name) | FieldType::Enum(name) => name,
        }
    }
}

impl ModType {
    /// Its name as layouts name it (`crate::enemy::Speed`).
    pub(crate) fn bevy_name(&self) -> String {
        self.name.clone()
    }

    /// `{mod path}::{path}` (`mods/a.ox::enemy::Speed`): also its Bevy
    /// component's name.
    pub fn qualified_name(&self) -> String {
        crate::components::qualified(&self.mod_path, &self.name)
    }

    /// The field named `name`.
    pub fn field(&self, name: &str) -> Option<&ModField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// This component's value on `entity`, as a dynamic struct; `Ok(None)`
    /// if the entity doesn't have it. `Err` as [`ModType::value`].
    pub fn reflect(
        &self,
        world: &World,
        entity: Entity,
    ) -> Result<Option<Box<dyn PartialReflect>>, String> {
        let Some(id) = self.component else {
            return Ok(None);
        };
        let Some(layouts) = world.resource::<ModTypes>().layouts.get(&self.mod_path) else {
            return Ok(None);
        };
        if let Some(image) = read_owned(world, entity, id) {
            return self.value(&image.bytes, layouts);
        }
        match read_bytes(world, entity, id, self.size) {
            Some(bytes) => self.value(&bytes, layouts),
            None => Ok(None),
        }
    }

    /// Sets this component's fields on `entity` from `value` (a struct or
    /// tuple struct with fields of the same names and types; fields it
    /// doesn't have are left as they are; a `Vec` field takes a list, all
    /// of it). Marks it changed. For a component owning memory, `Err` if
    /// the mod's values would own more than its cap with it, as for the
    /// mod's own writes; nothing changes then.
    pub fn apply(
        &self,
        world: &mut World,
        entity: Entity,
        value: &dyn PartialReflect,
    ) -> Result<(), String> {
        let id = self
            .component
            .ok_or_else(|| format!("`{}` isn't a component", self.path))?;
        if let Some(old) = read_owned(world, entity, id) {
            let old = old.clone();
            let (layouts, cap) = self.layouts_and_cap(world)?;
            let layout = self.layout_in(&layouts)?;
            let image = rebuild(layout, Some(&old), cap, |out, heap| {
                write_value(out, value, heap)
            })?;
            return set_owned(world, entity, id, image, &self.mod_path, cap);
        }
        let mut bytes = read_bytes(world, entity, id, self.size)
            .ok_or_else(|| format!("the entity has no `{}`", self.path))?;
        self.write(world, value, &mut bytes)?;
        if write_bytes(world, entity, id, &bytes) {
            Ok(())
        } else {
            Err(format!("the entity has no `{}`", self.path))
        }
    }

    /// This resource's value, if the mod added it. `Err` as
    /// [`ModType::value`].
    pub fn reflect_resource(
        &self,
        world: &World,
    ) -> Result<Option<Box<dyn PartialReflect>>, String> {
        let Some(r) = mod_resource(world, &self.mod_path, &self.name) else {
            return Ok(None);
        };
        let Some(layouts) = world.resource::<ModTypes>().layouts.get(&self.mod_path) else {
            return Ok(None);
        };
        if let Some(image) = read_image(world, r.entity, r.id) {
            return self.value(&image.bytes, layouts);
        }
        match read_bytes(world, r.entity, r.id, r.size) {
            Some(bytes) => self.value(&bytes, layouts),
            None => Ok(None),
        }
    }

    /// Sets this resource's fields from `value`, as [`ModType::apply`].
    pub fn apply_resource(
        &self,
        world: &mut World,
        value: &dyn PartialReflect,
    ) -> Result<(), String> {
        let (entity, id, size) = mod_resource(world, &self.mod_path, &self.name)
            .map(|r| (r.entity, r.id, r.size))
            .ok_or_else(|| format!("the mod hasn't added the resource `{}`", self.path))?;
        if let Some(old) = read_image(world, entity, id) {
            let old = old.clone();
            let (layouts, cap) = self.layouts_and_cap(world)?;
            let layout = self.layout_in(&layouts)?;
            let image = rebuild(layout, Some(&old), cap, |out, heap| {
                write_value(out, value, heap)
            })?;
            return set_kept_resource(world, &self.mod_path, &self.name, layout, image, cap);
        }
        let mut bytes = read_bytes(world, entity, id, size).ok_or("the resource disappeared")?;
        self.write(world, value, &mut bytes)?;
        write_bytes(world, entity, id, &bytes);
        Ok(())
    }

    /// A value of this type from its bytes, laid out as `layouts` (its
    /// mod's) say. `None` if they don't have it, or `bytes` are too few.
    /// For a value owning memory, `bytes` go on with what it owns, its
    /// `String`s and `Vec`s pointing there by offset (as the host keeps
    /// it).
    /// `Err` for a value the host can't walk whole
    /// ([`Elem::nests_too_deep`](oxeon_compiler::layout::Elem::nests_too_deep)).
    pub fn value(
        &self,
        bytes: &[u8],
        layouts: &Layouts,
    ) -> Result<Option<Box<dyn PartialReflect>>, String> {
        let Some(view) = self.layout(layouts).and_then(|l| l.view(bytes)) else {
            return Ok(None);
        };
        read_value(view, bytes)
            .map(Some)
            .map_err(|e| format!("`{}`: {e}", self.path))
    }

    /// Its layout in `layouts` (its mod's).
    pub(crate) fn layout<'a>(&self, layouts: &'a Layouts) -> Option<LayoutRef<'a>> {
        layouts.get(&self.name)
    }

    fn layout_in<'a>(&self, layouts: &'a Layouts) -> Result<LayoutRef<'a>, String> {
        self.layout(layouts)
            .ok_or_else(|| format!("`{}` has no layout", self.path))
    }

    /// Its mod's layouts, and the most its values owning memory may own.
    pub(crate) fn layouts_and_cap(&self, world: &World) -> Result<(Layouts, usize), String> {
        let types = world.resource::<ModTypes>();
        let layouts = types
            .layouts
            .get(&self.mod_path)
            .cloned()
            .ok_or_else(|| format!("`{}`'s mod isn't loaded", self.path))?;
        Ok((layouts, types.cap(&self.mod_path)))
    }

    /// Writes the fields `value` has into `bytes`, laid out as its mod's
    /// layouts say.
    fn write(
        &self,
        world: &World,
        value: &dyn PartialReflect,
        bytes: &mut [u8],
    ) -> Result<(), String> {
        let layouts = world
            .resource::<ModTypes>()
            .layouts
            .get(&self.mod_path)
            .ok_or_else(|| format!("`{}`'s mod isn't loaded", self.path))?;
        let mut out = self
            .layout(layouts)
            .and_then(|l| l.view_mut(bytes))
            .ok_or_else(|| format!("`{}` doesn't fit its layout", self.path))?;
        write_value(&mut out, value, &mut Heap::none())
    }
}

impl ModTypes {
    /// Every type, mod by mod.
    pub fn iter(&self) -> impl Iterator<Item = &ModType> {
        self.types.iter()
    }

    /// The types of one mod.
    pub fn of_mod<'a>(&'a self, mod_path: &'a str) -> impl Iterator<Item = &'a ModType> {
        self.types.iter().filter(move |t| t.mod_path == mod_path)
    }

    /// A mod's type by its path in the mod (`Health`, `enemy::Speed`).
    pub fn get(&self, mod_path: &str, path: &str) -> Option<&ModType> {
        self.types
            .iter()
            .find(|t| t.mod_path == mod_path && t.path == path)
    }

    /// The mod type behind a Bevy component.
    pub fn by_component(&self, id: ComponentId) -> Option<&ModType> {
        self.types.iter().find(|t| t.component == Some(id))
    }

    /// A mod's types' fields' earlier names: by type name, then field.
    pub(crate) fn aliases(&self, mod_path: &str) -> HashMap<String, HashMap<String, Vec<String>>> {
        self.of_mod(mod_path)
            .map(|t| {
                let fields = t
                    .fields
                    .iter()
                    .filter(|f| !f.aliases.is_empty())
                    .map(|f| (f.name.clone(), f.aliases.clone()))
                    .collect();
                (t.name.clone(), fields)
            })
            .collect()
    }

    /// The layouts a mod's types use, by name.
    pub fn layouts(&self, mod_path: &str) -> Option<&Layouts> {
        self.layouts.get(mod_path)
    }

    /// The most a mod's values owning memory may own together.
    pub(crate) fn cap(&self, mod_path: &str) -> usize {
        self.caps
            .get(mod_path)
            .copied()
            .unwrap_or(crate::components::MAX_KEPT_RESOURCE_BYTES)
    }
}

/// Records a mod's types (replacing what it had), registering its
/// components and resources with Bevy; `cap` is the most its values
/// owning memory may own together ([`KeptBytes::cap`]).
pub(crate) fn register(
    world: &mut World,
    mod_path: &str,
    types: &[TypeInfo],
    layouts: &Layouts,
    cap: usize,
) {
    world.init_resource::<ModTypes>();
    // The version this replaces, for moving its data over.
    let old_types: Vec<ModType> = world
        .resource::<ModTypes>()
        .of_mod(mod_path)
        .cloned()
        .collect();
    let old_fit = crate::save::Fit::of(world, mod_path);
    let mut found = Vec::new();
    for t in types {
        let kind = if t.derives("Component") {
            ModTypeKind::Component
        } else if t.derives("Resource") {
            ModTypeKind::Resource
        } else if t.derives("Message") {
            ModTypeKind::Message
        } else {
            ModTypeKind::Plain
        };
        let name = t.layout.name.clone();
        let qualified = crate::components::qualified(mod_path, &name);
        let shared = oxeon_compiler::is_shared_type(&name);
        let layout = layouts.get(&name);
        let component = match (kind, layout) {
            (ModTypeKind::Component, Some(layout)) => {
                mod_component(world, &qualified, shared, layout).ok()
            }
            (ModTypeKind::Resource, Some(layout)) => {
                crate::components::mod_resource_component(world, &qualified, shared, layout).ok()
            }
            _ => None,
        };
        let tuple = t.layout.fields.first().is_some_and(|f| f.name == "0");
        found.push(ModType {
            mod_path: mod_path.to_owned(),
            path: t.path.clone(),
            kind,
            derives: t.derives.clone(),
            doc: t.doc.clone(),
            size: t.layout.size as usize,
            align: t.layout.align as usize,
            fields: t
                .layout
                .fields
                .iter()
                .enumerate()
                .map(|(i, f)| ModField {
                    name: f.name.clone(),
                    ty: FieldType::parse(&f.ty, layouts),
                    offset: f.offset as usize,
                    doc: t.field_docs.get(i).cloned().flatten(),
                    aliases: t.field_aliases.get(i).cloned().unwrap_or_default(),
                })
                .collect(),
            component,
            tuple,
            name,
        });
    }
    let mut types = world.resource_mut::<ModTypes>();
    types.types.retain(|t| t.mod_path != mod_path);
    types.types.extend(found);
    types.layouts.insert(mod_path.to_owned(), layouts.clone());
    types.caps.insert(mod_path.to_owned(), cap);
    migrate(world, mod_path, &old_types, &old_fit);
}

/// Moves what a mod's components and resources hold to their new layouts,
/// after a reload changed them: fields by name (or earlier name), numbers
/// converted, the game's migrations applied; new fields start at zero.
fn migrate(world: &mut World, mod_path: &str, old_types: &[ModType], old_fit: &crate::save::Fit) {
    use crate::save::{Fit, LoadReport, from_saved, migrated, to_saved};
    let new_types: Vec<ModType> = world
        .resource::<ModTypes>()
        .of_mod(mod_path)
        .cloned()
        .collect();
    let fit = Fit::of(world, mod_path);
    let no_entities = HashMap::new();
    for new in &new_types {
        let Some(new_id) = new.component else {
            continue;
        };
        let Some(old) = old_types.iter().find(|o| {
            o.name == new.name && o.kind == new.kind && o.component.is_some_and(|id| id != new_id)
        }) else {
            continue;
        };
        let old_id = old.component.expect("checked");
        let (Some(old_layout), Some(new_layout)) =
            (old.layout(&old_fit.layouts), new.layout(&fit.layouts))
        else {
            continue;
        };
        let convert = |world: &World, bytes: &[u8], report: &mut LoadReport| {
            let mut out = vec![0; new_layout.size()];
            let Some(old_value) = old_layout.view(bytes) else {
                return out;
            };
            // (Plain values: what owns memory isn't moved, below.)
            // (Plain values hold no `Vec`, so always save.)
            let Ok(saved) = to_saved(old_value, bytes) else {
                report.mismatched.push(new.path.clone());
                return out;
            };
            let saved = migrated(world, &new.path, &saved);
            let mut new_value = new_layout.view_mut(&mut out).expect("its size");
            from_saved(
                &mut new_value,
                &fit,
                &saved,
                &new.path,
                &no_entities,
                report,
                &mut Heap::none(),
            );
            out
        };
        let mut report = LoadReport::default();
        let mut moved = 0;
        match new.kind {
            ModTypeKind::Component => {
                let entities: Vec<Entity> = world
                    .query::<bevy_ecs::world::EntityRef>()
                    .iter(world)
                    .filter(|e| e.contains_id(old_id))
                    .map(|e| e.id())
                    .collect();
                // One owning memory, before or after, isn't moved yet: its
                // values go (and stop counting against the mod's room).
                let owned = world
                    .get_resource::<crate::components::ModComponents>()
                    .is_some_and(|c| c.is_owned(old_id) || c.is_owned(new_id));
                if owned {
                    for &e in &entities {
                        world.entity_mut(e).remove_by_id(old_id);
                    }
                    if !entities.is_empty() {
                        bevy_log::warn!(
                            "{mod_path}: `{}` changed and owns a `String` or a `Vec`: its {} value(s) aren't moved to the new layout yet, and were removed",
                            new.path,
                            entities.len()
                        );
                    }
                    continue;
                }
                for e in entities {
                    let Some(bytes) = read_bytes(world, e, old_id, old.size) else {
                        continue;
                    };
                    let out = convert(world, &bytes, &mut report);
                    world.entity_mut(e).remove_by_id(old_id);
                    crate::components::insert_bytes(world, e, new_id, &out);
                    moved += 1;
                }
            }
            ModTypeKind::Resource => {
                let Some((entity, size)) =
                    mod_resource(world, mod_path, &old.name).map(|r| (r.entity, r.size))
                else {
                    continue;
                };
                let Some(bytes) = read_bytes(world, entity, old_id, size) else {
                    continue;
                };
                let out = convert(world, &bytes, &mut report);
                if crate::components::set_mod_resource(
                    world,
                    mod_path,
                    &new.name,
                    new_layout,
                    Some(crate::captures::Image::plain(out)),
                )
                .is_ok()
                {
                    moved = 1;
                }
            }
            _ => {}
        }
        if moved > 0 {
            // Only the field names: the same ones come up for every value.
            let names = |paths: &[String]| {
                let mut v: Vec<String> = paths.to_vec();
                v.sort();
                v.dedup();
                v.join(", ")
            };
            bevy_log::info!(
                "{mod_path}: `{}` changed; moved {moved} value(s) to the new layout{}{}",
                new.path,
                if report.unknown.is_empty() {
                    String::new()
                } else {
                    format!(" (dropped: {})", names(&report.unknown))
                },
                if report.missing.is_empty() {
                    String::new()
                } else {
                    format!(" (new, zero: {})", names(&report.missing))
                },
            );
        }
    }
}

/// Forgets a mod's types, when it's removed.
pub(crate) fn unregister(world: &mut World, mod_path: &str) {
    if let Some(mut types) = world.get_resource_mut::<ModTypes>() {
        types.types.retain(|t| t.mod_path != mod_path);
        types.layouts.remove(mod_path);
        types.caps.remove(mod_path);
    }
}

/// The bytes the mod `mod_path`'s values owning memory (resources,
/// components, `Local`s) take now, counted against its cap: 0 for a mod
/// that keeps none.
pub fn kept_bytes(world: &World, mod_path: &str) -> usize {
    world
        .get_resource::<crate::components::ModKeptBytes>()
        .and_then(|k| k.get(mod_path))
        .map_or(0, KeptBytes::total)
}

/// The memory a value the host rebuilds owns, as offsets: what it held
/// (its [`Image`]'s bytes, its root first), then what the writes add.
/// [`rebuild`] keeps only what the value then reaches.
pub(crate) struct Heap {
    bytes: Vec<u8>,
    /// What may still be added.
    left: usize,
    cap: usize,
    /// Why a write couldn't add what it would have.
    failed: Option<String>,
}

impl Heap {
    /// For a plain value: nothing to point to, nothing may be added.
    pub fn none() -> Heap {
        Heap {
            bytes: Vec::new(),
            left: 0,
            cap: 0,
            failed: None,
        }
    }

    /// The `len` bytes at `ptr`, if it holds them.
    pub fn get(&self, ptr: u32, len: usize) -> Option<&[u8]> {
        heap_get(&self.bytes, ptr, len)
    }

    /// Adds `block`, aligned to `align` (1 to 8): its offset. `Err` past
    /// the cap.
    pub fn add(&mut self, block: &[u8], align: usize) -> Result<u32, String> {
        let at = self.bytes.len().div_ceil(align) * align;
        let more = at - self.bytes.len() + block.len();
        let (Some(left), Ok(ptr)) = (self.left.checked_sub(more), u32::try_from(at)) else {
            let why = if self.cap == 0 {
                "a plain value owns memory".to_owned()
            } else {
                KeptBytes::too_much(self.cap)
            };
            return Err(self.fail(why));
        };
        self.left = left;
        self.bytes.resize(at, 0);
        self.bytes.extend_from_slice(block);
        Ok(ptr)
    }

    /// `n` zeros, to build a block of that size in: `None` (the reason
    /// kept) if it couldn't be added.
    pub fn zeroed(&mut self, n: usize) -> Option<Vec<u8>> {
        if n > self.left {
            self.fail(KeptBytes::too_much(self.cap));
            return None;
        }
        Some(vec![0; n])
    }

    /// Counts `len` elements of a `Vec` of empty values, which take no
    /// bytes, as [`crate::captures::EMPTY_ELEMENT_COST`] each (as the
    /// mod's own writes count them): `None` (the reason kept) past the
    /// cap.
    pub fn empty_elements(&mut self, len: usize) -> Option<()> {
        let n = len.saturating_mul(crate::captures::EMPTY_ELEMENT_COST);
        if n > self.left {
            self.fail(KeptBytes::too_much(self.cap));
            return None;
        }
        self.left -= n;
        Some(())
    }

    /// Where the heap is now, for [`Heap::discard_since`].
    pub fn mark(&self) -> (usize, usize) {
        (self.bytes.len(), self.left)
    }

    /// Drops what was added since `mark` (the elements of a `Vec` that
    /// isn't kept after all, nothing pointing to them), giving back the
    /// room it was counted as.
    pub fn discard_since(&mut self, (len, left): (usize, usize)) {
        self.bytes.truncate(len);
        self.left = left;
    }

    /// Remembers why a write failed (the first reason): `e`. A loader
    /// goes on past a field of the wrong type, but not past the cap:
    /// [`rebuild`] then refuses the whole value, as the mod's own write
    /// of a value past its cap fails.
    fn fail(&mut self, e: String) -> String {
        self.failed.get_or_insert_with(|| e.clone());
        e
    }

    /// Why a write past the cap failed, if one did: the whole value is
    /// refused then.
    pub fn failure(&mut self) -> Option<String> {
        self.failed.take()
    }
}

/// The `len` bytes at `ptr` of `heap`, if it holds them.
fn heap_get(heap: &[u8], ptr: u32, len: usize) -> Option<&[u8]> {
    heap.get(ptr as usize..(ptr as usize).checked_add(len)?)
}

/// A value laid out as `layout` owning memory, rebuilt by the host: `old`
/// (all zeros if `None`), changed by `write`, which writes into its root
/// and adds what its `String`s and `Vec`s hold to the heap. Only what the
/// value then reaches is kept, as the mod's own write would leave it
/// ([`crate::captures::save_within`]). `Err` if `write` fails or the
/// value would own more than `cap`.
pub(crate) fn rebuild(
    layout: LayoutRef<'_>,
    old: Option<&Image>,
    cap: usize,
    write: impl FnOnce(&mut ViewMut<'_, '_>, &mut Heap) -> Result<(), String>,
) -> Result<Image, String> {
    let size = layout.size();
    let mut root = old
        .and_then(|i| i.bytes.get(..size))
        .map_or_else(|| vec![0; size], <[u8]>::to_vec);
    let mut heap = Heap {
        bytes: old.map(|i| i.bytes.clone()).unwrap_or_default(),
        left: cap,
        cap,
        failed: None,
    };
    let mut out = layout
        .view_mut(&mut root)
        .ok_or("the value doesn't fit its layout")?;
    write(&mut out, &mut heap)?;
    if let Some(e) = heap.failure() {
        return Err(e);
    }
    let shape = crate::captures::layout_shape(layout);
    let mut mem = crate::heap::Bytes {
        base: 0,
        left: usize::MAX,
        bytes: heap.bytes,
    };
    crate::captures::save_within(&shape, root, &mut mem, cap, &|| KeptBytes::too_much(cap))
}

/// A `String`'s or `Vec`'s parts, from its bytes.
pub(crate) fn heap_parts(bytes: &[u8]) -> HeapParts {
    let word = |i: usize| {
        bytes
            .get(i..i + 4)
            .map_or(0, |b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
    };
    HeapParts {
        ptr: word(0),
        len: word(4),
        cap: word(8),
    }
}

/// The most elements a `Vec` of empty values may hold: as many as fit the
/// largest cap, each counted as
/// [`crate::captures::EMPTY_ELEMENT_COST`] (as every value kept was).
const MAX_EMPTY_ELEMENTS: usize =
    crate::components::MAX_KEPT_RESOURCE_BYTES / crate::captures::EMPTY_ELEMENT_COST;

/// The elements of a `Vec` whose parts are `parts`, each `size` bytes, in
/// `heap`, one by one: `None` if it doesn't hold them all (or a `Vec` of
/// empty values claims more of them than [`MAX_EMPTY_ELEMENTS`]).
pub(crate) fn heap_elems(
    heap: &[u8],
    parts: HeapParts,
    size: usize,
) -> Option<impl ExactSizeIterator<Item = &[u8]>> {
    let len = parts.len as usize;
    let all = if size == 0 {
        if len > MAX_EMPTY_ELEMENTS {
            return None;
        }
        &[][..]
    } else {
        heap_get(heap, parts.ptr, len.checked_mul(size)?)?
    };
    Some((0..len).map(move |i| &all[i * size..(i + 1) * size]))
}

/// A `String` in `heap` with the parts `parts`: `None` if it doesn't hold
/// it, or it isn't UTF-8.
pub(crate) fn heap_str(heap: &[u8], parts: HeapParts) -> Option<&str> {
    if parts.len == 0 {
        return Some("");
    }
    std::str::from_utf8(heap_get(heap, parts.ptr, parts.len as usize)?).ok()
}

/// A struct's value from its bytes: a dynamic struct (or tuple struct),
/// with dynamic structs for struct fields, dynamic enums for enum
/// fields, `String`s and dynamic lists for `String`s and `Vec`s (whose
/// contents are in `heap`, by offset). `Err` for a non-empty `Vec` nesting
/// deeper than the host walks ([`Elem::nests_too_deep`](oxeon_compiler::layout::Elem::nests_too_deep)).
fn read_value(value: View<'_, '_>, heap: &[u8]) -> Result<Box<dyn PartialReflect>, String> {
    let field = |bytes| read_field(bytes, heap);
    let layout = value.layout();
    if layout.is_enum() {
        // (A tag no variant has: a value its type can't have.)
        let Some((variant, fields)) = value.variant_fields() else {
            return Ok(Box::new(()));
        };
        let built = if variant.fields().len() == 0 {
            DynamicVariant::Unit
        } else if variant.is_tuple() {
            let mut t = DynamicTuple::default();
            for (_, bytes) in fields {
                t.insert_boxed(field(bytes)?);
            }
            DynamicVariant::Tuple(t)
        } else {
            let mut s = DynamicStruct::default();
            for (f, bytes) in fields {
                s.insert_boxed(f.name().to_owned(), field(bytes)?);
            }
            DynamicVariant::Struct(s)
        };
        return Ok(Box::new(DynamicEnum::new(variant.name(), built)));
    }
    if layout.fields().next().is_some_and(|f| f.name() == "0") {
        let mut s = DynamicTupleStruct::default();
        for (_, bytes) in value.fields() {
            s.insert_boxed(field(bytes)?);
        }
        Ok(Box::new(s))
    } else {
        let mut s = DynamicStruct::default();
        for (f, bytes) in value.fields() {
            s.insert_boxed(f.name().to_owned(), field(bytes)?);
        }
        Ok(Box::new(s))
    }
}

/// A field's (or a `Vec`'s element's) value. A value its type can't have
/// (a `char` that isn't one, a `String` that isn't UTF-8 or isn't in
/// `heap`) is `()`. `Err` as [`read_value`].
fn read_field(bytes: FieldView<'_, '_>, heap: &[u8]) -> Result<Box<dyn PartialReflect>, String> {
    Ok(match bytes {
        FieldView::Struct(inner) | FieldView::Enum(inner) => read_value(inner, heap)?,
        FieldView::Scalar(s, b) => crate::values::read(s, b).unwrap_or_else(|_| Box::new(())),
        // A handle as the id the mod holds.
        FieldView::Handle(id, _) => Box::new(id),
        FieldView::String(parts) => match heap_str(heap, parts) {
            Some(s) => Box::new(s.to_owned()),
            None => Box::new(()),
        },
        FieldView::Vec(parts, elem) => {
            let Some(elems) = heap_elems(heap, parts, elem.size()) else {
                return Ok(Box::new(()));
            };
            if elem.nests_too_deep() && parts.len > 0 {
                return Err(elem.too_deep("the value"));
            }
            let mut list = DynamicList::default();
            for b in elems {
                match elem.view(b) {
                    Some(v) => list.push_box(read_field(v, heap)?),
                    None => return Ok(Box::new(())),
                }
            }
            Box::new(list)
        }
    })
}

/// Writes the fields `value` has into `out`. An enum takes `value`'s
/// variant: the fields `value` doesn't give are left as they are if it's
/// the variant `out` holds, and zero if it's another. What `String`s and
/// `Vec`s hold goes to `heap`.
pub(crate) fn write_value(
    out: &mut ViewMut<'_, '_>,
    value: &dyn PartialReflect,
    heap: &mut Heap,
) -> Result<(), String> {
    let layout = out.layout();
    if layout.is_enum() {
        let ReflectRef::Enum(e) = value.reflect_ref() else {
            return Err(format!("`{}` takes an enum", layout.name()));
        };
        let variant = layout
            .variant(e.variant_name())
            .ok_or_else(|| format!("`{}` has no variant `{}`", layout.name(), e.variant_name()))?;
        if out.as_view().variant().map(|v| v.index()) != Some(variant.index()) {
            out.set_variant(variant);
        }
        for (i, f) in variant.fields().enumerate() {
            let given = if variant.is_tuple() {
                e.field_at(i)
            } else {
                e.field(f.name())
            };
            if let Some(given) = given {
                write_field(out, f, given, heap)?;
            }
        }
        return Ok(());
    }
    for (i, f) in layout.fields().enumerate() {
        let given = match value.reflect_ref() {
            ReflectRef::Struct(s) => s.field(f.name()),
            ReflectRef::TupleStruct(s) => s.field(i),
            ReflectRef::Tuple(s) => s.field(i),
            _ => return Err(format!("`{}` takes a struct", layout.name())),
        };
        let Some(given) = given else { continue };
        write_field(out, f, given, heap)?;
    }
    Ok(())
}

fn write_field<'a>(
    out: &mut ViewMut<'a, '_>,
    f: Field<'a>,
    given: &dyn PartialReflect,
    heap: &mut Heap,
) -> Result<(), String> {
    let what = format!("`{}.{}`", out.layout().name(), f.name());
    write_slot(out.field(f), f.type_name(), &what, given, heap)
}

/// Writes `given` into a field's (or a `Vec`'s element's) bytes, of the
/// type `type_name`; `what` names it in errors.
fn write_slot(
    slot: FieldViewMut<'_, '_>,
    type_name: &str,
    what: &str,
    given: &dyn PartialReflect,
    heap: &mut Heap,
) -> Result<(), String> {
    let wrong = || {
        format!(
            "{what} is a `{type_name}`, not a `{}`",
            given.reflect_type_path()
        )
    };
    match slot {
        FieldViewMut::Struct(mut inner) | FieldViewMut::Enum(mut inner) => {
            write_value(&mut inner, given, heap)
        }
        FieldViewMut::Scalar(s, bytes) => crate::values::write(s, given, bytes).ok_or_else(wrong),
        FieldViewMut::Handle(bytes, _) => {
            crate::values::write(oxeon_compiler::layout::Scalar::U64, given, bytes).ok_or_else(
                || {
                    format!(
                        "{what} is a handle (its id, a `u64`), not a `{}`",
                        given.reflect_type_path()
                    )
                },
            )
        }
        FieldViewMut::String(bytes) => {
            let text = given.try_downcast_ref::<String>().ok_or_else(wrong)?;
            write_string(bytes, text, heap)
        }
        FieldViewMut::Vec(bytes, elem) => {
            let items: Vec<&dyn PartialReflect> = match given.reflect_ref() {
                ReflectRef::List(l) => l.iter().collect(),
                ReflectRef::Array(a) => a.iter().collect(),
                _ => return Err(wrong()),
            };
            if elem.nests_too_deep() && !items.is_empty() {
                return Err(elem.too_deep(what));
            }
            let size = elem.size();
            let n = items.len().saturating_mul(size);
            if size == 0 {
                heap.empty_elements(items.len())
                    .ok_or_else(|| KeptBytes::too_much(heap.cap))?;
            }
            // Each element starts as the one it replaces (so a patch of an
            // element's fields keeps the others), or zero.
            let old = heap_parts(bytes);
            let mut block = heap
                .zeroed(n)
                .ok_or_else(|| KeptBytes::too_much(heap.cap))?;
            if size > 0
                && let Some(old) = heap.get(
                    old.ptr,
                    (old.len as usize).min(items.len()).saturating_mul(size),
                )
            {
                block[..old.len()].copy_from_slice(old);
            }
            let elem_name = elem.type_name();
            for (i, item) in items.iter().enumerate() {
                let slot = elem
                    .view_mut(&mut block[i * size..])
                    .expect("the block holds every element");
                write_slot(slot, &elem_name, &format!("{what}[{i}]"), *item, heap)?;
            }
            let len = items.len() as u32;
            let ptr = if items.is_empty() {
                0
            } else if size == 0 {
                crate::captures::elem_align(elem) as u32
            } else {
                heap.add(&block, crate::captures::elem_align(elem))?
            };
            HeapParts { ptr, len, cap: len }.write(bytes);
            Ok(())
        }
    }
}

/// Writes `text` as a `String` into its bytes, adding what it holds to
/// `heap`.
pub(crate) fn write_string(bytes: &mut [u8], text: &str, heap: &mut Heap) -> Result<(), String> {
    let len = u32::try_from(text.len()).map_err(|_| KeptBytes::too_much(heap.cap))?;
    let ptr = if text.is_empty() {
        0
    } else {
        heap.add(text.as_bytes(), 1)?
    };
    debug_assert_eq!(bytes.len(), HEAP_PARTS);
    HeapParts { ptr, len, cap: len }.write(bytes);
    Ok(())
}
