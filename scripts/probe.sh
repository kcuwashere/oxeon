#!/usr/bin/env bash
# Runs a Rust program with rustc and with oxeon and compares what they print.
# Prints "SAME", or the diff (and exits 1). The exit status of each is compared too.
#
#     scripts/probe.sh <program.rs> [oxeon binary] [-- args...]
#
# The program is copied to <program>.ox beside it; rustc builds with
# --edition 2024 -O. OXEON_CPUS=2,3,5-23 pins oxeon to those CPUs.
set -uo pipefail
src=${1:?usage: scripts/probe.sh <program.rs> [oxeon binary]}
oxeon=${2:-oxeon}
shift $(( $# >= 2 ? 2 : 1 ))
[ "${1:-}" = "--" ] && shift
base=$(cd "$(dirname "$src")" && pwd)/$(basename "${src%.rs}")
pin=()
if [ -n "${OXEON_CPUS:-}" ] && command -v taskset >/dev/null; then
    pin=(taskset -c "$OXEON_CPUS")
fi
if ! rustc --edition 2024 -O "$src" -o "$base.rustc" 2> "$base.rustc.err"; then
    echo "rustc refused it:"
    grep -E '^error' -A6 "$base.rustc.err" | head -30
    exit 2
fi
"$base.rustc" "$@" > "$base.want" 2>&1
echo "[exit status: $?]" >> "$base.want"
cp "$src" "$base.ox"
"${pin[@]}" "$oxeon" run "$base.ox" -- "$@" > "$base.got" 2>&1
echo "[exit status: $?]" >> "$base.got"
if diff "$base.want" "$base.got" > "$base.diff"; then
    echo SAME
else
    head -40 "$base.diff"
    exit 1
fi
