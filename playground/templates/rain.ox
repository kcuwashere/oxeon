// Rain: catch the falling drops with the bucket (the mouse, or the arrow
// keys). Each catch is a point; each miss costs a life.

#[derive(Component)]
struct Drop {
    speed: f32,
}

#[derive(Component)]
struct Bucket;

#[derive(Component)]
struct Counter {
    lives: bool,
}

/// The mod's own state.
#[derive(Resource, Default)]
struct Weather {
    /// Seconds until the next drop.
    wait: f32,
    caught: f32,
    lives: f32,
    last_mouse: f32,
}

fn setup(mut commands: Commands, arena: Res<Arena>, mut weather: ResMut<Weather>) {
    weather.lives = 5.0;
    commands.spawn((
        Transform::from_xyz(0.0, -arena.height * 0.5 + 30.0, 1.0),
        Draw::rect(70.0, 18.0).color(0.9, 0.8, 0.5),
        Bucket,
    ));
    let top = arena.height * 0.5 - 30.0;
    commands.spawn((
        Transform::from_xyz(-arena.width * 0.4, top, 2.0),
        Number::new(0.0).size(28.0),
        Counter { lives: false },
    ));
    commands.spawn((
        Transform::from_xyz(arena.width * 0.4, top, 2.0),
        Number::new(5.0).size(28.0).color(0.5, 0.7, 1.0),
        Counter { lives: true },
    ));
    println!("Catch the rain with the bucket.");
}

fn rain(time: Res<Time>, arena: Res<Arena>, mut weather: ResMut<Weather>, mut commands: Commands) {
    weather.wait -= time.delta_secs();
    if weather.wait <= 0.0 && weather.lives > 0.0 {
        // Faster as you catch more.
        weather.wait = (0.6 - weather.caught * 0.01).max(0.2);
        let x = rand::random_range(-0.45..0.45) * arena.width;
        commands.spawn((
            Transform::from_xyz(x, arena.height * 0.5 + 20.0, 0.0),
            Draw::ellipse(12.0, 18.0)
                .color(0.3, rand::random_range(0.6..1.0), 1.0)
                .alpha(0.9),
            Drop {
                speed: rand::random_range(140.0..260.0) + weather.caught * 4.0,
            },
        ));
    }
}

fn bucket(
    time: Res<Time>,
    mouse: Res<Mouse>,
    keyboard: Res<Keyboard>,
    arena: Res<Arena>,
    mut weather: ResMut<Weather>,
    mut buckets: Query<&mut Transform, With<Bucket>>,
) {
    for mut t in &mut buckets {
        if mouse.x != weather.last_mouse {
            t.translation.x = mouse.x;
            weather.last_mouse = mouse.x;
        }
        t.translation.x += keyboard.horizontal() * 500.0 * time.delta_secs();
        let limit = arena.width * 0.5 - 35.0;
        t.translation.x = t.translation.x.clamp(-limit, limit);
        t.translation.y = -arena.height * 0.5 + 30.0;
    }
}

fn fall(
    time: Res<Time>,
    arena: Res<Arena>,
    mut weather: ResMut<Weather>,
    mut commands: Commands,
    mut sounds: MessageWriter<Sound>,
    mut drops: Query<(Entity, &mut Transform, &Drop), Without<Bucket>>,
    buckets: Query<&Transform, (With<Bucket>, Without<Drop>)>,
    mut counters: Query<(&mut Number, &Counter)>,
) {
    let dt = time.delta_secs();
    for (e, mut t, drop) in &mut drops {
        t.translation.y -= drop.speed * dt;
        for b in &buckets {
            let dx = (t.translation.x - b.translation.x).abs();
            let dy = (t.translation.y - b.translation.y).abs();
            if weather.lives > 0.0 && dx < 40.0 && dy < 16.0 {
                weather.caught += 1.0;
                commands.entity(e).despawn();
                sounds.write(Sound::tone(660.0 + weather.caught * 10.0, 0.07).wave(Wave::Triangle));
            }
        }
        if t.translation.y < -arena.height * 0.5 - 20.0 {
            commands.entity(e).despawn();
            if weather.lives > 0.0 {
                weather.lives -= 1.0;
                sounds.write(
                    Sound::tone(220.0, 0.2)
                        .wave(Wave::Sawtooth)
                        .slide_to(110.0)
                        .volume(0.2),
                );
                if weather.lives == 0.0 {
                    info!("Game over! You caught {} drops.", weather.caught);
                }
            }
        }
    }
    for (mut n, counter) in &mut counters {
        n.value = if counter.lives {
            weather.lives
        } else {
            weather.caught
        };
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Weather>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (rain, bucket, fall).chain());
}
