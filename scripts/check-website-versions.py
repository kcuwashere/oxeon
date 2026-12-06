#!/usr/bin/env python3
"""Fails if oxeon.dev shows a different version than the code.

The website marks versions with `data-version` attributes:
  <span data-version="crates">v0.0.1</span>   -> [workspace.package] version in Cargo.toml
  <span data-version="vscode">v0.0.2</span>   -> version in editors/vscode/package.json

Run on every pull request, so a version bump can't land without the site.
"""
import json
import pathlib
import re
import sys
import tomllib

root = pathlib.Path(__file__).resolve().parent.parent
expected = {
    "crates": tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["package"]["version"],
    "vscode": json.loads((root / "editors/vscode/package.json").read_text())["version"],
}
html = (root / "website/content/index.html").read_text()
shown: dict[str, list[str]] = {}
for name, value in re.findall(r'data-version="([^"]+)"[^>]*>\s*v?([^<\s]+)\s*<', html):
    shown.setdefault(name, []).append(value)

problems = []
for name, version in expected.items():
    values = shown.get(name)
    if not values:
        problems.append(f'website/content/index.html has no data-version="{name}" element')
    for value in values or []:
        if value != version:
            problems.append(f'website shows {name} v{value}, but the code is at v{version}')

if problems:
    print("The website is out of date with the version numbers:", *problems, sep="\n  ")
    print("Update website/content/index.html (see docs/RELEASING.md), then deploy it.")
    sys.exit(1)
print("website versions match:", ", ".join(f"{k} v{v}" for k, v in expected.items()))
