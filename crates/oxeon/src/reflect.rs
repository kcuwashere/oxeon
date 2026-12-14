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
//! reflection as they do for Rust types.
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
use bevy_reflect::structs::DynamicStruct;
use bevy_reflect::tuple::DynamicTuple;
use bevy_reflect::tuple_struct::DynamicTupleStruct;
use bevy_reflect::{PartialReflect, ReflectRef};
use oxeon_compiler::TypeInfo;
use oxeon_compiler::layout::{Field, FieldView, FieldViewMut, LayoutRef, Layouts, View, ViewMut};

use crate::components::{mod_component, mod_resource, read_bytes, write_bytes};

/// Every type the loaded mods declare, by mod.
#[derive(Resource, Default)]
pub struct ModTypes {
    types: Vec<ModType>,
    /// Each mod's struct layouts by name, its own and the ones it uses
    /// (`Vec3`), for fields that are structs.
    layouts: HashMap<String, Layouts>,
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

    /// This component's value on `entity`, as a dynamic struct; `None` if
    /// the entity doesn't have it.
    pub fn reflect(&self, world: &World, entity: Entity) -> Option<Box<dyn PartialReflect>> {
        let bytes = read_bytes(world, entity, self.component?, self.size)?;
        let layouts = world.resource::<ModTypes>().layouts.get(&self.mod_path)?;
        self.value(&bytes, layouts)
    }

    /// Sets this component's fields on `entity` from `value` (a struct or
    /// tuple struct with fields of the same names and types; fields it
    /// doesn't have are left as they are). Marks it changed.
    pub fn apply(
        &self,
        world: &mut World,
        entity: Entity,
        value: &dyn PartialReflect,
    ) -> Result<(), String> {
        let id = self
            .component
            .ok_or_else(|| format!("`{}` isn't a component", self.path))?;
        let mut bytes = read_bytes(world, entity, id, self.size)
            .ok_or_else(|| format!("the entity has no `{}`", self.path))?;
        self.write(world, value, &mut bytes)?;
        if write_bytes(world, entity, id, &bytes) {
            Ok(())
        } else {
            Err(format!("the entity has no `{}`", self.path))
        }
    }

    /// This resource's value, if the mod added it.
    pub fn reflect_resource(&self, world: &World) -> Option<Box<dyn PartialReflect>> {
        let r = mod_resource(world, &self.mod_path, &self.name)?;
        let bytes = read_bytes(world, r.entity, r.id, r.size)?;
        let layouts = world.resource::<ModTypes>().layouts.get(&self.mod_path)?;
        self.value(&bytes, layouts)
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
        let mut bytes = read_bytes(world, entity, id, size).ok_or("the resource disappeared")?;
        self.write(world, value, &mut bytes)?;
        write_bytes(world, entity, id, &bytes);
        Ok(())
    }

    /// A value of this type from its bytes, laid out as `layouts` (its
    /// mod's) say. `None` if they don't have it, or `bytes` are too few.
    pub fn value(&self, bytes: &[u8], layouts: &Layouts) -> Option<Box<dyn PartialReflect>> {
        Some(read_value(self.layout(layouts)?.view(bytes)?))
    }

    /// Its layout in `layouts` (its mod's).
    pub(crate) fn layout<'a>(&self, layouts: &'a Layouts) -> Option<LayoutRef<'a>> {
        layouts.get(&self.name)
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
        write_value(&mut out, value)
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
}

/// Records a mod's types (replacing what it had), registering its
/// components and resources with Bevy.
pub(crate) fn register(world: &mut World, mod_path: &str, types: &[TypeInfo], layouts: &Layouts) {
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
            let saved = migrated(world, &new.path, &to_saved(old_value));
            let mut new_value = new_layout.view_mut(&mut out).expect("its size");
            from_saved(
                &mut new_value,
                &fit,
                &saved,
                &new.path,
                &no_entities,
                report,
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
    }
}

/// A struct's value from its bytes: a dynamic struct (or tuple struct),
/// with dynamic structs for struct fields and dynamic enums for enum
/// fields.
fn read_value(value: View<'_, '_>) -> Box<dyn PartialReflect> {
    let field = |bytes| -> Box<dyn PartialReflect> {
        match bytes {
            FieldView::Struct(inner) | FieldView::Enum(inner) => read_value(inner),
            // A value its type can't have (a `char` that isn't one).
            FieldView::Scalar(s, b) => crate::values::read(s, b).unwrap_or_else(|_| Box::new(())),
            // A handle as the id the mod holds.
            FieldView::Handle(id, _) => Box::new(id),
            // (Not read: `read_bytes` gives none for a type owning memory.)
            FieldView::String(_) | FieldView::Vec(..) => Box::new(()),
        }
    };
    let layout = value.layout();
    if layout.is_enum() {
        // (A tag no variant has: a value its type can't have.)
        let Some((variant, fields)) = value.variant_fields() else {
            return Box::new(());
        };
        let built = if variant.fields().len() == 0 {
            DynamicVariant::Unit
        } else if variant.is_tuple() {
            let mut t = DynamicTuple::default();
            for (_, bytes) in fields {
                t.insert_boxed(field(bytes));
            }
            DynamicVariant::Tuple(t)
        } else {
            let mut s = DynamicStruct::default();
            for (f, bytes) in fields {
                s.insert_boxed(f.name().to_owned(), field(bytes));
            }
            DynamicVariant::Struct(s)
        };
        return Box::new(DynamicEnum::new(variant.name(), built));
    }
    if layout.fields().next().is_some_and(|f| f.name() == "0") {
        let mut s = DynamicTupleStruct::default();
        for (_, bytes) in value.fields() {
            s.insert_boxed(field(bytes));
        }
        Box::new(s)
    } else {
        let mut s = DynamicStruct::default();
        for (f, bytes) in value.fields() {
            s.insert_boxed(f.name().to_owned(), field(bytes));
        }
        Box::new(s)
    }
}

/// Writes the fields `value` has into `out`. An enum takes `value`'s
/// variant: the fields `value` doesn't give are left as they are if it's
/// the variant `out` holds, and zero if it's another.
fn write_value(out: &mut ViewMut<'_, '_>, value: &dyn PartialReflect) -> Result<(), String> {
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
                write_field(out, f, given)?;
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
        write_field(out, f, given)?;
    }
    Ok(())
}

fn write_field<'a>(
    out: &mut ViewMut<'a, '_>,
    f: Field<'a>,
    given: &dyn PartialReflect,
) -> Result<(), String> {
    let layout = out.layout();
    match out.field(f) {
        FieldViewMut::Struct(mut inner) | FieldViewMut::Enum(mut inner) => {
            write_value(&mut inner, given)
        }
        FieldViewMut::Scalar(s, bytes) => crate::values::write(s, given, bytes).ok_or_else(|| {
            format!(
                "`{}.{}` is a `{}`, not a `{}`",
                layout.name(),
                f.name(),
                f.type_name(),
                given.reflect_type_path()
            )
        }),
        FieldViewMut::Handle(bytes, _) => {
            crate::values::write(oxeon_compiler::layout::Scalar::U64, given, bytes).ok_or_else(
                || {
                    format!(
                        "`{}.{}` is a handle (its id, a `u64`), not a `{}`",
                        layout.name(),
                        f.name(),
                        given.reflect_type_path()
                    )
                },
            )
        }
        FieldViewMut::String(_) | FieldViewMut::Vec(..) => Err(format!(
            "`{}.{}` is a `{}`, which a mod's own type can't hold",
            layout.name(),
            f.name(),
            f.type_name()
        )),
    }
}
