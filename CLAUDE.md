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

`website/content/examples.toml` says what each example shows and what works. When a feature lands, update the examples that use it, and their `works` text, in the same pull request. `oxeon build <file>` prints a note for every function that doesn't compile yet.

## Before a pull request

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Commit `Cargo.lock` (and `playground/Cargo.lock`) when dependencies change.
- Update the docs, the book and `website/content/docs/changelog.md` (under "Unreleased") for user-visible changes.
