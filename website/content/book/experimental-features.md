# Experimental features

> Opting into parts of Oxeon, or of a game's API, whose design may still change.

Some parts of Oxeon, and of the APIs games give their mods, are **experimental**. They work, but their design may still change, so code has to ask for each one by name. That way nothing comes to depend on an experimental part by accident, and when one changes, you know which code to look at.

## Asking for a feature

There are three ways to enable a feature. Choose the one that matches how long you want it:

- In the code, for a crate: `#![feature(name)]` at the top of `src/main.ox` or `src/lib.ox` (or of a mod's file). Several go in one list: `#![feature(a, b)]`.
- In `Oxeon.toml`, for a package: `experimental = ["name"]` under `[package]`.
- On the command line, for one command: `oxeon run --experimental name` (also `check` and `build`).

```toml
[package]
name = "starship"
experimental = ["warp"]
```

## When a feature is missing

Using an experimental item without its feature is error E0658. The error names the feature and how to enable it:

```text
error[E0658]: use of unstable `warp` (feature `warp`): its range may change
 --> src/main.ox:4:5
  |
4 |     warp(2.0);
  |     ^^^^
  |
  = help: it's experimental: enable it with `#![feature(warp)]` at the top of the crate's root file, `experimental = ["warp"]` in `[package]` in Oxeon.toml, or `--experimental warp`
```

Enabling a feature that doesn't exist is error E0635, which lists the ones that do. `#![feature(..)]` anywhere but the top of a crate's root file is an error too, because a feature applies to a whole crate.

## Which features exist

Oxeon's own language has no experimental features at the moment. New parts of the language will start out as features, and the [reference](/docs/latest/experimental-features/) lists them.

Games are the other source. A game can mark parts of the Oxeon code it gives its mods with `#[unstable(feature = "..", reason = "..")]`. Its documentation says what the features are, and the language server completes their names in `Oxeon.toml` and `#![feature(..)]`.

## Summary

- Experimental items need their feature, from `#![feature(..)]`, `experimental = [..]` or `--experimental`.
- Without it, the code doesn't compile (E0658), and the error says how to fix that.
