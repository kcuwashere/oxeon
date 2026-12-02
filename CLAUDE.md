# Working on Oxeon

Rules for changes to this repository, for people and coding agents alike.

## Keep the roadmap current

`docs/ROADMAP.md` is the source of the roadmap on oxeon.dev's home page. In the pull request that does the work:

- Check off the items it finishes (`- [x]`), and reword an item it finishes only in part so the open rest stays listed.
- Add an item for planned work that isn't listed, in the milestone it belongs to.
- Keep each milestone's open items in the order they're planned: the home page shows the first one as "next".
- Keep the one-line `>` summary under each milestone heading; the site build fails without it.

## Regenerate the website

Pages under `website/` are generated from `website/content/`, `docs/ROADMAP.md` (the home page's roadmap) and the examples. After changing any of them, run `python3 scripts/build-website.py` and commit the result; CI's `website-versions` check fails when they're out of date. Don't edit generated pages by hand.

## Keep the examples honest

`website/content/examples.toml` says what each example shows and what works. When a feature lands, update the examples that use it, and their `works` text, in the same pull request. `oxeon check <file>` prints a note for every function that doesn't compile yet. Tests enforce it:

- `crates/oxeon-cli/tests/website_examples.rs`: an example marked `works` compiles with nothing left out, and one marked `partial` names (in backticks) each function that doesn't compile yet.
- `crates/oxeon-compiler/tests/std_survey.tsv` lists everyday uses of Rust's `std` and whether each works (`ok` or `missing`). `tests/std_coverage.rs` fails when one marked `missing` starts working: mark it `ok`, then rebuild the website, whose standard library page shows the table.
- Every mod shown runs in a game: a mod in `crates/oxeon/examples/assets/mods/<name>.ox` needs `crates/oxeon/examples/<name>.rs`, the Bevy app that loads it (shown in the mod's Rust tab), and `crates/oxeon/tests/examples.rs` runs each one. A mod elsewhere names its game with `game = ".."` in `examples.toml`.

## Before a pull request

- `scripts/check.sh` (formatting, clippy for native and wasm32, the tests, the website); `scripts/check.sh fast` while working. It prints only what fails.
- Bring a branch up to date with `scripts/update-branch.sh [branch] [--push]`.
- Debugging: `OXEON_DEBUG_SKIPS=1` (why a function wasn't compiled, the library's included), `oxeon mir <file>`, `oxeon build <file> --wat`.
- Commit `Cargo.lock` (and `playground/Cargo.lock`) when dependencies change.
- Update the docs and the book for user-visible changes, and add a changelog entry as a file of its own in `website/content/docs/changes/` (`<pr>-<topic>.md`, one or more `- ` lines): the build puts them under "Unreleased", so pull requests don't conflict over the changelog.
