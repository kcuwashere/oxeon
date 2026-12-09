#!/usr/bin/env bash
# Merge pull requests in order: scripts/merge-chain.sh PR[:worktree]...
# For each: update the worktree's branch first if given (its scripts/update-branch.sh --push),
# wait for the checks, merge only when every check passed. Stops at the first conflict,
# red check or failed merge. Run it from the repository root (or any worktree).
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root" || exit 1
[ $# -gt 0 ] || { echo "usage: scripts/merge-chain.sh PR[:worktree]..." >&2; exit 2; }

green() { [ "$(gh pr checks "$1" 2>/dev/null | awk -F'\t' '$2!="pass" && $2!="skipping"' | wc -l)" = 0 ]; }

step() { # pr [worktree]
  local p=$1 wt=${2:-}
  if [ -n "$wt" ]; then
    (cd ~/oxeon-wt/"$wt" && scripts/update-branch.sh --push >/dev/null 2>&1) \
      || { echo "STOP: update of $wt failed (conflict?)"; exit 1; }
    sleep 60 # let CI notice the push
  fi
  scripts/wait-pr.sh "$p" >/dev/null 2>&1
  if ! green "$p"; then
    echo "STOP: #$p not green:"
    gh pr checks "$p" 2>/dev/null | awk -F'\t' '$2!="pass" && $2!="skipping"{print "  ",$1,$2,$4}'
    exit 1
  fi
  timeout 300 scripts/merge.sh "$p" 2>&1 | grep -E 'merged|refus|error' | tail -1
  [ "$(gh pr view "$p" --json state --jq .state 2>/dev/null)" = MERGED ] \
    || { echo "STOP: #$p not merged"; exit 1; }
  echo "merged #$p"
}

for arg in "$@"; do step "${arg%%:*}" "$([[ $arg == *:* ]] && echo "${arg#*:}")"; done
echo DONE
