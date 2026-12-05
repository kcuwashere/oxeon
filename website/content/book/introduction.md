# Introduction

> What Oxeon is, who this book is for, and how to read it.

Oxeon is a programming language with Rust's syntax and semantics, made for two jobs:

- **Modding games built with [Bevy](https://bevyengine.org).** A mod is Oxeon code that the game loads, compiles and runs while it plays. Mods use Bevy's own ECS: their systems take `Query`, `Res`, `Commands` and messages, like the game's systems do.
- **Small standalone programs** that run in a sandbox: tools, simulations, puzzles, anything that computes.

Either way, Oxeon code is compiled to WebAssembly and runs in a sandbox. It can only do what its host allows. A program that loops forever runs out of fuel and stops, and one that asks for too much memory is refused. A mod that crashes is stopped while the game keeps running.

## Who this book is for

You don't need to know Rust. The book starts from your first program and introduces each part of the language with examples. If you do know Rust, you'll recognize almost everything. Skim the language chapters, and read [Differences from Rust](/book/differences-from-rust/) for what's missing or different.

If you're here to mod a game, the chapters on the language come first, because mods are written in it. Then [Modding Bevy games](/book/mods/) shows how a mod plugs into a game.

## How to read it

Read the chapters in order, or jump to the one you need. Every program in the book is compiled and run by Oxeon's test suite, and what it prints is checked against what the book shows. So the examples work, and they keep working as Oxeon changes.

Programs look like this, with their output after them. Press **Run** to compile and run one in your browser, in the same sandbox as `oxeon run`, with the clocks and an empty directory of its own in memory for `std::fs`. You can change the code first (Ctrl+Enter runs it), and **Reset** brings the book's version back:

```oxeon,program
fn main() {
    println!("Hello from the book!");
}
```

```text,output
Hello from the book!
```

Some examples show code that doesn't compile, to explain an error. The error follows them:

```oxeon,fail
fn main() {
    let x: i32 = true;
}
```

```text,error
error[E0308]: mismatched types: expected `i32`, found `bool`
```

You can try every example in the [playground](/play/) (mods), or with the `oxeon` command (programs), which the next chapter installs.

Oxeon is young. Some of Rust isn't there yet (see [Differences from Rust](/book/differences-from-rust/)). The book only uses what works today, and says so where something is planned.
