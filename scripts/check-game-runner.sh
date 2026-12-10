#!/usr/bin/env bash
# `oxeon-game`, the runner games are put on, stays without Wasmtime's
# compiler (Cranelift): a game's module comes to it compiled ahead of time,
# from `oxeon run` and `oxeon build`. (`oxeon-compiler` is among its
# dependencies for the modules' metadata and layouts; the plugin doesn't
# call its compiler without the `compiler` feature, so the linker leaves
# that out, which the size shows.)
#
#     scripts/check-game-runner.sh          # its dependencies
#     scripts/check-game-runner.sh size     # and its release build's size
set -eu
cd "$(dirname "$0")/.."
manifest=crates/oxeon-game/Cargo.toml

compiler='^(cranelift-codegen|wasmtime-internal-cranelift) '
tree=$(cargo tree --locked --manifest-path "$manifest" -e normal --prefix none)
found=$(grep -E "$compiler" <<<"$tree" | sort -u || true)
if [ -n "$found" ]; then
    echo "error: oxeon-game depends on Wasmtime's compiler:" >&2
    echo "$found" >&2
    exit 1
fi

if [ "${1:-}" = "size" ]; then
    # With the profile released runners are built with (`runner`).
    dir=${CARGO_TARGET_DIR:-$PWD/target}/game
    cargo build --locked --profile runner --manifest-path "$manifest" --target-dir "$dir"
    exe=$dir/runner/oxeon-game
    size=$(wc -c <"$exe")
    echo "oxeon-game: $size bytes"
    # 43.2 MB on Linux with Bevy UI (39.5 MB before it, 51.7 MB with the
    # compiler): the budget leaves room, not a compiler.
    if [ "$size" -gt 45000000 ]; then
        echo "error: oxeon-game is over 45 MB" >&2
        exit 1
    fi
fi
