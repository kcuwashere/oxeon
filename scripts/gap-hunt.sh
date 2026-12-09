#!/usr/bin/env bash
# Runs every *.rs probe under a directory through scripts/probe.sh and prints only
# the ones where oxeon's output or exit status differs from rustc's, each with a
# short diff, then a count.
#
#     scripts/gap-hunt.sh [dir] [oxeon binary]      (dir defaults to ~/oxeon-wt/probes)
#
# Environment: JOBS (parallel probes, default 6), OXEON_CPUS (default 2,3,5-23, the
# usable cores of this machine; "" for no pinning). Probes rustc refuses are counted
# separately, not as gaps. Artifacts (<probe>.want/.got/.diff) stay beside each probe.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dir=${1:-$HOME/oxeon-wt/probes}
oxeon=${2:-oxeon}
export OXEON_CPUS=${OXEON_CPUS-2,3,5-23}
jobs=${JOBS:-6}
[ -d "$dir" ] || { echo "no such directory: $dir" >&2; exit 2; }
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

one() { # probe.rs
  local src=$1 here=$2 oxeon=$3 out=$4
  local id; id=$(echo "$src" | tr '/' '_')
  local pin=()
  [ -n "${OXEON_CPUS:-}" ] && command -v taskset >/dev/null && pin=(taskset -c "$OXEON_CPUS")
  local text
  text=$(timeout 300 "${pin[@]}" "$here/probe.sh" "$src" "$oxeon" 2>&1); local rc=$?
  case $rc in
    0) ;;
    2) echo "$src" > "$out/$id.refused" ;;
    *) { echo "== $src"; echo "$text" | head -10; } > "$out/$id.differs" ;;
  esac
}
export -f one
find "$dir" -name '*.rs' -not -path '*/target/*' | sort \
  | xargs -r -P "$jobs" -I{} bash -c 'one "$@"' _ {} "$here" "$oxeon" "$out"

shopt -s nullglob
differs=("$out"/*.differs); refused=("$out"/*.refused)
total=$(find "$dir" -name '*.rs' -not -path '*/target/*' | wc -l)
for f in "${differs[@]}"; do cat "$f"; done
echo "$total probes: ${#differs[@]} differ, ${#refused[@]} refused by rustc, $((total - ${#differs[@]} - ${#refused[@]})) same"
[ "${#differs[@]}" = 0 ]
