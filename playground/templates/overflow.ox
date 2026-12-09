// Overflow: integer arithmetic is checked. `charge` is a `u8`, so it holds
// 0 to 255; adding past 255 panics, and the panic shows in the console below
// with the line. (The same program in Rust's debug builds does the same.)
//
// Press Space to charge: the sixth press is one too many. Then use the
// restart button, and try the three ways to say what you mean instead:
//   `charge.saturating_add(50)`  stops at 255
//   `charge.wrapping_add(50)`    wraps around to 0
//   `charge.checked_add(50)`     is `None` on overflow, to decide for yourself

#[derive(Resource, Default)]
struct Battery {
    charge: u8,
}

#[derive(Component)]
struct Bar;

#[derive(Component)]
struct Readout;

fn setup(mut commands: Commands) {
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 0.0),
        Draw::rect(260.0, 40.0).color(0.2, 0.2, 0.25),
    ));
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 1.0),
        Draw::rect(1.0, 32.0).color(0.4, 0.9, 0.5),
        Bar,
    ));
    commands.spawn((
        Transform::from_xyz(0.0, 70.0, 1.0),
        Number::new(0.0).size(40.0),
        Readout,
    ));
    println!("Press Space to add 50 to the charge (a u8).");
}

fn charge(keyboard: Res<Keyboard>, mut battery: ResMut<Battery>) {
    if keyboard.just_pressed(Key::Space) {
        // Panics when the charge would pass 255.
        battery.charge += 50;
    }
}

fn show(
    battery: Res<Battery>,
    mut bars: Query<(&mut Draw, &mut Transform), With<Bar>>,
    mut readouts: Query<&mut Number, With<Readout>>,
) {
    let width = battery.charge as f32 / 255.0 * 250.0;
    for (mut draw, mut t) in &mut bars {
        draw.width = width.max(1.0);
        t.translation.x = -125.0 + draw.width * 0.5;
    }
    for mut n in &mut readouts {
        n.value = battery.charge as f32;
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Battery>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (charge, show).chain());
}
