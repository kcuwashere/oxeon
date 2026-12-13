#!/usr/bin/env python3
"""Generates the documentation pages of oxeon.dev from their sources.

  website/content/guide.md       -> website/learn/index.html
  website/content/examples/*.toml -> website/examples/index.html, website/examples/<slug>/index.html
  (both, plus the .ox files)     -> website/llms.txt, website/llms-full.txt, website/sitemap.xml
  (the crawler policy below)     -> website/robots.txt
  website/content/index.html     -> website/index.html (with the roadmap from docs/ROADMAP.md)
  website/content/docs.toml, docs/*.md
                                 -> website/docs/latest/<page>/, website/docs/<version>/<page>/

The generated pages aren't in git (.gitignore lists them): CI and
deploy/deploy-website.sh build them, so pull requests don't conflict over
them. Two kinds of output are committed: each released version's copy of
the docs, and the playground page's navigation.

website/docs/latest/ follows the sources. A version's own copy is written
once, by the first build after the version bump (in the release's pull
request), and then kept as released: later changes only go to latest/. Only
each copy's list of versions is refreshed, and when a newer version comes
out, the older copies get a banner pointing at the latest docs.

The example pages embed the .ox files from the repository, so they can't drift
from the examples.

  python3 scripts/build-website.py          # write the generated files
  python3 scripts/build-website.py --check  # fail if a committed one is out of date (CI)
  python3 scripts/build-website.py --release  # also rewrite the current version's
                                              # copy (fixes in a release's pull request)

Standard library only. The Markdown support is the small subset that
guide.md and examples/*.toml use: headings, paragraphs, lists, tables, fenced
code, `code`, **bold** and [links](url).
"""
import datetime
import html
import json
import pathlib
import re
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
SITE = ROOT / "website"
CONTENT = SITE / "content"
ORIGIN = "https://oxeon.dev"
REPO = "https://github.com/kcuwashere/oxeon"
SOURCE = f"{REPO}/blob/main"


def versions() -> tuple[str, str]:
    """The released versions the docs describe: the crates', the extension's."""
    crates = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M).group(1)
    vscode = json.loads((ROOT / "editors/vscode/package.json").read_text())["version"]
    return crates, vscode


def last_changed(*paths: str) -> str:
    """When any of `paths` last changed in git (YYYY-MM-DD), or today."""
    out = subprocess.run(
        ["git", "log", "-1", "--format=%cs", "--", *paths],
        cwd=ROOT, capture_output=True, text=True,
    ).stdout.strip()
    return out or datetime.date.today().isoformat()

# ---- Syntax highlighting (Rust-like), using the classes in style.css ----

KEYWORDS = set("""
as async await break const continue crate dyn else enum extern false fn for if impl in let loop
match mod move mut pub ref return self Self static struct super trait true type unsafe use where while
""".split())
PRIMITIVES = set("i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 bool char str".split())
TOKEN = re.compile(r"""
    (?P<c>//[^\n]*|/\*.*?\*/)
  | (?P<s>b?r\#*".*?"\#*|b?"(?:\\.|[^"\\])*"|b?'(?:\\.|[^'\\])')
  | (?P<life>'[A-Za-z_]\w*)
  | (?P<a>\#!?\[[^\]\n]*\])
  | (?P<n>\b(?:0x[0-9A-Fa-f_]+|0b[01_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)(?:_?(?:[iu](?:8|16|32|64|128|size)|f32|f64))?\b)
  | (?P<mac>\b[a-z_]\w*!)
  | (?P<id>\b[A-Za-z_]\w*\b)
""", re.S | re.X)


def highlight(code: str) -> str:
    out, pos = [], 0
    for m in TOKEN.finditer(code):
        out.append(html.escape(code[pos:m.start()], quote=False))
        text, kind = m.group(), m.lastgroup
        if kind == "id":
            after = code[m.end():m.end() + 3]
            if text in KEYWORDS:
                kind = "k"
            elif text in PRIMITIVES or text[0].isupper():
                kind = "t"
            elif after.startswith("(") or after.startswith("::<"):
                kind = "f"
            else:
                kind = None
        elif kind == "mac":
            kind = "f"
        elif kind == "life":
            kind = "a"
        esc = html.escape(text, quote=False)
        out.append(f'<span class="{kind}">{esc}</span>' if kind else esc)
        pos = m.end()
    out.append(html.escape(code[pos:], quote=False))
    return "".join(out)


def highlight_shell(code: str) -> str:
    lines = []
    for line in code.split("\n"):
        if line.startswith("$ "):
            lines.append('<span class="p">$</span> ' + html.escape(line[2:], quote=False))
        else:
            lines.append(html.escape(line, quote=False))
    return "\n".join(lines)


def code_window(code: str, lang: str, label: str) -> str:
    code = code.rstrip("\n")
    if lang in ("rust", "oxeon", "ox"):
        body = highlight(code)
    elif lang in ("sh", "shell", "console"):
        body = highlight_shell(code)
    else:
        body = html.escape(code, quote=False)
    bar = f'<div class="code-bar"><span class="code-file">{html.escape(label)}</span></div>' if label else ""
    aria = html.escape(label or "Code example")
    return f'<figure class="code-window code-small" aria-label="{aria}">{bar}\n<pre><code>{body}</code></pre>\n</figure>'


# ---- Markdown subset -> HTML ----

def slugify(text: str) -> str:
    text = re.sub(r"<[^>]+>|`", "", text).lower()
    return re.sub(r"[^a-z0-9]+", "-", text).strip("-")


def inline(text: str) -> str:
    parts = re.split(r"(`[^`]+`)", text)
    out = []
    for part in parts:
        if part.startswith("`") and part.endswith("`") and len(part) > 1:
            out.append(f"<code>{html.escape(part[1:-1], quote=False)}</code>")
            continue
        part = html.escape(part, quote=False)
        part = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", part)
        part = re.sub(r"\[([^\]]+)\]\(([^)\s]+)\)", lambda m: f'<a href="{m.group(2)}">{m.group(1)}</a>', part)
        part = part.replace("'", "&rsquo;")
        out.append(part)
    return "".join(out)


def markdown(text: str, code_labels: dict | None = None) -> tuple[str, list[tuple[str, str]]]:
    """Returns the HTML and the (id, title) of each ## heading."""
    lines = text.strip("\n").split("\n")
    out, toc, i = [], [], 0
    while i < len(lines):
        line = lines[i]
        if not line.strip():
            i += 1
            continue
        if line.startswith("```"):
            info = line[3:].strip()
            lang, _, flag = info.split(" ")[0].partition(",")
            j = i + 1
            while not lines[j].startswith("```"):
                j += 1
            code = "\n".join(lines[i + 1:j])
            label = ""
            # ```rust file=path anchor=name: the code is (part of) a file in
            # the repository, so it's the code that builds and runs.
            attrs = dict(a.split("=", 1) for a in info.split(" ")[1:] if "=" in a)
            if "file" in attrs:
                code = include_code(attrs["file"], attrs.get("anchor"))
                out.append(code_window(code, lang, attrs["file"].rsplit("/", 1)[-1]))
                out.append(f'<p class="source-link"><a href="{SOURCE}/{attrs["file"]}">{html.escape(attrs["file"])} on GitHub</a></p>')
                i = j + 1
                continue
            first = code.split("\n", 1)[0]
            m = re.match(r"//\s*(\S+\.(?:ox|rs))$", first)
            if m:
                label = m.group(1)
            elif lang in ("rust",):
                label = "src/main.rs" if "fn main" in code else "Rust"
            elif lang in ("oxeon", "ox"):
                label = "Oxeon (planned, not compiled yet)" if flag == "ignore" else "Oxeon"
            elif lang in ("sh", "shell", "console"):
                label = "Terminal"
            elif lang == "text" and flag in ("output", "error"):
                label = "Output" if flag == "output" else "Error"
            window = code_window(code, lang, label)
            # A program the book's tests run (or one that must fail): the
            # reader can run it, and edit it first (website/book-run.js).
            if lang in ("oxeon", "ox") and flag in ("program", "fail"):
                seed = attrs.get("seed", "42")
                window = f'<div class="runnable" data-seed="{html.escape(seed)}">{window}</div>'
            out.append(window)
            i = j + 1
            continue
        m = re.match(r"(#{1,3}) (.*)", line)
        if m:
            level = len(m.group(1))
            title = inline(m.group(2))
            if level == 1:
                i += 1
                continue  # the page template renders the title
            anchor = slugify(m.group(2))
            if level == 2:
                toc.append((anchor, title))
            out.append(f'<h{level} id="{anchor}">{title}</h{level}>')
            i += 1
            continue
        if line.startswith("|"):
            rows = []
            while i < len(lines) and lines[i].startswith("|"):
                cells = [c.strip() for c in lines[i].strip().strip("|").split("|")]
                if not all(re.fullmatch(r":?-+:?", c) for c in cells):
                    rows.append(cells)
                i += 1
            head, body = rows[0], rows[1:]
            thead = "" if not any(head) else "<thead><tr>" + "".join(f"<th>{inline(c)}</th>" for c in head) + "</tr></thead>"
            if not any(head):
                tbody = "".join("<tr>" + f'<th scope="row">{inline(r[0])}</th>' + "".join(f"<td>{inline(c)}</td>" for c in r[1:]) + "</tr>" for r in body)
            else:
                tbody = "".join("<tr>" + "".join(f"<td>{inline(c)}</td>" for c in r) + "</tr>" for r in body)
            out.append(f'<div class="table-wrap"><table>{thead}<tbody>{tbody}</tbody></table></div>')
            continue
        if re.match(r"(- |\d+\. )", line):
            ordered = not line.startswith("- ")
            items = []
            while i < len(lines) and re.match(r"(- |\d+\. )", lines[i]):
                items.append(re.sub(r"^(- |\d+\. )", "", lines[i]))
                i += 1
            tag = "ol" if ordered else "ul"
            out.append(f"<{tag}>" + "".join(f"<li>{inline(it)}</li>" for it in items) + f"</{tag}>")
            continue
        para = []
        while i < len(lines) and lines[i].strip() and not re.match(r"(```|#{1,3} |\||- |\d+\. )", lines[i]):
            para.append(lines[i])
            i += 1
        out.append(f"<p>{inline(' '.join(para))}</p>")
    return "\n".join(out), toc


def include_code(path: str, anchor: str | None) -> str:
    """A repository file, or the part of it between `// ANCHOR: name` and
    `// ANCHOR_END: name` (mdBook's convention), without anchor lines."""
    text = (ROOT / path).read_text()
    if anchor:
        m = re.search(rf"// ANCHOR: {re.escape(anchor)}\n(.*?)// ANCHOR_END: {re.escape(anchor)}\n", text, re.S)
        if not m:
            raise SystemExit(f"{path} has no anchor `{anchor}`")
        text = m.group(1)
    return "\n".join(l for l in text.rstrip("\n").split("\n") if not re.match(r"\s*// ANCHOR(_END)?: ", l))


# ---- Page template ----

NAV = [("/docs/latest/", "Docs"), ("/book/", "Book"), ("/learn/", "Learn"), ("/examples/", "Examples"), ("/editor/", "Editor"), ("/play/", "Playground"), ("/#roadmap", "Roadmap")]


def page(path: str, title: str, description: str, body: str, section: str, canonical: str | None = None, script: str | None = None) -> str:
    url = ORIGIN + (canonical or path)
    nav = nav_items(section)
    full_title = f"{title} · Oxeon"
    desc = html.escape(description)
    ld = (
        '{"@context": "https://schema.org", "@type": "TechArticle", '
        f'"headline": {json_str(title)}, "description": {json_str(description)}, "url": {json_str(url)}, '
        '"about": {"@type": "SoftwareSourceCode", "name": "Oxeon", "url": "https://oxeon.dev/", '
        f'"codeRepository": "{REPO}"}}, "isPartOf": {{"@type": "WebSite", "name": "Oxeon", "url": "https://oxeon.dev/"}}}}'
    )
    return f"""<!doctype html>
<!-- Generated by scripts/build-website.py. Don't edit; change website/content/ instead. -->
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{html.escape(full_title)}</title>
  <meta name="description" content="{desc}">
  <link rel="canonical" href="{url}">
  <meta name="theme-color" content="#16141f">
  <link rel="icon" href="/favicon.svg" type="image/svg+xml">
  <link rel="apple-touch-icon" href="/apple-touch-icon.png">
  <link rel="alternate" type="text/plain" href="/llms-full.txt" title="Oxeon documentation as plain text">
  <meta property="og:type" content="article">
  <meta property="og:url" content="{url}">
  <meta property="og:title" content="{html.escape(full_title)}">
  <meta property="og:description" content="{desc}">
  <meta property="og:image" content="https://oxeon.dev/og.png">
  <meta name="twitter:card" content="summary_large_image">
  <script type="application/ld+json">{ld}</script>
  <link rel="stylesheet" href="/style.css">{f"""
  <script type="module" src="{script}"></script>""" if script else ""}
</head>
<body>
  <a class="skip" href="#main">Skip to content</a>

  <header class="nav">
    <div class="wrap nav-inner">
      <a class="brand" href="/" aria-label="Oxeon home">
        <img src="/logo.svg" alt="" width="32" height="32">
        <span>Oxeon</span>
      </a>
      <nav aria-label="Main">
        <ul>
{nav}
          <li><a class="nav-gh" href="{REPO}">GitHub</a></li>
        </ul>
      </nav>
    </div>
  </header>

  <main id="main" class="doc">
    <div class="wrap doc-wrap">
{body}
    </div>
  </main>

  <footer class="footer">
    <div class="wrap footer-inner">
      <div class="footer-brand">
        <img src="/logo.svg" alt="" width="24" height="24">
        <span>Oxeon</span>
      </div>
      <ul class="footer-links">
        <li><a href="{REPO}">GitHub</a></li>
        <li><a href="https://crates.io/crates/oxeon">crates.io</a></li>
        <li><a href="https://docs.rs/oxeon">docs.rs</a></li>
        <li><a href="https://marketplace.visualstudio.com/items?itemName=oxeon.oxeon">VS Code</a></li>
      </ul>
      <p class="footer-fine">
        Open source under MIT or Apache-2.0.
        Oxeon is an independent project and is not affiliated with or endorsed by the Bevy project.
      </p>
    </div>
  </footer>
</body>
</html>
"""


def nav_items(section: str, home: bool = False) -> str:
    """The main navigation's links, the current section's marked."""
    current = ' aria-current="page"'
    wide = ' class="nav-wide"'
    items = [("#features", "Features")] if home else []
    items += [("#roadmap" if home and href == "/#roadmap" else href, label) for href, label in NAV]
    return "\n".join(
        f'          <li{wide if "#" in href else ""}><a href="{href}"{current if label == section else ""}>{label}</a></li>'
        for href, label in items
    )


def with_nav(text: str, section: str, home: bool = False) -> str:
    """A hand-written page (the home page, the playground's) with the main
    navigation the generated pages have."""
    new = f'<nav aria-label="Main">\n        <ul>\n{nav_items(section, home)}\n          <li><a class="nav-gh" href="{REPO}">GitHub</a></li>\n        </ul>\n      </nav>'
    text, n = re.subn(r'<nav aria-label="Main">.*?</nav>', lambda _: new, text, count=1, flags=re.S)
    if n != 1:
        raise SystemExit("a page without the main navigation")
    return text


def roadmap_milestones() -> list[dict]:
    """docs/ROADMAP.md's milestones: name, summary, items done and open."""
    text = (ROOT / "docs" / "ROADMAP.md").read_text()
    out = []
    for block in re.split(r"(?m)^## ", text)[1:]:
        head, _, rest = block.partition("\n")
        m = re.fullmatch(r"M(\d+): (.+)", head.strip())
        if not m:
            continue
        summary = re.search(r"(?m)^> (.+)$", rest)
        if not summary:
            raise SystemExit(f"docs/ROADMAP.md: `## {head}` needs a one-line `> summary` under it")
        done = len(re.findall(r"(?m)^- \[x\] ", rest))
        todo = re.findall(r"(?m)^- \[ \] (.+)$", rest)
        out.append({"name": m.group(2), "summary": summary.group(1), "done": done, "todo": todo})
    return out


def roadmap_html() -> str:
    """The home page's roadmap, from docs/ROADMAP.md: each milestone's
    summary, progress, and first open item (so the open items are listed
    in the order they're planned)."""
    items = []
    for m in roadmap_milestones():
        total = m["done"] + len(m["todo"])
        cls = "done" if not m["todo"] else "planned" if not m["done"] else "current"
        progress = f"all {total} done" if not m["todo"] else f"{total} items planned" if not m["done"] else f"{m['done']} of {total} done"
        # Links to the plans next to the roadmap.
        summary = re.sub(r"\]\(([A-Z]+\.md)\)", rf"]({REPO}/blob/main/docs/\1)", m["summary"].rstrip("."))
        detail = f"{inline(summary)}. {progress.capitalize()}"
        if m["todo"]:
            # The first open item, up to its details in parentheses.
            nxt = re.split(r" \(", m["todo"][0], maxsplit=1)[0]
            detail += f"; next: {inline(nxt[0].lower() + nxt[1:] if nxt[:2] != nxt[:2].upper() else nxt)}"
        items.append(f'          <li class="{cls}"><strong>{html.escape(m["name"])}</strong><span>{detail}</span></li>')
    return '<ol class="roadmap">\n' + "\n".join(items) + "\n        </ol>"


def build_home() -> str:
    """website/index.html: website/content/index.html, written by hand, with
    the generated navigation and roadmap."""
    text = with_nav((CONTENT / "index.html").read_text(), "", home=True)
    text, n = re.subn(r'<ol class="roadmap">.*?</ol>', lambda _: roadmap_html(), text, count=1, flags=re.S)
    if n != 1:
        raise SystemExit("website/content/index.html has no roadmap")
    return text


def json_str(s: str) -> str:
    import json
    return json.dumps(s, ensure_ascii=False).replace("</", "<\\/")


STATUS = {
    "works": ("pill-done", "Works today"),
    "partial": ("pill-wip", "Partly works today"),
    "planned": ("pill-plan", "Planned"),
}


# ---- Pages ----

def read_guide():
    text = (CONTENT / "guide.md").read_text()
    title = re.match(r"# (.*)", text).group(1)
    intro = text.split("\n## ", 1)[0].split("\n", 1)[1].strip()
    description = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", intro.split("\n")[0])
    description = re.sub(r"`", "", description)
    description = description.split(". ")[0] + "."
    return text, title, description


def build_learn(text: str, title: str, description: str) -> str:
    body, toc = markdown(text)
    intro, _, rest = body.partition("<h2 ")
    rest = "<h2 " + rest
    toc_html = "\n".join(f'<li><a href="#{a}">{t}</a></li>' for a, t in toc)
    content = f"""      <p class="crumbs"><a href="/">Oxeon</a> / Learn</p>
      <h1>{inline(title)}</h1>
      <div class="prose doc-intro">
{intro}
      </div>
      <nav class="toc" aria-label="On this page"><p>On this page</p><ul>
{toc_html}
      </ul></nav>
      <article class="prose">
{rest}
      </article>
      <p class="pager"><a class="btn btn-primary" href="/examples/">See the examples &rarr;</a></p>"""
    return page("/learn/", title, description, content, "Learn")


EDITOR_PAGES = [("", "The editor", "index.md"), ("plugins/", "Plugins", "plugins.md"), ("api/", "API", None)]


def editor_api_markdown() -> str:
    """docs/editor/API.md as the page's Markdown: the file itself, so the
    page can't drift. Relative links point at the repository; a nested
    list is flattened and an italic `*Why ..*` note made bold, as the page's
    Markdown has neither."""
    out = []
    for line in (ROOT / "docs" / "editor" / "API.md").read_text().split("\n"):
        line = re.sub(r"\]\((?!https?:|#|/)([^)\s]+)\)", lambda m: f"]({SOURCE}/docs/editor/{m.group(1)})", line)
        line = re.sub(r"^\s+\*(Why [^*]+)\*", r"**\1**", line)
        line = re.sub(r"^\s+- ", "- ", line)
        out.append(line)
    return "\n".join(out)


def build_editor(slug: str, title: str, source: str | None) -> str:
    text = (CONTENT / "editor" / source).read_text() if source else editor_api_markdown()
    heading = re.match(r"# (.*)", text).group(1)
    lede, _, rest = text.split("\n", 1)[1].strip().partition("\n\n")
    body, toc = markdown(rest)
    description = re.sub(r"\[([^\]]+)\]\([^)]+\)|`", lambda m: m.group(1) or "", lede)
    description = description.split(". ")[0].rstrip(".") + "."
    tabs = " &middot; ".join(
        f'<a href="/editor/{s}"{" aria-current=\"page\"" if s == slug else ""}>{t}</a>' for s, t, _ in EDITOR_PAGES
    )
    toc_html = "".join(f'<li><a href="#{a}">{t}</a></li>' for a, t in toc)
    toc_block = f'<nav class="toc" aria-label="On this page"><p>On this page</p><ul>{toc_html}</ul></nav>' if len(toc) > 2 else ""
    crumbs = '<a href="/">Oxeon</a> / ' + ("Editor" if not slug else f'<a href="/editor/">Editor</a> / {html.escape(title)}')
    content = f"""      <p class="crumbs">{crumbs}</p>
      <h1>{inline(heading)}</h1>
      <p class="doc-lede">{inline(lede)}</p>
      <p class="pager-links">{tabs}</p>
      {toc_block}
      <article class="prose">
{body}
      </article>"""
    return page(f"/editor/{slug}", heading, description, content, "Editor")


def example_files(ex: dict) -> list[str]:
    if "files" in ex:
        return ex["files"]
    return [ex["file"], *ex.get("extra_files", [])]


MOD_ASSETS = "crates/oxeon/examples/assets/mods"


def game_of(ex: dict, f: str) -> str | None:
    """The Rust game a mod runs in (a Cargo example of the `oxeon` crate):
    `examples/<name>.rs` for a mod in its assets, or the example's `game`."""
    if ex.get("game") and f == ex.get("file"):
        return ex["game"]
    p = pathlib.PurePosixPath(f)
    if str(p.parent) != MOD_ASSETS:
        return None
    game = f"crates/oxeon/examples/{p.stem}.rs"
    if not (ROOT / game).is_file():
        raise SystemExit(f"{f} has no game to run in: add {game}")
    return game


def code_tabs(name: str, tabs: list[tuple[str, str]]) -> str:
    """Code windows under tabs (`(label, html)` each), switched without
    scripts: a radio button per tab."""
    group = f"tabs-{slugify(name)}"
    radios = "".join(
        f'<input type="radio" class="tab-radio tab-radio-{i}" name="{group}" id="{group}-{i}"{" checked" if i == 0 else ""}>'
        for i in range(len(tabs))
    )
    labels = "".join(f'<label for="{group}-{i}">{html.escape(label)}</label>' for i, (label, _) in enumerate(tabs))
    panels = "\n".join(f'<div class="tab-panel tab-panel-{i}">\n{body}\n</div>' for i, (_, body) in enumerate(tabs))
    return f'<div class="code-tabs">{radios}<div class="tab-bar">{labels}</div>\n{panels}\n</div>'


def status_block(ex: dict) -> str:
    cls, label = STATUS[ex["status"]]
    works, _ = markdown(ex["works"])
    return f'<div class="status status-{ex["status"]}"><span class="pill {cls}">{label}</span>{works}</div>'


def build_example(ex: dict, prev: dict | None, nxt: dict | None) -> str:
    files = example_files(ex)

    def one(f: str) -> str:
        link = f'<p class="source-link"><a href="{SOURCE}/{f}">{html.escape(f)} on GitHub</a></p>'
        lang = "rust" if f.endswith(".rs") else "oxeon"
        return f"{code_window((ROOT / f).read_text(), lang, f)}\n{link}"

    def window(f: str) -> str:
        # A mod, with the game it runs in.
        game = game_of(ex, f)
        if game:
            return code_tabs(pathlib.Path(f).stem, [("Oxeon", one(f)), ("Rust", one(game))])
        return one(f)

    sections = re.split(r"(?m)^(?=## )", ex["body"].strip())
    parts, placed = [], set()
    for section in sections:
        parts.append(markdown(section)[0])
        m = re.match(r"## (\S+\.ox)\b", section)
        f = next((f for f in files if m and pathlib.Path(f).name == m.group(1)), None)
        if f:
            parts.append(window(f))
            placed.add(f)
    body = "\n".join(parts)
    windows = []
    for f in files:
        if f not in placed:
            label = pathlib.Path(f).name
            windows.append(f'<h2 id="{slugify(label)}">{html.escape(label)}</h2>\n{window(f)}')
    pager = []
    if prev:
        pager.append(f'<a href="/examples/{prev["slug"]}/">&larr; {html.escape(prev["title"])}</a>')
    else:
        pager.append('<a href="/examples/">&larr; All examples</a>')
    if nxt:
        pager.append(f'<a href="/examples/{nxt["slug"]}/">{html.escape(nxt["title"])} &rarr;</a>')
    else:
        pager.append('<a href="/learn/">Language guide &rarr;</a>')
    content = f"""      <p class="crumbs"><a href="/">Oxeon</a> / <a href="/examples/">Examples</a> / {html.escape(ex["title"])}</p>
      <h1>{html.escape(ex["title"])}</h1>
      <p class="doc-lede">{inline(ex["summary"])}</p>
      {status_block(ex)}
      <article class="prose">
{body}
{chr(10).join(windows)}
      </article>
      <nav class="pager-links" aria-label="More examples">{"".join(pager)}</nav>"""
    return page(f"/examples/{ex['slug']}/", ex["title"], ex["summary"], content, "Examples")


def build_example_index(examples: list[dict]) -> str:
    cards = []
    for ex in examples:
        cls, label = STATUS[ex["status"]]
        cards.append(
            f'<li class="feature example-card"><a href="/examples/{ex["slug"]}/">'
            f'<div class="feature-head"><h2>{html.escape(ex["title"])}</h2><span class="pill {cls}">{label}</span></div>'
            f'<p>{inline(ex["summary"])}</p></a></li>'
        )
    description = "Annotated Oxeon code: complete mods that run in Bevy today, and one example for each language feature, each marked with what works today."
    content = f"""      <p class="crumbs"><a href="/">Oxeon</a> / Examples</p>
      <h1>Examples</h1>
      <p class="doc-lede">Start with <a href="/examples/mods/">Mods that run today</a>: complete mods from Oxeon's test suite. The other examples each cover one part of the language. They show the full design, including parts that aren't implemented yet, and each page says what works today.</p>
      <ul class="features example-grid">
{chr(10).join(cards)}
      </ul>"""
    return page("/examples/", "Examples", description, content, "Examples")


# ---- Documentation pages (/docs/<version>/) ----

STD_AREAS = {
    "option": "`Option`", "result": "`Result`", "vec": "`Vec` and slices", "array": "Arrays", "str": "`str`",
    "string": "`String`", "char": "`char`", "num": "Numbers", "iter": "Iterators",
    "coll": "Collections", "mem": "`std::mem`", "marker": "`std::marker`", "cmp": "`std::cmp`",
    "smart": "`Rc`, `Cell`, `RefCell`, `Arc`", "traits": "`Default` and other traits",
    "time": "`std::time`", "path": "`std::path`", "net": "`std::net`", "fmt": "Formatting", "ops": "Ranges",
    "sync": "`std::sync` and atomics", "process": "`std::process`",
}


def std_coverage() -> str:
    """The standard library survey's table (crates/oxeon-compiler/tests/std_survey.tsv,
    whose statuses a test checks): for each area, how many of its uses work."""
    counts: dict[str, list[int]] = {}
    for line in (ROOT / "crates/oxeon-compiler/tests/std_survey.tsv").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        area, status = line.split("\t")[:2]
        c = counts.setdefault(area, [0, 0])
        c[0] += status == "ok"
        c[1] += 1
    unknown = set(counts) - set(STD_AREAS)
    if unknown:
        raise SystemExit(f"std_survey.tsv: areas without a name: {sorted(unknown)}")
    ok, total = sum(c[0] for c in counts.values()), sum(c[1] for c in counts.values())
    rows = "\n".join(f"| {STD_AREAS[a]} | {c[0]} of {c[1]} |" for a, c in counts.items())
    return (f"Of {total} everyday uses of Rust's standard library, **{ok} work** today. "
            "The test suite checks each one, so this table is always current:\n\n"
            f"| Area | Works |\n|---|---|\n{rows}")


def unreleased_changes() -> str:
    """The changelog's entries not yet released: one file each in
    website/content/docs/changes/ (so pull requests don't edit the same
    lines), in the order they were committed."""
    entries = [f.read_text().strip() for f in changes_in_order()]
    return "\n".join(e for e in entries if e)


def changes_in_order() -> list[pathlib.Path]:
    """The files in website/content/docs/changes/, oldest commit first; files
    not committed yet come last. scripts/fold-changes.py folds them in this
    order too."""
    files = list((CONTENT / "docs" / "changes").glob("*.md"))
    added = {}
    try:
        log = subprocess.run(
            ["git", "log", "--diff-filter=A", "--name-only", "--format=%x00%ct", "--", str(CONTENT / "docs" / "changes")],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stdout
    except (OSError, subprocess.CalledProcessError):
        log = ""
    for chunk in log.split("\0")[1:]:
        lines = chunk.strip().splitlines()
        for name in lines[1:]:
            # The log is newest first: the last time a file was added wins.
            added[pathlib.Path(name).name] = int(lines[0])
    return sorted(files, key=lambda f: (added.get(f.name, float("inf")), f.name))


def error_index() -> str:
    """The error codes' explanations (crates/oxeon-diagnostics/errors/,
    which `oxeon explain` prints), one section each: `## E0308` (linked as
    `#e0308`), its title, then its text. Its examples are shown, not
    compiled here: crates/oxeon-cli/tests/explain.rs checks them."""
    out = []
    for f in sorted((ROOT / "crates" / "oxeon-diagnostics" / "errors").glob("E*.md")):
        text = f.read_text()
        head, rest = text.split("\n", 1)
        code, title = re.match(r"# (E\d{4}): (.*)", head).groups()
        rest = re.sub(r"^```oxeon,(fail|program|ignore)$", "```oxeon,ignore", rest, flags=re.M)
        out.append(f"## {code}\n\n**{title}**\n{rest.rstrip()}")
    return "\n\n".join(out)


def read_docs() -> list[dict]:
    """The pages in docs.toml order: slug, group, title, description, body."""
    index = tomllib.loads((CONTENT / "docs.toml").read_text())
    pages = []
    for group in index["group"]:
        for slug in group["pages"]:
            # The contribution guide is the repository's, which GitHub shows.
            source = ROOT / "CONTRIBUTING.md" if slug == "contributing" else CONTENT / "docs" / f"{slug}.md"
            text = source.read_text()
            title = re.match(r"# (.*)", text).group(1)
            description = re.search(r"^> (.*)$", text, re.M).group(1)
            body = re.sub(r"^> .*\n", "", text.split("\n", 1)[1], count=1, flags=re.M).strip()
            body = body.replace("{{std-coverage}}", std_coverage())
            body = body.replace("{{unreleased}}", unreleased_changes())
            body = body.replace("{{error-index}}", error_index())
            pages.append({"slug": slug, "group": group["title"], "title": title,
                          "description": description, "body": body})
    return pages


# ---- The book ----

def read_book() -> list[dict]:
    """The chapters in book.toml order: slug, part, number, title, description, body."""
    index = tomllib.loads((CONTENT / "book.toml").read_text())
    chapters = []
    for part in index["part"]:
        for slug in part["chapters"]:
            text = (CONTENT / "book" / f"{slug}.md").read_text()
            title = re.match(r"# (.*)", text).group(1)
            description = re.search(r"^> (.*)$", text, re.M).group(1)
            body = re.sub(r"^> .*\n", "", text.split("\n", 1)[1], count=1, flags=re.M).strip()
            chapters.append({"slug": slug, "part": part["title"], "number": len(chapters) + 1,
                             "title": title, "description": description, "body": body})
    return chapters


def book_sidebar(chapters: list[dict], current: str | None) -> str:
    parts, out = [], []
    for c in chapters:
        if c["part"] not in parts:
            parts.append(c["part"])
    for part in parts:
        items = "".join(
            f'<li><a href="/book/{c["slug"]}/"{" aria-current=\"page\"" if c["slug"] == current else ""}>'
            f'{c["number"]}. {html.escape(c["title"])}</a></li>'
            for c in chapters if c["part"] == part
        )
        out.append(f'<p class="docs-group">{html.escape(part)}</p><ul>{items}</ul>')
    return (f'<nav class="docs-nav" aria-label="The Oxeon book">'
            f'<p class="docs-version"><a href="/book/">The Oxeon book</a></p>{"".join(out)}</nav>')


def build_book(chapters: list[dict]) -> dict[str, str]:
    out = {}
    for i, c in enumerate(chapters):
        body, toc = markdown(c["body"])
        prev = chapters[i - 1] if i > 0 else None
        nxt = chapters[i + 1] if i + 1 < len(chapters) else None
        pager = []
        if prev:
            pager.append(f'<a href="/book/{prev["slug"]}/">&larr; {prev["number"]}. {html.escape(prev["title"])}</a>')
        if nxt:
            pager.append(f'<a href="/book/{nxt["slug"]}/">{nxt["number"]}. {html.escape(nxt["title"])} &rarr;</a>')
        toc_html = "".join(f'<li><a href="#{a}">{t}</a></li>' for a, t in toc)
        toc_block = f'<nav class="toc" aria-label="In this chapter"><p>In this chapter</p><ul>{toc_html}</ul></nav>' if len(toc) > 2 else ""
        content = f"""      <div class="docs-layout">
      {book_sidebar(chapters, c["slug"])}
      <div class="docs-main">
      <p class="crumbs"><a href="/">Oxeon</a> / <a href="/book/">Book</a> / {html.escape(c["part"])}</p>
      <h1>{c["number"]}. {html.escape(c["title"])}</h1>
      <p class="doc-lede">{inline(c["description"])}</p>
      {toc_block}
      <article class="prose">
{body}
      </article>
      <nav class="pager-links" aria-label="More chapters">{"".join(pager)}</nav>
      </div>
      </div>"""
        script = "/book-run.js" if 'class="runnable"' in body else None
        out[f"book/{c['slug']}/index.html"] = page(f"/book/{c['slug']}/", f"{c['title']} · The Oxeon book", c["description"], content, "Book", script=script)
    parts = []
    for c in chapters:
        if c["part"] not in [p for p, _ in parts]:
            parts.append((c["part"], []))
        parts[-1][1].append(c)
    sections = "".join(
        f'<h2 id="{slugify(part)}">{html.escape(part)}</h2><ol class="book-contents" start="{cs[0]["number"]}">'
        + "".join(f'<li><a href="/book/{c["slug"]}/">{html.escape(c["title"])}</a>: {inline(c["description"])}</li>' for c in cs)
        + "</ol>"
        for part, cs in parts
    )
    description = "The Oxeon book: learn the language from your first program to modding Bevy games, with examples the test suite runs."
    content = f"""      <div class="docs-layout">
      {book_sidebar(chapters, None)}
      <div class="docs-main">
      <p class="crumbs"><a href="/">Oxeon</a> / Book</p>
      <h1>The Oxeon book</h1>
      <p class="doc-lede">Learn Oxeon from your first program to mods for Bevy games. Read it in order, or jump to a chapter. Every program in it is compiled and run by the test suite, and its output is checked against what the book shows.</p>
      <article class="prose">
{sections}
      </article>
      </div>
      </div>"""
    out["book/index.html"] = page("/book/", "The Oxeon book", description, content, "Book")
    return out


def doc_versions(current: str) -> list[str]:
    """The versions with documentation: the current one and frozen earlier ones, newest first."""
    found = {p.name for p in (SITE / "docs").glob("*") if p.is_dir() and re.fullmatch(r"\d+\.\d+\.\d+", p.name)}
    found.add(current)
    return sorted(found, key=lambda v: tuple(int(x) for x in v.split(".")), reverse=True)


def docs_sidebar(pages: list[dict], base: str, current_slug: str | None, version: str, all_versions: list[str]) -> str:
    groups, out = [], []
    for p in pages:
        if p["group"] not in groups:
            groups.append(p["group"])
    for g in groups:
        items = "".join(
            f'<li><a href="{base}{p["slug"]}/"{" aria-current=\"page\"" if p["slug"] == current_slug else ""}>{html.escape(p["title"])}</a></li>'
            for p in pages if p["group"] == g
        )
        out.append(f'<p class="docs-group">{html.escape(g)}</p><ul>{items}</ul>')
    versions = " ".join(
        f'<a href="/docs/{v}/"{" aria-current=\"true\"" if v == version else ""}>{v}</a>' for v in all_versions
    )
    return (f'<nav class="docs-nav" aria-label="Documentation">'
            f'<p class="docs-version">Oxeon {version} &middot; <a href="/docs/latest/">latest</a></p>'
            f'{"".join(out)}<p class="docs-group">Versions</p><p class="docs-versions">{versions}</p></nav>')


def build_doc_page(pages: list[dict], i: int, base: str, version: str, all_versions: list[str], canonical: str) -> str:
    p = pages[i]
    body, toc = markdown(p["body"])
    prev = pages[i - 1] if i > 0 else None
    nxt = pages[i + 1] if i + 1 < len(pages) else None
    pager = []
    if prev:
        pager.append(f'<a href="{base}{prev["slug"]}/">&larr; {html.escape(prev["title"])}</a>')
    if nxt:
        pager.append(f'<a href="{base}{nxt["slug"]}/">{html.escape(nxt["title"])} &rarr;</a>')
    toc_html = "".join(f'<li><a href="#{a}">{t}</a></li>' for a, t in toc)
    toc_block = f'<nav class="toc" aria-label="On this page"><p>On this page</p><ul>{toc_html}</ul></nav>' if len(toc) > 2 else ""
    content = f"""      <div class="docs-layout">
      {docs_sidebar(pages, base, p["slug"], version, all_versions)}
      <div class="docs-main">
      <p class="crumbs"><a href="/">Oxeon</a> / <a href="{base}">Docs</a> / {html.escape(p["group"])}</p>
      <h1>{html.escape(p["title"])}</h1>
      <p class="doc-lede">{inline(p["description"])}</p>
      {toc_block}
      <article class="prose">
{body}
      </article>
      <nav class="pager-links" aria-label="More documentation">{"".join(pager)}</nav>
      </div>
      </div>"""
    return page(f"{base}{p['slug']}/", p["title"], p["description"], content, "Docs", canonical=canonical)


def build_doc_index(pages: list[dict], base: str, version: str, all_versions: list[str], canonical: str) -> str:
    groups = []
    for p in pages:
        if p["group"] not in groups:
            groups.append(p["group"])
    sections = []
    for g in groups:
        cards = "".join(
            f'<li class="feature example-card"><a href="{base}{p["slug"]}/"><div class="feature-head"><h3>{html.escape(p["title"])}</h3></div>'
            f'<p>{inline(p["description"])}</p></a></li>'
            for p in pages if p["group"] == g
        )
        sections.append(f'<h2 id="{slugify(g)}">{html.escape(g)}</h2><ul class="features example-grid">{cards}</ul>')
    description = f"The Oxeon documentation for version {version}: the language, its Bevy ECS integration, the WebAssembly sandbox, the compiler, and troubleshooting."
    content = f"""      <div class="docs-layout">
      {docs_sidebar(pages, base, None, version, all_versions)}
      <div class="docs-main">
      <p class="crumbs"><a href="/">Oxeon</a> / Docs</p>
      <h1>Oxeon documentation</h1>
      <p class="doc-lede">For Oxeon {version}, the latest release. Every Oxeon example on these pages is compiled by the test suite; features that aren't implemented yet are marked as planned. New to Oxeon? Start with the <a href="{base}introduction/">introduction</a>, or try the <a href="/play/">playground</a>.</p>
      <article class="prose">
{"".join(sections)}
      </article>
      </div>
      </div>"""
    return page(base, "Documentation", description, content, "Docs", canonical=canonical)


def build_docs(pages: list[dict], current: str, snapshot: bool) -> dict[str, str]:
    """latest/, and with `snapshot` the current version's copy (whose
    canonical is latest/ until a newer version comes out)."""
    out = {}
    all_versions = doc_versions(current)
    bases = [("/docs/latest/", "/docs/latest/")]
    if snapshot:
        bases.append((f"/docs/{current}/", "/docs/latest/"))
    for base, canon in bases:
        rel = base.strip("/")
        out[f"{rel}/index.html"] = build_doc_index(pages, base, current, all_versions, canon)
        for i, p in enumerate(pages):
            out[f"{rel}/{p['slug']}/index.html"] = build_doc_page(pages, i, base, current, all_versions, f"{canon}{p['slug']}/")
    return out


FROZEN = "<!-- frozen: an earlier release's documentation -->"


def kept_docs(current: str, snapshot: bool) -> dict[str, str]:
    """Versions' copies as released, with their list of versions refreshed.
    The current version's is left as it is (unless `snapshot` rewrites it).
    Earlier ones are frozen once: canonical to themselves, links in the text
    to their own version, and a banner pointing at the latest release. The
    site's navigation (the top bar, the sidebar's "latest" link) still leads
    to the latest docs."""
    out = {}
    all_versions = doc_versions(current)
    for d in (SITE / "docs").glob("*"):
        v = d.name
        if not d.is_dir() or v == "latest" or not re.fullmatch(r"\d+\.\d+\.\d+", v):
            continue
        if v == current and snapshot:
            continue
        for f in d.rglob("index.html"):
            text = f.read_text()
            if v != current and FROZEN not in text:
                rel = "/" + str(f.parent.relative_to(SITE)) + "/"
                latest = rel.replace(f"/docs/{v}/", "/docs/latest/")
                head, main = text.split('<div class="docs-main">', 1)
                text = head + '<div class="docs-main">' + main.replace('href="/docs/latest/', f'href="/docs/{v}/')
                text = re.sub(r'<link rel="canonical" href="[^"]*">', f'<link rel="canonical" href="{ORIGIN}{rel}">', text)
                text = re.sub(r'<meta property="og:url" content="[^"]*">', f'<meta property="og:url" content="{ORIGIN}{rel}">', text)
                banner = (f'{FROZEN}\n      <p class="docs-old">This is the documentation for Oxeon {v}, an earlier release. '
                          f'<a href="{latest}">See this page for the latest release</a>.</p>')
                text = text.replace('<div class="docs-main">', f'<div class="docs-main">\n      {banner}', 1)
            versions = " ".join(
                f'<a href="/docs/{x}/"{" aria-current=\"true\"" if x == v else ""}>{x}</a>' for x in all_versions
            )
            text = re.sub(r'<p class="docs-versions">.*?</p>', f'<p class="docs-versions">{versions}</p>', text, count=1)
            out[str(f.relative_to(SITE))] = text
    return out


# ---- Plain-text versions for AI tools (https://llmstxt.org) ----

def strip_md_links(text: str) -> str:
    """Makes site-relative links absolute, so the text works on its own."""
    return re.sub(r"\]\((/[^)]*)\)", lambda m: f"]({ORIGIN}{m.group(1)})", text)


def build_llms_txt(examples: list[dict], description: str, docs: list[dict] | None = None) -> str:
    lines = [
        "# Oxeon",
        "",
        "> Oxeon is a Rust-like scripting language for modding games made with the Bevy engine. "
        "Mods are .ox files with Rust's syntax and semantics, compiled to WebAssembly and run sandboxed in Wasmtime, "
        "using Bevy's own ECS (Query, Res, schedules) and reflection. It's open source (MIT OR Apache-2.0) and in early development.",
        "",
        "Oxeon is not Rust and can't use crates from crates.io. A mod uses the language, a small built-in prelude "
        "(Option, Result) and the components the game exposes with `app.expose_to_mods::<T>()`. "
        "Many Rust features are designed but not implemented yet; the guide lists exactly what works today. "
        "When writing Oxeon code, stay within that list.",
        "",
        f"These docs describe Oxeon {versions()[0]} (the `oxeon` crates) and the VS Code extension {versions()[1]}, "
        f"the latest releases. Official sources: this site ({ORIGIN}/) and the GitHub repository ({REPO}).",
        "",
        "## Docs",
        "",
        f"- [Documentation]({ORIGIN}/docs/latest/): the language, its Bevy ECS integration, the sandbox and the compiler, page by page (versioned: /docs/<version>/)",
        f"- [The Oxeon book]({ORIGIN}/book/): learning Oxeon from a first program to mods for Bevy games, chapter by chapter",
        *[f"  - [{d['title']}]({ORIGIN}/docs/latest/{d['slug']}/): {d['description']}" for d in (docs or [])],
        f"- [Language guide]({ORIGIN}/learn/): what Oxeon is, a first mod, how mods run, what works today, what's planned, and how it differs from Rust",
        f"- [Full documentation as plain text]({ORIGIN}/llms-full.txt): the guide and every example with its source code, in one file",
        "",
        "## Examples",
        "",
    ]
    for ex in examples:
        lines.append(f"- [{ex['title']}]({ORIGIN}/examples/{ex['slug']}/): {ex['summary']} Status: {STATUS[ex['status']][1].lower()}.")
    lines += [
        "",
        "## Project",
        "",
        f"- [Source code]({REPO}): the compiler, runtime, Bevy plugin, language server and VS Code extension",
        f"- [Design]({SOURCE}/docs/DESIGN.md): the decisions behind the language and the reasons for them",
        f"- [Roadmap]({SOURCE}/docs/ROADMAP.md): what's done and what comes next",
        "- [oxeon on crates.io](https://crates.io/crates/oxeon): the Bevy plugin crate that games depend on",
        "",
        "## Optional",
        "",
        "- [VS Code extension](https://marketplace.visualstudio.com/items?itemName=oxeon.oxeon): highlighting and the language server",
        "",
    ]
    return "\n".join(lines)


def build_llms_full(guide: str, examples: list[dict], docs: list[dict] | None = None, book: list[dict] | None = None) -> str:
    parts = [
        "# Oxeon documentation",
        "",
        f"Source: {ORIGIN}/ . This file is generated from the pages of oxeon.dev, for AI tools and offline reading.",
        f"Version: Oxeon {versions()[0]} (the `oxeon` crates), VS Code extension {versions()[1]}. Repository: {REPO}",
        "",
        strip_md_links(guide.split("\n", 1)[1].strip()),
        "",
        f"# Documentation (Oxeon {versions()[0]})",
        "",
    ]
    for d in docs or []:
        body = re.sub(
            r"^```(\w+)[^\n]* file=(\S+)(?: anchor=(\S+))?\n```$",
            lambda m: f"```{'rust' if m.group(1) in ('oxeon', 'rust') else m.group(1)}\n// {m.group(2)}\n{include_code(m.group(2), m.group(3))}\n```",
            d["body"],
            flags=re.M,
        )
        body = re.sub(r"^## ", "### ", body, flags=re.M)
        body = re.sub(r"^```oxeon(?:,(?:fragment|ignore))?$", "```rust", body, flags=re.M)
        parts += [f"## {d['title']}", "", f"Page: {ORIGIN}/docs/latest/{d['slug']}/", "", d["description"], "", strip_md_links(body), ""]
    if book:
        parts += ["# The Oxeon book", ""]
    for c in book or []:
        body = re.sub(r"^## ", "### ", c["body"], flags=re.M)
        body = re.sub(r"^```oxeon(?:,\w+)?$", "```rust", body, flags=re.M)
        body = re.sub(r"^```text,\w+$", "```text", body, flags=re.M)
        parts += [f"## {c['number']}. {c['title']}", "", f"Page: {ORIGIN}/book/{c['slug']}/", "", c["description"], "", strip_md_links(body), ""]
    parts += [
        "# Examples",
        "",
    ]
    for ex in examples:
        parts += [
            f"## Example: {ex['title']}",
            "",
            f"Page: {ORIGIN}/examples/{ex['slug']}/",
            "",
            f"Status: {STATUS[ex['status']][1]}. {strip_md_links(ex['works'])}",
            "",
            strip_md_links(re.sub(r"^## ", "### ", ex["body"].strip(), flags=re.M)),
            "",
        ]
        for f in example_files(ex):
            parts += [f"### {f}", "", "```rust", (ROOT / f).read_text().rstrip("\n"), "```", ""]
            game = game_of(ex, f)
            if game:
                parts += [f"### {game} (the game it runs in)", "", "```rust", (ROOT / game).read_text().rstrip("\n"), "```", ""]
    return "\n".join(parts)


def build_sitemap(pages: list[tuple[str, str]]) -> str:
    """`pages`: each page's path, and when its sources last changed."""
    urls = "\n".join(f"  <url><loc>{ORIGIN}{p}</loc><lastmod>{d}</lastmod></url>" for p, d in pages)
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
{urls}
</urlset>
"""


# ---- Crawlers and security contact ----

# Who may crawl oxeon.dev, by purpose. Everything here is public
# documentation, and every group is allowed: search engines (so people find
# the docs), AI search and assistants that fetch a page when asked (they
# cite and link it), and AI training crawlers (so models learn Oxeon's
# syntax and API, which helps coding agents write correct Oxeon). Only the
# playground's build assets are kept out of crawls: they're megabytes of
# WebAssembly with nothing to index. Names change: check each provider's
# documentation when editing.
CRAWLERS = [
    ("Search engines", ["Googlebot", "Bingbot", "DuckDuckBot", "Applebot", "YandexBot"]),
    (
        "AI search and assistants (fetch pages to answer, and link them)",
        ["OAI-SearchBot", "ChatGPT-User", "Claude-SearchBot", "Claude-User", "PerplexityBot",
         "Perplexity-User", "DuckAssistBot", "MistralAI-User"],
    ),
    (
        "AI training (allowed: models that know Oxeon write better Oxeon)",
        ["GPTBot", "ClaudeBot", "Google-Extended", "Applebot-Extended", "CCBot", "meta-externalagent", "Amazonbot"],
    ),
]


def build_robots() -> str:
    lines = [
        "# oxeon.dev: public documentation for the Oxeon language. Generated by",
        "# scripts/build-website.py, which explains the policy.",
        "",
        "User-agent: *",
        "Allow: /",
        "Disallow: /play/assets/",
        "",
    ]
    for purpose, agents in CRAWLERS:
        lines.append(f"# {purpose}")
        lines += [f"User-agent: {a}" for a in agents]
        lines += ["Allow: /", "Disallow: /play/assets/", ""]
    lines.append(f"Sitemap: {ORIGIN}/sitemap.xml")
    return "\n".join(lines) + "\n"


def security_txt_problems() -> list[str]:
    """security.txt must exist and not expire within a month (RFC 9116)."""
    path = SITE / ".well-known/security.txt"
    if not path.exists():
        return [".well-known/security.txt is missing"]
    m = re.search(r"^Expires: (\d{4}-\d{2}-\d{2})", path.read_text(), re.M)
    if not m:
        return [".well-known/security.txt has no Expires line"]
    if datetime.date.fromisoformat(m.group(1)) - datetime.date.today() < datetime.timedelta(days=30):
        return [f".well-known/security.txt expires on {m.group(1)}: move Expires forward (at most a year)"]
    return []


def read_examples() -> list[dict]:
    """The example pages: one file per example in content/examples/, in `order`."""
    found = [tomllib.loads(f.read_text()) for f in sorted((CONTENT / "examples").glob("*.toml"))]
    return sorted(found, key=lambda e: e["order"])


def main() -> int:
    check = "--check" in sys.argv[1:]
    release = "--release" in sys.argv[1:]
    guide, title, description = read_guide()
    examples = read_examples()
    docs = read_docs()
    book = read_book()
    current = versions()[0]
    # The current version's copy is written once, after the version bump.
    snapshot = release or not (SITE / "docs" / current).is_dir()

    out = {
        "learn/index.html": build_learn(guide, title, description),
        "examples/index.html": build_example_index(examples),
        **{f"editor/{slug}index.html": build_editor(slug, title, src) for slug, title, src in EDITOR_PAGES},
        "llms.txt": build_llms_txt(examples, description, docs),
        "llms-full.txt": build_llms_full(guide, examples, docs, book),
        "sitemap.xml": build_sitemap(
            [
                ("/", last_changed("website/content/index.html", "docs/ROADMAP.md")),
                ("/learn/", last_changed("website/content/guide.md")),
                ("/examples/", last_changed("website/content/examples")),
                ("/play/", last_changed("playground")),
                ("/editor/", last_changed("website/content/editor/index.md")),
                ("/editor/plugins/", last_changed("website/content/editor/plugins.md")),
                ("/editor/api/", last_changed("docs/editor/API.md")),
            ]
            + [
                (f"/examples/{e['slug']}/", last_changed(f"website/content/examples/{e['slug']}.toml", *example_files(e), *filter(None, (game_of(e, f) for f in example_files(e)))))
                for e in examples
            ]
            + [("/book/", last_changed("website/content/book.toml", "website/content/book"))]
            + [(f"/book/{c['slug']}/", last_changed(f"website/content/book/{c['slug']}.md")) for c in book]
            + [("/docs/latest/", last_changed("website/content/docs.toml", "website/content/docs"))]
            + [(f"/docs/latest/{d['slug']}/", last_changed("CONTRIBUTING.md" if d["slug"] == "contributing" else f"website/content/docs/{d['slug']}.md")) for d in docs]
            + [
                ("/" + str(p.parent.relative_to(SITE)) + "/", last_changed(str(p.parent.relative_to(ROOT))))
                for v in doc_versions(current) if v != current
                for p in sorted((SITE / "docs" / v).rglob("index.html"))
            ]
        ),
        "robots.txt": build_robots(),
        "index.html": build_home(),
        # The playground page's source; `scripts/build-playground.sh` builds
        # it into play/index.html (not committed).
        "../playground/web/index.html": with_nav((ROOT / "playground" / "web" / "index.html").read_text(), "Playground"),
    }
    out.update(build_docs(docs, current, snapshot))
    out.update(build_book(book))
    out.update(kept_docs(current, snapshot))
    for i, ex in enumerate(examples):
        prev = examples[i - 1] if i > 0 else None
        nxt = examples[i + 1] if i + 1 < len(examples) else None
        out[f"examples/{ex['slug']}/index.html"] = build_example(ex, prev, nxt)

    # Example pages that no longer have a source entry.
    stale = [p for p in (SITE / "examples").glob("*/index.html") if p.parent.name not in {e["slug"] for e in examples}]

    # `lastmod` dates come from git, so they move when a change is committed:
    # the check doesn't compare them. It compares only what's committed:
    # the released versions' docs and the playground page.
    def same(path: str, text: str) -> bool:
        dest = SITE / path
        if not dest.exists():
            return False
        undated = lambda t: re.sub(r"<lastmod>[^<]*</lastmod>", "", t)
        return undated(dest.read_text()) == undated(text)

    if check:
        committed = {p: text for p, text in out.items() if p.startswith("../") or re.match(r"docs/\d+\.\d+\.\d+/", p)}
        problems = [p for p, text in committed.items() if not same(p, text)]
        problems += security_txt_problems()
        if problems:
            print("Committed website files are out of date:", *problems, sep="\n  ")
            print("Run `python3 scripts/build-website.py` and commit the result.")
            return 1
        print(f"website builds; its committed files are up to date ({len(committed)} files)")
        return 0

    for p, text in out.items():
        dest = SITE / p
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(text)
    for p in stale:
        p.unlink()
        p.parent.rmdir()
    print(f"wrote {len(out)} files to website/")
    return 0


if __name__ == "__main__":
    sys.exit(main())
