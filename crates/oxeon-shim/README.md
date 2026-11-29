# oxeon-shim

The Oxeon mod API, implemented natively in Rust.

Oxeon is a subset of Rust. A mod that sticks to that subset and imports only from `oxeon_shim::prelude` also compiles as a native Bevy plugin. That's useful for debugging it with Rust's tools, for benchmarking it, and for moving a mod into the game itself.

The prelude grows along with Oxeon's own, so both always expose the same names.

Part of [Oxeon](https://oxeon.dev), a Rust-like language for modding Bevy games. Licensed under MIT or Apache-2.0, at your option.
