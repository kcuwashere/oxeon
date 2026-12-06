# Variables and types

> let and mut, shadowing, constants, the number types, bool and char, tuples, and how types are inferred.

## Variables

`let` gives a value a name. A variable can't change unless it's declared `mut`:

```oxeon,program
fn main() {
    let lives = 3;
    let mut score = 0;
    score += 10;
    score += 5;
    println!("{lives} lives, {score} points");
}
```

```text,output
3 lives, 15 points
```

Changing `lives` is an error, because it isn't `mut`:

```oxeon,fail
fn main() {
    let lives = 3;
    lives -= 1;
}
```

```text,error
error[E0384]: cannot assign twice to immutable variable `lives`
```

A new `let` with the same name *shadows* the old variable: it's a new variable, which can even have another type.

```oxeon,program
fn main() {
    let speed = 2;
    let speed = speed * 10;
    let speed = speed as f32 / 3.0;
    println!("{speed:.2}");
}
```

```text,output
6.67
```

`{speed:.2}` prints the number with two decimals. The format strings are Rust's: `{}` for a value, `{:?}` for a debug view, width and precision, and the variable's name inside the braces.

## Constants

`const` declares a value that never changes, known when the program compiles. Its type is always written:

```oxeon,program
const MAX_LIVES: u32 = 5;
const GRAVITY: f32 = 9.81;

fn main() {
    println!("{MAX_LIVES} lives, gravity {GRAVITY}");
}
```

```text,output
5 lives, gravity 9.81
```

## Numbers

| Integers | Signed | Unsigned |
|---|---|---|
| 8 bits | `i8` | `u8` |
| 16 bits | `i16` | `u16` |
| 32 bits | `i32` | `u32` |
| 64 bits | `i64` | `u64` |
| pointer-sized | `isize` | `usize` |

Floats are `f32` and `f64`. A whole number literal is an `i32` unless something says otherwise, and one with a `.` is an `f64`. A suffix picks the type: `5u8`, `2.5f32`. `_` separates digits: `1_000_000`.

`as` converts between number types:

```oxeon,program
fn main() {
    let big: u32 = 300;
    let small = big as u8;
    let ratio = 7 as f32 / 2.0;
    let rounded = ratio as i32;
    println!("{small} {ratio} {rounded}");
}
```

```text,output
44 3.5 3
```

`300 as u8` keeps the low 8 bits (300 - 256 = 44); a float becomes an integer by dropping its fraction. Integer arithmetic that overflows stops the program, as Rust's debug builds do: `255u8 + 1` panics with `attempt to add with overflow`. When wrapping around is what you want, say so: `255u8.wrapping_add(1)` is 0, and `checked_add` gives `None` instead. Dividing an integer by zero stops the program too.

Numbers have Rust's methods: `abs`, `pow`, `min`, `max`, `clamp`, `count_ones`, `sqrt`, `sin`, `powf`, `floor`, `round` and the rest.

```oxeon,program
fn main() {
    let x: f64 = 2.0;
    println!("{:.4} {} {}", x.sqrt(), (-7i32).abs(), 3i32.pow(4));
}
```

```text,output
1.4142 7 81
```

## bool and char

`bool` is `true` or `false`; `&&`, `||` and `!` combine them. `char` is one Unicode character, in single quotes:

```oxeon,program
fn main() {
    let raining = true;
    let cold = false;
    let grade = 'B';
    println!("{} {} {grade}", raining && !cold, raining || cold);
}
```

```text,output
true true B
```

## Tuples

A tuple groups a few values of any types. Its parts are `.0`, `.1` and so on, or a `let` takes it apart:

```oxeon,program
fn main() {
    let point = (3, 4.5, 'x');
    let (a, b, c) = point;
    println!("{} {b} {c} {a}", point.0);
}
```

```text,output
3 4.5 x 3
```

`()`, the empty tuple, is the "unit" value: what a function that returns nothing returns.

## Inference

Oxeon works out most types from how values are used, as Rust does, so you only write a type where it matters: function signatures, constants, and where a value could be several types.

```oxeon,program
fn main() {
    let mut list = Vec::new();
    list.push(1.5);
    let total = list[0] * 2.0;
    println!("{total}");
}
```

```text,output
3
```

`list` is a `Vec<f64>`, from the value pushed into it. When a number's type can't be worked out, it's an `i32` (or an `f64` with a `.`).

Text has a chapter of its own: [Strings](/book/strings/). Arrays and lists are in [Collections](/book/collections/).
