// Breakout: move the paddle with the mouse (or the arrow keys), press
// space or click to serve, and break every brick. The ball speeds up with
// each one.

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
    points: f32,
}

/// The numbers at the top: which one this is.
#[derive(Component)]
struct Counter {
    lives: bool,
}

/// How the game is going: the mod's own resource.
#[derive(Resource, Default)]
struct Round {
    score: f32,
    lives: f32,
    bricks: u32,
    /// The ball waits on the paddle until you serve.
    serving: bool,
    /// Where the mouse was, to tell when it moves.
    last_mouse: f32,
}

const ROWS: u32 = 6;
const COLUMNS: u32 = 10;
const BALL: f32 = 14.0;

/// A wall of bricks, a rainbow from the top.
fn build_wall(commands: &mut Commands, arena: &Arena, round: &mut Round) {
    let width = arena.width * 0.8 / COLUMNS as f32;
    let height = 20.0;
    let left = -arena.width * 0.4 + width * 0.5;
    let top = arena.height * 0.5 - 80.0;
    for row in 0..ROWS {
        let hue = row as f32 / ROWS as f32 * 5.0;
        for column in 0..COLUMNS {
            commands.spawn((
                Transform::from_xyz(
                    left + column as f32 * width,
                    top - row as f32 * (height + 6.0),
                    0.0,
                ),
                Draw::rect(width - 6.0, height).color(
                    0.6 + 0.4 * hue.cos(),
                    0.6 + 0.4 * (hue + 2.1).cos(),
                    0.6 + 0.4 * (hue + 4.2).cos(),
                ),
                Brick {
                    points: (ROWS - row) as f32,
                },
            ));
        }
    }
    round.bricks = ROWS * COLUMNS;
}

fn setup(
    mut commands: Commands,
    arena: Res<Arena>,
    mut round: ResMut<Round>,
    mut background: ResMut<Background>,
) {
    background.r = 0.05;
    background.g = 0.05;
    background.b = 0.12;
    round.lives = 3.0;
    round.serving = true;
    commands.spawn((
        Transform::from_xyz(0.0, -arena.height * 0.5 + 40.0, 0.0),
        Draw::rect(110.0, 14.0).color(0.85, 0.9, 1.0),
        Paddle { width: 110.0 },
    ));
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 1.0),
        Draw::circle(BALL).color(1.0, 0.85, 0.3),
        Ball { vx: 0.0, vy: 0.0 },
    ));
    let top = arena.height * 0.5 - 30.0;
    commands.spawn((
        Transform::from_xyz(-arena.width * 0.4, top, 0.0),
        Number::new(0.0).size(28.0),
        Counter { lives: false },
    ));
    commands.spawn((
        Transform::from_xyz(arena.width * 0.4, top, 0.0),
        Number::new(3.0).size(28.0).color(1.0, 0.45, 0.45),
        Counter { lives: true },
    ));
    build_wall(&mut commands, &arena, &mut round);
    println!("Move with the mouse or the arrow keys; space or click serves.");
}

fn move_paddle(
    time: Res<Time>,
    keyboard: Res<Keyboard>,
    mouse: Res<Mouse>,
    arena: Res<Arena>,
    mut round: ResMut<Round>,
    mut paddles: Query<(&mut Transform, &Paddle)>,
) {
    for (mut t, paddle) in &mut paddles {
        let limit = (arena.width - paddle.width) * 0.5;
        // The mouse leads when it moves; otherwise the keys do.
        if mouse.x != round.last_mouse {
            t.translation.x = mouse.x;
            round.last_mouse = mouse.x;
        }
        t.translation.x += keyboard.horizontal() * 600.0 * time.delta_secs();
        t.translation.x = t.translation.x.clamp(-limit, limit);
        t.translation.y = -arena.height * 0.5 + 40.0;
    }
}

fn play(
    time: Res<Time>,
    keyboard: Res<Keyboard>,
    mouse: Res<Mouse>,
    arena: Res<Arena>,
    mut round: ResMut<Round>,
    mut commands: Commands,
    mut sounds: MessageWriter<Sound>,
    mut balls: Query<(&mut Transform, &mut Ball), Without<Paddle>>,
    paddles: Query<(&Transform, &Paddle), Without<Ball>>,
    bricks: Query<(Entity, &Transform, &Draw, &Brick), (Without<Ball>, Without<Paddle>)>,
) {
    let dt = time.delta_secs();
    let radius = BALL * 0.5;
    let serve = keyboard.just_pressed(Key::Space) || mouse.just_pressed(MouseButton::Left);
    for (mut ball_t, mut ball) in &mut balls {
        // On the paddle until served.
        if round.serving {
            for (paddle_t, _) in &paddles {
                ball_t.translation.x = paddle_t.translation.x;
                ball_t.translation.y = paddle_t.translation.y + 20.0;
            }
            if serve && round.lives > 0.0 {
                round.serving = false;
                ball.vx = rand::random_range(-180.0..180.0);
                ball.vy = 340.0;
                sounds.write(Sound::tone(520.0, 0.08).wave(Wave::Square).volume(0.2));
            }
            continue;
        }
        ball_t.translation.x += ball.vx * dt;
        ball_t.translation.y += ball.vy * dt;
        let (x, y) = (ball_t.translation.x, ball_t.translation.y);

        // Walls and the ceiling.
        let half_w = arena.width * 0.5 - radius;
        if (x < -half_w && ball.vx < 0.0) || (x > half_w && ball.vx > 0.0) {
            ball.vx = -ball.vx;
            sounds.write(Sound::tone(300.0, 0.04).volume(0.15));
        }
        if y > arena.height * 0.5 - radius && ball.vy > 0.0 {
            ball.vy = -ball.vy;
            sounds.write(Sound::tone(300.0, 0.04).volume(0.15));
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
                sounds.write(Sound::tone(440.0, 0.06).wave(Wave::Triangle));
            }
        }

        // Bricks: bounce off the side it hit.
        for (e, brick_t, draw, brick) in &bricks {
            let dx = x - brick_t.translation.x;
            let dy = y - brick_t.translation.y;
            let over_x = draw.width * 0.5 + radius - dx.abs();
            let over_y = draw.height * 0.5 + radius - dy.abs();
            if over_x > 0.0 && over_y > 0.0 {
                if over_x < over_y {
                    ball.vx = ball.vx.abs() * dx.signum();
                } else {
                    ball.vy = ball.vy.abs() * dy.signum();
                }
                commands.entity(e).despawn();
                round.score += brick.points;
                round.bricks -= 1;
                ball.vx *= 1.02;
                ball.vy *= 1.02;
                sounds.write(
                    Sound::tone(600.0 + brick.points * 80.0, 0.08)
                        .wave(Wave::Square)
                        .volume(0.2),
                );
                break;
            }
        }
        if round.bricks == 0 {
            info!("Cleared the wall! Score {}", round.score);
            sounds.write(Sound::tone(440.0, 0.5).slide_to(1760.0));
            build_wall(&mut commands, &arena, &mut round);
            round.serving = true;
        }

        // Missed: lose a life.
        if y < -arena.height * 0.5 - 20.0 {
            round.lives -= 1.0;
            round.serving = true;
            sounds.write(Sound::tone(300.0, 0.4).wave(Wave::Sawtooth).slide_to(80.0));
            if round.lives <= 0.0 {
                info!(
                    "Game over! Score {}. Press Restart to play again.",
                    round.score
                );
            } else {
                warn!("Missed! {} lives left", round.lives);
            }
        }
    }
}

/// The score and lives at the top.
fn show(round: Res<Round>, mut counters: Query<(&mut Number, &Counter)>) {
    for (mut n, counter) in &mut counters {
        n.value = if counter.lives {
            round.lives
        } else {
            round.score
        };
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Round>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (move_paddle, play, show).chain());
}
