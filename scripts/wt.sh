#!/usr/bin/env bash
# A worktree for a new branch from origin/main, with a build directory of
# its own (never copy one between worktrees: test binaries keep the path of
# the worktree they were built in).
#
#     scripts/wt.sh <branch> [dir]     # dir defaults to ../wt-<branch>
#
# Prints the directory and the CARGO_TARGET_DIR to use with it.
set -euo pipefail
cd "$(dirname "$0")/.."
branch=${1:?usage: scripts/wt.sh <branch> [dir]}
dir=${2:-"$(dirname "$(pwd)")/wt-$branch"}
git fetch -q origin
git worktree add -q -b "$branch" "$dir" origin/main
echo "worktree: $dir"
echo "CARGO_TARGET_DIR=$(pwd)/target/wt/$branch"
