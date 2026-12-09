---
name: feature-pr
description: Checklist for finishing an Oxeon pull request that adds or changes a feature (language, std, CLI, programs, mods). Use before committing such a change and before opening its pull request, so CI's roadmap, website, example and std-survey checks pass the first time.
---

# Finishing a feature pull request

Work through these in order; skip a step only when it clearly doesn't apply. CLAUDE.md has the reasons behind each.

1. **Tests.** Add a test next to the closest existing one: language and `std` behaviour in `crates/oxeon-compiler/tests/<area>.rs`, CLI and executables in `crates/oxeon-cli/tests/`, mods in `crates/oxeon/tests/`. A program-level feature is best shown in a reference program under `examples/programs/` (compared with `rustc` by `crates/oxeon-cli/tests/programs.rs`).
2. **Std survey.** If a use listed in `crates/oxeon-compiler/tests/std_survey.tsv` now works, mark it `ok` (`tests/std_coverage.rs` fails otherwise). Add a row for an everyday use the change makes work that isn't listed.
3. **Examples.** In `website/content/examples.toml`, update the `works` text of examples that use the feature; an example marked `partial` names, in backticks, each function that still doesn't compile (`oxeon check <file>` lists them).
4. **Roadmap.** In `docs/ROADMAP.md`, check off what's finished (`- [x]`), reword a partly finished item so the open rest stays, add planned work that isn't listed, keep open items in planned order. Also update the "Where things stand" section of the plan the work belongs to (`docs/PROGRAMS.md`, `STD.md`, `THREADS.md`, `MEMORY.md`, `ARCHITECTURE.md`).
5. **Docs.** User-visible changes go into `website/content/docs/` and the book (`website/content/book/`).
6. **Changelog.** A new file `website/content/docs/changes/<topic>.md` with one or more `- ` lines (the website orders them by commit).
7. **Generated files.** `scripts/gen-library.sh` if `crates/oxeon-types/src/prelude/generate.rs` changed, and commit what it writes. The website's pages aren't committed; `scripts/check.sh` builds them, which catches a broken roadmap or example.
8. **Check.** `scripts/check.sh` (or `scripts/check.sh changed` / `fast` while iterating) prints only failures. Commit `Cargo.lock` if dependencies changed.

