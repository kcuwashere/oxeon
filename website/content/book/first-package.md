# Your first package

> Making a package with oxeon new, running it, and building a standalone executable.

## Hello, world

Make a package:

```sh
oxeon new hello
cd hello
```

`oxeon new` creates a folder with this in it:

```text
hello/
├── Oxeon.toml       the package's settings
├── .gitignore
└── src/
    └── main.ox      the program
```

`src/main.ox` is a program that says hello:

```oxeon,program
fn main() {
    println!("Hello, world!");
}
```

```text,output
Hello, world!
```

Run it:

```sh
oxeon run
```

`oxeon run` compiles the package and calls its `main` function. A program starts there. `fn main() { .. }` declares a function named `main` that takes nothing, and `println!` prints a line. (The `!` means it's a macro: it takes a format string, like `"{} apples"`, and the values for it.)

## Oxeon.toml

```toml
[package]
name = "hello"
version = "0.1.0"

[dependencies]
```

That's the package's name and version. Its dependencies, other packages it uses, are listed under `[dependencies]` (see [Modules and packages](/book/modules-and-packages/)). The file can also set the sandbox the program runs in, as [The sandbox](/book/the-sandbox/) explains.

## The commands

In the package's folder (or any folder inside it):

| Command | What it does |
|---|---|
| `oxeon run` | Compiles the program and runs `main` |
| `oxeon check` | Reports errors, without running anything |
| `oxeon build` | Writes `target/hello`, a standalone executable |
| `oxeon fmt` | Formats every `.ox` file in `src/` |

`oxeon build` makes an executable you can run on its own, on any machine of the same kind, with nothing installed:

```sh
oxeon build
./target/hello
```

It runs the program in the same sandbox as `oxeon run`.

## Errors

Change `main` to have a mistake in it:

```oxeon,fail
fn main() {
    let count = 3;
    println!("{}", cuont);
}
```

```text,error
error[E0425]: cannot find value `cuont` in this scope
```

`oxeon check` (and `oxeon run`) shows where it is, and suggests the name you probably meant:

```text
error[E0425]: cannot find value `cuont` in this scope
 --> src/main.ox:3:20
  |
3 |     println!("{}", cuont);
  |                    ^^^^^
  |
  = help: a similar name exists: `count`
```

In VS Code, the same error shows as you type, with a quick fix that replaces the name.
