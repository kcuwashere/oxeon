---
name: probe-gap
description: Find and fix what Oxeon doesn't do like Rust, with probe programs. Use when picking roadmap work for standalone programs, when a program behaves differently under oxeon than rustc, or when asked to find gaps.
---

# Probing for gaps and fixing them

1. **Write probes.** Small, everyday Rust programs (40–120 lines) of the kind `docs/PROGRAMS.md` aims at, each printing what it computes. Valid Rust first: `rustc --edition 2024` must accept it. Put them in the scratchpad, not the repository.
2. **Run them.** `scripts/probe.sh <program.rs> <path to oxeon>` prints `SAME`, or the diff (exit 1). Build `oxeon` once per worktree: `cargo build -p oxeon-cli` with that worktree's `CARGO_TARGET_DIR`.
   For a whole directory: `scripts/gap-hunt.sh [dir] [oxeon]` (default `~/oxeon-wt/probes`) runs every `*.rs` through `probe.sh` in parallel (`JOBS`, pinned to `OXEON_CPUS`) and prints only the probes that differ, with a short diff, and a count. Output and exit status are compared.
3. **Shrink each failure** to the smallest program that still differs. A compile error names the stage: `oxeon check <file>`; `OXEON_DEBUG_SKIPS=1` says why a function wasn't compiled; `oxeon mir <file>` and `oxeon build <file> --wat` show the lowering.
4. **Find the stage at fault**, from the pipeline: `syntax` (parse, desugar) → `types` (`resolve.rs`, `check/<concern>.rs`) → `mir` (`build/<construct>.rs`, `borrowck.rs`, `drops.rs`) → `codegen` → `runtime`. A missing `std` item is usually library source in `crates/oxeon-types/library/` or `src/prelude/generate.rs` (then `scripts/gen-library.sh`).
5. **Test first.** Add the shrunk program as a test next to the closest one (`crates/oxeon-compiler/tests/<area>.rs`, `program_fixes.rs` for mixed finds) and see it fail. Then fix it, and see it pass.
6. **Group fixes** found by the same probes into one branch (at most three open branches), and finish with the `feature-pr` skill. List in the roadmap what a probe found but the branch doesn't fix.

Only claim what a test or a probe showed. Rust that `rustc` rejects isn't a gap.
