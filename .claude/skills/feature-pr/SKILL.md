---
name: feature-pr
description: Checklist for finishing an Oxeon pull request that adds or changes a feature (language, std, CLI, programs, mods). Use before committing such a change and before opening its pull request, so CI's roadmap, website, example and std-survey checks pass the first time.
---

# Finishing a feature pull request

Work through these in order; skip a step only when it clearly doesn't apply. CLAUDE.md states each rule and its reason; this list is the order of the steps.

1. **Tests.** Add a test next to the closest existing one: language and `std` behaviour in `crates/oxeon-compiler/tests/<area>.rs`, CLI and executables in `crates/oxeon-cli/tests/`, mods in `crates/oxeon/tests/`. A program-level feature is best shown in a reference program under `examples/programs/` (compared with `rustc` by `crates/oxeon-cli/tests/programs.rs`).
2. **Std survey.** If a use listed in `crates/oxeon-compiler/tests/std_survey.tsv` now works, mark it `ok` (`tests/std_coverage.rs` fails otherwise). Add a row for an everyday use the change makes work that isn't listed.
3. **Examples.** Update the `works` text of examples that use the feature in `website/content/examples/<name>.toml` ("Keep the examples honest" in CLAUDE.md; `oxeon check <file>` lists what doesn't compile).
4. **Roadmap.** Update `docs/ROADMAP.md` as "Keep the roadmap current" in CLAUDE.md says. Also update the "Where things stand" section of the plan the work belongs to (`docs/PROGRAMS.md`, `STD.md`, `THREADS.md`, `MEMORY.md`, `ARCHITECTURE.md`).
5. **Docs and changelog.** User-visible changes go into `website/content/docs/` and the book (`website/content/book/`), with a changelog file as "Before a pull request" in CLAUDE.md says.
6. **Generated files.** `scripts/gen-library.sh` if `crates/oxeon-types/src/prelude/generate.rs` changed, and commit what it writes.
7. **Check.** `scripts/check.sh` as "Before a pull request" in CLAUDE.md says; `scripts/check.sh changed` or `fast` while iterating.

## Self-review before the PR

Bugs reviews found (2026-12-09); look for each in your diff:

- Unsizing and coercions only where rustc allows them (a `?Sized` tail parameter); no user impls of internal lang traits.
- Layouts agree between the sized and the unsized view of a type.
- A written `impl Copy` checks its fields (E0204).
- Every refusal rustc makes has a negative test with rustc's error code.
- Spawned child processes are killed on every error path (a guard that kills on drop).
- Exit codes that don't fit a `u8` become failures.
- Files the host writes refuse symlinks (`create_new`).
- Tests cover the `&T` and the `T` forms of an API.
