// Reflection through bevy_reflect: field access by name, and runtime
// trait queries on values whose type is not known statically.

use bevy::prelude::*;
use bevy::reflect::{Reflect, ReflectRef, reflect_trait};

#[derive(Reflect, Default)]
struct Stats {
    strength: u32,
    agility: u32,
    title: String,
}

#[reflect_trait]
trait Describe {
    fn describe(&self) -> String;
}

#[derive(Component, Reflect)]
#[reflect(Component, Describe)]
struct Lantern {
    brightness: f32,
}

impl Describe for Lantern {
    fn describe(&self) -> String {
        format!("a lantern at {} lumens", self.brightness)
    }
}

fn reflect_fields(stats: &mut Stats) {
    // Read and write fields by name.
    if let Some(strength) = stats.get_field_mut::<u32>("strength") {
        *strength += 1;
    }

    // Walk every field generically.
    if let ReflectRef::Struct(s) = stats.reflect_ref() {
        for i in 0..s.field_len() {
            let name = s.name_at(i).unwrap();
            info!("field {name}");
        }
    }
}

// Ask, at runtime, whether a reflected value implements `Describe`.
fn describe_any(value: &dyn Reflect, registry: &TypeRegistry) -> Option<String> {
    let reflect_describe = registry.get_type_data::<ReflectDescribe>(value.type_id())?;
    let describe: &dyn Describe = reflect_describe.get(value)?;
    Some(describe.describe())
}
