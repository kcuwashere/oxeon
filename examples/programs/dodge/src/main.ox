// Dodge: a square the arrow keys move along the bottom of the window,
// blocks falling faster as the score grows. A block that reaches you ends
// the round; `Space` starts the next. The best score is kept in
// `data/best.txt`.
//
// It's a Bevy app: `oxeon run` runs it on `oxeon-game`, and Cargo builds
// the same source (Cargo.toml), whose `main` runs it on the same harness.
// Its random numbers come from a generator of its own, seeded with
// `DODGE_SEED` or the clock, so both draw the same ones.
use bevy::prelude::*;
use std::time::{SystemTime, UNIX_EPOCH};

const WIDTH: f32 = 480.0;
const HEIGHT: f32 = 640.0;
const PLAYER_SIZE: f32 = 32.0;
const PLAYER_SPEED: f32 = 320.0;
const PLAYER_Y: f32 = -HEIGHT / 2.0 + 40.0;
/// Seconds before a round's first block.
const FIRST_BLOCK: f32 = 0.5;
const BEST_FILE: &str = "data/best.txt";

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Block {
    size: Vec2,
}

#[derive(Component)]
struct ScoreText;

/// Where a round is.
#[derive(Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Playing,
    Over,
}

/// The game's state: one resource, set up by `setup`.
#[derive(Resource, Default)]
struct Dodge {
    phase: Phase,
    score: u32,
    best: u32,
    /// Seconds until the next block.
    next_block: f32,
    rng: Rng,
}

impl Dodge {
    /// How fast blocks fall, in pixels a second.
    fn speed(&self) -> f32 {
        160.0 + 12.0 * self.score as f32
    }

    /// Seconds between blocks.
    fn interval(&self) -> f32 {
        (0.8 - 0.025 * self.score as f32).max(0.25)
    }
}

/// An xorshift generator: the same numbers from the same seed, in any
/// build.
#[derive(Default)]
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Rng {
        // Zero would stay zero.
        Rng { state: seed | 1 }
    }

    fn next(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    /// A number from `lo` to `hi`.
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        let unit = (self.next() >> 40) as f32 / (1u64 << 24) as f32;
        lo + unit * (hi - lo)
    }
}

/// `DODGE_SEED`, or the clock's nanoseconds.
fn seed() -> u64 {
    match std::env::var("DODGE_SEED") {
        Ok(text) => text.trim().parse().unwrap_or(1),
        Err(_) => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1),
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Dodge>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (steer, fall, collide, spawn_blocks, restart, show_score).chain(),
        );
}

fn setup(mut commands: Commands, mut dodge: ResMut<Dodge>) {
    dodge.rng = Rng::new(seed());
    dodge.next_block = FIRST_BLOCK;
    dodge.best = match std::fs::read_to_string(BEST_FILE) {
        Ok(text) => text.trim().parse().unwrap_or(0),
        Err(_) => 0,
    };
    commands.spawn(Camera2d);
    commands.spawn((
        Player,
        Sprite::from_color(
            Color::srgb(0.3, 0.8, 0.4),
            Vec2::new(PLAYER_SIZE, PLAYER_SIZE),
        ),
        Transform::from_xyz(0.0, PLAYER_Y, 0.0),
    ));
    commands.spawn((
        ScoreText,
        Text2d::new(""),
        Transform::from_xyz(0.0, HEIGHT / 2.0 - 40.0, 1.0),
    ));
}

/// The arrow keys move the square, within the window.
fn steer(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    dodge: Res<Dodge>,
    mut player: Query<&mut Transform, With<Player>>,
) {
    if dodge.phase != Phase::Playing {
        return;
    }
    let mut dir = 0.0;
    if keys.pressed(KeyCode::ArrowLeft) {
        dir -= 1.0;
    }
    if keys.pressed(KeyCode::ArrowRight) {
        dir += 1.0;
    }
    let limit = (WIDTH - PLAYER_SIZE) / 2.0;
    for mut t in &mut player {
        let x = t.translation.x + dir * PLAYER_SPEED * time.delta_secs();
        t.translation.x = x.clamp(-limit, limit);
    }
}

/// Blocks fall; one that leaves the window scores a point.
fn fall(
    mut commands: Commands,
    time: Res<Time>,
    mut dodge: ResMut<Dodge>,
    mut blocks: Query<(Entity, &mut Transform, &Block)>,
) {
    if dodge.phase != Phase::Playing {
        return;
    }
    let step = dodge.speed() * time.delta_secs();
    for (entity, mut t, block) in &mut blocks {
        t.translation.y -= step;
        if t.translation.y + block.size.y / 2.0 < -HEIGHT / 2.0 {
            commands.entity(entity).despawn();
            dodge.score += 1;
        }
    }
}

/// A block touching the square ends the round, and keeps the best score.
fn collide(
    mut dodge: ResMut<Dodge>,
    player: Query<&Transform, With<Player>>,
    blocks: Query<(&Transform, &Block), Without<Player>>,
) {
    if dodge.phase != Phase::Playing {
        return;
    }
    for p in &player {
        for (t, block) in &blocks {
            let dx = (p.translation.x - t.translation.x).abs();
            let dy = (p.translation.y - t.translation.y).abs();
            if dx < (PLAYER_SIZE + block.size.x) / 2.0 && dy < (PLAYER_SIZE + block.size.y) / 2.0 {
                dodge.phase = Phase::Over;
            }
        }
    }
    if dodge.phase == Phase::Over && dodge.score > dodge.best {
        dodge.best = dodge.score;
        if let Err(e) = std::fs::write(BEST_FILE, dodge.best.to_string()) {
            eprintln!("dodge: can't keep the best score in {BEST_FILE}: {e}");
        }
    }
}

/// A new block at the top, more often as the score grows.
fn spawn_blocks(mut commands: Commands, time: Res<Time>, mut dodge: ResMut<Dodge>) {
    if dodge.phase != Phase::Playing {
        return;
    }
    dodge.next_block -= time.delta_secs();
    if dodge.next_block > 0.0 {
        return;
    }
    dodge.next_block = dodge.interval();
    let size = Vec2::new(dodge.rng.range(24.0, 64.0), dodge.rng.range(24.0, 40.0));
    let x = dodge
        .rng
        .range(-(WIDTH - size.x) / 2.0, (WIDTH - size.x) / 2.0);
    let shade = dodge.rng.range(0.5, 1.0);
    commands.spawn((
        Block { size },
        Sprite::from_color(Color::srgb(shade, 0.3, 0.2), size),
        Transform::from_xyz(x, HEIGHT / 2.0 + size.y / 2.0, 0.0),
    ));
}

/// `Space` after a round starts the next.
fn restart(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mut dodge: ResMut<Dodge>,
    blocks: Query<Entity, With<Block>>,
    mut player: Query<&mut Transform, With<Player>>,
) {
    if dodge.phase != Phase::Over || !keys.just_pressed(KeyCode::Space) {
        return;
    }
    for entity in &blocks {
        commands.entity(entity).despawn();
    }
    for mut t in &mut player {
        t.translation.x = 0.0;
    }
    dodge.phase = Phase::Playing;
    dodge.score = 0;
    dodge.next_block = FIRST_BLOCK;
}

fn show_score(dodge: Res<Dodge>, mut text: Query<&mut Text2d, With<ScoreText>>) {
    let line = match dodge.phase {
        Phase::Playing => format!("score {}   best {}", dodge.score, dodge.best),
        Phase::Over => format!(
            "score {}   best {}\ncaught! Space to play again",
            dodge.score, dodge.best
        ),
    };
    for mut t in &mut text {
        if t.0 != line {
            t.0 = line.clone();
        }
    }
}

/// The Rust build's entry (Cargo.toml): the game on `oxeon-game`'s harness,
/// in a window or headless, as `oxeon run` runs it.
#[cfg(not(oxeon))]
fn main() -> AppExit {
    oxeon_game::harness::run("Dodge", 480, 640, plugin)
}
