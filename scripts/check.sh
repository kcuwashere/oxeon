#!/usr/bin/env bash
# Everything CI checks, before a pull request: formatting, clippy (native and
# wasm32), the tests (native and, with wasm-bindgen-test-runner installed, in
# a JavaScript engine), and the website being up to date. Prints one line per
# step, and the output of a step that fails.
#
#     scripts/check.sh            # all of it
#     scripts/check.sh fast       # formatting, clippy and the tests, natively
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
    if "$@" >"$log" 2>&1; then
        echo "ok    $name"
    else
        echo "FAIL  $name"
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
step "tests" "${pin[@]}" cargo test --workspace "${jobs[@]}" "${threads[@]}"
# The tests write the bindings an editor reads; they're checked in.
git checkout -q crates/oxeon/examples/assets/oxeon-bindings.ox 2>/dev/null

if [ "${1:-}" != "fast" ]; then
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
    if [ -n "$(git status --porcelain website)" ]; then
        echo "note  the website changed: commit it"
    fi
fi

rm -f "$log"
exit $failed
