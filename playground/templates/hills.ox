// Hills: the game lends mods methods on its own resources. `Hills` is the
// game's land: this mod can't see inside it, but it can ask it for the
// height at any point with `hills.height(x, y)`, as it would on any `Res`.
//
// The dots show the land (brighter is higher). The ball rolls downhill:
// click to drop it somewhere else.

#[derive(Component)]
struct Ball {
    vx: f32,
    vy: f32,
}

fn setup(mut commands: Commands, hills: Res<Hills>) {
    // A grid of dots, colored by the height under each.
    let mut y = -280.0;
    while y <= 280.0 {
        let mut x = -380.0;
        while x <= 380.0 {
            let h = hills.height(x, y);
            commands.spawn((
                Transform::from_xyz(x, y, 0.0),
                Draw::circle(6.0 + h * 12.0).color(0.1 + h * 0.3, 0.2 + h * 0.7, 0.35 + h * 0.3),
            ));
            x += 40.0;
        }
        y += 40.0;
    }
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 1.0),
        Draw::circle(22.0).color(1.0, 0.6, 0.2),
        Ball { vx: 0.0, vy: 0.0 },
    ));
    println!("Click to drop the ball; it rolls downhill.");
}

fn roll(
    time: Res<Time>,
    mouse: Res<Mouse>,
    hills: Res<Hills>,
    mut balls: Query<(&mut Transform, &mut Ball)>,
) {
    let dt = time.delta_secs();
    for (mut t, mut ball) in &mut balls {
        if mouse.just_pressed(MouseButton::Left) {
            t.translation.x = mouse.x;
            t.translation.y = mouse.y;
            ball.vx = 0.0;
            ball.vy = 0.0;
        }
        let (x, y) = (t.translation.x, t.translation.y);
        // The slope, from the height a little to each side.
        let slope_x = hills.height(x + 4.0, y) - hills.height(x - 4.0, y);
        let slope_y = hills.height(x, y + 4.0) - hills.height(x, y - 4.0);
        ball.vx = (ball.vx - slope_x * 3000.0 * dt) * 0.99;
        ball.vy = (ball.vy - slope_y * 3000.0 * dt) * 0.99;
        t.translation.x += ball.vx * dt;
        t.translation.y += ball.vy * dt;
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, roll);
}
