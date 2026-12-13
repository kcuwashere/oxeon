#!/usr/bin/env bash
# Removes what's left of branches whose pull requests were merged: the
# worktree, the local branch and its build directory (target/wt/<branch>),
# and fast-forwards main. Worktrees on a detached HEAD are left alone, and so
# is a worktree with a `.track` file (see wt.sh --track): only its branch goes.
#
#     scripts/tidy.sh
set -euo pipefail
cd "$(dirname "$0")/.."
git fetch -q --prune origin
merged=$(gh pr list --state merged --limit 100 --json headRefName,headRefOid -q '.[] | "\(.headRefName) \(.headRefOid)"' 2>/dev/null || true)
for branch in $(git for-each-ref --format='%(refname:short)' refs/heads/); do
    [ "$branch" != main ] || continue
    head=$(echo "$merged" | awk -v b="$branch" '$1 == b {print $2; exit}')
    [ -n "$head" ] || continue
    # A branch with commits the merged pull request didn't have is kept.
    if ! git merge-base --is-ancestor "$branch" "$head" 2>/dev/null; then
        echo "kept $branch: it has commits that weren't merged"
        continue
    fi
    worktree=$(git worktree list --porcelain | awk -v b="refs/heads/$branch" '/^worktree /{w=substr($0, 10)} $0 == "branch " b {print w}')
    # A worktree reused for another branch (its folder isn't named after
    # this one) is treated as a track's too: only its own branch's is removed.
    if [ -n "$worktree" ] && { [ -f "$worktree/.track" ] || [ "$(basename "$worktree")" != "$branch" ]; }; then
        # A track's worktree (scripts/wt.sh --track) and build directory stay:
        # the worktree moves to main's commit and the branch goes.
        git -C "$worktree" checkout -q --detach origin/main
        git branch -q -D "$branch"
        echo "removed $branch; kept worktree $worktree (track $(cat "$worktree/.track" 2>/dev/null || echo "-")) and its build directory"
        continue
    fi
    if [ -n "$worktree" ]; then
        git worktree remove --force "$worktree"
    fi
    git branch -q -D "$branch"
    rm -rf "target/wt/$branch"
    echo "removed $branch"
done
if [ "$(git branch --show-current)" = main ]; then
    git pull -q --ff-only
fi
