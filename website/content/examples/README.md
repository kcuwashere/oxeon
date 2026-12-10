# Example pages

One `<slug>.toml` per page of oxeon.dev/examples/, read by `scripts/build-website.py`
and `crates/oxeon-cli/tests/website_examples.rs`. `order` (a number, ascending) is the
page's place in the index. A new example is a new file, so pull requests that add or
edit different examples don't conflict.

`status`:

- `works`: everything shown compiles and runs today.
- `partial`: some of it does; `works` says which.
- `planned`: shows the intended design; little or none compiles yet.

Keep `works` honest: check with `oxeon build <file>`, which prints a note for every
function it can't compile yet.
