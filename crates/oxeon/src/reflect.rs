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
use bevy_reflect::structs::DynamicStruct;
use bevy_reflect::tuple_struct::DynamicTupleStruct;
use bevy_reflect::{PartialReflect, ReflectRef};
use oxeon_compiler::{Layout, TypeInfo};

use crate::components::{mod_component, mod_resource, read_bytes, write_bytes};

/// Every type the loaded mods declare, by mod.
#[derive(Resource, Default)]
pub struct ModTypes {
    types: Vec<ModType>,
    /// Each mod's struct layouts by name, its own and the ones it uses
    /// (`Vec3`), for fields that are structs.
    layouts: HashMap<String, HashMap<String, Layout>>,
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
    /// A struct, by name: the mod's own, or one it uses (`Vec3`).
    Struct(String),
}

impl FieldType {
    fn parse(ty: &str) -> FieldType {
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
            other => FieldType::Struct(other.to_owned()),
        }
    }

    /// Its name, as the mod writes it.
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
            FieldType::Struct(name) => name,
        }
    }
}

impl ModType {
    /// Its name without inline modules, as layouts and Bevy name it.
    pub(crate) fn bevy_name(&self) -> String {
        self.name.clone()
    }

    /// `{mod path}::{name}`: also its Bevy component's name.
    pub fn qualified_name(&self) -> String {
        format!("{}::{}", self.mod_path, self.name)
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
        Some(self.value(&bytes, layouts))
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
        let layouts = world
            .resource::<ModTypes>()
            .layouts
            .get(&self.mod_path)
            .cloned()
            .unwrap_or_default();
        write_value(&self.mod_layout(), &layouts, value, &mut bytes)?;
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
        Some(self.value(&bytes, layouts))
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
        let layouts = world
            .resource::<ModTypes>()
            .layouts
            .get(&self.mod_path)
            .cloned()
            .unwrap_or_default();
        write_value(&self.mod_layout(), &layouts, value, &mut bytes)?;
        write_bytes(world, entity, id, &bytes);
        Ok(())
    }

    /// A value of this type from its bytes.
    pub fn value(
        &self,
        bytes: &[u8],
        layouts: &HashMap<String, Layout>,
    ) -> Box<dyn PartialReflect> {
        read_value(&self.mod_layout(), layouts, bytes)
    }

    /// Its layout, as the compiler described it.
    pub(crate) fn mod_layout(&self) -> Layout {
        Layout {
            name: self.name.clone(),
            size: self.size as u32,
            align: self.align as u32,
            fields: self
                .fields
                .iter()
                .map(|f| oxeon_compiler::FieldLayout {
                    name: f.name.clone(),
                    ty: f.ty.name().to_owned(),
                    offset: f.offset as u32,
                })
                .collect(),
        }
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
    pub fn layouts(&self, mod_path: &str) -> Option<&HashMap<String, Layout>> {
        self.layouts.get(mod_path)
    }
}

/// Records a mod's types (replacing what it had), registering its
/// components and resources with Bevy.
pub(crate) fn register(world: &mut World, mod_path: &str, types: &[TypeInfo], layouts: &[Layout]) {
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
        let qualified = format!("{mod_path}::{name}");
        let component = match kind {
            ModTypeKind::Component => mod_component(world, &qualified, &t.layout).ok(),
            ModTypeKind::Resource => {
                mod_component(world, &format!("{qualified} (resource)"), &t.layout).ok()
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
                    ty: FieldType::parse(&f.ty),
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
    types.layouts.insert(
        mod_path.to_owned(),
        layouts
            .iter()
            .map(|l| (l.name.clone(), l.clone()))
            .collect(),
    );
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
        let old_layout = old.mod_layout();
        let new_layout = new.mod_layout();
        let convert = |world: &World, bytes: &[u8], report: &mut LoadReport| {
            let saved = to_saved(&old_layout, &old_fit.layouts, bytes);
            let saved = migrated(world, &new.path, &saved);
            let mut out = vec![0; new.size];
            from_saved(
                &new_layout,
                &fit,
                &saved,
                &mut out,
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
                    &new_layout,
                    Some(&out),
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

fn scalar(ty: &str, b: &[u8]) -> Option<Box<dyn PartialReflect>> {
    macro_rules! get {
        ($t:ty) => {
            Box::new(<$t>::from_le_bytes(
                b.get(..size_of::<$t>())?.try_into().ok()?,
            ))
        };
    }
    Some(match ty {
        "bool" => Box::new(*b.first()? != 0),
        "char" => Box::new(char::from_u32(u32::from_le_bytes(
            b.get(..4)?.try_into().ok()?,
        ))?),
        "i8" => get!(i8),
        "i16" => get!(i16),
        "i32" => get!(i32),
        "i64" => get!(i64),
        "isize" => Box::new(i32::from_le_bytes(b.get(..4)?.try_into().ok()?) as isize),
        "u8" => get!(u8),
        "u16" => get!(u16),
        "u32" => get!(u32),
        "u64" => get!(u64),
        "usize" => Box::new(u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize),
        "f32" => get!(f32),
        "f64" => get!(f64),
        _ => return None,
    })
}

/// A struct's value from its bytes: a dynamic struct (or tuple struct),
/// with dynamic structs for struct fields.
fn read_value(
    layout: &Layout,
    layouts: &HashMap<String, Layout>,
    bytes: &[u8],
) -> Box<dyn PartialReflect> {
    let field = |f: &oxeon_compiler::FieldLayout| -> Box<dyn PartialReflect> {
        let at = bytes.get(f.offset as usize..).unwrap_or(&[]);
        match scalar(&f.ty, at) {
            Some(v) => v,
            None => match layouts.get(&f.ty) {
                Some(inner) => read_value(inner, layouts, at),
                None => Box::new(()),
            },
        }
    };
    if layout.fields.first().is_some_and(|f| f.name == "0") {
        let mut s = DynamicTupleStruct::default();
        for f in &layout.fields {
            s.insert_boxed(field(f));
        }
        Box::new(s)
    } else {
        let mut s = DynamicStruct::default();
        for f in &layout.fields {
            s.insert_boxed(f.name.clone(), field(f));
        }
        Box::new(s)
    }
}

/// Writes the fields `value` has into `bytes`, laid out as `layout`.
fn write_value(
    layout: &Layout,
    layouts: &HashMap<String, Layout>,
    value: &dyn PartialReflect,
    bytes: &mut [u8],
) -> Result<(), String> {
    for (i, f) in layout.fields.iter().enumerate() {
        let given = match value.reflect_ref() {
            ReflectRef::Struct(s) => s.field(&f.name),
            ReflectRef::TupleStruct(s) => s.field(i),
            ReflectRef::Tuple(s) => s.field(i),
            _ => return Err(format!("`{}` takes a struct", layout.name)),
        };
        let Some(given) = given else { continue };
        let at = f.offset as usize;
        if let Some(inner) = layouts.get(&f.ty) {
            let end = at + inner.size as usize;
            let slice = bytes.get_mut(at..end).ok_or("a field outside the value")?;
            write_value(inner, layouts, given, slice)?;
            continue;
        }
        let wrong = || {
            format!(
                "`{}.{}` is a `{}`, not a `{}`",
                layout.name,
                f.name,
                f.ty,
                given.reflect_type_path()
            )
        };
        macro_rules! put {
            ($t:ty) => {{
                let v: $t = *given.try_downcast_ref::<$t>().ok_or_else(wrong)?;
                v.to_le_bytes().to_vec()
            }};
        }
        let new: Vec<u8> = match f.ty.as_str() {
            "bool" => vec![u8::from(
                *given.try_downcast_ref::<bool>().ok_or_else(wrong)?,
            )],
            "char" => (*given.try_downcast_ref::<char>().ok_or_else(wrong)? as u32)
                .to_le_bytes()
                .to_vec(),
            "i8" => put!(i8),
            "i16" => put!(i16),
            "i32" => put!(i32),
            "i64" => put!(i64),
            "isize" => (*given.try_downcast_ref::<isize>().ok_or_else(wrong)? as i32)
                .to_le_bytes()
                .to_vec(),
            "u8" => put!(u8),
            "u16" => put!(u16),
            "u32" => put!(u32),
            "u64" => put!(u64),
            "usize" => (*given.try_downcast_ref::<usize>().ok_or_else(wrong)? as u32)
                .to_le_bytes()
                .to_vec(),
            "f32" => put!(f32),
            "f64" => put!(f64),
            other => {
                return Err(format!(
                    "`{}.{}` has the unknown type `{other}`",
                    layout.name, f.name
                ));
            }
        };
        bytes
            .get_mut(at..at + new.len())
            .ok_or("a field outside the value")?
            .copy_from_slice(&new);
    }
    Ok(())
}
