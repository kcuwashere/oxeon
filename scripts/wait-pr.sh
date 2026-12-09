#!/usr/bin/env bash
# Waits for a pull request's checks to finish, then prints how each ended
# and, for a failed one, the end of its log. Run it in the background
# (an agent's run_in_background) instead of a loop of `gh pr checks`.
#
#     scripts/wait-pr.sh <pr> [--merged]
#
# Exits 0 when every check passed, 1 when one failed. --merged also waits
# for the pull request to be merged (auto-merge), and exits 1 if it was
# closed instead.
set -uo pipefail
cd "$(dirname "$0")/.."
pr=${1:?usage: scripts/wait-pr.sh <pr> [--merged]}
merged=0
[ "${2:-}" = "--merged" ] && merged=1

# gh now and then fails for a minute (HTTP 401): try again before giving up.
for i in 1 2 3 4 5; do
    scripts/gh-q pr view "$pr" --json number >/dev/null && break
    [ "$i" = 5 ] && { echo "no pull request $pr (or gh can't reach GitHub)" >&2; exit 2; }
    sleep $((i * 15))
done
# Right after a push, GitHub has no runs for the new commit yet, and a job
# that waits for another isn't listed as a check until it starts: so wait
# for the head commit's workflow runs to exist and complete, then read the
# checks. A push while waiting starts again with the new commit.
while :; do
    sha=$(scripts/gh-q pr view "$pr" --json headRefOid -q .headRefOid 2>/dev/null) || { sleep 30; continue; }
    for _ in $(seq 60); do
        n=$(scripts/gh-q run list --commit "$sha" --json status -q length 2>/dev/null || echo 0)
        [ "${n:-0}" -gt 0 ] && break
        sleep 10
    done
    while :; do
        runs=$(scripts/gh-q run list --commit "$sha" --json status -q '.[].status' 2>/dev/null) || { sleep 30; continue; }
        [ -n "$runs" ] && ! echo "$runs" | grep -qv '^completed$' && break
        sleep 30
    done
    [ "$(scripts/gh-q pr view "$pr" --json headRefOid -q .headRefOid 2>/dev/null)" = "$sha" ] || continue
    states=$(scripts/gh-q pr checks "$pr" --json name,state,link -q '.[] | "\(.state)\t\(.name)\t\(.link)"' 2>/dev/null)
    pending=$(echo "$states" | grep -E '^(PENDING|QUEUED|IN_PROGRESS|EXPECTED|WAITING|REQUESTED)' || true)
    [ -n "$states" ] && [ -z "$pending" ] && break
    sleep 30
done
echo "$states" | cut -f1,2 | sort
failed=$(echo "$states" | grep -E '^(FAILURE|ERROR|CANCELLED|TIMED_OUT|STARTUP_FAILURE|ACTION_REQUIRED)' || true)
if [ -n "$failed" ]; then
    echo "$failed" | while IFS=$'\t' read -r _ name link; do
        # .../actions/runs/<run>/job/<job>
        job=${link##*/job/}
        echo "--- $name: the end of its log ($link)"
        gh run view --job "$job" --log-failed 2>/dev/null | cut -f3- | tail -40
    done
    exit 1
fi
if [ "$merged" = 1 ]; then
    while :; do
        state=$(scripts/gh-q pr view "$pr" --json state -q .state 2>/dev/null || echo OPEN)
        [ "$state" = OPEN ] || break
        sleep 30
    done
    echo "#$pr: $state"
    [ "$state" = MERGED ] || exit 1
fi
