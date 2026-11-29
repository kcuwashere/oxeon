# Standard library

> What every mod can use without declaring it: Option and Result, Vec and Box, number methods and float math, Bevy's math types, random numbers and logging.

Oxeon has no `std`: a mod gets a small built-in prelude, written mostly in Oxeon itself, plus the types the game exposes. Everything here is available in every mod without a `use`.

## Option and Result

`Option<T>` (`Some`, `None`) and `Result<T, E>` (`Ok`, `Err`), with `is_some`, `is_none`, `unwrap`, `unwrap_or`, `unwrap_or_else`, `map`, `and_then`, `map_or`, `ok_or`, `ok`, `is_some_and`, `map_err` and the `?` operator. `?` doesn't convert errors with `From` yet: both sides need the same error type.

```oxeon
fn half(n: i32) -> Result<i32, u32> {
    if n % 2 == 0 { Ok(n / 2) } else { Err(1) }
}

fn quarter(n: i32) -> Result<i32, u32> {
    let h = half(n)?;
    half(h)
}

pub fn safe_quarter(n: i32) -> i32 {
    quarter(n).unwrap_or(-1)
}
```

## Vec and Box

`Vec<T>`: `new`, `with_capacity`, `push`, `pop`, `get`, `get_mut`, `first`, `last`, `len`, `is_empty`, `capacity`, `clear`, `v[i]` (traps when out of range), `for x in &v` and `&mut v`, and `vec![a, b]` / `vec![x; n]`. Memory comes from an arena that's freed after each system call, so a `Vec` lives for one call; keep lasting state in components and resources.

`Box<T>` and `Box<dyn Trait>`: see [Ownership and borrowing](/docs/latest/ownership-and-borrowing/).

## Numbers

Rust's methods on integers and floats, compiled to WebAssembly instructions where there's one (`count_ones`, `sqrt`, `floor`, `min`, `max`, `copysign`, `to_bits`, ...). Float functions WebAssembly lacks are implemented in software after fdlibm: `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `exp2`, `exp_m1`, `ln`, `log`, `log2`, `log10`, `ln_1p`, `powf`, `cbrt`, `hypot` and the hyperbolic functions. `f32` results match Rust's; `f64` results are within 2 ULP.

## Bevy's math types

`Vec2`, `Vec3`, `Vec4` and `Quat`, with glam's constants (`Vec3::ZERO`, `Quat::IDENTITY`), methods (`length`, `normalize`, `dot`, `cross`, `lerp`, `distance`, `Quat::from_rotation_z`, `slerp`, ...) and operators. With `Transform` exposed, its methods too: `from_xyz`, `with_scale`, `rotate_z`, `up`, `forward`, `transform_point`.

```oxeon,fragment
let a = Vec2::new(3.0, 4.0);
let b = a.normalize() * 10.0 + Vec2::Y;
let turn = Quat::from_rotation_z(0.5) * Vec3::X;
let t = Transform::from_xyz(1.0, 2.0, 0.0);
```

## Random numbers

Like the `rand` crate's: `rand::random::<T>()` for integers, `f32` and `f64` (from 0 up to 1) and `bool`; `rand::random_range(1..=6)` and `rand::random_range(-1.0..1.0)`, with the range written in the call; `rand::random_bool(p)`. The host seeds them per mod; `RuntimeConfig::random_seed` makes them repeatable.

```oxeon,fragment
let die: u8 = rand::random_range(1..=6);
let jitter = rand::random_range(-0.5..0.5f32);
let coin = rand::random_bool(0.5);
```

## Logging

`info!`, `warn!`, `error!`, `debug!`, `trace!`, `println!` and `eprintln!`, with Rust's format strings: `{}`, `{:?}`, `{:#?}`, captured variables (`{score}`), positions, names, width, precision, fill and alignment, `+`, `#`, `0`, and `x`, `X`, `b`, `o`, `e`, `E`. Arguments can be numbers, `bool`, `char`, `Entity`, tuples, and structs with `#[derive(Debug)]`. The game formats the message, and logs it with the mod's name.

```oxeon,fragment
let score = 42;
let pos = Vec2::new(1.5, -2.0);
info!("score {score:>5}, at {pos:?}, {:.1}% done", 12.345);
```

## Bevy types

`Entity` (with `Entity::PLACEHOLDER`), `Commands` and `EntityCommands`, `Time`, `App`, query filters (`With`, `Without`, `Changed`, `Added`), and `MessageReader`/`MessageWriter`: see the [Bevy](/docs/latest/ecs-components/) pages.
