#!/usr/bin/env bash
# Merges origin/main into the current branch (or the branch given), and
# settles the conflicts that come from both sides changing generated or
# shared files: the generated website is regenerated, and the roadmap and
# changelog keep both sides' lines. Any other conflict stops it, for a
# person to resolve. Pushes the result with `--push`.
#
#     scripts/update-branch.sh [branch] [--push]
set -euo pipefail
cd "$(dirname "$0")/.."

branch=""
push=0
for arg in "$@"; do
    case "$arg" in
        --push) push=1 ;;
        *) branch=$arg ;;
    esac
done

git fetch -q origin
if [ -n "$branch" ]; then
    git switch -q "$branch"
fi
if ! git merge -q origin/main -m "Merge main into $(git branch --show-current)" 2>/dev/null; then
    for f in $(git diff --name-only --diff-filter=U); do
        case "$f" in
            docs/ROADMAP.md | website/content/docs/changelog.md)
                # Both sides' lines, ours first.
                python3 - "$f" <<'PY'
import re, sys
p = sys.argv[1]
s = open(p).read()
s = re.sub(r"<<<<<<< [^\n]*\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n",
           lambda m: m.group(1) + m.group(2), s, flags=re.S)
open(p, "w").write(s)
PY
                ;;
            website/*) git checkout -q --theirs "$f" ;;
            *)
                echo "conflict in $f: resolve it, then commit"
                exit 1
                ;;
        esac
        git add "$f"
    done
fi
python3 scripts/build-website.py >/dev/null
python3 scripts/check-website-versions.py
if grep -rlE '^(<<<<<<<|>>>>>>>) ' website docs >/dev/null 2>&1; then
    echo "conflict markers are left"
    exit 1
fi
git add website
if git rev-parse -q --verify MERGE_HEAD >/dev/null; then
    git commit -q --no-edit
elif ! git diff --cached --quiet; then
    git commit -q -m "Regenerate the website after merging main"
fi
if [ "$push" = 1 ]; then
    git push -q
fi
git log --oneline -1
