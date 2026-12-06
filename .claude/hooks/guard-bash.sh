#!/usr/bin/env bash
# PreToolUse hook for Bash commands:
#
# - `gh pr merge N` runs only once every check of #N has passed (a pull
#   request was merged once with a check still pending). scripts/merge.sh
#   checks the same itself; `--auto` leaves the wait to GitHub.
# - `git worktree prune` is refused: it would also remove worktrees other
#   sessions keep in temporary directories.
# - A force push to main is refused.
#
# Reads the hook's JSON on stdin; prints a deny decision, or nothing.
set -uo pipefail
cmd=$(jq -r '.tool_input.command // ""')
deny() {
    jq -n --arg r "$1" '{hookSpecificOutput: {hookEventName: "PreToolUse", permissionDecision: "deny", permissionDecisionReason: $r}}'
    exit 0
}
if [[ "$cmd" =~ git[[:space:]]+worktree[[:space:]]+prune ]]; then
    deny "git worktree prune is not allowed here: remove one worktree with git worktree remove <path>."
fi
if [[ "$cmd" =~ git[[:space:]]+push[[:space:]] && "$cmd" =~ [[:space:]](-f|--force|--force-with-lease)([[:space:]]|=|$) && "$cmd" =~ [[:space:]:+](main|master)([[:space:]]|$) ]]; then
    deny "force-pushing main is not allowed: main only moves by merging pull requests."
fi
if [[ "$cmd" =~ gh[[:space:]]+pr[[:space:]]+merge([[:space:]]+([0-9]+))? ]]; then
    [[ "$cmd" == *--auto* ]] && exit 0
    pr=${BASH_REMATCH[2]:-}
    [ -n "$pr" ] || deny "gh pr merge needs the pull request's number, so its checks can be looked at first (or use scripts/merge.sh <n>)."
    states=$(timeout 60 gh pr checks "$pr" --json state,name -q '.[] | "\(.state) \(.name)"' 2>/dev/null)
    [ -n "$states" ] || deny "couldn't read the checks of #$pr (is gh signed in?); not merging blind."
    bad=$(echo "$states" | grep -v '^SUCCESS\|^SKIPPED\|^NEUTRAL' || true)
    [ -z "$bad" ] || deny "#$pr isn't green yet: $(echo "$bad" | tr '\n' ';') Wait for every check (scripts/merge.sh $pr --wait)."
fi
exit 0
