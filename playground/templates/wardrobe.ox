// Wardrobe: handles. `Skin` is a component of the game's that holds a
// handle to a `Tint`, a color kept in a file (`red.tint`, `gold.tint`, ...).
// A mod gets handles from `Res<AssetServer>` with `load`, like any Bevy
// game, and the game paints each shape with its skin's color.
//
// Press Space to pass the skins along: each square takes its neighbor's
// handle. Handles are cloned, not copied, as in Bevy.

#[derive(Component)]
struct Slot(usize);

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    let names = ["red.tint", "gold.tint", "green.tint", "blue.tint", "violet.tint"];
    for (i, name) in names.iter().enumerate() {
        commands.spawn((
            Transform::from_xyz(-200.0 + i as f32 * 100.0, 0.0, 0.0),
            // White until the tint has loaded.
            Draw::rect(80.0, 80.0).color(1.0, 1.0, 1.0),
            Skin { tint: assets.load(*name) },
            Slot(i),
        ));
    }
    println!("Press Space to pass the skins along.");
}

fn pass_along(keyboard: Res<Keyboard>, mut skins: Query<(&Slot, &mut Skin)>) {
    if !keyboard.just_pressed(Key::Space) {
        return;
    }
    // Collect the handles in slot order, then give each square the next's.
    let mut tints: Vec<(usize, Handle<Tint>)> = Vec::new();
    for (slot, skin) in &skins {
        tints.push((slot.0, skin.tint.clone()));
    }
    tints.sort_by_key(|t| t.0);
    let count = tints.len();
    for (slot, mut skin) in &mut skins {
        skin.tint = tints[(slot.0 + 1) % count].1.clone();
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, pass_along);
}
