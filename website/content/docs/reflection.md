# Bevy Reflection integration

> How Oxeon uses bevy_reflect: bindings generated from the game's type registry, values converted through reflection, game-supplied Oxeon code, and what's coming for inspecting mods' own types.

Oxeon is built on Bevy's reflection. Nobody writes bindings by hand: the game's types reach mods through `bevy_reflect`.

## Bindings from the type registry

When the app finishes building, `OxeonPlugin` reads the `TypeRegistry` and generates Oxeon declarations for every type exposed with `expose_to_mods` (components and resources) and `expose_message_to_mods` (messages). Structs and enums used as fields are declared too (`Transform` brings `Vec3` and `Quat`). Mods are compiled with these declarations, so they're type-checked against the game's real types.

A type can be exposed when:

- it derives `Reflect`, with `#[reflect(Component)]` or `#[reflect(Resource)]` (messages need only `Reflect`);
- its fields are numbers, `bool`, `char`, `String`s, handles (`Handle<A>`), structs and enums of those, or `Option`s and `Vec`s of any of them (an enum crosses as a field's type, not as a component of its own; other collections, `Box`es and references can't cross).

Bevy's own types (`Transform`, `Sprite`, `Color`, `KeyCode`, ...) are found by type path, and derive what they derive in Rust, with Bevy's constructors from Oxeon's library (`Sprite::from_color`, `Color::srgb`); the game's own types derive `Debug` only, as the registry doesn't say what they derive. `expose_bevy_to_mods` exposes Bevy's 2D components the registry has (see [ECS components](/docs/latest/ecs-components/)).

A type that can't be exposed is left out, with a warning that says why. An error in the bindings is reported as a problem with the game, not with the mod.

## Values through reflection

When a system runs, components and resources are copied into the mod's memory and back through reflection: each field is read with `bevy_reflect` and laid out as the mod expects, and only changed values are written back. An enum crosses as its variant (by name) and that variant's fields: one the mod left in the same variant is updated field by field, and one it changed to another variant is replaced by the variant the mod set. A `String`'s or `Vec`'s contents are copied into the mod's memory with the call's data, where the mod can grow, change or drop them as its own; coming back, what they hold is read from the mod's memory, checked (within it, no more in all than it holds, and UTF-8 for a `String`), and the field is replaced only if it changed. A handle crosses as a number the mod holds, which the host keeps a table of for each mod (see [ECS components](/docs/latest/ecs-components/)); `ModTypes` shows a handle in a mod's own type as that number. A mod's own components (declared in the mod) aren't Rust types: they're dynamic Bevy components holding the mod's bytes.

## Editors see the bindings

With `OxeonPlugin { bindings_file: Some(path), .. }`, the plugin writes the generated declarations to a file (`oxeon-bindings.ox`); the language server reads it from the mod's folder or one above, so completion, hover and type errors know the game's types. The language server also reads them straight from the game's Rust source (with the types' doc comments) when the mod is inside the game's crate, so the game doesn't have to run first. The game's methods (`expose_method_to_mods`) come only through the bindings file so far.

## The game's methods

A game gives mods Rust functions as methods of its resources with `expose_method_to_mods` (see [Queries and resources](/docs/latest/queries-and-resources/)). The bindings declare each resource that has methods (a generic one, like `ButtonInput<T>`, once), the types the methods' arguments use (from the type registry, so `KeyCode` must be registered, as Bevy's `InputPlugin` does), and an `impl` with each method. A method's body puts its arguments in a struct and calls the host, which reads them through reflection as it reads fields and builds each with `FromReflect`.

## The game's own Oxeon code

A game can give mods helper code alongside its types (methods, constants, enums) with `add_mod_source`. It's compiled with every mod and included in the bindings editors read:

```rust
app.expose_to_mods::<Health>().add_mod_source(
    "impl Health { pub fn is_low(&self) -> bool { self.current < self.max * 0.25 } }",
);
```

The [playground](/play/)'s game uses this for its builders and input methods (`Draw::circle(20.0)`, `keyboard.just_pressed(Key::Space)`).

## Logging values

`#[derive(Debug)]` on a mod's struct lets the logging macros print it with `{:?}` and `{:#?}`, laid out as Rust's derived `Debug` would. The game's exposed types and the math types can always be printed this way.

## Mods' own types

- **Reflection:** the `ModTypes` resource (`oxeon::reflect`) describes every type a mod declares (its mod, fields, types, offsets, docs and Bevy `ComponentId`), and reads and writes their values as `DynamicStruct` (an enum field as a `DynamicEnum`), for inspectors and editor tools.
- **Saving mods' data** by field name with serde (`oxeon::save`), for save games and editor projects. See [Hot reload and saving](/book/hot-reload-and-saving/).
- **Hot reloads keep data** when a component's or resource's fields change: values move by field name, and `#[oxeon(was = "old")]` follows a rename.
