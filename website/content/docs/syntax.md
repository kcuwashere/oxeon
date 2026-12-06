# Language syntax

> Oxeon's syntax is Rust's: items, statements, expressions, comments and attributes, and the parts of Rust's grammar that work today.

Oxeon uses Rust's syntax unchanged. Everything Rust can parse, Oxeon parses: the whole grammar is implemented, with error recovery, so the editor understands a file even while you type. Not everything that parses compiles to WebAssembly yet; each page says what does.

## Items

A file is a list of items: functions, structs, enums, traits, `impl` blocks, constants, statics, type aliases, inline modules and `use` declarations.

```oxeon
/// A point on the map. Doc comments work as in Rust.
struct Point {
    x: i32,
    y: i32,
}

const ORIGIN: Point = Point { x: 0, y: 0 };

fn manhattan(a: Point, b: Point) -> i32 {
    (a.x - b.x).abs() + (a.y - b.y).abs()
}

mod geometry {
    pub fn double(n: i32) -> i32 {
        n * 2
    }
}

use geometry::double;

pub fn distance_to_origin(p: Point) -> i32 {
    double(manhattan(p, ORIGIN)) / 2
}
```

## Statements and expressions

As in Rust, almost everything is an expression: blocks, `if`, `match` and `loop` have values, and the last expression of a block (without a semicolon) is its value.

```oxeon,fragment
let n = 7;
let parity = if n % 2 == 0 { 0 } else { 1 };
let size = match n {
    0 => 0,
    1..=9 => 1,
    _ => 2,
};
let mut count = 0;
let found = loop {
    count += 1;
    if count == 3 {
        break count * 10;
    }
};
```

## Comments and attributes

`//` and `/* */` comments (block comments nest), `///` and `//!` doc comments, and attributes such as `#[derive(Component)]`. `#[derive(..)]` matters to Oxeon for `Component`, `Resource`, `Message`, `Copy`, `Debug` and `Default`; other attributes are accepted and ignored.

`#[cfg(..)]` keeps an item (a function, type, module, or an item in an `impl` or trait) only where its predicate holds, with `not`, `all` and `any`. Oxeon answers as rustc does for a program built for `wasm32-wasip1`, which is what it builds (`target_os = "wasi"`, `target_family = "wasm"`, `target_arch = "wasm32"`, `target_pointer_width = "32"`; `unix` and `windows` don't hold), `test` holds in `oxeon test`, `debug_assertions` holds, and so does `oxeon`. A name Oxeon doesn't know, a Cargo `feature` among them, doesn't, as in rustc. So `#[cfg(oxeon)]` and `#[cfg(not(oxeon))]` keep a program that rustc builds too: `fetch` (`examples/programs/fetch`) uses Oxeon's built-in `native_tls` for `https://` only under `oxeon`.

## Macros

The built-in macros are `vec![..]`, `format!`, `write!` and `writeln!`, the logging macros (`info!`, `warn!`, `error!`, `debug!`, `trace!`, `print!`, `println!`, `eprint!`, `eprintln!`), `assert!`, `assert_eq!` and `assert_ne!`, `matches!`, `panic!` (with `unreachable!`, `todo!` and `unimplemented!`), and, in a package, `include_str!` and `include_bytes!` (see [Packages](/docs/latest/packages/#modules-in-files)). You can write your own with `macro_rules!`, as in Rust:

```oxeon
macro_rules! my_vec {
    () => { Vec::new() };
    ($($x:expr),+ $(,)?) => {{
        let mut v = Vec::new();
        $(v.push($x);)+
        v
    }};
}
```

A call (`my_vec![1, 2, 3]`, `my_vec!()`, `my_vec! {}`) is matched against the rules in order, and replaced by the first matching rule's expansion before the program is compiled. Patterns take the fragments Rust's do (`expr`, `ty`, `ident`, `pat`, `pat_param`, `path`, `literal`, `lifetime`, `block`, `stmt`, `item`, `tt`, `vis`, `meta`) and repetitions (`$(..),*`, `+`, `?`, nested); a macro can call macros, itself included (up to 128 deep), and write items (structs, `impl` blocks, functions). A macro is used after its definition, or by path (`crate::my_vec!`) anywhere; a later definition of the same name shadows it. An error in an expansion, or a panic, is shown at the call. One difference from Rust: names in a macro aren't hygienic, so a `let` in its expansion is seen by the code it's given (and the other way round): name a macro's own variables so they don't clash.

## Formatting

`oxeon fmt` and the editor (format on save in VS Code, the playground's Format button) lay files out the way rustfmt lays out Rust, with its default settings: what fits in 100 columns stays on one line, within rustfmt's limits for call arguments, struct literals, arrays and method chains, and what doesn't breaks one item per line with a trailing comma. Comments and single blank lines stay. Two things rustfmt does are left out: `use` items keep their order, and a return isn't given a `;`. A file with syntax errors is left alone.

## Not yet

These parse but don't compile to WebAssembly yet: `async`/`.await`. See [Variables and types](/docs/latest/variables-and-types/) for the types that work.
