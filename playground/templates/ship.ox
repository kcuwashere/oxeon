// Rocks: steer with the arrow keys (or WASD), fire with space, and break
// the rocks before one hits you. Big rocks split in two.

#[derive(Component)]
struct Ship {
    vx: f32,
    vy: f32,
    cooldown: f32,
}

#[derive(Component)]
struct Bullet {
    vx: f32,
    vy: f32,
    life: f32,
}

#[derive(Component)]
struct Rock {
    vx: f32,
    vy: f32,
    spin: f32,
    size: f32,
}

#[derive(Component)]
struct Score;

/// The mod's own state: points, and the time until the next wave.
#[derive(Resource, Default)]
struct Game {
    points: f32,
    next_wave: f32,
    wave: u32,
    over: bool,
}

fn setup(
    mut commands: Commands,
    arena: Res<Arena>,
    mut game: ResMut<Game>,
    mut background: ResMut<Background>,
) {
    background.r = 0.02;
    background.g = 0.02;
    background.b = 0.06;
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 1.0),
        Draw::triangle(28.0, 36.0).color(0.4, 0.8, 1.0),
        Ship {
            vx: 0.0,
            vy: 0.0,
            cooldown: 0.0,
        },
    ));
    commands.spawn((
        Transform::from_xyz(0.0, arena.height * 0.5 - 30.0, 2.0),
        Number::new(0.0).size(28.0),
        Score,
    ));
    game.next_wave = 0.5;
}

/// Wraps a position around the edges of the screen.
fn wrap(t: &mut Transform, arena: &Arena) {
    let (hw, hh) = (arena.width * 0.5, arena.height * 0.5);
    if t.translation.x > hw {
        t.translation.x -= arena.width;
    }
    if t.translation.x < -hw {
        t.translation.x += arena.width;
    }
    if t.translation.y > hh {
        t.translation.y -= arena.height;
    }
    if t.translation.y < -hh {
        t.translation.y += arena.height;
    }
}

fn new_rock(size: f32, x: f32, y: f32) -> (Transform, Draw, Rock) {
    let angle = rand::random_range(0.0..6.283f32);
    let speed = rand::random_range(40.0..120.0) * 40.0 / size;
    let shade = rand::random_range(0.45..0.7);
    (
        Transform::from_xyz(x, y, 0.0),
        Draw::rect(size, size).color(shade, shade * 0.9, shade * 0.8),
        Rock {
            vx: angle.cos() * speed,
            vy: angle.sin() * speed,
            spin: rand::random_range(-2.0..2.0),
            size,
        },
    )
}

fn waves(
    time: Res<Time>,
    arena: Res<Arena>,
    mut game: ResMut<Game>,
    mut commands: Commands,
    rocks: Query<&Rock>,
) {
    if game.over {
        return;
    }
    let mut left = 0;
    for _rock in &rocks {
        left += 1;
    }
    if left > 0 {
        return;
    }
    game.next_wave -= time.delta_secs();
    if game.next_wave > 0.0 {
        return;
    }
    game.wave += 1;
    game.next_wave = 1.5;
    info!("Wave {}", game.wave);
    for i in 0..(2 + game.wave) {
        // Along the edges, away from the ship in the middle.
        let along = rand::random_range(-0.5..0.5);
        let (x, y) = if i % 2 == 0 {
            (along * arena.width, arena.height * 0.5)
        } else {
            (arena.width * 0.5, along * arena.height)
        };
        commands.spawn(new_rock(64.0, x, y));
    }
}

fn steer(
    time: Res<Time>,
    keyboard: Res<Keyboard>,
    arena: Res<Arena>,
    game: Res<Game>,
    mut commands: Commands,
    mut lines: MessageWriter<Line>,
    mut sounds: MessageWriter<Sound>,
    mut ships: Query<(&mut Transform, &mut Ship)>,
) {
    let dt = time.delta_secs();
    for (mut t, mut ship) in &mut ships {
        if game.over {
            continue;
        }
        t.rotate_z(-keyboard.horizontal() * 4.0 * dt);
        let forward = t.up();
        if keyboard.vertical() > 0.0 {
            ship.vx += forward.x * 400.0 * dt;
            ship.vy += forward.y * 400.0 * dt;
            // The flame, drawn this frame only.
            let back = t.translation - forward * 22.0;
            let flicker = rand::random_range(10.0..22.0);
            lines.write(
                Line::new(back.truncate(), (back - forward * flicker).truncate())
                    .color(1.0, 0.6, 0.2),
            );
        }
        // A little drag.
        ship.vx *= 1.0 - 0.6 * dt;
        ship.vy *= 1.0 - 0.6 * dt;
        t.translation.x += ship.vx * dt;
        t.translation.y += ship.vy * dt;
        wrap(&mut t, &arena);
        ship.cooldown -= dt;
        if keyboard.pressed(Key::Space) && ship.cooldown <= 0.0 {
            ship.cooldown = 0.18;
            commands.spawn((
                Transform::from_translation(t.translation + forward * 20.0),
                Draw::circle(6.0).color(1.0, 0.95, 0.5),
                Bullet {
                    vx: forward.x * 560.0 + ship.vx,
                    vy: forward.y * 560.0 + ship.vy,
                    life: 1.0,
                },
            ));
            sounds.write(
                Sound::tone(880.0, 0.06)
                    .wave(Wave::Square)
                    .slide_to(440.0)
                    .volume(0.12),
            );
        }
    }
}

fn fly(
    time: Res<Time>,
    arena: Res<Arena>,
    mut commands: Commands,
    mut bullets: Query<(Entity, &mut Transform, &mut Bullet), Without<Rock>>,
    mut rocks: Query<(&mut Transform, &mut Rock), Without<Bullet>>,
) {
    let dt = time.delta_secs();
    for (e, mut t, mut b) in &mut bullets {
        t.translation.x += b.vx * dt;
        t.translation.y += b.vy * dt;
        wrap(&mut t, &arena);
        b.life -= dt;
        if b.life <= 0.0 {
            commands.entity(e).despawn();
        }
    }
    for (mut t, mut r) in &mut rocks {
        t.translation.x += r.vx * dt;
        t.translation.y += r.vy * dt;
        t.rotate_z(r.spin * dt);
        wrap(&mut t, &arena);
    }
}

fn hits(
    mut game: ResMut<Game>,
    mut commands: Commands,
    mut sounds: MessageWriter<Sound>,
    bullets: Query<(Entity, &Transform), (With<Bullet>, Without<Rock>)>,
    rocks: Query<(Entity, &Transform, &Rock), Without<Bullet>>,
    ships: Query<&Transform, (With<Ship>, Without<Rock>, Without<Bullet>)>,
    mut scores: Query<&mut Number, With<Score>>,
) {
    for (rock_e, rock_t, rock) in &rocks {
        let at = rock_t.translation;
        for (bullet_e, bullet_t) in &bullets {
            if (bullet_t.translation - at).truncate().length() < rock.size * 0.6 {
                commands.entity(bullet_e).despawn();
                commands.entity(rock_e).despawn();
                game.points += 100.0 / rock.size * 10.0;
                sounds.write(Sound::noise(0.15 + rock.size / 400.0).volume(0.25));
                if rock.size > 30.0 {
                    commands.spawn(new_rock(rock.size * 0.55, at.x, at.y));
                    commands.spawn(new_rock(rock.size * 0.55, at.x, at.y));
                }
                break;
            }
        }
        for ship_t in &ships {
            if !game.over && (ship_t.translation - at).truncate().length() < rock.size * 0.5 + 12.0
            {
                game.over = true;
                sounds.write(Sound::tone(400.0, 0.8).wave(Wave::Sawtooth).slide_to(40.0));
                info!(
                    "Hit! You scored {}. Press Restart to fly again.",
                    game.points
                );
            }
        }
    }
    for mut n in &mut scores {
        n.value = game.points.round();
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Game>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (waves, steer, fly, hits).chain());
}
