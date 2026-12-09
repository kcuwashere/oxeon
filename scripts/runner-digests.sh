#!/usr/bin/env bash
# Writes crates/oxeon-cli/runners.toml: the SHA-256 of each runner a run of
# the Runners workflow (.github/workflows/release-runners.yml) built. A
# release's pull request commits it (docs/RELEASING.md), so that `oxeon`
# carries the digests of its own version's runners.
#
#     scripts/runner-digests.sh <run-id>   # downloads that run's runners (gh)
#     scripts/runner-digests.sh <dir>      # runners already downloaded
#
# Each runner must be there, once, named `oxeon-standalone-<triple>[.exe]`,
# and say (in its marker) that it's for that triple's platform; all must be
# of one version, which the file records.
set -euo pipefail
cd "$(dirname "$0")/.."
from=${1:?usage: scripts/runner-digests.sh <run-id|dir>}

if [ -d "$from" ]; then
    dir=$from
else
    dir=$(mktemp -d)
    trap 'rm -rf "$dir"' EXIT
    gh run download "$from" --pattern 'runner-*' --dir "$dir"
fi

# The targets and their platforms, as oxeon_standalone::TARGETS has them.
targets="x86_64-unknown-linux-gnu x86_64-linux
aarch64-unknown-linux-gnu aarch64-linux
x86_64-apple-darwin x86_64-macos
aarch64-apple-darwin aarch64-macos
x86_64-pc-windows-msvc x86_64-windows"

version=
entries=
while read -r triple platform; do
    exe=
    case $triple in *windows*) exe=.exe ;; esac
    mapfile -t found < <(find "$dir" -type f -name "oxeon-standalone-$triple$exe")
    if [ "${#found[@]}" -ne 1 ]; then
        echo "error: ${#found[@]} files named oxeon-standalone-$triple$exe in $dir, not 1" >&2
        exit 1
    fi
    file=${found[0]}
    marker=$(grep -aoE 'OXEON-STANDALONE-RUNNER v[^ ]+ format [0-9]+ for [a-z0-9_]+-[a-z]+' "$file" | head -n1 || true)
    if [ -z "$marker" ]; then
        echo "error: $file isn't an oxeon-standalone runner" >&2
        exit 1
    fi
    if [ "${marker##* for }" != "$platform" ]; then
        echo "error: $file says \"$marker\", not for $platform" >&2
        exit 1
    fi
    v=${marker#OXEON-STANDALONE-RUNNER v}
    v=${v%% *}
    if [ -n "$version" ] && [ "$v" != "$version" ]; then
        echo "error: $file is oxeon-standalone $v, the others $version" >&2
        exit 1
    fi
    version=$v
    sum=$(sha256sum "$file" | cut -d' ' -f1)
    entries+="\"$triple\" = \"$sum\""$'\n'
done <<<"$targets"

out=crates/oxeon-cli/runners.toml
{
    cat <<'EOF'
# The SHA-256 of each runner (`oxeon-standalone`, built with the `runner`
# profile) released with this version of oxeon, by target; `[game-sha256]`,
# those of `oxeon-game`, which games are put on. `oxeon build --target`
# refuses a downloaded runner whose digest differs: a release's files can
# be replaced, but a published crate can't.
#
# Written by scripts/runner-digests.sh from a run of the Runners workflow
# (.github/workflows/release-runners.yml), in a release's pull request.
# (The workflow doesn't build `oxeon-game` yet: its table stays empty.)
EOF
    echo "version = \"$version\""
    echo
    echo "[sha256]"
    printf '%s' "$entries"
    echo
    echo "[game-sha256]"
} >"$out"
echo "wrote $out: the digests of oxeon-standalone $version's 5 runners"
