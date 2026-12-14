# Standard library

> What every mod can use without declaring it: Option and Result, Vec and Box, iterators and ranges, number methods and float math, Bevy's math types, random numbers and logging.

Oxeon's standard library is a prelude written mostly in Oxeon itself, with Rust's names and paths: `std::vec::Vec`, `std::collections::HashMap`, `std::iter::Iterator`, `core::option::Option`, `alloc::string::String` and the rest, from any module. A path to something it doesn't have yet is an error (E0432). A mod also gets the types the game exposes. Everything here is available in every mod without a `use`.

## How much of Rust's std

{{std-coverage}}

What's missing in each area, and the order it comes in, is in the [standard library plan](https://github.com/kcuwashere/oxeon/blob/main/docs/STD.md).

## Option and Result

`Option<T>` (`Some`, `None`) and `Result<T, E>` (`Ok`, `Err`) have Rust's methods:

- `Option`: `is_some`, `is_none`, `is_some_and`, `is_none_or`, `unwrap`, `expect`, `unwrap_or`, `unwrap_or_else`, `map`, `map_or`, `map_or_else`, `and_then`, `and`, `or`, `or_else`, `xor`, `filter`, `zip`, `ok_or`, `ok_or_else`, `as_ref`, `as_mut`, `as_deref`, `as_deref_mut`, `take`, `replace`, `insert`, `get_or_insert`, `get_or_insert_with`, `inspect`, `iter`, `iter_mut`, `into_iter` (and `for x in option`), `flatten`, `copied`, `cloned` and `transpose`.
- `Result`: `is_ok`, `is_err`, `is_ok_and`, `is_err_and`, `unwrap`, `expect` (`message: {error:?}`, as Rust), `unwrap_err`, `expect_err`, `unwrap_or`, `unwrap_or_else`, `ok`, `err`, `map`, `map_err`, `map_or`, `map_or_else`, `and_then`, `and`, `or`, `or_else`, `as_ref`, `as_mut`, `inspect`, `inspect_err`, `iter`, `into_iter`, `copied`, `cloned` and `transpose`, and `unwrap_or_default` on both.

The `?` operator converts errors with the function's error type's `From` impl, in closures too (`.map(|p| { let n: i64 = p.parse()?; Ok(n) })` into a `Result<_, AppError>`).

`From` and `Into`: `impl From<A> for B` gives `B::from(a)` and `a.into()` (where the type says it's a `B`), and `?` uses it for errors. Numbers convert as in Rust where nothing can be lost (`i64::from(1_i32)`, `f64::from(1.5_f32)`, `u32::from('a')`, `u8::from(true)`), and `String::from("..")` and `"..".into()` make a `String`. `Option`, `Box`, `Rc`, `Arc`, `Cell`, `RefCell`, `Mutex` and `RwLock` have Rust's `From<T>` (`let o: Option<u32> = 3.into()`, `Rc::from(s)`), and a generic impl of your own (`impl<T> From<T> for Wrap<T>`) works too: each gives only its own type, so `T: Into<i64>` still needs a `From<T> for i64`.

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

`Vec<T>`: `new`, `with_capacity`, `push`, `pop`, `get` and `get_mut` (an index, or a range: `v.get(1..)` is an `Option<&[T]>`), `get_unchecked` and `get_unchecked_mut` (which panic out of range, where Rust leaves it undefined), `first`, `last`, `first_mut`, `last_mut`, `clone`, `len`, `is_empty`, `capacity`, `clear`, `insert`, `remove`, `swap_remove`, `swap`, `truncate`, `reverse`, `retain`, `extend`, `append`, `contains`, `dedup`, `sort` and `sort_unstable` (stable merge sorts), `sort_by_key`, `sort_by` (with a function giving an `Ordering`), `binary_search` (and `_by`, `_by_key`), `drain` (any range: `v.drain(..2)`, `v.drain(1..)`), `split_off`, `resize` and `resize_with`, `extend_from_slice`, `fill` and `fill_with`, `rotate_left` and `rotate_right`, `retain_mut`, `dedup_by_key`, `starts_with` and `ends_with`, `repeat`, `split_first` and `split_last`, `copy_from_slice`, `concat` (of lists, or of text into a `String`) and `join` (of text, with a separator), `as_slice`, `to_vec`, `split_at` and `split_at_mut`, `windows`, `chunks`, `chunks_exact`, `rchunks`, `chunk_by` and `split` (slices of it, as iterators), `sort_by_cached_key`, `partition_point`, `select_nth_unstable`, `dedup_by`, `is_sorted` and `is_sorted_by_key`, `v[i]` (panics when out of range, as do `remove` and `insert` with Rust's messages), `iter()` and `into_iter()` (see below), `for x in &v` and `&mut v`, `vec![a, b]` / `vec![x; n]`, and `Vec::from` an array (its elements moved), a slice (cloned), a `&str` or a `String` (the bytes), as `[1, 2].into()` makes one too. `&v[a..b]` borrows part of it as a slice (`&[T]`), which has the same reading methods. Memory comes from an arena that's freed after each system call, so a `Vec` lives for one call; keep lasting state in components and resources.

## Assertions

`assert!(cond)` panics with `assertion failed: cond` unless `cond` holds, and `assert!(cond, "..", ..)` with your message. `assert_eq!(a, b)` and `assert_ne!(a, b)` compare two values and panic with both, as `{:?}`, as Rust does:

```text
assertion `left == right` failed: totals differ
  left: [1, 2]
 right: [1, 3]
```

`debug_assert!`, `debug_assert_eq!` and `debug_assert_ne!` do the same.

## HashMap and HashSet

`std::collections::HashMap<K, V>`: `new`, `with_capacity`, `from` an array of pairs (as `BTreeMap`, `HashSet` and `BTreeSet` have `from` an array), `insert` (the old value, if any), `get`, `get_mut`, `get_key_value`, `contains_key`, `remove`, `entry(key)` with `or_insert`, `or_insert_with`, `or_insert_with_key`, `or_default` (`*counts.entry(w).or_default() += 1`) and `and_modify`, or matched as Rust's enum (`Entry::Occupied(e)`, with `get`, `get_mut`, `into_mut`, `insert`, `remove`, `remove_entry`; `Entry::Vacant(e)`, with `insert` and `into_key`; `std::collections::hash_map::Entry`), `len`, `is_empty`, `capacity`, `clear`, `retain`, `iter`, `iter_mut`, `keys`, `values`, `values_mut`, `into_iter`, `for (k, v) in &map` (and `&mut map`, `map`), `map[&key]` (panics when the key is missing; read-only, as in Rust), and `{:?}`. `HashSet<T>`: `new`, `with_capacity`, `insert` (whether it was new), `contains`, `remove`, `len`, `is_empty`, `clear`, `retain`, `iter`, `into_iter` (and `for x in set`), `extend`, `union`, `intersection`, `difference`, `symmetric_difference`, `is_subset`, `is_superset`, `is_disjoint` and `{:?}`; `HashMap::extend`.

`BTreeMap<K, V>` keeps its keys in order: `insert`, `get`, `get_mut`, `contains_key`, `remove`, `entry` (as `HashMap`'s: `or_insert`, `or_default`, `and_modify`, `btree_map::Entry::Occupied`/`Vacant`), `first_key_value`, `last_key_value`, `pop_first`, `pop_last`, `retain`, `iter`, `iter_mut`, `keys`, `values` and `values_mut` (from the smallest key; `for (k, v) in &mut map`), `extend`, `collect` and `{:?}`. `BTreeSet<T>` likewise, with `first` and `last`. They're sorted lists: finding is quick, and adding moves the later entries along. `VecDeque<T>`: `push_back`, `push_front`, `pop_back`, `pop_front`, `front`, `back`, `get`, `insert`, `remove`, `append`, `drain`, `rotate_left`, `rotate_right`, `iter` and the rest (taking or adding at the front moves the others). `BinaryHeap<T>`: `push`, `pop` and `peek` give the largest value first; `into_sorted_vec`.

Keys are numbers (not floats), text, `bool`, `char`, tuples, arrays, `Option`, `Result`, `Vec`, and types that derive `PartialEq`, `Eq` and `Hash`; a key type without them is an error (E0277). A `HashMap<String, V>` is looked up with a `&str` as well. Entries are kept in open-addressed slots, and their order is unspecified.

## Text

`&str` (string literals, and borrowed text) and `String` (owned text), as UTF-8:

- `String`: `new`, `with_capacity`, `from`, `as_str`, `push_str`, `push`, `pop`, `len` (in bytes), `is_empty`, `capacity`, `clear`, `truncate`, `insert`, `insert_str`, `remove`, `retain`, `split_off`, `replace_range`, `into_bytes`, `from_utf8` (with Rust's `FromUtf8Error` and `Utf8Error`; `std::str::from_utf8` checks a `&[u8]` without taking it), `clone`; `+` and `+=` add a `&str`, and `write!(s, ..)` writes into it (`use std::fmt::Write`; `write_str` and `write_char` too). A `&String` passes as a `&str`, and a `String` has `str`'s methods.
- `str`: `len`, `is_empty`, `to_string`, `to_owned`, `chars`, `bytes`, `split`, `split_terminator`, `splitn`, `split_once`, `rsplit_once`, `rsplit`, `rsplit_terminator`, `rsplitn`, `split_inclusive`, `split_whitespace`, `split_ascii_whitespace`, `split_at` (and `_checked`), `lines`, `find`, `rfind`, `contains`, `starts_with`, `ends_with`, `strip_prefix`, `strip_suffix`, `trim_matches`, `trim_start_matches`, `trim_end_matches`, `matches`, `match_indices`, `rmatches`, `rmatch_indices`, `replace` and `replacen` (each with a pattern, as Rust's `Pattern`: a `char`, a `&str`, a `&String`, a `&[char]` or an array `[',', ';']` of characters to match any of, or a closure or function deciding for each character, `|c: char| c == ','` or `char::is_numeric`), `char_indices` and `split` (from either end), `is_char_boundary`, `escape_default`, `as_bytes`, `get(a..b)` (`None` off the text or inside a character), `eq_ignore_ascii_case`, `trim`, `trim_start`, `trim_end`, `to_uppercase`, `to_lowercase` (Unicode's case mappings, with Rust's final `ς`), `repeat`, `&s[a..b]` (part of the text, by byte position; a position inside a character panics), and `parse::<T>()` for integers (`ParseIntError`, whose `kind()` is `Empty`, `InvalidDigit`, `PosOverflow` or `NegOverflow`), floats (`ParseFloatError`) and `bool`, with Rust's messages (`invalid digit found in string`).
- `char`: `is_ascii_digit`, `is_ascii_alphabetic`, `is_ascii_alphanumeric`, `is_ascii_uppercase`, `is_ascii_lowercase`, `is_ascii_whitespace`, `is_ascii_punctuation`, `is_ascii`, `is_alphabetic`, `is_numeric`, `is_alphanumeric`, `is_whitespace`, `is_uppercase`, `is_lowercase` and `is_control` (Unicode's, as Rust's: `'é'.is_alphabetic()`, `'٣'.is_numeric()`), `to_uppercase` and `to_lowercase` (iterators of one character or more, `'ß'.to_uppercase()` is `SS`, which print and `collect` into a `String`), `to_ascii_uppercase`, `to_ascii_lowercase`, `to_digit`, `len_utf8`, `char::from_digit`, `char::from_u32`.
- `format!("..", ..)` gives a `String`, filled in as `println!` prints, as Rust fills it in, however long its text and lists are. Numbers, `bool` and `char` have `to_string()`. (A log message, `info!` and the rest, and a panic's message show at most 8 KiB of each text in them.)

`Box<T>` and `Box<dyn Trait>`: see [Ownership and borrowing](/docs/latest/ownership-and-borrowing/).

## Iterators and ranges

`Iterator`, as Rust's: a type with `type Item` and `fn next(&mut self) -> Option<Self::Item>` gets every other method, and `for x in it` loops over it. Ranges (`a..b`, `a..=b`, of numbers or of `char`s: `'a'..='z'`) and `v.iter()` (references to a `Vec`'s elements) and `v.into_iter()` (the elements themselves) are iterators.

Iterator types have Rust's paths, for fields and signatures: `std::iter::Peekable<std::str::Chars<'a>>`, `std::str::{Chars, CharIndices, Bytes, Lines, Split, SplitWhitespace}`, `std::slice::{Iter, IterMut, Windows, Chunks}`, `std::vec::{IntoIter, Drain}`, `std::option::Iter`, and each collection's module: `std::collections::hash_map::{Entry, Iter, Keys, Values, IntoIter}`, `hash_set::Iter`, `btree_map::{Entry, Iter, Keys, Values}`, `btree_set::Iter`, `vec_deque::Iter` and `binary_heap::Iter`. `Copied<I>` and `Cloned<I>` are Rust's too (`Copied<std::slice::Iter<'a, u32>>`). `Map`, `Flatten` and the adapters that take closures still have a parameter more than Rust's (`Map<I, F, B>`): name those through `impl Iterator<Item = T>`.

- Adapters, which make a new iterator: `map`, `filter`, `copied`, `cloned`, `filter_map`, `enumerate`, `zip`, `chain`, `take`, `skip`, `step_by`, `take_while`, `skip_while`, `inspect`, `peekable` (with `peek`, `peek_mut`, `next_if` and `next_if_eq`), `flat_map` and `flatten` (of iterators), `scan`, `map_while`, `fuse`, and `rev()` on iterators that give values from both ends (`DoubleEndedIterator`, with `next_back`): ranges, a `Vec`'s `iter()` and `into_iter()`, `chars()`, `bytes()`, and `map`, `filter`, `filter_map`, `copied`, `cloned`, `inspect`, `chain`, `rev`, `peekable`, `flatten` and `flat_map` of those, and `step_by` of those that also know their length; `enumerate`, `zip`, `take` and `skip` of those that also know their length (`ExactSizeIterator`, with `len()`: ranges, a `Vec`'s iterators, and the adapters of them that keep a known length).
- Consumers, which use it up: `count`, `last`, `nth`, `fold`, `try_fold` and `try_for_each` (stopping at the first `None` or `Err`), `for_each`, `any`, `all`, `find`, `position`, `min`, `max`, `min_by`, `max_by`, `min_by_key`, `max_by_key`, `reduce`, `find_map`, `partition` (into two of any `Default + Extend`: `Vec`s, `String`s, sets, maps; a `Vec<f64>` takes `&f64`s), `is_sorted`, `sum`, `product` and `collect` (into any `FromIterator`: a `Vec`, a `String` from `char`s, `&char`s, `&str`s or `String`s, a `HashMap` from pairs, a `HashSet`, and `Option`/`Result` of those from `Option`s/`Result`s, stopping at the first `None` or `Err`; `let v: Vec<i32> = it.collect();`, `let v: Vec<_> = it.collect();` or `it.collect::<Result<Vec<_>, _>>()?`).

```oxeon
struct Countdown {
    left: u32,
}

impl Iterator for Countdown {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        Some(self.left)
    }
}

pub fn totals() -> u32 {
    let squares: u32 = (1..=4).map(|x| x * x).sum();
    let evens = (0..10).filter(|x| x % 2 == 0).count() as u32;
    let mut scores = Vec::new();
    scores.push(7);
    scores.push(3);
    let best = *scores.iter().max().unwrap();
    let mut launched = 0;
    for (i, n) in (Countdown { left: 3 }).enumerate() {
        launched += i as u32 * n;
    }
    squares + evens + best + launched
}
```

`sum` and `product` need the result's type (`let s: i32 = it.sum();` or `it.sum::<i32>()`), as in Rust; they add numbers or references to numbers, and `Result`s or `Option`s of them into a `Result` or `Option` (the first `Err` or `None` if there is one: `let total: Result<i64, _> = text.split(' ').map(str::parse::<i64>).sum();`). `for i in a..b` compiles to a plain counting loop. Like `sum`, `collect` needs to know what it makes; `_` works for the parts the values decide (`Vec<_>`, `HashMap<_, _>`). `std::iter` makes iterators: `once`, `empty`, `repeat`, `repeat_with`, `from_fn` and `successors`. A `Vec`'s `iter_mut()` is an iterator (`v.iter_mut().for_each(|x| *x += 1)`), and ranges have `contains` and `is_empty` (`RangeInclusive` also `start` and `end`).

`unzip` (into any two collections), `cycle`, `rposition` (which asks its closure about every value, from the front, unlike Rust's), `eq` and `ne` work too.

`Box<dyn Iterator<Item = T>>` and `&mut dyn Iterator<Item = T>` work as Rust's: a function can return one of several iterators as one type, and the adapters and `for` loops take them. `&mut it` is an iterator too, as in Rust: `f(&mut it)`, `it.by_ref().take(3)` (the rest stays in `it`), `for x in &mut it`. Items collected through `by_ref()` borrow what `it` borrows (the text, or the `Vec` it reads), not `it`, as in Rust.

`IntoIterator` is Rust's: `extend`, `zip`, `chain`, `flatten` and `flat_map` take collections and `Option`s as well as iterators (`v.extend(vec![3, 4])`, `.flat_map(|n| vec![n; 2])`), and a function can be generic over `I: IntoIterator<Item = T>`.

Arrays of any length are too, by value and by reference (`&a`, `&mut a`): `[[1, 2], [3, 4]].into_iter().flatten()`, `grid.iter().flatten()`, `.flat_map(|x| [x, x * 10])`, and where generic code takes an `IntoIterator` (`summarize([1, 2])`, `v.extend(&[1, 2])`, `.chain([x])`, `HashSet::from_iter([..])`). References to collections are `IntoIterator`s too, of references (`&v`, `&mut v`, `&slice`, `&map`, `&set`, `&deque`): `vs.iter().flatten()` over `&Vec`s, `a.iter().zip(&b)`, `(&map).into_iter()`. `extend` takes references to `Copy` values too, as Rust's `Extend<&T>` does: `v.extend(&other)`, `set.extend(other.iter())`; a `String` takes `char`s, `&char`s, `&str`s and `String`s. The collections implement Rust's `Extend` trait, so generic code can fill one (`fn fill<C: Extend<u8>>(c: &mut C)`), and an untyped `Vec::new()` learns its element type from what it's extended with, as in Rust.

## Numbers

Rust's methods on integers and floats, compiled to WebAssembly instructions where there's one (`count_ones`, `sqrt`, `floor`, `min`, `max`, `copysign`, `to_bits`, ...). Float functions WebAssembly lacks are implemented in software after fdlibm: `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `exp2`, `exp_m1`, `ln`, `log`, `log2`, `log10`, `ln_1p`, `powf`, `cbrt`, `hypot` and the hyperbolic functions. They give the same results as Rust's `libm` crate (`exp2` and `cbrt` within 1 ULP of it). `%` on floats is exact, as Rust's (C's `fmod`), and so are `rem_euclid` and `div_euclid`.

Integers have Rust's checked, saturating, overflowing and wrapping arithmetic (`checked_add` gives `None` on overflow, `saturating_sub` stops at the type's limit, `overflowing_mul` gives the wrapped value and whether it wrapped), `checked_div`, `checked_pow`, `checked_neg` and `checked_abs`, `unsigned_abs`, `abs_diff`, `ilog2` and `ilog10` (and `checked_`), `isqrt`, `div_euclid` and `rem_euclid`, `div_ceil` and `midpoint` (unsigned), `checked_add_signed` and its `saturating_`, `wrapping_` and `overflowing_` forms (unsigned: `i.checked_add_signed(-1)`), `checked_add_unsigned` and `checked_sub_unsigned` and their forms (signed), `next_power_of_two` (and `checked_`), `reverse_bits`, `swap_bytes`, `to_be`, `to_le`, `from_be` and `from_le`, `wrapping_shl` and `wrapping_shr`, and their bytes: `to_le_bytes`, `to_be_bytes`, `to_ne_bytes` and `from_*_bytes`. `i64::from_str_radix("ff", 16)` reads any base from 2 to 36, as `parse` reads base 10. Plain arithmetic panics on overflow, as in Rust's debug builds, unless `[profile] overflow-checks = false` ([Variables and types](/docs/latest/variables-and-types/)).

`TryFrom` and `TryInto` convert between any two integer types, with `Err(TryFromIntError)` when the value doesn't fit: `u8::try_from(300)` and `let b: Result<u8, _> = 300.try_into();`. Your own `impl TryFrom<A> for B` works the same way, with its own `Error` type, and `a.try_into()` uses it.

Floats have `total_cmp` (IEEE 754's total order, for `v.sort_by(|a, b| a.total_cmp(b))`) and `mul_add` (`self * a + b` rounded once, as Rust's: in software, since WebAssembly has no fused multiply-add). Trigonometric functions reduce large arguments (above about 1.6 million radians, up to `1e308`) as precisely as Rust's.

`f32` and `f64` have Rust's constants (`MAX`, `MIN`, `MIN_POSITIVE`, `EPSILON`, `INFINITY`, `NEG_INFINITY`, `NAN`), and `std::f32::consts` and `std::f64::consts` have `PI`, `TAU`, `E`, `SQRT_2`, `LN_2` and the rest: `use std::f32::consts::PI;`.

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

## Exiting

`fn main() -> Result<(), E>`: an `Err` ends the program with status 1, printing `Error: ` and the error's `Debug` text, as in Rust. `std::process::exit(code)` ends it at once with that status; `catch_unwind` doesn't catch it. `fn main() -> ExitCode` ends it with the code it returns (`ExitCode::SUCCESS`, `FAILURE`, `ExitCode::from(4)`), and `std::process::abort()` ends it at once as Rust's does, without unwinding (`SIGABRT`, status 134 from a shell), from any thread. `std::process::id()` is the id of the process the program runs in. A mod can't end the game: `std::process` isn't available to mods ([Runtime capabilities](/docs/latest/capabilities/)).

## Running other programs

`std::process::Command` runs the programs a program's sandbox lists (`process = ["git"]`, or `oxeon run --process git`), as in Rust: `output()` runs one to its end and gives its `status`, `stdout` and `stderr`; `status()` runs it sharing the program's output; `spawn()` starts it, and the `Child` it gives has `wait`, `try_wait`, `kill`, `id`, `wait_with_output` and, with `Stdio::piped()`, `stdin` to write to and `stdout` and `stderr` to read from. `arg`, `args`, `env`, `envs`, `env_remove`, `env_clear` and `current_dir` set it up (`get_args` and `get_envs` give back what was set), a child's `stdout` given to another's `stdin` (`Stdio::from(child.stdout.take().unwrap())`) pipes one into the other, and `ExitStatus` (`success`, `code`, `exit status: 0`), `Output` and `Command` print as Rust prints them on Linux. There's no shell between the program and what it runs, and what it runs is outside the sandbox ([Runtime capabilities](/docs/latest/capabilities/#the-operating-system-for-programs) says what the grant allows and why to keep it short).

```rust
use std::process::Command;

fn main() -> std::io::Result<()> {
    let out = Command::new("git").args(["log", "-1", "--format=%s"]).output()?;
    if out.status.success() {
        print!("last commit: {}", String::from_utf8_lossy(&out.stdout));
    } else {
        eprintln!("git failed: {}", out.status);
    }
    Ok(())
}
```

## The terminal

`std::io::IsTerminal` says whether a stream is a terminal (`std::io::stdin().is_terminal()`, `stdout()`, `stderr()`), as in Rust. For a game or another program that reads keys as they're pressed, Oxeon has the `crossterm` crate's `crossterm::terminal` built in, behind the `terminal` capability (with `stdin`): `enable_raw_mode()` and `disable_raw_mode()` (in raw mode, input isn't line-buffered or echoed, and Ctrl-C is a key like the others), `is_raw_mode_enabled()` and `size()` (columns and rows). Oxeon leaves raw mode when the program ends, however it ends. Moving the cursor, clearing the screen and colors are ANSI escape codes the program prints. `crossterm`'s events aren't there: a thread that reads the input and sends the bytes over a channel, with `recv_timeout` for a frame's ticks, does what `event::poll` does, in Rust's `std` alone ([`examples/programs/snake`](https://github.com/kcuwashere/oxeon/tree/main/examples/programs/snake)).

```rust
use std::io::{IsTerminal, Read};

fn main() -> std::io::Result<()> {
    if !std::io::stdin().is_terminal() {
        eprintln!("run me in a terminal");
        return Ok(());
    }
    crossterm::terminal::enable_raw_mode()?;
    let (columns, rows) = crossterm::terminal::size()?;
    print!("{columns}x{rows}: press a key\r\n");
    let mut key = [0u8; 1];
    std::io::stdin().read_exact(&mut key)?;
    crossterm::terminal::disable_raw_mode()?;
    println!("you pressed {:?}", key[0] as char);
    Ok(())
}
```

## Defaults, `std::mem` and `Duration`

`Default` is Rust's: `T::default()` (with `T: Default`), `Default::default()`, and `Type::default()` for numbers (zero), `bool`, `char`, `()`, tuples, `String`, `Vec`, `Option`, `HashMap`, `HashSet`, types that derive it (each field's default, or an enum's `#[default]` variant) and types with their own `impl Default`.

`std::mem` has `swap`, `replace`, `take` (which leaves the default), `size_of`, `align_of`, `drop` and `forget`. `std::cmp::Reverse` sorts the other way round (`v.sort_by_key(|x| Reverse(*x))`). `std::time::Duration` has Rust's constructors (`from_secs`, `from_millis`, `from_secs_f32`, ...), accessors (`as_secs_f32`, `subsec_millis`, ...), `+`, `-`, `*` and `/` by `u32`, `checked_*` and `saturating_*`, and prints as Rust's does (`1.5s`, `250ms`), and `as_millis`, `as_micros` and `as_nanos` give a `u128`.

```oxeon,fragment
#[derive(Default, Debug)]
struct Stats { kills: u32, name: String }
let mut s = Stats::default();
s.kills += 1;
let before = std::mem::take(&mut s.name);
let cooldown = std::time::Duration::from_millis(1500);
info!("{s:?} {before:?} {cooldown:?}");
```

## Reading and writing bytes

`std::io` has Rust's `Read` (`read`, `read_to_end`, `read_to_string`, `read_exact`), `BufRead` (`read_line`, `lines`) and `Write` (`write`, `flush`, `write_all`), `Write` for `Vec<u8>`, `Cursor` over a `Vec<u8>`, `&[u8]` or `String`, and `io::Error` (`new`, `other`, `kind`, `ErrorKind`) with `io::Result`. The program's own input and output and files come with the operating system's part of `std`, for programs. Byte strings (`b"text\n"`, `br"raw"`, any byte with `\xNN`) are `&[u8; N]`, as in Rust. `write!` and `writeln!` write to an `io::Write` too, giving an `io::Result<()>`.

## Time

For programs with the `clock` capability: `std::time::Instant` (`now`, `elapsed`, `duration_since`, `+` and `-`), `SystemTime` (`now`, `duration_since(UNIX_EPOCH)`, `elapsed`) and `std::thread::sleep(Duration)`, which waits as long as Rust's does (a 1 ms sleep takes about 1.05 ms). A program that ticks can sleep in its own loop, or let `[run]` call a function each frame ([Frame loops](/docs/latest/packages/#frame-loops)).

## Files

For programs, with directories granted in `[sandbox]` (see [Runtime capabilities](/docs/latest/capabilities/)): `std::fs::read_to_string`, `read`, `write` (text, or bytes: a `Vec<u8>`, a slice, an array or a byte string, `fs::write(path, b"..")`), `create_dir`, `create_dir_all`, `remove_file`, `remove_dir`, `rename`, `read_dir`, `metadata` (`is_file`, `is_dir`, `len`) and `exists`; `File::open`, `File::create` and `OpenOptions` (`read`, `write`, `append`, `create`, `truncate`), with `Read`, `Write` and `BufRead`; `io::BufReader` and `BufWriter`. Paths are `&str`, `String`, `Path` or `PathBuf`. Names (`OsStr`, `OsString`, `Path`) have `to_str` and `to_string_lossy`, which gives a `String` where Rust's gives a `Cow<str>` (its `to_string()` and `into_owned()` work the same).

## Borrowed or owned: Cow

`std::borrow::Cow` holds a borrowed value until something needs to change it: `Cow<'a, str>` is a `&'a str` (`Cow::Borrowed`) or a `String` (`Cow::Owned`), and `Cow<'a, [T]>` a `&'a [T]` or a `Vec<T>`. A function can hand back its argument untouched, or a changed copy, through one type (`fn normalize(s: &str) -> Cow<'_, str>`). `to_mut()` makes it owned (copying what it borrows) and gives the owned value to change; `into_owned()` gives the owned value; it dereferences to `str` or the slice, so their methods work on it (`c.len()`, `c.to_uppercase()`); it prints as what it holds, compares in `matches!`, and is made with `.into()` from a `&str`, a `String`, a slice or a `Vec`. `ToOwned` is there too (`[1, 2][..].to_owned()` is a `Vec`), and `Borrow` for `String` and `Vec`.

## Rc, Cell and RefCell

`std::rc::Rc` shares a value: `Rc::clone(&rc)` makes another owner, `Rc::strong_count` counts them, and the value is dropped with the last one. `Rc::downgrade` gives a `std::rc::Weak`, which doesn't keep the value alive: `upgrade()` gives an `Rc` while one is left, and `None` after (a child's link to its parent, as in Rust). `Rc::try_unwrap`, `into_inner`, `make_mut` and `get_mut` are there too. `std::cell::Cell` replaces a value through a shared reference (`get`, `set`, `replace`, `take`), and `RefCell` lends it out with Rust's rules checked as the program runs: any number of `borrow()`s or one `borrow_mut()`, and a conflict panics (`RefCell already mutably borrowed`, as Rust says); `try_borrow` and `try_borrow_mut` give a `BorrowError` or `BorrowMutError` instead. `Rc<RefCell<T>>` is shared, changeable state, as in Rust. `OnceCell` holds a value set once (`get`, `set`, which gives the value back when it's full, `get_or_init`, `get_mut`, `take`, `into_inner`), and `LazyCell` makes its value with its function on first deref (`force`, `get`, `force_mut`, `get_mut`; used again after its function panicked, it panics: `LazyCell instance has previously been poisoned`). `UnsafeCell` has `new`, `get_mut`, `into_inner`, and `get` and `raw_get` give pointers to the value; reading or writing through those isn't there yet, as for other raw pointers. `std::sync::Arc` and its `Weak` work as `Rc`'s, and are types of their own, for `Send` and `Sync`: as in Rust, `Rc` is neither, `Cell` and `RefCell` aren't `Sync`, and `Arc<T>` is both when `T` is. A bound that asks for one (`F: Send`), or a value made into a `dyn Trait + Send`, is checked through what the type holds, closures' captures included: `Rc<i32>` cannot be sent between threads safely (E0277), as rustc says. An `Rc`'s block is given back with its last `Rc` or `Weak`, so a long-running program that makes and drops them doesn't grow.

`std::sync::atomic` has `AtomicBool`, `AtomicU8` to `AtomicU64`, `AtomicI8` to `AtomicI64`, `AtomicUsize` and `AtomicIsize`, with Rust's methods (`load`, `store`, `swap`, `compare_exchange`, `fetch_add`, `fetch_update`, `fetch_max` and the rest), and `fence`. Every `Ordering` is sequentially consistent, as WebAssembly's atomics are, which is never weaker than what's asked. A `static` atomic works as in Rust (`static NEXT: AtomicUsize = AtomicUsize::new(0);`) in a program; a mod refuses one, as each of its calls starts from fresh memory ([state between calls](/docs/latest/queries-and-resources/#state-between-calls)).

## Threads

`std::thread::spawn` runs a closure on a thread of its own, and its `JoinHandle`'s `join` waits for it: `Ok` with what it returned, or `Err` with its panic's payload, as in Rust (a panic in a thread ends only that thread). `thread::Builder` names a thread and sets its stack (1 MiB if not set), `thread::current()` gives the running thread's `Thread` (`name`, `id`), and `thread::scope` starts threads that borrow from the function that made the scope, and waits for them. `std::sync::Mutex` locks as Rust's does: `lock` waits, gives a guard to the value, and is poisoned when a thread panics while holding it (`lock` then gives `Err(PoisonError)`, with the guard in it); `try_lock`, `into_inner`, `get_mut`, `is_poisoned` and `clear_poison` are there too. `Arc`'s counts change atomically, so `Arc<Mutex<T>>` is shared state between threads, as in Rust. A program needs the `threads` grant to start threads ([Capabilities](/docs/latest/capabilities/)); the closure must be `Send` and `'static`, and what it captures is checked as rustc checks it.

```oxeon,fragment
use std::sync::{Arc, Mutex};
use std::thread;
let count = Arc::new(Mutex::new(0));
let handles: Vec<thread::JoinHandle<()>> = (0..4)
    .map(|_| {
        let count = Arc::clone(&count);
        thread::spawn(move || *count.lock().unwrap() += 1)
    })
    .collect();
for h in handles {
    h.join().unwrap();
}
info!("{}", *count.lock().unwrap());
```

The rest of `std::sync` works as Rust's too:

- `RwLock` lets many threads `read` at once, or one `write` (`try_read`, `try_write`, poisoning by a writer that panics).
- `Condvar` lets a thread wait for a change another makes under a `Mutex`: `wait`, `wait_while`, `wait_timeout` (with `WaitTimeoutResult`), `notify_one`, `notify_all`.
- `Once` runs a function once (`call_once`, `is_completed`), and `OnceLock` holds a value set once (`get`, `set`, `get_or_init`, `into_inner`, `take`).
- `LazyLock` makes its value with its function on first use, once (`static TABLE: LazyLock<HashMap<&str, u32>> = LazyLock::new(|| ..)`, then `TABLE["one"]` or `TABLE.get(..)` through `Deref`); `LazyLock::force`, `get`, `force_mut` and `get_mut` as Rust's, and a function that panics poisons it.
- `Barrier` lets a set number of threads wait for each other (`wait`, with one leader).
- `mpsc::channel` and `mpsc::sync_channel` carry values from any number of `Sender`s (or `SyncSender`s, which wait while a bounded channel is full) to one `Receiver`: `send`, `recv`, `try_recv`, `recv_timeout`, `iter`, `try_iter`, with Rust's errors once the other side is gone. A `sync_channel(0)` holds one value, where Rust's hands each one over directly.

`static`s of these types (`static M: Mutex<Vec<String>> = Mutex::new(Vec::new());`) work as in Rust: the first use sets one, while other threads wait for it. A `static mut` works in `unsafe` code (`unsafe { COUNT += 1; }`, `unsafe { LOG.push(line) }`); using one outside `unsafe` is an error (E0133), as calling an `unsafe fn` there is. As in Rust, nothing stops two threads changing a `static mut` at once: use an atomic or a `Mutex` for what threads share. A mod refuses both kinds of `static`, and `thread_local!` ([state between calls](/docs/latest/queries-and-resources/#state-between-calls)).

Types implementing `Deref` (and `DerefMut`) work as in Rust: `*x`, and a method or field of what they point to (`rc.len()`, `guard.push(1)`), through as many as it takes, and in generic code through a bound (`t.name` for `T: Deref<Target = Node>`, or `DerefMut<Target = Node>`, whatever `T` turns out to be: a type of yours, a reference, a `Box` or an `Rc`). `Rc`, `Arc`, `Ref`, `RefMut` and the lock guards print as what they point to, with the placeholder as written (`{:>8}`, `{:.2}`, `{:#?}`), as Rust's do.

```oxeon,fragment
use std::cell::RefCell;
use std::rc::Rc;
let log = Rc::new(RefCell::new(Vec::new()));
let writer = Rc::clone(&log);
writer.borrow_mut().push("hit");
info!("{:?} {}", log.borrow(), Rc::strong_count(&log));
```

## Errors

`std::error::Error` is Rust's: a type with `Debug` and `Display` implements it (`impl Error for MyError {}`), and `source()` can name the error that caused it. The library's errors (`ParseIntError`, `ParseFloatError`, `ParseBoolError`, `TryFromIntError`, `Utf8Error`, `FromUtf8Error`, `fmt::Error`) implement it, with Rust's messages. `Box<dyn Error>` holds any error: `?` converts one into it, and so does `into()` from text (`Err("negative".into())`). `{}` prints its message, `{:?}` its `Debug` form, and `to_string()` gives the message. `e.is::<T>()`, `e.downcast_ref::<T>()` and `downcast_mut` find the error a `dyn Error` holds, and `Box<dyn Error>`'s `downcast::<T>()` gives it back as a `Box<T>` (or the box, if it isn't one).

```oxeon
use std::error::Error;

fn halve(s: &str) -> Result<i32, Box<dyn Error>> {
    let n: i32 = s.parse()?;
    if n % 2 != 0 {
        return Err(format!("{n} is odd").into());
    }
    Ok(n / 2)
}

fn report(input: &str) {
    match halve(input) {
        Ok(h) => info!("{h}"),
        Err(e) => warn!("{e}"),
    }
}
```

## Any

`std::any::Any` is every type's, as in Rust: a `&dyn Any` or `Box<dyn Any>` holds a value of any type, and `downcast_ref::<T>()` (`downcast_mut`) gives it back as a `T` if it is one, `None` if not. `is::<T>()` asks without taking it. `TypeId::of::<T>()` tells types apart, and `value.type_id()` is its value's.

```oxeon,fragment
let things: Vec<Box<dyn std::any::Any>> = vec![Box::new(5), Box::new(String::from("five"))];
for t in &things {
    if let Some(n) = t.downcast_ref::<i32>() {
        info!("a number: {n}");
    } else if let Some(s) = t.downcast_ref::<String>() {
        info!("text: {s}");
    }
}
```

## Panics

`std::panic::catch_unwind(|| ..)` runs a closure and catches a panic in it: `Ok` of what it returns, or `Err` with the panic's payload, a `Box<dyn Any + Send>`. As in Rust, what the closure did before it panicked stays, the panic's message is still logged, and the panic unwinds: the functions it leaves drop what they hold, innermost first, up to the `catch_unwind` (a panic nothing catches drops what `main` holds too, then ends the program). A panic in a `Drop` while a panic unwinds isn't caught: Rust aborts then. Running out of fuel or memory, or a stack overflow, isn't a panic and isn't caught: Rust aborts on those. The payload is the panic's message, as in Rust: a `&'static str` for a message without arguments (`panic!("boom")`, `unwrap` on `None`, dividing by zero), a `String` for one with them (`panic!("bad {n}")`, an index out of bounds). `resume_unwind(payload)` panics again with it. `AssertUnwindSafe(|| ..)` is accepted, and Oxeon doesn't check `UnwindSafe`.

```oxeon,fragment
let v: Vec<f32> = Vec::new();
let first = std::panic::catch_unwind(|| v[0]).unwrap_or(0.0);
if let Err(payload) = std::panic::catch_unwind(|| v[1]) {
    if let Some(message) = payload.downcast_ref::<String>() {
        warn!("caught: {message}");
    }
}
```

`std::panic::set_hook(Box::new(|info| ..))` sets a hook that is given each panic, caught or not, instead of the host showing it: `info.payload_as_str()` is the message, `info.location()` where it happened (`file()`, `line()`, `column()`), and `{info}` shows both as Rust does (`panicked at src/main.ox:3:5:` and the message on the next line). The panic still unwinds, and one nothing catches still ends the program. `std::panic::take_hook()` gives back the hook set (the host shows panics again), or, without one, a hook that shows them as the host does, to call from a hook of your own:

```oxeon,fragment
let shown = std::panic::take_hook();
std::panic::set_hook(Box::new(move |info| {
    eprintln!("the game stopped");
    shown(info);
}));
```

## Logging

`info!`, `warn!`, `error!`, `debug!`, `trace!`, `println!` and `eprintln!`, with Rust's format strings: `{}`, `{:?}`, `{:#?}`, captured variables (`{score}`), positions, names, width, precision (also from arguments: `{:1$}`, `{:w$}`, `{:.*}`, for numbers, text, `char` and `bool`), fill and alignment, `+`, `#`, `0`, and `x`, `X`, `b`, `o`, `e`, `E`. Arguments can be numbers, `bool`, `char`, `Entity`, tuples, and structs with `#[derive(Debug)]`. The game formats the message, and logs it with the mod's name.

```oxeon,fragment
let score = 42;
let pos = Vec2::new(1.5, -2.0);
info!("score {score:>5}, at {pos:?}, {:.1}% done", 12.345);
```

## Bevy types

`Entity` (with `Entity::PLACEHOLDER`), `Commands` and `EntityCommands`, `Time`, `App`, query filters (`With`, `Without`, `Changed`, `Added`), and `MessageReader`/`MessageWriter`: see the [Bevy](/docs/latest/ecs-components/) pages.
