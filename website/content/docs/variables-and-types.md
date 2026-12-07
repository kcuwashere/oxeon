# Variables and types

> Bindings, mutability and shadowing, and the types Oxeon has: integers, floats, bool, char, tuples, arrays, references and the types you declare.

## Bindings

`let` binds a value; `let mut` lets you change it. A new `let` with the same name shadows the old binding. Types are inferred, and you can write them out.

```oxeon,fragment
let speed = 4.5;            // f64: float literals default to f64, as in Rust
let lives: u32 = 3;
let mut score = 0;          // i32
score += 10;
let score = score as f32;   // shadowing, with a cast
```

## Numbers

| Type | Notes |
|---|---|
| `i8`, `i16`, `i32`, `i64`, `isize` | Signed integers. `isize` is 32 bits (WebAssembly's address size) |
| `u8`, `u16`, `u32`, `u64`, `usize` | Unsigned integers. `usize` is 32 bits |
| `i128`, `u128` | Two `u64`s in memory; their operators are a few instructions (division is a call), about 4 times slower than a `u64`'s. Printed with `{}`, `{:?}`, `{:x}`, `{:X}`, `{:o}` and `{:b}` |
| `f32`, `f64` | IEEE floats; NaNs are canonicalized, so results match across platforms |

Integer arithmetic that overflows **panics**, as in Rust's debug builds (what `cargo run`, `cargo test` and `cargo build` make): `255u8 + 1` is `attempt to add with overflow`, and so are `-`, `*`, `-x`, a shift by the type's width or more, `abs`, `pow`, `sum` and `product`. `wrapping_add`, `checked_add` and the rest are there for arithmetic that's meant to wrap or to fail. `[profile] overflow-checks = false` in `Oxeon.toml` makes a package's arithmetic wrap instead, as release builds do; a game sets `OxeonPlugin::overflow_checks` for its mods. Dividing by zero, and `MIN / -1` or `MIN % -1`, panic either way, as in Rust. Numbers have Rust's methods: `abs`, `pow`, `min`, `max`, `clamp`, `count_ones`, `leading_zeros`, `rotate_left`, `wrapping_add` and more on integers; `sqrt`, `floor`, `round`, `sin`, `cos`, `atan2`, `exp`, `ln`, `powf` and the rest on floats.

```oxeon,fragment
let a: u8 = 250;
let b = a.wrapping_add(10);     // 4
let c = (-7i32).abs().pow(2);   // 49
let angle = 0.5f32;
let (s, k) = (angle.sin(), angle.cos());
let limit = u32::MAX;
```

A method on a number whose type isn't known yet is an error, as in Rust: `let x = 2.0; x.sqrt()` needs `2.0_f32` or `let x: f32`.

## bool and char

`bool` is `true` or `false`, with `&&`, `||` and `!`; `cond.then_some(x)` is `Some(x)` when it's `true` (and `then(|| ..)` calls a function only then). `char` is a Unicode scalar value: `'a'`, `'\n'`, `'\u{1F600}'`.

## Tuples, arrays and references

```oxeon,fragment
let pair = (3, 4.0);
let (x, y) = pair;
let first = pair.0;
let r = &x;                 // a shared reference
let mut n = 5;
let m = &mut n;             // a mutable reference
*m += 1;
```

Arrays, `[T; N]`, hold a fixed number of values of one type: `[1, 2, 3]`, or `[0; 16]` for 16 zeros. `N` must be a number or a constant (`const SIZE: usize = 4 * 4;`), of any size; in a `let`'s type it can be `_`, the value's length (`let a: [i32; _] = [1, 2, 3];`). An array is a local value, on the 1 MiB stack (Rust's on wasm32): `let a = [0u8; 1_000_000];` fits, large values that aren't alive at the same time share their room, as with rustc, and a value is built where it goes: `S { buf: [0; N], .. }` in the struct, a function's result in the caller's variable, and `Box::new([0u8; 2_000_000])` in the box, never on the stack (`b[i]` indexes it). Several alive at once may not fit, so keep big data in a `Vec` (`vec![0; n]`). `a[i]` reads or changes an element and panics past the end; `for x in a`, `&a` and `&mut a` loop over them; patterns take them apart (`let [first, .., last] = a;`); `{:?}` prints them, and `==` and `<` compare them element by element. Arrays have `Vec`'s reading methods (`len`, `is_empty`, `iter`, `contains`, `first`, `last`, `get`, `binary_search`) and `sort`, `sort_unstable`, `sort_by_key`, `reverse` and `swap`; `to_vec()` copies one into a `Vec`, and `into_iter()` gives its elements themselves, as in Rust 2021: arrays of any length are `IntoIterator`s, by value and by reference, so arrays of arrays flatten (`grid.iter().flatten()`). `a.map(f)` makes a new array of what `f` gives for each element (moved out of `a`), `each_ref()` and `each_mut()` an array of references to them, and `std::array::from_fn(f)` one of `f(0)`, `f(1)`, ..., its length from the type where it goes: `let squares: [u64; 8] = std::array::from_fn(|i| (i * i) as u64);`.

A slice, `&[T]` (or `&mut [T]`), borrows a run of elements in a row: all of a `Vec` or an array, or part of one. A function that takes `&[T]` takes a `&Vec<T>` or a `&[T; N]` too:

```oxeon
fn sum(xs: &[i32]) -> i32 {
    let mut t = 0;
    for x in xs {
        t += x;
    }
    t
}

fn main() {
    let v = vec![5, 3, 8, 1];
    let total = sum(&v) + sum(&[1, 2, 3]);
    let middle = &v[1..3];      // [3, 8]; also &v[2..], &v[..2], &v[..=1]
    let (left, right) = v.split_at(2);
    println!("{} {:?} {:?} {:?}", total, middle, left, right);
}
```

A range outside the list panics, with Rust's messages; `s.get(1..3)` gives `None` instead. Slices have arrays' methods (`len`, `iter`, `contains`, `first`, `get`, `sort`, `reverse`, `iter_mut`, ...), plus `split_at`, `windows` and `chunks`; `to_vec()` copies one into a `Vec`. A trait implemented for a slice (`impl Total for [i32]`) has its methods on arrays too (`[1, 2, 3].total()`), the array passed as a slice, as Rust's method lookup does. Patterns match on their length: `[]`, `[one]`, `[first, .., last]`, `[head, rest @ ..]`. For lists that grow, use `Vec<T>` (see [Standard library](/docs/latest/standard-library/)).

## Strings

Text is UTF-8, as in Rust. A string literal is a `&str`: borrowed text. A `\` at the end of a line inside one leaves out the line break and the next line's indentation, as in Rust. `String` owns text and grows (`String::new()`, `String::from("..")`, `push_str`, `push`, `+` and `+=`). A `&String` passes where a `&str` is expected, and a `String` has `str`'s methods. `format!` builds a `String` like `println!` prints; `to_string()` and `parse()` convert numbers, `bool` and `char` to and from text. Strings compare with `==` and `<`, `match` compares a `&str` with string literals, and `{}` and `{:?}` print them. See [Standard library](/docs/latest/standard-library/) for the methods.

Like a `Vec`, a `String` lives in the call's memory, so components and resources can't hold one. Not yet: slicing text by position (`&s[1..3]`), `&mut str`, and Unicode-aware `char` classification (`is_alphabetic` and the like know ASCII).

## Your own types

Structs, enums and type aliases: see [Structs and enums](/docs/latest/structs-and-enums/). Generic types: see [Traits and generics](/docs/latest/traits-and-generics/).
