//! Saving and loading what mods' components and resources hold, for save
//! games and editor projects.
//!
//! Values are saved by field name, as [`SavedValue`]s (serde types: save
//! them as JSON, RON or anything else serde writes). Loading matches fields
//! by name, so saved data keeps working when a mod's struct changes: new
//! fields keep their current value (zero, for a new component), fields that
//! are gone are skipped, and numbers convert between number types when they
//! fit. [`LoadReport`] says what didn't line up. `String`s and `Vec`s
//! are saved as they are: loading one into a value owning memory is
//! counted against its mod's cap as the mod's own writes are, and refused
//! past it.
//!
//! ```ignore
//! let saved = oxeon::save::save_mods(world)?;
//! let text = serde_json::to_string(&saved)?;
//! // later, or in another session:
//! let saved: SavedMods = serde_json::from_str(&text)?;
//! let report = oxeon::save::load_mods(world, &saved, &mut HashMap::new());
//! ```

use std::collections::{BTreeMap, HashMap};

use bevy_ecs::prelude::*;
use bevy_ecs::world::EntityRef;
use oxeon_compiler::layout::{Field, FieldView, FieldViewMut, Layouts, Scalar, View, ViewMut};
use serde::{Deserialize, Serialize};

use crate::components::{
    insert_bytes, mod_resource, read_bytes, read_image, read_owned, set_kept_resource,
    set_mod_resource, set_owned, write_bytes,
};
use crate::reflect::{
    Heap, ModType, ModTypeKind, ModTypes, heap_elems, heap_parts, heap_str, rebuild, write_string,
};

/// A saved value: a number, `bool`, `char`, `String`, `Vec`'s elements,
/// or a struct's fields by name. An enum is saved as a struct with one
/// field, named after its variant, holding the variant's fields
/// (`{"Some": {"0": 1.5}}`, `{"Idle": {}}`). (A one-letter `String`
/// read back from JSON is a `Char`: either loads into either.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SavedValue {
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Char(char),
    Str(String),
    List(Vec<SavedValue>),
    Struct(BTreeMap<String, SavedValue>),
}

/// One component or resource of a mod.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedComponent {
    /// The mod it's from.
    pub mod_path: String,
    /// Its type's path in the mod (`Health`, `enemy::Speed`).
    pub path: String,
    pub value: SavedValue,
    /// For a dependency's type mods share (`common@0.1#..::Score`), its
    /// layout all the way down when saved: it loads only into the same
    /// layout (mods share it only laid out alike), and is skipped
    /// otherwise, reported in [`LoadReport::mismatched`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
}

/// A shared type's layout, all the way down (`ModMessages::key`), as its
/// mod lays it out; `None` for a mod's own type.
fn shared_layout(world: &World, t: &ModType) -> Option<String> {
    let name = t.bevy_name();
    if !oxeon_compiler::is_shared_type(&name) {
        return None;
    }
    let layouts = world.resource::<ModTypes>().layouts(&t.mod_path)?;
    Some(crate::messages::ModMessages::key(&name, t.layout(layouts)?))
}

/// An entity's mod components.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedEntity {
    /// The entity's id when saved ([`Entity::to_bits`]): loading maps it
    /// to an entity of the new world.
    pub entity: u64,
    pub components: Vec<SavedComponent>,
}

/// Everything the loaded mods hold in a world.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedMods {
    pub entities: Vec<SavedEntity>,
    pub resources: Vec<SavedComponent>,
}

/// What didn't line up when loading, by field path (`Mover.heading.x`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadReport {
    /// Fields the type has but the data doesn't: kept as they were.
    pub missing: Vec<String>,
    /// Fields the data has but the type doesn't: skipped.
    pub unknown: Vec<String>,
    /// Values that don't fit their field's type: skipped.
    pub mismatched: Vec<String>,
    /// Types the data has but no loaded mod declares: skipped.
    pub unknown_types: Vec<String>,
}

impl LoadReport {
    /// Whether everything lined up.
    pub fn is_clean(&self) -> bool {
        self.missing.is_empty()
            && self.unknown.is_empty()
            && self.mismatched.is_empty()
            && self.unknown_types.is_empty()
    }

    fn extend(&mut self, other: LoadReport) {
        self.missing.extend(other.missing);
        self.unknown.extend(other.unknown);
        self.mismatched.extend(other.mismatched);
        self.unknown_types.extend(other.unknown_types);
    }
}

impl ModType {
    /// This component's value on `entity`, to save; `Ok(None)` if the
    /// entity doesn't have it. `Err` for a value the host can't walk
    /// whole ([`Elem::nests_too_deep`](oxeon_compiler::layout::Elem::nests_too_deep)):
    /// nothing of it is left out silently.
    pub fn save(&self, world: &World, entity: Entity) -> Result<Option<SavedValue>, String> {
        let Some(id) = self.component else {
            return Ok(None);
        };
        let Some(layout) = world
            .resource::<ModTypes>()
            .layouts(&self.mod_path)
            .and_then(|l| self.layout(l))
        else {
            return Ok(None);
        };
        let saved = |bytes: &[u8]| match layout.view(bytes) {
            Some(v) => to_saved(v, bytes)
                .map(Some)
                .map_err(|e| format!("`{}`: {e}", self.path)),
            None => Ok(None),
        };
        if let Some(image) = read_owned(world, entity, id) {
            return saved(&image.bytes);
        }
        match read_bytes(world, entity, id, self.size) {
            Some(bytes) => saved(&bytes),
            None => Ok(None),
        }
    }

    /// This resource's value, to save; `Ok(None)` if the mod hasn't added
    /// it. `Err` as [`ModType::save`].
    pub fn save_resource(&self, world: &World) -> Result<Option<SavedValue>, String> {
        let Some(r) = mod_resource(world, &self.mod_path, &self.bevy_name()) else {
            return Ok(None);
        };
        let Some(layout) = world
            .resource::<ModTypes>()
            .layouts(&self.mod_path)
            .and_then(|l| self.layout(l))
        else {
            return Ok(None);
        };
        let saved = |bytes: &[u8]| match layout.view(bytes) {
            Some(v) => to_saved(v, bytes)
                .map(Some)
                .map_err(|e| format!("`{}`: {e}", self.path)),
            None => Ok(None),
        };
        if let Some(image) = read_image(world, r.entity, r.id) {
            return saved(&image.bytes);
        }
        match read_bytes(world, r.entity, r.id, r.size) {
            Some(bytes) => saved(&bytes),
            None => Ok(None),
        }
    }

    /// Sets this component on `entity` from saved data, adding it if the
    /// entity doesn't have it (fields the data lacks are then zero).
    /// `entities` maps saved entity ids in `Entity` fields to this world's.
    pub fn load(
        &self,
        world: &mut World,
        entity: Entity,
        value: &SavedValue,
        entities: &HashMap<u64, Entity>,
    ) -> Result<LoadReport, String> {
        let id = self
            .component
            .ok_or_else(|| format!("`{}` isn't a component", self.path))?;
        let fit = Fit::of(world, &self.mod_path);
        let value = migrated(world, &self.path, value);
        let mut report = LoadReport::default();
        if world
            .get_resource::<crate::components::ModComponents>()
            .is_some_and(|c| c.is_owned(id))
        {
            let old = read_owned(world, entity, id).cloned();
            let (_, cap) = self.layouts_and_cap(world)?;
            let layout = self
                .layout(&fit.layouts)
                .ok_or_else(|| format!("`{}` has no layout", self.path))?;
            let image = rebuild(layout, old.as_ref(), cap, |out, heap| {
                from_saved(out, &fit, &value, &self.path, entities, &mut report, heap);
                Ok(())
            })?;
            set_owned(world, entity, id, image, &self.mod_path, cap)?;
            return Ok(report);
        }
        let existing = read_bytes(world, entity, id, self.size);
        let mut bytes = existing.clone().unwrap_or_else(|| vec![0; self.size]);
        let mut out = self
            .layout(&fit.layouts)
            .and_then(|l| l.view_mut(&mut bytes))
            .ok_or_else(|| format!("`{}` doesn't fit its layout", self.path))?;
        from_saved(
            &mut out,
            &fit,
            &value,
            &self.path,
            entities,
            &mut report,
            &mut Heap::none(),
        );
        if existing.is_some() {
            write_bytes(world, entity, id, &bytes);
        } else {
            insert_bytes(world, entity, id, &bytes);
        }
        Ok(report)
    }

    /// Sets this resource from saved data, adding it if the mod hasn't.
    pub fn load_resource(
        &self,
        world: &mut World,
        value: &SavedValue,
        entities: &HashMap<u64, Entity>,
    ) -> Result<LoadReport, String> {
        let fit = Fit::of(world, &self.mod_path);
        let layout = self
            .layout(&fit.layouts)
            .ok_or_else(|| format!("`{}` has no layout", self.path))?;
        let value = migrated(world, &self.path, value);
        let mut report = LoadReport::default();
        if layout.has_heap() {
            let old = mod_resource(world, &self.mod_path, &self.bevy_name())
                .and_then(|r| read_image(world, r.entity, r.id))
                .cloned();
            let (_, cap) = self.layouts_and_cap(world)?;
            let image = rebuild(layout, old.as_ref(), cap, |out, heap| {
                from_saved(out, &fit, &value, &self.path, entities, &mut report, heap);
                Ok(())
            })?;
            set_kept_resource(world, &self.mod_path, &self.bevy_name(), layout, image, cap)?;
            return Ok(report);
        }
        let mut bytes = mod_resource(world, &self.mod_path, &self.bevy_name())
            .and_then(|r| read_bytes(world, r.entity, r.id, r.size))
            .unwrap_or_else(|| vec![0; self.size]);
        let mut out = layout
            .view_mut(&mut bytes)
            .ok_or_else(|| format!("`{}` doesn't fit its layout", self.path))?;
        from_saved(
            &mut out,
            &fit,
            &value,
            &self.path,
            entities,
            &mut report,
            &mut Heap::none(),
        );
        set_mod_resource(
            world,
            &self.mod_path,
            &self.bevy_name(),
            layout,
            Some(crate::captures::Image::plain(bytes)),
        )?;
        Ok(report)
    }
}

/// Saves every mod component of every entity, and every mod resource.
/// `Err` if a value can't be saved whole (it nests deeper than the host
/// walks: [`ModType::save`]); nothing is saved then.
pub fn save_mods(world: &mut World) -> Result<SavedMods, String> {
    let types: Vec<ModType> = world.resource::<ModTypes>().iter().cloned().collect();
    let mut saved = SavedMods::default();
    let entities: Vec<Entity> = world
        .query::<EntityRef>()
        .iter(world)
        .filter(|e| {
            types.iter().any(|t| {
                t.kind == ModTypeKind::Component && t.component.is_some_and(|c| e.contains_id(c))
            })
        })
        .map(|e| e.id())
        .collect();
    for entity in entities {
        // A dependency's type mods share is one component: saved once,
        // under the first mod declaring it.
        let mut seen = Vec::new();
        let mut components = Vec::new();
        for t in types
            .iter()
            .filter(|t| t.kind == ModTypeKind::Component)
            .filter(|t| match t.component {
                Some(c) if !seen.contains(&c) => {
                    seen.push(c);
                    true
                }
                _ => false,
            })
        {
            if let Some(value) = t.save(world, entity)? {
                components.push(SavedComponent {
                    mod_path: t.mod_path.clone(),
                    path: t.path.clone(),
                    value,
                    layout: shared_layout(world, t),
                });
            }
        }
        saved.entities.push(SavedEntity {
            entity: entity.to_bits(),
            components,
        });
    }
    let mut seen = Vec::new();
    for t in types.iter().filter(|t| t.kind == ModTypeKind::Resource) {
        // (A shared one once.)
        let name = t.qualified_name();
        if seen.contains(&name) {
            continue;
        }
        seen.push(name);
        if let Some(value) = t.save_resource(world)? {
            saved.resources.push(SavedComponent {
                mod_path: t.mod_path.clone(),
                path: t.path.clone(),
                value,
                layout: shared_layout(world, t),
            });
        }
    }
    Ok(saved)
}

/// Loads saved mod data into `world`. Each saved entity goes to the entity
/// `entities` maps its id to (as a scene load would fill it in), or to a
/// new entity, which is added to the map. Types no loaded mod declares are
/// skipped, and reported.
pub fn load_mods(
    world: &mut World,
    saved: &SavedMods,
    entities: &mut HashMap<u64, Entity>,
) -> LoadReport {
    // Every saved entity gets its entity first, so `Entity` fields can
    // point at any of them.
    for e in &saved.entities {
        entities
            .entry(e.entity)
            .or_insert_with(|| world.spawn_empty().id());
    }
    let mut report = LoadReport::default();
    // A dependency's type mods share (`common@0.1::Score`) loads into
    // whichever loaded mod declares it, if the one saved with it is gone.
    let find = |world: &World, c: &SavedComponent| {
        let types = world.resource::<ModTypes>();
        types
            .get(&c.mod_path, &c.path)
            .or_else(|| {
                oxeon_compiler::is_shared_type(&c.path)
                    .then(|| types.iter().find(|t| t.path == c.path))
                    .flatten()
            })
            .cloned()
    };
    // A shared value saved laid out otherwise than the loaded mods lay its
    // type out: skipped, as a value that doesn't fit its field is.
    let other_layout = |world: &World, c: &SavedComponent, t: &ModType| {
        let (Some(saved), Some(now)) = (&c.layout, shared_layout(world, t)) else {
            return None;
        };
        (*saved != now).then(|| {
            format!(
                "`{}` was saved laid out otherwise than the loaded mods lay it out",
                oxeon_compiler::shown_type_names(&c.path)
            )
        })
    };
    for e in &saved.entities {
        let target = entities[&e.entity];
        for c in &e.components {
            match find(world, c) {
                Some(t) if let Some(e) = other_layout(world, c, &t) => report.mismatched.push(e),
                Some(t) => match t.load(world, target, &c.value, entities) {
                    Ok(r) => report.extend(r),
                    Err(e) => report.mismatched.push(e),
                },
                None => report
                    .unknown_types
                    .push(format!("{}::{}", c.mod_path, c.path)),
            }
        }
    }
    for c in &saved.resources {
        match find(world, c) {
            Some(t) if let Some(e) = other_layout(world, c, &t) => report.mismatched.push(e),
            Some(t) => match t.load_resource(world, &c.value, entities) {
                Ok(r) => report.extend(r),
                Err(e) => report.mismatched.push(e),
            },
            None => report
                .unknown_types
                .push(format!("{}::{}", c.mod_path, c.path)),
        }
    }
    report
}

/// A value, by field name (an enum by its variant's name, then field).
/// What its `String`s and `Vec`s hold is in `heap`, by offset (the
/// value's [`Image`](crate::captures::Image)). `Err` for a non-empty
/// `Vec` nesting deeper than the host walks
/// ([`Elem::nests_too_deep`](oxeon_compiler::layout::Elem::nests_too_deep)),
/// rather than leaving it out.
pub(crate) fn to_saved(value: View<'_, '_>, heap: &[u8]) -> Result<SavedValue, String> {
    if value.layout().is_enum() {
        let mut variant = BTreeMap::new();
        // (A tag no variant has saves as no variant, which doesn't load.)
        if let Some((v, fields)) = value.variant_fields() {
            variant.insert(v.name().to_owned(), fields_saved(fields, heap)?);
        }
        return Ok(SavedValue::Struct(variant));
    }
    fields_saved(value.fields(), heap)
}

fn fields_saved<'a, 'b>(
    fields: impl Iterator<Item = (Field<'a>, FieldView<'a, 'b>)>,
    heap: &[u8],
) -> Result<SavedValue, String> {
    let mut saved = BTreeMap::new();
    for (f, bytes) in fields {
        if let Some(value) = slot_saved(bytes, heap)? {
            saved.insert(f.name().to_owned(), value);
        }
    }
    Ok(SavedValue::Struct(saved))
}

/// A field's (or a `Vec`'s element's) value; `None` for a `String` or
/// `Vec` `heap` doesn't hold (or a `String` that isn't UTF-8), left out
/// as a value its type can't have. `Err` as [`to_saved`].
fn slot_saved(bytes: FieldView<'_, '_>, heap: &[u8]) -> Result<Option<SavedValue>, String> {
    Ok(Some(match bytes {
        FieldView::Struct(inner) | FieldView::Enum(inner) => to_saved(inner, heap)?,
        FieldView::Scalar(s, b) => scalar(s, b).unwrap_or(SavedValue::Int(0)),
        // A handle as the id the mod holds.
        FieldView::Handle(id, _) => SavedValue::UInt(id),
        FieldView::String(parts) => match heap_str(heap, parts) {
            Some(s) => SavedValue::Str(s.to_owned()),
            None => return Ok(None),
        },
        FieldView::Vec(parts, elem) => {
            let Some(elems) = heap_elems(heap, parts, elem.size()) else {
                return Ok(None);
            };
            let mut list = Vec::new();
            for b in elems {
                if elem.nests_too_deep() {
                    return Err(elem.too_deep("the value"));
                }
                let Some(view) = elem.view(b) else {
                    return Ok(None);
                };
                match slot_saved(view, heap)? {
                    Some(v) => list.push(v),
                    None => return Ok(None),
                }
            }
            SavedValue::List(list)
        }
    }))
}

/// A scalar's bytes (exactly its size) as a saved value.
fn scalar(s: Scalar, b: &[u8]) -> Option<SavedValue> {
    macro_rules! int {
        ($t:ty, $variant:ident, $wide:ty) => {
            SavedValue::$variant(<$t>::from_le_bytes(b.try_into().ok()?) as $wide)
        };
    }
    Some(match s {
        Scalar::Bool => SavedValue::Bool(b[0] != 0),
        Scalar::Char => SavedValue::Char(char::from_u32(u32::from_le_bytes(b.try_into().ok()?))?),
        Scalar::I8 => int!(i8, Int, i64),
        Scalar::I16 => int!(i16, Int, i64),
        Scalar::I32 | Scalar::Isize => int!(i32, Int, i64),
        Scalar::I64 => int!(i64, Int, i64),
        Scalar::U8 => int!(u8, UInt, u64),
        Scalar::U16 => int!(u16, UInt, u64),
        Scalar::U32 | Scalar::Usize => int!(u32, UInt, u64),
        Scalar::U64 => int!(u64, UInt, u64),
        Scalar::F32 => SavedValue::Float(f64::from(f32::from_le_bytes(b.try_into().ok()?))),
        Scalar::F64 => SavedValue::Float(f64::from_le_bytes(b.try_into().ok()?)),
        Scalar::U128 | Scalar::I128 => return None,
    })
}

/// What loading needs to know about a mod's types: their layouts, and
/// their fields' earlier names.
pub(crate) struct Fit {
    pub layouts: Layouts,
    /// By type name, then field: the field's earlier names.
    pub aliases: HashMap<String, HashMap<String, Vec<String>>>,
}

impl Fit {
    /// For the types of the mod `mod_path`, as they are now.
    pub(crate) fn of(world: &World, mod_path: &str) -> Fit {
        let types = world.resource::<ModTypes>();
        Fit {
            layouts: types.layouts(mod_path).cloned().unwrap_or_default(),
            aliases: types.aliases(mod_path),
        }
    }

    fn aliases(&self, ty: &str, field: &str) -> &[String] {
        self.aliases
            .get(ty)
            .and_then(|fields| fields.get(field))
            .map_or(&[], Vec::as_slice)
    }
}

/// A function that updates saved values of a type whose fields changed in
/// ways matching by name can't follow (see
/// [`crate::OxeonAppExt::add_mod_migration`]).
pub type Migration = Box<dyn Fn(&mut SavedValue) + Send + Sync>;

/// The game's migrations, by type path.
#[derive(Resource, Default)]
pub(crate) struct ModMigrations(pub HashMap<String, Vec<Migration>>);

/// `value`, after the game's migrations for the type `path`.
pub(crate) fn migrated(world: &World, path: &str, value: &SavedValue) -> SavedValue {
    let mut value = value.clone();
    if let Some(migrations) = world
        .get_resource::<ModMigrations>()
        .and_then(|m| m.0.get(path))
    {
        for m in migrations {
            m(&mut value);
        }
    }
    value
}

/// Writes the fields of `value` into `out`, matching them by name; what
/// `String`s and `Vec`s hold goes to `heap` (past its cap, the field is
/// reported, and [`Heap::failure`] says why).
pub(crate) fn from_saved(
    out: &mut ViewMut<'_, '_>,
    fit: &Fit,
    value: &SavedValue,
    path: &str,
    entities: &HashMap<u64, Entity>,
    report: &mut LoadReport,
    heap: &mut Heap,
) {
    let SavedValue::Struct(given) = value else {
        report.mismatched.push(path.to_owned());
        return;
    };
    let layout = out.layout();
    if layout.is_enum() {
        // Its one field names the variant.
        let mut entries = given.iter();
        let (Some((name, fields)), None) = (entries.next(), entries.next()) else {
            report.mismatched.push(path.to_owned());
            return;
        };
        let variant_path = format!("{path}::{name}");
        let (Some(variant), SavedValue::Struct(saved)) = (layout.variant(name), fields) else {
            report.mismatched.push(variant_path);
            return;
        };
        if out.as_view().variant().map(|v| v.index()) != Some(variant.index()) {
            out.set_variant(variant);
        }
        let fields: Vec<Field<'_>> = variant.fields().collect();
        fill(
            out,
            fit,
            &fields,
            saved,
            &variant_path,
            entities,
            report,
            heap,
        );
        return;
    }
    let fields: Vec<Field<'_>> = layout.fields().collect();
    fill(out, fit, &fields, given, path, entities, report, heap);
}

/// Writes the saved values in `given` into `out`'s `fields` (a struct's,
/// or its variant's), matching them by name.
#[allow(clippy::too_many_arguments)]
fn fill<'a>(
    out: &mut ViewMut<'a, '_>,
    fit: &Fit,
    fields: &[Field<'a>],
    given: &BTreeMap<String, SavedValue>,
    path: &str,
    entities: &HashMap<u64, Entity>,
    report: &mut LoadReport,
    heap: &mut Heap,
) {
    let layout = out.layout();
    let aliases = |field: &str| fit.aliases(layout.name(), field);
    for name in given.keys() {
        if !fields
            .iter()
            .any(|f| f.name() == name || aliases(f.name()).iter().any(|a| a == name))
        {
            report.unknown.push(format!("{path}.{name}"));
        }
    }
    for &f in fields {
        let field_path = format!("{path}.{}", f.name());
        // Under its name, or a name it had (`#[oxeon(was = "..")]`).
        let found = given
            .get(f.name())
            .or_else(|| aliases(f.name()).iter().find_map(|a| given.get(a)));
        let Some(v) = found else {
            report.missing.push(field_path);
            continue;
        };
        load_slot(
            out.field(f),
            f.type_name(),
            fit,
            v,
            &field_path,
            entities,
            report,
            heap,
        );
    }
}

/// Writes the saved value `v` into a field's (or a `Vec`'s element's)
/// bytes, of the type `type_name`.
#[allow(clippy::too_many_arguments)]
fn load_slot(
    slot: FieldViewMut<'_, '_>,
    type_name: &str,
    fit: &Fit,
    v: &SavedValue,
    path: &str,
    entities: &HashMap<u64, Entity>,
    report: &mut LoadReport,
    heap: &mut Heap,
) {
    match slot {
        FieldViewMut::Enum(mut inner) => {
            from_saved(&mut inner, fit, v, path, entities, report, heap);
        }
        FieldViewMut::Struct(mut inner) => {
            from_saved(&mut inner, fit, v, path, entities, report, heap);
            // An entity saved in another world: this world's entity.
            if type_name == "Entity"
                && let Some(slot) = inner.bytes().get_mut(..8)
                && let Some(e) =
                    entities.get(&u64::from_le_bytes((&*slot).try_into().expect("8 bytes")))
            {
                slot.copy_from_slice(&e.to_bits().to_le_bytes());
            }
        }
        FieldViewMut::Scalar(s, slot) => match encode(s, v) {
            Some(new) => slot.copy_from_slice(&new),
            None => report.mismatched.push(path.to_owned()),
        },
        FieldViewMut::Handle(slot, _) => match encode(Scalar::U64, v) {
            Some(new) => slot.copy_from_slice(&new),
            None => report.mismatched.push(path.to_owned()),
        },
        FieldViewMut::String(slot) => {
            let text = match v {
                SavedValue::Str(s) => s.clone(),
                SavedValue::Char(c) => c.to_string(),
                _ => return report.mismatched.push(path.to_owned()),
            };
            if write_string(slot, &text, heap).is_err() {
                report.mismatched.push(path.to_owned());
            }
        }
        FieldViewMut::Vec(slot, elem) => {
            let SavedValue::List(items) = v else {
                return report.mismatched.push(path.to_owned());
            };
            // (Saved data nesting deeper than a value may doesn't fit.)
            if elem.nests_too_deep() && !items.is_empty() {
                return report.mismatched.push(path.to_owned());
            }
            // Each element starts as the one it replaces (its fields the
            // data lacks kept), or zero; one of the wrong type leaves the
            // whole `Vec` as it was, what its elements added given back.
            // (Past the cap, the whole value is refused: `rebuild`.)
            let size = elem.size();
            let n = items.len().saturating_mul(size);
            let old = heap_parts(slot);
            let mark = heap.mark();
            if size == 0 && heap.empty_elements(items.len()).is_none() {
                return report.mismatched.push(path.to_owned());
            }
            let Some(mut block) = heap.zeroed(n) else {
                return report.mismatched.push(path.to_owned());
            };
            if let Some(old) = heap.get(
                old.ptr,
                (old.len as usize).min(items.len()).saturating_mul(size),
            ) {
                block[..old.len()].copy_from_slice(old);
            }
            let before = report.mismatched.len();
            let elem_name = elem.type_name();
            for (i, item) in items.iter().enumerate() {
                let slot = elem
                    .view_mut(&mut block[i * size..])
                    .expect("the block holds every element");
                let at = format!("{path}.{i}");
                load_slot(slot, &elem_name, fit, item, &at, entities, report, heap);
            }
            if report.mismatched.len() > before {
                return heap.discard_since(mark);
            }
            let len = items.len() as u32;
            let ptr = if items.is_empty() {
                Ok(0)
            } else if size == 0 {
                Ok(crate::captures::elem_align(elem) as u32)
            } else {
                heap.add(&block, crate::captures::elem_align(elem))
            };
            match ptr {
                Ok(ptr) => oxeon_compiler::layout::HeapParts { ptr, len, cap: len }.write(slot),
                Err(_) => {
                    heap.discard_since(mark);
                    report.mismatched.push(path.to_owned());
                }
            }
        }
    }
}

/// A saved value as a scalar's bytes, if it fits.
fn encode(s: Scalar, v: &SavedValue) -> Option<Vec<u8>> {
    // Every number as an integer (if it is one) and as a float.
    let (int, float): (Option<i128>, Option<f64>) = match *v {
        SavedValue::Int(i) => (Some(i128::from(i)), Some(i as f64)),
        SavedValue::UInt(u) => (Some(i128::from(u)), Some(u as f64)),
        SavedValue::Float(f) => {
            let whole = f.fract() == 0.0 && f.abs() < 1e30;
            (whole.then_some(f as i128), Some(f))
        }
        _ => (None, None),
    };
    macro_rules! int {
        ($t:ty) => {
            <$t>::try_from(int?).ok()?.to_le_bytes().to_vec()
        };
    }
    Some(match (s, v) {
        (Scalar::Bool, SavedValue::Bool(b)) => vec![u8::from(*b)],
        (Scalar::Char, SavedValue::Char(c)) => (*c as u32).to_le_bytes().to_vec(),
        // (A `char` read back from JSON as a `String`.)
        (Scalar::Char, SavedValue::Str(text)) => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => (c as u32).to_le_bytes().to_vec(),
                _ => return None,
            }
        }
        (Scalar::Bool | Scalar::Char, _) => return None,
        (Scalar::I8, _) => int!(i8),
        (Scalar::I16, _) => int!(i16),
        (Scalar::I32 | Scalar::Isize, _) => int!(i32),
        (Scalar::I64, _) => int!(i64),
        (Scalar::U8, _) => int!(u8),
        (Scalar::U16, _) => int!(u16),
        (Scalar::U32 | Scalar::Usize, _) => int!(u32),
        (Scalar::U64, _) => int!(u64),
        (Scalar::F32, _) => (float? as f32).to_le_bytes().to_vec(),
        (Scalar::F64, _) => float?.to_le_bytes().to_vec(),
        (Scalar::U128 | Scalar::I128, _) => return None,
    })
}
