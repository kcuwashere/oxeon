// Breakout: move the paddle with the mouse, press space (or click) to
// serve, and break every brick. The ball speeds up with each one.

#[derive(Component)]
struct Paddle {
    width: f32,
}

#[derive(Component)]
struct Ball {
    vx: f32,
    vy: f32,
}

#[derive(Component)]
struct Brick {
    points: i32,
}

/// How the round is going: the mod's own resource.
#[derive(Resource, Default)]
struct Round {
    bricks: u32,
    /// The ball waits on the paddle until you serve.
    serving: bool,
}

const ROWS: u32 = 5;
const COLUMNS: u32 = 10;
const BALL: f32 = 14.0;

/// A wall of bricks, brighter at the top.
fn build_wall(commands: &mut Commands, arena: &Arena, round: &mut Round) {
    let width = arena.width * 0.8 / COLUMNS as f32;
    let height = 22.0;
    let left = -arena.width * 0.4 + width * 0.5;
    let top = arena.height * 0.5 - 70.0;
    for row in 0..ROWS {
        let shade = 1.0 - row as f32 * 0.14;
        for column in 0..COLUMNS {
            commands.spawn((
                Transform::from_xyz(left + column as f32 * width, top - row as f32 * (height + 6.0), 0.0)
                    .with_scale(Vec3::new(width - 6.0, height, 1.0)),
                Shape { kind: 1, size: 1.0, r: 0.95 * shade, g: 0.35 + 0.4 * shade, b: 0.45 },
                Brick { points: (ROWS - row) as i32 },
            ));
        }
    }
    round.bricks = ROWS * COLUMNS;
}

fn setup(mut commands: Commands, arena: Res<Arena>, mut hud: ResMut<Hud>, mut round: ResMut<Round>) {
    hud.score = 0;
    hud.lives = 3;
    round.serving = true;
    commands.spawn((
        Transform::from_xyz(0.0, -arena.height * 0.5 + 40.0, 0.0).with_scale(Vec3::new(110.0, 14.0, 1.0)),
        Shape { kind: 1, size: 1.0, r: 0.85, g: 0.9, b: 1.0 },
        Paddle { width: 110.0 },
    ));
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 1.0),
        Shape { kind: 0, size: BALL, r: 1.0, g: 0.85, b: 0.3 },
        Ball { vx: 0.0, vy: 0.0 },
    ));
    build_wall(&mut commands, &arena, &mut round);
    println!("Move the paddle with the mouse; press space or click to serve.");
}

fn move_paddle(keys: Res<Keys>, arena: Res<Arena>, mut paddles: Query<(&mut Transform, &Paddle)>) {
    for (mut t, paddle) in &mut paddles {
        let limit = (arena.width - paddle.width) * 0.5;
        t.translation.x = keys.mouse_x.clamp(-limit, limit);
        t.translation.y = -arena.height * 0.5 + 40.0;
    }
}

fn play(
    time: Res<Time>,
    keys: Res<Keys>,
    arena: Res<Arena>,
    mut hud: ResMut<Hud>,
    mut round: ResMut<Round>,
    mut commands: Commands,
    mut balls: Query<(&mut Transform, &mut Ball), Without<Paddle>>,
    paddles: Query<(&Transform, &Paddle), Without<Ball>>,
    bricks: Query<(Entity, &Transform, &Brick), (Without<Ball>, Without<Paddle>)>,
) {
    let dt = time.delta_secs();
    let radius = BALL * 0.5;
    for (mut ball_t, mut ball) in &mut balls {
        // On the paddle until served.
        if round.serving {
            for (paddle_t, _) in &paddles {
                ball_t.translation.x = paddle_t.translation.x;
                ball_t.translation.y = paddle_t.translation.y + 20.0;
            }
            if hud.lives > 0 && (keys.space || keys.mouse_down) {
                round.serving = false;
                ball.vx = rand::random_range(-180.0..180.0);
                ball.vy = 340.0;
            }
            continue;
        }
        ball_t.translation.x += ball.vx * dt;
        ball_t.translation.y += ball.vy * dt;
        let (x, y) = (ball_t.translation.x, ball_t.translation.y);

        // Walls and the ceiling.
        let half_w = arena.width * 0.5 - radius;
        if x < -half_w || x > half_w {
            ball.vx = -ball.vx;
            ball_t.translation.x = x.clamp(-half_w, half_w);
        }
        if y > arena.height * 0.5 - radius && ball.vy > 0.0 {
            ball.vy = -ball.vy;
        }

        // The paddle: where it hits decides the angle.
        for (paddle_t, paddle) in &paddles {
            let dx = x - paddle_t.translation.x;
            let dy = y - paddle_t.translation.y;
            if ball.vy < 0.0 && dx.abs() < paddle.width * 0.5 + radius && dy.abs() < 7.0 + radius {
                let speed = Vec2::new(ball.vx, ball.vy).length();
                let aim = (dx / (paddle.width * 0.5)).clamp(-1.0, 1.0) * 1.1;
                ball.vx = aim.sin() * speed;
                ball.vy = aim.cos() * speed;
            }
        }

        // Bricks: bounce off the side it hit.
        for (e, brick_t, brick) in &bricks {
            let dx = x - brick_t.translation.x;
            let dy = y - brick_t.translation.y;
            let over_x = brick_t.scale.x * 0.5 + radius - dx.abs();
            let over_y = brick_t.scale.y * 0.5 + radius - dy.abs();
            if over_x > 0.0 && over_y > 0.0 {
                if over_x < over_y {
                    ball.vx = ball.vx.abs() * dx.signum();
                } else {
                    ball.vy = ball.vy.abs() * dy.signum();
                }
                commands.entity(e).despawn();
                hud.score += brick.points;
                round.bricks -= 1;
                ball.vx *= 1.02;
                ball.vy *= 1.02;
                break;
            }
        }
        if round.bricks == 0 {
            info!("Cleared the wall! Score {}", hud.score);
            build_wall(&mut commands, &arena, &mut round);
            round.serving = true;
        }

        // Missed: lose a life.
        if y < -arena.height * 0.5 - 20.0 {
            hud.lives -= 1;
            round.serving = true;
            if hud.lives == 0 {
                info!("Game over! Score {}. Edit the mod or press Restart to play again.", hud.score);
            } else {
                warn!("Missed! {} lives left", hud.lives);
            }
        }
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Round>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (move_paddle, play).chain());
}
