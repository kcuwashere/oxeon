// Twelve circles circling the middle, changing color as they go.

#[derive(Component)]
struct Orbiter {
    index: f32,
}

fn spawn(mut commands: Commands) {
    let mut i = 0;
    while i < 12 {
        commands.spawn((
            Transform::from_xyz(0.0, 0.0, 0.0),
            Shape { kind: 0, size: 24.0, r: 1.0, g: 1.0, b: 1.0 },
            Orbiter { index: i as f32 },
        ));
        i += 1;
    }
}

fn orbit(time: Res<Time>, mut q: Query<(&mut Transform, &mut Shape, &Orbiter)>) {
    let t = time.elapsed_secs();
    for (mut transform, mut shape, orbiter) in &mut q {
        let angle = t * 0.8 + orbiter.index * 0.5236;
        let radius = 160.0 + 40.0 * (t * 2.0 + orbiter.index).sin();
        transform.translation = (Vec2::from_angle(angle) * radius).extend(0.0);
        shape.r = 0.5 + 0.5 * angle.cos();
        shape.g = 0.5 + 0.5 * (angle + 2.1).cos();
        shape.b = 0.5 + 0.5 * (angle + 4.2).cos();
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, orbit);
}
