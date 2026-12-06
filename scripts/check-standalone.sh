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
    # Built by itself, so other packages' features don't add the compiler.
    cargo build --locked --release -p oxeon-standalone
    exe=target/release/oxeon-standalone
    size=$(wc -c <"$exe")
    echo "oxeon-standalone: $size bytes"
    # About 10.6 MB on Linux, 4.3 MB of it TLS (rustls, aws-lc-rs): the
    # budget leaves room, not a compiler.
    if [ "$size" -gt 12000000 ]; then
        echo "error: oxeon-standalone is over 12 MB" >&2
        exit 1
    fi
fi
