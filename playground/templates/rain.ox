// Catch the falling squares with the mouse. Each catch is a point; each
// miss costs a life.

/// Seconds until the next drop: the mod's own resource.
#[derive(Resource, Default)]
struct Cloud {
    wait: f32,
}

#[derive(Component)]
struct Drop {
    speed: f32,
}

fn setup(mut hud: ResMut<Hud>) {
    hud.lives = 5;
    println!("Catch the rain with the mouse.");
}

fn rain(
    time: Res<Time>,
    arena: Res<Arena>,
    mut commands: Commands,
    mut cloud: ResMut<Cloud>,
) {
    cloud.wait -= time.delta_secs();
    if cloud.wait <= 0.0 {
        cloud.wait = 0.5;
        let x = rand::random_range(-0.45..0.45) * arena.width;
        commands.spawn((
            Transform::from_xyz(x, arena.height * 0.5 + 20.0, 0.0),
            Shape { kind: 1, size: 22.0, r: 0.3, g: rand::random_range(0.6..1.0), b: 1.0 },
            Drop { speed: rand::random_range(120.0..240.0) },
        ));
    }
}

fn fall(
    time: Res<Time>,
    keys: Res<Keys>,
    arena: Res<Arena>,
    mut hud: ResMut<Hud>,
    mut commands: Commands,
    mut drops: Query<(Entity, &mut Transform, &Drop)>,
) {
    let dt = time.delta_secs();
    for (e, mut t, drop) in &mut drops {
        t.translation.y -= drop.speed * dt;
        let near = Vec2::new(t.translation.x - keys.mouse_x, t.translation.y - keys.mouse_y);
        if hud.lives > 0 && near.length() < 30.0 {
            hud.score += 1;
            commands.entity(e).despawn();
        } else if t.translation.y < -arena.height * 0.5 - 20.0 {
            if hud.lives > 0 {
                hud.lives -= 1;
                if hud.lives == 0 {
                    info!("Game over! You caught {} drops.", hud.score);
                }
            }
            commands.entity(e).despawn();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Cloud>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (rain, fall));
}
