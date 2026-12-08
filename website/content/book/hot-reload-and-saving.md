# Hot reload and saving

> Changing a mod while the game runs, what happens to its data when its types change, and saving mods' data in save games.

## Hot reload

With the `oxeon` crate's `hot-reload` feature on, saving a mod's file recompiles it while the game runs. Its new systems replace the old ones from the next frame. A version that doesn't compile changes nothing: the previous one keeps running, and the errors are logged. You can fix the mistake and save again without restarting anything.

## What happens to a mod's data

Entities keep the mod's components across a reload, and resources added with `init_resource` keep their values. This holds even when the struct changed, because values move to the new version **by field name**:

- A field that's still there keeps its value. If its type changed between number types (`u32` to `f32`, say), the value converts.
- A new field starts at zero.
- A field that's gone is dropped.

Say a mod has this component, and some entities have it:

```oxeon
#[derive(Component)]
struct Shield {
    strength: f32,
}

fn decay(mut q: Query<&mut Shield>) {
    for mut s in &mut q {
        s.strength *= 0.99;
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, decay);
}
```

The next version renames `strength` and adds a field. `#[oxeon(was = "strength")]` tells the reload where the renamed field's value comes from:

```oxeon
#[derive(Component)]
struct Shield {
    #[oxeon(was = "strength")]
    power: f32,
    hits_taken: u32,
}

fn decay(mut q: Query<&mut Shield>) {
    for mut s in &mut q {
        s.power *= 0.99;
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, decay);
}
```

After the reload, each shield's `power` is what its `strength` was, and `hits_taken` is 0.

For changes that matching by name can't follow, such as a value that changes meaning, the game can register a migration in Rust: `app.add_mod_migration("Shield", |value| ..)` rewrites each saved value before it's loaded.

A resource added with `insert_resource` is replaced by the new version's starting value, as Bevy replaces one inserted again.

## Starting from scratch

Some games would rather start each version of a mod fresh. With `OxeonPlugin { restart_on_reload: true, .. }`, reloading a mod (or removing it) despawns every entity it spawned and removes its resources first. The playground does this, so each edit runs the mod from its `Startup` systems.

## Saving

A game that saves its world needs to save mods' data too. Mods' components aren't ordinary Rust types, so the game uses `oxeon::save`:

```rust
let saved = oxeon::save::save_mods(world);      // every mod component and resource
let text = serde_json::to_string(&saved)?;
// later, maybe after the mods changed:
let saved: SavedMods = serde_json::from_str(&text)?;
let report = oxeon::save::load_mods(world, &saved, &mut HashMap::new());
```

Values are saved by field name (an enum by its variant's name, holding that variant's fields: `{"Go": {"speed": 1.5}}`), so loading follows the same rules as a hot reload: an old save still loads after a mod's structs change, `#[oxeon(was = ..)]` and migrations apply, and `Entity` fields follow their entities. The `LoadReport` says what didn't line up, such as types that no loaded mod declares any more.

## Summary

- Saving a mod's file reloads it while the game runs. A version with errors leaves the old one running.
- Data moves to a mod's new version by field name, and `#[oxeon(was = "old")]` follows a rename.
- `oxeon::save` saves and loads mods' data by field name, for save games.
