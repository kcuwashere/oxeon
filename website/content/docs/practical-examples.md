# Practical examples

> Complete Oxeon mods for the example game: regeneration with a cap, a timed spawner with its own resource, damage over time with messages, and where to find more.

Each mod here is a whole `.ox` file for the game in [Installation and setup](/docs/latest/installation/) (`Health`, `Regen`, `Score`, `Hit`). They're files in the repository, run by the test suite, and the game below runs them all: `cargo run -p oxeon --example docs_game`, or one with `cargo run -p oxeon --example docs_game -- mods/docs/spawner.ox`.

## The game

The game exposes its types to mods (see [Installation and setup](/docs/latest/installation/)), spawns two units, and loads each mod as an asset:

```rust file=crates/oxeon/examples/docs_game.rs anchor=load
```

## Regeneration, faster when low

```oxeon file=crates/oxeon/examples/assets/mods/docs/regen.ox
```

## A timed spawner

The mod keeps its own state in a resource, and spawns an entity every few seconds, up to a limit.

```oxeon file=crates/oxeon/examples/assets/mods/docs/spawner.ox
```

## Damage over time, with messages

Every unit is poisoned for five seconds. One system sends `Hit` messages for the damage; another reads them and keeps the score.

```oxeon file=crates/oxeon/examples/assets/mods/docs/poison.ox
```

## More

- [Mods that run today](/examples/mods/): complete mods from Oxeon's test suite, including what happens when a mod loops forever or has a type error.
- [The playground](/play/): a 3D tower-stacking game, breakout, an asteroids-style game, orbits and rain, a ball rolling over land the game lends methods for, and a `u8` that panics on overflow, each a single mod you can edit in the browser.
- The [examples](/examples/) for each language feature, marked with what works today.
