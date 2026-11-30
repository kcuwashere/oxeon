// Moves things with the game's own `Transform`, whose fields are structs.
fn place(mut commands: Commands) {
    commands.spawn(Transform {
        translation: Vec3 {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        },
        rotation: Quat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        scale: Vec3 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
        },
    });
}

fn drift(time: Res<Time>, mut q: Query<&mut Transform>) {
    for mut t in &mut q {
        // Bevy's math: vector operators, and `Transform`'s methods.
        t.translation += Vec3::X * 10.0 * time.delta_secs();
        t.scale.y = 2.0;
        t.rotate_z(0.5);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, place);
    app.add_systems(Update, drift);
}
