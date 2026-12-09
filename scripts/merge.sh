#!/usr/bin/env bash
# Merges a pull request: now when every check has passed, otherwise by
# turning on GitHub's auto-merge, which merges once the required checks
# pass. Refuses when the branch's roadmap lists an item twice or a check
# has failed. Cleans up after a merge (scripts/tidy.sh).
#
#     scripts/merge.sh <pr-number> [--wait]
#
# --wait stays until the pull request is merged, then cleans up.
set -euo pipefail
cd "$(dirname "$0")/.."
pr=${1:?usage: scripts/merge.sh <pr-number> [--wait]}
wait=0
[ "${2:-}" = "--wait" ] && wait=1

# gh now and then fails with HTTP 401 for a minute: try again.
retry() {
    local i
    for i in 1 2 3 4 5; do
        "$@" && return 0
        sleep $((i * 15))
    done
    return 1
}

branch=$(retry scripts/gh-q pr view "$pr" --json headRefName -q .headRefName)
git fetch -q origin
dupes=$(git show "origin/$branch:docs/ROADMAP.md" | grep -E '^\s*- \[.\] ' | sort | uniq -d || true)
if [ -n "$dupes" ]; then
    echo "not merging #$pr: the roadmap lists these twice:" >&2
    echo "$dupes" >&2
    exit 1
fi
states=$(retry scripts/gh-q pr checks "$pr" --json name,state -q '.[] | "\(.state) \(.name)"' || true)
failed=$(echo "$states" | grep -E '^(FAILURE|ERROR|CANCELLED|TIMED_OUT|ACTION_REQUIRED|STARTUP_FAILURE)' || true)
if [ -n "$failed" ]; then
    echo "not merging #$pr: a check failed:" >&2
    echo "$failed" >&2
    exit 1
fi
if [ -n "$states" ] && ! echo "$states" | grep -qv '^SUCCESS\|^SKIPPED\|^NEUTRAL'; then
    retry scripts/gh-q pr merge "$pr" --merge --delete-branch >/dev/null
else
    retry scripts/gh-q pr merge "$pr" --auto --merge --delete-branch >/dev/null
    echo "#$pr merges when its checks pass"
    [ "$wait" = 1 ] || exit 0
    while :; do
        state=$(retry scripts/gh-q pr view "$pr" --json state -q .state)
        [ "$state" = OPEN ] || break
        sleep 60
    done
    if [ "$state" != MERGED ]; then
        echo "#$pr was $state, not merged (a check failed?)" >&2
        exit 1
    fi
fi
scripts/tidy.sh
echo "merged #$pr; main is at $(git log --oneline -1 main)"
