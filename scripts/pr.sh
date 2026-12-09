#!/usr/bin/env bash
# Squashes the current branch into one commit on origin/main and opens its
# pull request. Everything in the worktree is staged first (a squash after
# `cargo fmt` once left the formatting out).
#
#     scripts/pr.sh <commit-message-file> <pr-body-file>
#
# The commit message's first line is the pull request's title. Run
# scripts/check.sh first; this doesn't.
set -euo pipefail
msg=${1:?usage: scripts/pr.sh <commit-message-file> <pr-body-file>}
body=${2:?usage: scripts/pr.sh <commit-message-file> <pr-body-file>}
branch=$(git branch --show-current)
[ "$branch" != main ] || { echo "on main: make a branch first" >&2; exit 1; }
git add -A
git fetch -q origin
# The squash is the branch's tree on main: a branch without main's latest
# commits would undo them (#351 and #352 once undid #348 that way).
if ! git merge-base --is-ancestor origin/main HEAD; then
    echo "$branch doesn't have origin/main's latest commits: run scripts/update-branch.sh first" >&2
    exit 1
fi
git reset -q --soft origin/main
git add -A
git commit -q -F "$msg"
git push -q -f -u origin "$branch" 2>&1 | grep -v '^remote:' || true
scripts/gh-q pr create --base main --head "$branch" --title "$(head -1 "$msg")" --body-file "$body"
