#!/usr/bin/env bash
# SessionStart hook: puts the queue of work (.claude/queue.md, not in git)
# and the open worktrees in front of a new session, so it picks up where
# the last one stopped without reading the old conversation.
cd "${CLAUDE_PROJECT_DIR:-$(dirname "$0")/../..}" || exit 0
if [ -s .claude/queue.md ]; then
    echo "## The work queue (.claude/queue.md: keep it current)"
    cat .claude/queue.md
else
    echo "No .claude/queue.md: start one when work spans more than one pull request."
fi
echo
echo "## Worktrees"
git worktree list 2>/dev/null | awk '{print $1, $3}'
exit 0
