# `library/std/std.ox`: a map

Facts only; a PR that changes this file's layout keeps this file current. Regenerate the table with `grep -nE '^    pub mod ' crates/oxeon-types/library/std/std.ox`.

- Files: `std.ox` (hand-written, ~9700 lines), `atomic.gen.ox` and `rand.gen.ox` (from `src/prelude/generate.rs`; `scripts/gen-library.sh`). Intrinsics are declared at the top (`__hash`, `__key_eq`, `__key_cmp`, ...); WASI imports are in `core/types.ox` (`__wasi_*`), used here.
- `pub mod std` (l.17) holds the modules below, then `core` (~9346), `alloc` (~9351), `native_tls` (~9366), `crossterm` (~9678) as paths for other crates.
- Modules and starting lines: `fmt` 19, `collections` 322, `f32` 2392, `f64` 2430, `array` 2472, `option` 2480, `result` 2490, `vec` 2494, `slice` 2502, `string` 2506, `boxed` 2510, `borrow` 2514, `iter` 2634, `ops` 2639, `marker` 2649, `mem` 2659, `hint` 2694, `ptr` 2703, `str` 2723, `char` 2738, `num` 2748, `convert` 2753, `error` 2764, `any` 2984, `panic` 3038, `io` 3238, `cell` 3842, `rc` 4086, `sync` 4318, `fs` 5698, `ffi` 6210, `path` 6360, `env` 6796, `net` 6900, `time` 7735, `thread` 8057, `process` 8395, `cmp` 9146, `terminal` 9679 (`crossterm::terminal`).
- Recipes: add a std item: write it here, flip its row in `crates/oxeon-compiler/tests/std_survey.tsv`, add a test in `crates/oxeon-compiler/tests/`; library bodies are checked only when used (`check/lazy.rs`), so a bug shows only when a program calls it. An OS item mods must be refused: the host table (`oxeon-host`) and the mods rules in `docs/PROGRAMS.md`.
