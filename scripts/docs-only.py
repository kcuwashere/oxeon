#!/usr/bin/env python3
"""Prints `true` when every file name on stdin (one per line) is one that no
build, test or CI step of `.github/workflows/rust.yml` reads, else `false`.

    gh api --paginate repos/OWNER/REPO/pulls/N/files \\
        --jq '.[] | .filename, .previous_filename // empty' | scripts/docs-only.py

CI's fast path for pull requests that change only these files: rust.yml's
jobs are skipped, and still report their checks as passed. The files:

- `docs/**/*.md`: the plans. Rust code only names them in comments; the one
  that is read, docs/ROADMAP.md (by scripts/build-website.py), is read in
  `website-versions` (release-sync.yml), which every pull request still runs.
- `CLAUDE.md`, `.claude/**`: the rules and tools for agents.
- `editor/**`: the editor, a workspace of its own that no Rust test or job here
  reads; `editor.yml` builds and tests it when it changes.

Anything else, or no file names at all, prints `false`: everything runs.
"""

import re
import sys

SKIPPABLE = re.compile(r"docs/(?:[^/]+/)*[^/]+\.md|CLAUDE\.md|\.claude/.+|editor/.+")

names = [line.strip() for line in sys.stdin if line.strip()]
print("true" if names and all(SKIPPABLE.fullmatch(n) for n in names) else "false")
