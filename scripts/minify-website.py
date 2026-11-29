#!/usr/bin/env python3
"""Copies website/ to a staging folder with HTML, CSS and SVG minified.

  python3 scripts/minify-website.py OUT_DIR

deploy-website.sh uploads the staging folder, so the files in the repo stay
readable while the server gets the small ones. Pages render exactly the same:
it only removes whitespace that browsers don't render, comments, optional
attribute quotes (outside <head>) and optional semicolons. Everything else is copied as is.
Standard library only.
"""
import json
import pathlib
import re
import shutil
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SITE = ROOT / "website"
SKIP = {"README.md"}
SKIP_DIRS = {"content"}  # sources of the generated pages

# Elements around which whitespace is never rendered (they're blocks, or live
# in <head>). Whitespace next to inline elements is kept, collapsed to one space.
BLOCK = set("""
!doctype html head body meta link title script style header nav main section article aside footer
div p ul ol li h1 h2 h3 h4 h5 h6 figure figcaption table thead tbody tfoot tr th td pre blockquote hr
""".split())
TAG = re.compile(r"(<!--.*?-->|<[^>]+>)", re.S)
TAG_NAME = re.compile(r"</?\s*(!?[a-zA-Z0-9]+)")
# Attribute values that don't need quotes (HTML spec: no whitespace, quotes,
# = < > or backtick). Kept conservative, and never ending in "/" so it can't
# merge with a following "/>".
UNQUOTED = re.compile(r'=\"([A-Za-z0-9_.:#-]+(?:/[A-Za-z0-9_.:#-]+)*)\"')


def tag_name(tag: str) -> str:
    m = TAG_NAME.match(tag)
    return m.group(1).lower() if m else ""


def minify_html(text: str) -> str:
    parts = TAG.split(text)
    out: list[str] = []
    raw = None  # "pre" or "script" while inside one: text is kept exactly
    script_json = False
    # Quotes stay in <head>: link-preview scrapers and site-verification
    # checks often match tags like property="og:image" literally.
    in_head = True
    for i, part in enumerate(parts):
        if i % 2 == 1:  # a tag or comment
            if part.startswith("<!--"):
                continue
            name = tag_name(part)
            if part.startswith("</"):
                if name == raw:
                    raw = None
            elif name in ("pre", "script", "style", "textarea") and raw is None:
                raw = name
                script_json = name == "script" and "ld+json" in part
            if name in ("body", "/body") or part.startswith("</head"):
                in_head = False
            out.append(part if in_head else UNQUOTED.sub(r"=\1", part))
            continue
        if raw:
            if raw == "script" and script_json and part.strip():
                part = json.dumps(json.loads(part), ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")
            out.append(part)
            continue
        part = re.sub(r"\s+", " ", part)
        # The nearest real tags on each side (comments are dropped).
        prev = next((parts[j] for j in range(i - 1, 0, -2) if not parts[j].startswith("<!--")), "")
        nxt = next((parts[j] for j in range(i + 1, len(parts), 2) if not parts[j].startswith("<!--")), "")
        if tag_name(prev) in BLOCK or not prev:
            part = part.lstrip(" ")
        if tag_name(nxt) in BLOCK or not nxt:
            part = part.rstrip(" ")
        out.append(part)
    return "".join(out) + "\n"


def minify_css(text: str) -> str:
    # Keep strings intact; minify everything between them.
    pieces = re.split(r'("(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\')', text)
    out = []
    for i, p in enumerate(pieces):
        if i % 2:
            out.append(p)
            continue
        p = re.sub(r"/\*.*?\*/", "", p, flags=re.S)
        p = re.sub(r"\s+", " ", p)
        p = re.sub(r"\s*([{};,])\s*", r"\1", p)
        p = re.sub(r":\s+", ":", p)  # after a colon (declarations, media features)
        p = p.replace(";}", "}")
        out.append(p)
    return "".join(out).strip() + "\n"


def minify_svg(text: str) -> str:
    text = re.sub(r"<!--.*?-->", "", text, flags=re.S)
    text = re.sub(r">\s+<", "><", text)
    return text.strip() + "\n"


MINIFIERS = {".html": minify_html, ".css": minify_css, ".svg": minify_svg}


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    out = pathlib.Path(sys.argv[1])
    if out.exists():
        shutil.rmtree(out)
    before = after = 0
    for src in sorted(SITE.rglob("*")):
        rel = src.relative_to(SITE)
        if src.is_dir() or rel.name in SKIP or rel.parts[0] in SKIP_DIRS:
            continue
        dest = out / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        minify = MINIFIERS.get(src.suffix)
        if minify:
            dest.write_text(minify(src.read_text()))
        else:
            shutil.copy2(src, dest)
        before += src.stat().st_size
        after += dest.stat().st_size
    print(f"staged website/ in {out}: {before} -> {after} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
