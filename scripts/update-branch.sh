#!/usr/bin/env bash
# Merges origin/main into the current branch (or the branch given), and
# settles the conflicts that come from both sides changing generated or
# shared files: generated pages are rebuilt, and the roadmap and changelog
# keep both sides' lines (less the lines either side removed). Any other
# conflict stops it, for a person to resolve. Pushes the result with `--push`.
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
if ! merged=$(git merge -q origin/main -m "Merge main into $(git branch --show-current)" 2>&1); then
    # A merge that didn't start (uncommitted changes in the way) has no
    # conflicts to settle: say why, and stop.
    if ! git rev-parse -q --verify MERGE_HEAD >/dev/null; then
        echo "$merged" >&2
        echo "the merge didn't start: commit or put aside the changes first" >&2
        exit 1
    fi
    base=$(git merge-base HEAD origin/main)
    for f in $(git diff --name-only --diff-filter=U); do
        case "$f" in
            docs/ROADMAP.md | website/content/docs/changelog.md)
                # Both sides' lines, ours first, without a line either side
                # removed (an item checked off or reworded keeps only its new
                # line) and without a line twice.
                python3 - "$f" <(git show "$base:$f" 2>/dev/null) <(git show "HEAD:$f") <(git show "origin/main:$f") <<'PY'
import re, sys
p, base, ours, theirs = sys.argv[1:5]
lines = lambda f: set(open(f).read().splitlines())
base, ours, theirs = lines(base), lines(ours), lines(theirs)
removed = (base - ours) | (base - theirs)
def keep(m):
    out, seen = [], set()
    for line in (m.group(1) + m.group(2)).splitlines():
        if line in removed or (line.strip() and line in seen):
            continue
        seen.add(line)
        out.append(line + "\n")
    return "".join(out)
s = open(p).read()
s = re.sub(r"<<<<<<< [^\n]*\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n", keep, s, flags=re.S)
open(p, "w").write(s)
PY
                git add "$f"
                ;;
            website/*)
                if git cat-file -e "origin/main:$f" 2>/dev/null; then
                    git checkout -q --theirs "$f"
                    git add "$f"
                else
                    # Generated, and no longer in git: it's rebuilt below.
                    git rm -q --cached "$f"
                fi
                ;;
            *)
                echo "conflict in $f: resolve it, then build and run its tests before committing"
                exit 1
                ;;
        esac
    done
fi
python3 scripts/build-website.py >/dev/null
python3 scripts/check-website-versions.py
if grep -rlE '^(<<<<<<<|>>>>>>>) ' website/content docs >/dev/null 2>&1; then
    echo "conflict markers are left"
    exit 1
fi
dupes=$(grep -E '^\s*- \[.\] ' docs/ROADMAP.md | sort | uniq -d)
if [ -n "$dupes" ]; then
    echo "the roadmap lists these twice:"
    echo "$dupes"
    exit 1
fi
# The released versions' docs are the only generated pages in git.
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
