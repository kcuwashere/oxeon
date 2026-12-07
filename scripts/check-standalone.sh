#!/usr/bin/env bash
# `oxeon-standalone`, the runner `oxeon build` puts programs on, stays
# without the compiler: none of the compiler's crates are among its
# dependencies.
#
#     scripts/check-standalone.sh          # its dependencies
#     scripts/check-standalone.sh size     # and its release build's size
set -eu
cd "$(dirname "$0")/.."

compiler='^(oxeon-compiler|cranelift-codegen|wasmtime-internal-cranelift) '
tree=$(cargo tree --locked -p oxeon-standalone -e normal --prefix none)
found=$(grep -E "$compiler" <<<"$tree" | sort -u || true)
if [ -n "$found" ]; then
    echo "error: oxeon-standalone depends on the compiler:" >&2
    echo "$found" >&2
    exit 1
fi

if [ "${1:-}" = "size" ]; then
    # Built by itself, so other packages' features don't add the compiler,
    # with the profile released runners are built with (`runner`).
    cargo build --locked --profile runner -p oxeon-standalone
    exe=${CARGO_TARGET_DIR:-target}/runner/oxeon-standalone
    size=$(wc -c <"$exe")
    echo "oxeon-standalone: $size bytes"
    # About 4.2 MB on Linux (10.8 MB with `release`'s settings), TLS
    # (rustls, aws-lc-rs) included: the budget leaves room, not a compiler.
    if [ "$size" -gt 5500000 ]; then
        echo "error: oxeon-standalone is over 5.5 MB" >&2
        exit 1
    fi
fi
