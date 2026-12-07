#!/usr/bin/env bash
# examples/programs' wc and grep, built by `oxeon build --target` on one
# machine and run on another's platform (the Runners workflow,
# .github/workflows/release-runners.yml).
#
#     scripts/cross-built.sh build <oxeon> <runners-dir> <out-dir> <triple>...
#     scripts/cross-built.sh run <dir> [exe-suffix]
#
# `build` puts each program in a package of its own (with its example's
# `[sandbox]`) and builds it for each <triple> on
# <runners-dir>/oxeon-standalone-<triple>[.exe], into
# <out-dir>/<triple>/<program>/, next to a copy of its data/.
#
# `run` runs what <dir> (one triple's) holds and checks what each program
# prints and its exit status: crates/oxeon-cli/tests/programs.rs's
# expected output, which rustc's builds give.
set -uo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
usage="usage: scripts/cross-built.sh build <oxeon> <runners-dir> <out-dir> <triple>... | run <dir> [exe-suffix]"

suffix() {
    case $1 in *windows*) echo .exe ;; *) echo ;; esac
}

# The absolute path of $1, which exists.
abs() {
    (cd "$(dirname "$1")" && echo "$PWD/$(basename "$1")")
}

build() {
    local oxeon runners out
    oxeon=$(abs "$1") runners=$(abs "$2")
    mkdir -p "$3"
    out=$(abs "$3")
    shift 3
    local work triple program exe
    work=$(mktemp -d)
    for program in wc grep; do
        mkdir -p "$work/$program/src"
        { printf '[package]\nname = "%s"\n\n' "$program"; cat "$root/examples/programs/$program/Oxeon.toml"; } >"$work/$program/Oxeon.toml"
        cp "$root/examples/programs/$program/$program.ox" "$work/$program/src/main.ox"
    done
    for triple in "$@"; do
        exe=$(suffix "$triple")
        for program in wc grep; do
            (cd "$work/$program" && "$oxeon" build --target "$triple" --runner "$runners/oxeon-standalone-$triple$exe") || exit 1
            mkdir -p "$out/$triple/$program"
            cp "$work/$program/target/$triple/$program$exe" "$out/$triple/$program/"
            cp -R "$root/examples/programs/$program/data" "$out/$triple/$program/"
        done
    done
    rm -rf "$work"
}

failed=0

# check <dir> <exe> <program> <stdin> <status> <stdout> [args...]
check() {
    local dir=$1 exe=$2 program=$3 stdin=$4 status=$5 want=$6
    shift 6
    local got code
    chmod +x "$dir/$program/$program$exe"
    got=$(cd "$dir/$program" && printf '%s' "$stdin" | "./$program$exe" "$@"; echo "status $?")
    code=${got##*status }
    got=${got%status *}
    if [ "$code" != "$status" ] || [ "$got" != "$want" ]; then
        echo "FAIL: $program $*: exit status $code (want $status), printed:" >&2
        printf '%s' "$got" >&2
        echo "--- wanted:" >&2
        printf '%s' "$want" >&2
        failed=1
    else
        echo "ok: $program $*"
    fi
}

run() {
    local dir=$1 exe=${2:-}
    check "$dir" "$exe" wc "" 0 "      4      13      71 data/poem.txt
      4       6      28 data/list.txt
      8      19      99 total
" data/poem.txt data/list.txt
    check "$dir" "$exe" wc $'a b c\nd\n' 0 "      2       4       8
"
    check "$dir" "$exe" wc "" 1 "" data/missing.txt
    check "$dir" "$exe" grep "" 0 "data/fox.txt:1:The quick brown fox
data/notes/old/archive.txt:2:foxes and hounds
data/notes/today.md:1:A fox, again.
" fox data
    exit $failed
}

case ${1:-} in
build)
    [ $# -ge 5 ] || { echo "$usage" >&2; exit 2; }
    shift
    build "$@"
    ;;
run)
    [ $# -ge 2 ] || { echo "$usage" >&2; exit 2; }
    shift
    run "$@"
    ;;
*)
    echo "$usage" >&2
    exit 2
    ;;
esac
