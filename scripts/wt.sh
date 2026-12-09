#!/usr/bin/env bash
# A worktree for a new branch from origin/main, with a build directory of
# its own (never copy one between worktrees: test binaries keep the path of
# the worktree they were built in).
#
#     scripts/wt.sh <branch> [dir]     # dir defaults to ~/oxeon-wt/<branch>
#
# The default is on disk ($OXEON_WT overrides it): a temporary directory
# can be emptied mid-session, work in progress with it.
#
# Prints the directory and the CARGO_TARGET_DIR to use with it.
set -euo pipefail
cd "$(dirname "$0")/.."
branch=${1:?usage: scripts/wt.sh <branch> [dir]}
dir=${2:-"${OXEON_WT:-$HOME/oxeon-wt}/$branch"}
mkdir -p "$(dirname "$dir")"
git fetch -q origin
git worktree add -q -b "$branch" "$dir" origin/main
[ -e "$(pwd)/CLAUDE.local.md" ] && ln -sf "$(pwd)/CLAUDE.local.md" "$dir/CLAUDE.local.md"
echo "worktree: $dir"
echo "CARGO_TARGET_DIR=$(pwd)/target/wt/$branch"
