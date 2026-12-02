#!/usr/bin/env python3
"""Moves the unreleased changelog entries (website/content/docs/changes/*.md)
into website/content/docs/changelog.md, where its `{{unreleased}}` marker is,
and deletes their files: the first step of turning "Unreleased" into a
release's section (docs/RELEASING.md)."""
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHANGES = ROOT / "website/content/docs/changes"
CHANGELOG = ROOT / "website/content/docs/changelog.md"

files = sorted(CHANGES.glob("*.md"))
entries = "\n".join(f.read_text().strip() for f in files if f.read_text().strip())
text = CHANGELOG.read_text()
if "{{unreleased}}\n" not in text:
    raise SystemExit("changelog.md has no {{unreleased}} marker")
text = text.replace("{{unreleased}}\n", "{{unreleased}}\n" + (entries + "\n" if entries else ""), 1)
CHANGELOG.write_text(text)
for f in files:
    f.unlink()
print(f"folded {len(files)} entries into {CHANGELOG.relative_to(ROOT)}")
