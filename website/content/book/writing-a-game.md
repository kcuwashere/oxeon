# Writing a game

> A whole 2D game in Oxeon: a package with `[game]`, sprites, keys, collisions and a score, run with `oxeon run`, built with `oxeon build`, and played back headless.

The chapters before this one wrote mods: code a game written in Rust loads. A game can be written in Oxeon too, from its first line. This chapter goes through `dodge`, a small game in [`examples/programs/dodge`](https://github.com/kcuwashere/oxeon/tree/main/examples/programs/dodge): a square the arrow keys move along the bottom of the window, blocks falling faster as the score grows, a block that reaches the square ending the round, and `Space` starting the next. The best score is kept in a file.

## The package

A game is a package whose `Oxeon.toml` has a `[game]` table:

```toml
[package]
name = "dodge"
version = "0.1.0"

[game]
title = "Dodge"
width = 480
height = 640

[sandbox]
allow = ["log", "clock", "commands", "resources"]
env = ["DODGE_SEED"]
fs = { read = ["data"], write = ["data"] }
```

`[game]` gives the window's title and size. `[sandbox]` is the same table a program has: unlike a mod, a game can be granted the operating system, here the clock, one environment variable and the `data` folder. With `allow`, it lists what it uses of a mod's capabilities too: `log` for `println!` and `eprintln!`, `commands` for `Commands`, `resources` for a resource of its own.

The game's code is `src/main.ox`. In place of `main`, it has a `plugin` function, as a mod does: it adds the game's resources and systems to Bevy's app.

```oxeon,ignore
use bevy::prelude::*;

pub fn plugin(app: &mut App) {
    app.init_resource::<Dodge>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (steer, fall, collide, spawn_blocks, restart, show_score).chain(),
        );
}
```

`use bevy::prelude::*` is what a Rust game writes, and it's how the code sees Bevy's built-ins: `Camera2d`, `Sprite`, `Transform`, `Text2d`, `Color`, `KeyCode` and the rest. `.chain()` runs the systems in that order, every frame.

## Its state

Three components mark the game's entities, and one resource holds the rest:

```oxeon,ignore
#[derive(Component)]
struct Player;

#[derive(Component)]
struct Block {
    size: Vec2,
}

#[derive(Component)]
struct ScoreText;

#[derive(Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Playing,
    Over,
}

#[derive(Resource, Default)]
struct Dodge {
    phase: Phase,
    score: u32,
    best: u32,
    next_block: f32,
    rng: Rng,
}
```

`Phase` is the game's state as a resource holds it: whether a round is being played or is over. `init_resource` adds `Dodge` with its `Default` value, which has to be derived for now; `setup` fills in the rest.

## Starting up

`setup` runs once, before the first frame. It spawns a camera, the player's square and the score's text, and reads the best score from its file:

```oxeon,ignore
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
```

`Sprite::from_color` is a colored rectangle, which is all `dodge` draws: it has no image files. A game with pictures puts them in its `assets` folder and loads them with `asset_server.load("player.png")` from a `Res<AssetServer>`.

The random numbers come from a small generator of its own (an xorshift), seeded with the clock or with `DODGE_SEED`, so that a run can be played again exactly.

## Each frame

`steer` reads the keyboard. `ButtonInput<KeyCode>` is Bevy's: `pressed` is true while a key is held, and `just_pressed` only in the frame it goes down.

```oxeon,ignore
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
```

`fall` moves the blocks down and despawns those that left the window, a point each. `collide` compares the square's rectangle with each block's; a hit ends the round, and a new best score is written to the file:

```oxeon,ignore
fn collide(
    mut dodge: ResMut<Dodge>,
    player: Query<&Transform, With<Player>>,
    blocks: Query<(&Transform, &Block), Without<Player>>,
) {
    // ...
    if dodge.phase == Phase::Over && dodge.score > dodge.best {
        dodge.best = dodge.score;
        if let Err(e) = std::fs::write(BEST_FILE, dodge.best.to_string()) {
            eprintln!("dodge: can't keep the best score in {BEST_FILE}: {e}");
        }
    }
}
```

`spawn_blocks` adds a block at the top when it's time, `restart` starts a new round when `Space` is pressed after one ended, and `show_score` writes the score into the text:

```oxeon,ignore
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
```

## Running it

In the package's folder:

```sh
oxeon run
```

`oxeon` compiles the game and runs it on `oxeon-game`, the runner with Bevy's 2D engine, in a window. While it runs, saving a change to `src/main.ox` compiles it again and starts the game again with it, in the same window; a version with errors is reported in the terminal, and the game goes on. (The runner isn't released yet: `cargo install --locked --path crates/oxeon-game` in a checkout of Oxeon builds it.)

`oxeon build` makes an executable, `target/dodge`, with the game's code compiled ahead of time and its assets inside. It runs on any machine of the same platform, with only the `data` folder its sandbox grants beside it.

## Playing it back

A game can run without a window, for tests: `OXEON_GAME_HEADLESS` runs that many frames, each 1/60 s of the game's time, and stops. `OXEON_GAME_KEYS` presses keys at given frames, and `OXEON_GAME_SNAPSHOTS` prints every few frames where each entity is, and its text:

```sh
OXEON_GAME_HEADLESS=120 OXEON_GAME_KEYS="40-90:ArrowLeft" OXEON_GAME_SNAPSHOTS=60 DODGE_SEED=7 oxeon run
```

```text
frame 60:
  (-112.0, -280.0)
  (0.0, 0.0)
  (0.0, 280.0) "score 0   best 0"
  (116.4, 258.2)
frame 120:
  (-224.0, -280.0)
  (-94.5, 231.0)
  (0.0, 0.0)
  (0.0, 280.0) "score 0   best 0"
  (116.4, 98.2)
```

`40-90:ArrowLeft` holds the left arrow from frame 40 to 90: by frame 120 the square is against the left side. The camera is at `(0.0, 0.0)`, the text at the top, and two blocks are falling.

## The same game in Rust

`dodge`'s source is Rust too. Its `Cargo.toml` builds `src/main.ox` as a Bevy app, and its last lines are a `main` only Rust compiles:

```rust
#[cfg(not(oxeon))]
fn main() -> AppExit {
    oxeon_game::harness::run("Dodge", 480, 640, plugin)
}
```

`oxeon_game::harness::run` runs the game as `oxeon-game` does, in a window or headless with the same keys and snapshots. Oxeon's tests run `dodge` three ways (`oxeon run`, the executable from `oxeon build`, and Cargo's build) for 1200 frames of a recorded game, two rounds of it, and check that the three print the same world at every frame. A game written in Oxeon can become a Rust game, or a Rust game's module, without changing how it plays.
