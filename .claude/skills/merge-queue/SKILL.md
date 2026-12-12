---
name: merge-queue
description: Moving several Oxeon branches and pull requests to main. Use when more than one branch or pull request is open, when one is ready to merge, or when resuming queued work from .claude/queue.md.
---

# The merge queue

`.claude/queue.md` (not in git) has one line per branch: its worktree, the pull request if there is one, and the next step. Update it when a step is done.

For each branch, in the queue's order:

1. `scripts/update-branch.sh` in its worktree. It settles the roadmap and changelog (both sides, less lines either removed) and generated pages by itself; it stops on any other conflict. After resolving one, build and run the tests of the files it touched before committing.
2. `scripts/check.sh` (in the background) must pass.
3. `scripts/pr.sh <message-file> <body-file>`: squashes onto `origin/main`, pushes and opens the pull request. It refuses a branch without `origin/main`'s latest commits (the squash keeps the branch's files, so it would undo them): run step 1 again first. The commit message ends with the `Co-Authored-By` line, the body with the Claude Code line.
4. `scripts/merge.sh <pr>`: merges at once when every check passed, else turns on auto-merge (GitHub merges once the required checks pass); `--wait` stays until then. A failed check stops it: read the failure with `gh run view <id> --log-failed | tail -50`, fix it on the branch, push. To wait for a pull request's checks, run `scripts/wait-pr.sh <pr>` in the background (`--merged` waits for the merge too): it returns when they finish and prints a failed check's log, so there's nothing to poll.
   For several in a row: `scripts/merge-chain.sh 12 13:branch-b 14:branch-c` (background). For each it updates the named worktree's branch (`update-branch.sh --push`), waits (`wait-pr.sh`) and merges only when every check passed; it stops with a message at the first conflict, red check or failed merge, and you resume from there. After merge.sh returns it polls the PR state for up to `MERGE_CHAIN_POLL` seconds (default 300) before reporting "not merged"; a worktree is a name in `~/oxeon-wt` or an absolute path.
5. After merges, `scripts/tidy.sh` removes the merged branches' worktrees, branches and build directories.

Pull requests don't conflict over generated pages, so more than one can wait for CI at once. Two that edit the same lines of the roadmap still do: the second gets `update-branch.sh` after the first merges.

## Before merging

Two pull requests that pass alone can break main together. For each pull request about to merge:

- List what merged to main since its CI ran: `git log --name-only origin/main ^<pr head>` or `gh pr list --state merged`.
- If any of it touches the same test files or shared types the branch uses (for example `programs.rs`'s `Case`), run `scripts/update-branch.sh --push` and wait for CI again (`scripts/wait-pr.sh <pr>`).
- Merge pull requests that touch shared hand-written files (roadmap, `programs.rs`) in a fixed order. Run `scripts/update-branch.sh` on the next one right after each merge.
- A cancelled job (the macOS queue cancels some) counts as not passed, and the merge hook refuses it. Re-run it: `gh run rerun <id> --failed`. Once the retry workflow from #405 is on main, cancelled jobs re-run themselves.

Not without the user: releases and version bumps, publishing, anything `docs/` or memory says waits on them.
