// Orbits: circles circling the mouse, joined by lines, changing color as
// they go. Scroll to zoom, click to add a circle, press C to clear.

#[derive(Component)]
struct Orbiter {
    phase: f32,
    radius: f32,
    speed: f32,
}

fn spawn_one(commands: &mut Commands, index: f32) {
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 0.0),
        Draw::circle(rand::random_range(14.0..34.0)).alpha(0.8),
        Orbiter {
            phase: index * 0.5236,
            radius: rand::random_range(80.0..220.0),
            speed: rand::random_range(0.4..1.4),
        },
    ));
}

fn spawn(mut commands: Commands) {
    for i in 0..12 {
        spawn_one(&mut commands, i as f32);
    }
}

fn orbit(
    time: Res<Time>,
    mouse: Res<Mouse>,
    keyboard: Res<Keyboard>,
    mut view: ResMut<View>,
    mut background: ResMut<Background>,
    mut commands: Commands,
    mut lines: MessageWriter<Line>,
    mut circles: MessageWriter<Circle>,
    mut q: Query<(Entity, &mut Transform, &mut Draw, &Orbiter)>,
) {
    let t = time.elapsed_secs();
    let center = mouse.position();
    // The scroll wheel zooms.
    if mouse.wheel != 0.0 {
        view.zoom = (view.zoom * (1.0 + mouse.wheel * 0.1)).clamp(0.3, 4.0);
    }
    if mouse.just_pressed(MouseButton::Left) {
        spawn_one(&mut commands, t);
    }
    // A slowly shifting background.
    background.r = 0.05 + 0.03 * (t * 0.3).sin();
    background.b = 0.10 + 0.04 * (t * 0.2).cos();
    circles.write(Circle::new(center, 10.0).color(1.0, 1.0, 1.0));
    for (e, mut transform, mut draw, orbiter) in &mut q {
        if keyboard.just_pressed(Key::C) {
            commands.entity(e).despawn();
            continue;
        }
        let angle = t * orbiter.speed + orbiter.phase;
        let radius = orbiter.radius + 30.0 * (t * 2.0 + orbiter.phase).sin();
        let at = center + Vec2::from_angle(angle) * radius;
        transform.translation = at.extend(0.0);
        draw.r = 0.5 + 0.5 * angle.cos();
        draw.g = 0.5 + 0.5 * (angle + 2.1).cos();
        draw.b = 0.5 + 0.5 * (angle + 4.2).cos();
        lines.write(
            Line::new(center, at)
                .color(draw.r, draw.g, draw.b)
                .alpha(0.25),
        );
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, orbit);
}
