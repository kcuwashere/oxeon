// Steer with the arrow keys (or WASD), and fire with space.

#[derive(Component)]
struct Ship {
    cooldown: f32,
}

#[derive(Component)]
struct Bullet {
    vx: f32,
    vy: f32,
    life: f32,
}

fn spawn(mut commands: Commands) {
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 1.0),
        Shape { kind: 2, size: 36.0, r: 0.4, g: 0.8, b: 1.0 },
        Ship { cooldown: 0.0 },
    ));
}

fn steer(
    time: Res<Time>,
    keys: Res<Keys>,
    arena: Res<Arena>,
    mut commands: Commands,
    mut ships: Query<(&mut Transform, &mut Ship)>,
) {
    let dt = time.delta_secs();
    for (mut t, mut ship) in &mut ships {
        if keys.left {
            t.rotate_z(3.5 * dt);
        }
        if keys.right {
            t.rotate_z(-3.5 * dt);
        }
        let forward = t.up();
        if keys.up {
            t.translation += forward * 260.0 * dt;
        }
        if keys.down {
            t.translation -= forward * 160.0 * dt;
        }
        // Leaving one side comes back on the other.
        let half_w = arena.width * 0.5;
        let half_h = arena.height * 0.5;
        if t.translation.x > half_w {
            t.translation.x -= arena.width;
        }
        if t.translation.x < -half_w {
            t.translation.x += arena.width;
        }
        if t.translation.y > half_h {
            t.translation.y -= arena.height;
        }
        if t.translation.y < -half_h {
            t.translation.y += arena.height;
        }
        ship.cooldown -= dt;
        if keys.space && ship.cooldown <= 0.0 {
            ship.cooldown = 0.15;
            let tip = t.translation + forward * 22.0;
            commands.spawn((
                Transform::from_translation(tip),
                Shape { kind: 0, size: 8.0, r: 1.0, g: 0.9, b: 0.3 },
                Bullet { vx: forward.x * 520.0, vy: forward.y * 520.0, life: 1.2 },
            ));
        }
    }
}

fn fly(time: Res<Time>, mut commands: Commands, mut bullets: Query<(Entity, &mut Transform, &mut Bullet)>) {
    let dt = time.delta_secs();
    for (e, mut t, mut b) in &mut bullets {
        t.translation.x += b.vx * dt;
        t.translation.y += b.vy * dt;
        b.life -= dt;
        if b.life <= 0.0 {
            commands.entity(e).despawn();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, (steer, fly));
}
