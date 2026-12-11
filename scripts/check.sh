#!/usr/bin/env bash
# Everything CI checks, before a pull request: formatting, clippy (native and
# wasm32), the tests (native and, with wasm-bindgen-test-runner installed, in
# a JavaScript engine), the host extensions in `extensions/` (each a crate
# of its own), the editor (`editor/`), and the website being up to date. Prints one line per
# step, and the output of a step that fails.
#
#     scripts/check.sh            # all of it
#     scripts/check.sh fast       # formatting, clippy and the tests, natively
#     scripts/check.sh changed    # as fast, with the tests of the packages the
#                                 # branch changed and of those depending on them
#
# OXEON_CPUS=2,3,5-23 runs the builds on those CPUs only (`taskset`), and
# OXEON_JOBS=6 limits how many run at once.
set -u
cd "$(dirname "$0")/.."

pin=()
if [ -n "${OXEON_CPUS:-}" ] && command -v taskset >/dev/null; then
    pin=(taskset -c "$OXEON_CPUS")
fi
jobs=()
threads=()
if [ -n "${OXEON_JOBS:-}" ]; then
    jobs=(-j "$OXEON_JOBS")
    threads=(-- --test-threads="$OXEON_JOBS")
fi

log=$(mktemp)
failed=0
step() {
    local name=$1
    shift
    local start=$SECONDS
    if "$@" >"$log" 2>&1; then
        printf 'ok    %-40s %4ss\n' "$name" $((SECONDS - start))
    else
        printf 'FAIL  %-40s %4ss\n' "$name" $((SECONDS - start))
        # The failures, without the compiler's own crash noise.
        grep -v -e 'librustc_driver' -e 'libc.so' "$log" | grep -E -A12 \
            -e '^(error|warning)(\[|:)' -e 'panicked at' -e '^test .* FAILED' \
            -e '^failures:' -e 'differ' -e '^Diff in' | head -80
        failed=1
    fi
}

step "fmt" cargo fmt --all --check
step "runner without the compiler" scripts/check-standalone.sh
step "clippy" "${pin[@]}" cargo clippy --workspace --all-targets "${jobs[@]}" -- -D warnings
# The example games `oxeon`'s tests run (`cargo run --example`, with
# `oxeon`'s own features): built first, not inside a test holding Cargo's lock.
step "examples" "${pin[@]}" cargo build -p oxeon --examples "${jobs[@]}"
# `cargo test`'s binaries, several at once (scripts/test.py).
only=()
[ "${1:-}" = changed ] && only=(--changed)
step "tests" "${pin[@]}" python3 scripts/test.py "${only[@]}" --workspace "${jobs[@]}" "${threads[@]}"
# The tests write the bindings an editor reads; they're checked in.
git checkout -q crates/oxeon/examples/assets/oxeon-bindings.ox 2>/dev/null
# Host extensions outside the workspace, each with its own lock file.
for manifest in extensions/*/Cargo.toml; do
    ext=$(basename "$(dirname "$manifest")")
    step "extension $ext: fmt" cargo fmt --manifest-path "$manifest" --check
    step "extension $ext: clippy" "${pin[@]}" cargo clippy --manifest-path "$manifest" \
        --all-targets --locked "${jobs[@]}" -- -D warnings
    step "extension $ext: tests" "${pin[@]}" cargo test --manifest-path "$manifest" --locked \
        "${jobs[@]}" "${threads[@]}"
done

# The plugin as `oxeon-game` builds it: a game's own module reaching the
# operating system (`os`), which no workspace crate turns on.
step "clippy (plugin for games)" "${pin[@]}" cargo clippy -p oxeon --features os \
    --all-targets "${jobs[@]}" -- -D warnings
step "clippy (plugin without the compiler)" "${pin[@]}" cargo clippy -p oxeon \
    --no-default-features --features os --lib "${jobs[@]}" -- -D warnings
# The game runner, outside the workspace (Bevy's window and renderer), with
# a build folder of its own; then `oxeon run` on it, headless.
game=crates/oxeon-game/Cargo.toml
game_dir="${CARGO_TARGET_DIR:-$PWD/target}/game"
step "game runner: fmt" cargo fmt --manifest-path "$game" --check
step "game runner: clippy" "${pin[@]}" cargo clippy --manifest-path "$game" --target-dir "$game_dir" \
    --all-targets --locked "${jobs[@]}" -- -D warnings
# Its harness alone, as a game's Rust build has it; and that build of
# `dodge`, in the same build folder (its Bevy the runner's).
step "game harness: clippy" "${pin[@]}" cargo clippy --manifest-path "$game" --target-dir "$game_dir" \
    --no-default-features --all-targets --locked "${jobs[@]}" -- -D warnings
dodge=examples/programs/dodge/Cargo.toml
step "dodge (Rust build): fmt" cargo fmt --manifest-path "$dodge" --check
step "dodge (Rust build): clippy" "${pin[@]}" cargo clippy --manifest-path "$dodge" --target-dir "$game_dir" \
    --locked "${jobs[@]}" -- -D warnings
step "game runner: tests" "${pin[@]}" cargo test --manifest-path "$game" --target-dir "$game_dir" \
    --locked "${jobs[@]}" "${threads[@]}"
# As it's released, without the compiler (the tests' build has it, for
# their games): what `oxeon run` and `oxeon build` use below.
step "game runner without the compiler" scripts/check-game-runner.sh
step "game runner: build" "${pin[@]}" cargo build --manifest-path "$game" --target-dir "$game_dir" \
    --locked "${jobs[@]}"
step "oxeon run and build for games" env OXEON_GAME_RUNNER="$game_dir/debug/oxeon-game$(
    [ "${OS:-}" = Windows_NT ] && echo .exe)" \
    "${pin[@]}" cargo test -p oxeon-cli --test games "${jobs[@]}" "${threads[@]}"

# The editor, a workspace of its own with a build folder of its own: in
# full runs, and in the others when the branch (or the worktree) changes it
# or the game its tests run (dodge, on `oxeon-game`'s harness), or the
# package format it reads plugins' grants with (`oxeon-package`), or the
# mods' plugin its app runs plugins on (`oxeon`), or the compiler and
# runtime its app builds and runs them with.
editor=editor/Cargo.toml
editor_dir="${CARGO_TARGET_DIR:-$PWD/target}/editor"
if { [ "${1:-}" != fast ] && [ "${1:-}" != changed ]; } ||
    git diff --name-only "$(git merge-base origin/main HEAD 2>/dev/null || echo HEAD)" -- editor \
    examples/programs/dodge crates/oxeon-game crates/oxeon-package crates/oxeon crates/oxeon-compiler \
    crates/oxeon-types crates/oxeon-mir crates/oxeon-codegen crates/oxeon-runtime crates/oxeon-host \
    crates/oxeon-syntax | grep -q . ||
    git ls-files --others --exclude-standard editor | grep -q .; then
    step "editor: fmt" cargo fmt --manifest-path "$editor" --all --check
    step "editor: clippy" "${pin[@]}" cargo clippy --manifest-path "$editor" --target-dir "$editor_dir" \
        --workspace --all-targets --locked "${jobs[@]}" -- -D warnings
    step "editor: tests" "${pin[@]}" cargo test --manifest-path "$editor" --target-dir "$editor_dir" \
        --workspace --locked "${jobs[@]}" "${threads[@]}"
fi

if [ "${1:-}" != fast ] && [ "${1:-}" != changed ]; then
    step "clippy (wasm32)" "${pin[@]}" cargo clippy --target wasm32-unknown-unknown \
        -p oxeon-runtime -p oxeon -p oxeon-lsp --all-targets "${jobs[@]}" -- -D warnings
    if command -v wasm-bindgen-test-runner >/dev/null; then
        step "tests (wasm32)" env CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
            "${pin[@]}" cargo test --target wasm32-unknown-unknown -p oxeon-runtime -p oxeon-compiler --lib
    fi
    step "website" python3 scripts/build-website.py
    step "website versions" python3 scripts/check-website-versions.py
    # As CI's website-versions job does: the pages must minify.
    site=$(mktemp -d)
    step "website minify" python3 scripts/minify-website.py "$site"
    rm -rf "$site"
    step "website (committed files)" python3 scripts/build-website.py --check
fi

rm -f "$log"
exit $failed
