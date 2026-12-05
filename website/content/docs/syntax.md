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

## Macros

The built-in macros are `vec![..]`, `format!`, `write!` and `writeln!`, the logging macros (`info!`, `warn!`, `error!`, `debug!`, `trace!`, `print!`, `println!`, `eprint!`, `eprintln!`), `assert!`, `assert_eq!` and `assert_ne!`, `matches!`, `panic!` (with `unreachable!`, `todo!` and `unimplemented!`), and, in a package, `include_str!` and `include_bytes!` (see [Packages](/docs/latest/packages/#modules-in-files)). Writing your own with `macro_rules!` is planned: such files parse, but the macros aren't expanded yet.

## Formatting

`oxeon fmt` and the editor (format on save in VS Code, the playground's Format button) lay files out the way rustfmt lays out Rust, with its default settings: what fits in 100 columns stays on one line, within rustfmt's limits for call arguments, struct literals, arrays and method chains, and what doesn't breaks one item per line with a trailing comma. Comments and single blank lines stay. Two things rustfmt does are left out: `use` items keep their order, and a return isn't given a `;`. A file with syntax errors is left alone.

## Not yet

These parse but don't compile to WebAssembly yet: `async`/`.await`, and `macro_rules!`. See [Variables and types](/docs/latest/variables-and-types/) for the types that work.
