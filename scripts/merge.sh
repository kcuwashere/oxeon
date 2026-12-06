#!/usr/bin/env bash
# Merges a pull request once every check has passed, then cleans up: the
# branch (here and on GitHub), its worktree and its build directory, and
# fast-forwards main. Refuses while a check is pending or has failed, and
# when the branch's roadmap lists an item twice.
#
#     scripts/merge.sh <pr-number> [--wait]
#
# --wait watches the checks until they finish first.
set -euo pipefail
cd "$(dirname "$0")/.."
pr=${1:?usage: scripts/merge.sh <pr-number> [--wait]}
if [ "${2:-}" = "--wait" ]; then
    gh pr checks "$pr" --watch --interval 60 > /dev/null 2>&1 || true
fi
states=$(gh pr checks "$pr" --json name,state -q '.[] | "\(.state) \(.name)"')
if [ -z "$states" ]; then
    echo "no checks found for #$pr" >&2; exit 1
fi
if echo "$states" | grep -qv '^SUCCESS\|^SKIPPED\|^NEUTRAL'; then
    echo "not merging #$pr: not every check passed" >&2
    echo "$states" | grep -v '^SUCCESS\|^SKIPPED\|^NEUTRAL' >&2
    exit 1
fi
branch=$(gh pr view "$pr" --json headRefName -q .headRefName)
git fetch -q origin
dupes=$(git show "origin/$branch:docs/ROADMAP.md" | grep -E '^- \[.\]' | sort | uniq -d || true)
if [ -n "$dupes" ]; then
    echo "not merging #$pr: the roadmap lists these twice:" >&2
    echo "$dupes" >&2
    exit 1
fi
gh pr merge "$pr" --merge
git push -q origin --delete "$branch" 2>/dev/null || true
worktree=$(git worktree list --porcelain | awk -v b="refs/heads/$branch" '/^worktree /{w=$2} $0=="branch " b {print w}')
if [ -n "$worktree" ]; then
    git worktree remove --force "$worktree"
fi
git branch -D "$branch" 2>/dev/null || true
rm -rf "target/wt/$branch"
git switch -q main 2>/dev/null || true
git pull -q --ff-only
echo "merged #$pr; main is at $(git log --oneline -1)"
