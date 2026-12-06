#!/usr/bin/env python3
"""Moves the unreleased changelog entries (website/content/docs/changes/*.md)
into website/content/docs/changelog.md, where its `{{unreleased}}` marker is,
and deletes their files: the first step of turning "Unreleased" into a
release's section (docs/RELEASING.md)."""
import importlib.util
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHANGES = ROOT / "website/content/docs/changes"
CHANGELOG = ROOT / "website/content/docs/changelog.md"

# The order the website shows them in: oldest commit first.
spec = importlib.util.spec_from_file_location("build_website", ROOT / "scripts/build-website.py")
build_website = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build_website)
files = build_website.changes_in_order()
entries = "\n".join(f.read_text().strip() for f in files if f.read_text().strip())
text = CHANGELOG.read_text()
if "{{unreleased}}\n" not in text:
    raise SystemExit("changelog.md has no {{unreleased}} marker")
text = text.replace("{{unreleased}}\n", "{{unreleased}}\n" + (entries + "\n" if entries else ""), 1)
CHANGELOG.write_text(text)
for f in files:
    f.unlink()
print(f"folded {len(files)} entries into {CHANGELOG.relative_to(ROOT)}")
