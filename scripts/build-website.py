#!/usr/bin/env python3
"""Generates the documentation pages of oxeon.dev from their sources.

  website/content/guide.md       -> website/learn/index.html
  website/content/examples.toml  -> website/examples/index.html, website/examples/<slug>/index.html
  (both, plus the .ox files)     -> website/llms.txt, website/llms-full.txt, website/sitemap.xml
  (the crawler policy below)     -> website/robots.txt

The example pages embed the .ox files from the repository, so they can't drift
from the examples. Run it after changing any of those sources:

  python3 scripts/build-website.py          # write the generated files
  python3 scripts/build-website.py --check  # fail if they're out of date (CI)

Standard library only. The Markdown support is the small subset that
guide.md and examples.toml use: headings, paragraphs, lists, tables, fenced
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
            lang = line[3:].strip()
            j = i + 1
            while not lines[j].startswith("```"):
                j += 1
            code = "\n".join(lines[i + 1:j])
            label = ""
            first = code.split("\n", 1)[0]
            m = re.match(r"//\s*(\S+\.(?:ox|rs))$", first)
            if m:
                label = m.group(1)
            elif lang in ("rust",):
                label = "src/main.rs" if "fn main" in code else "Rust"
            elif lang in ("oxeon", "ox"):
                label = "Oxeon"
            elif lang in ("sh", "shell", "console"):
                label = "Terminal"
            out.append(code_window(code, lang, label))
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


# ---- Page template ----

NAV = [("/learn/", "Learn"), ("/examples/", "Examples"), ("/play/", "Playground"), ("/#roadmap", "Roadmap")]


def page(path: str, title: str, description: str, body: str, section: str) -> str:
    url = ORIGIN + path
    current = ' aria-current="page"'
    wide = ' class="nav-wide"'
    nav = "\n".join(
        f'          <li{wide if href.startswith("/#") else ""}><a href="{href}"{current if label == section else ""}>{label}</a></li>'
        for href, label in NAV
    )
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
  <link rel="stylesheet" href="/style.css">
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


def example_files(ex: dict) -> list[str]:
    if "files" in ex:
        return ex["files"]
    return [ex["file"], *ex.get("extra_files", [])]


def status_block(ex: dict) -> str:
    cls, label = STATUS[ex["status"]]
    works, _ = markdown(ex["works"])
    return f'<div class="status status-{ex["status"]}"><span class="pill {cls}">{label}</span>{works}</div>'


def build_example(ex: dict, prev: dict | None, nxt: dict | None) -> str:
    files = example_files(ex)

    def window(f: str) -> str:
        link = f'<p class="source-link"><a href="{SOURCE}/{f}">{html.escape(f)} on GitHub</a></p>'
        return f"{code_window((ROOT / f).read_text(), 'oxeon', f)}\n{link}"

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


# ---- Plain-text versions for AI tools (https://llmstxt.org) ----

def strip_md_links(text: str) -> str:
    """Makes site-relative links absolute, so the text works on its own."""
    return re.sub(r"\]\((/[^)]*)\)", lambda m: f"]({ORIGIN}{m.group(1)})", text)


def build_llms_txt(examples: list[dict], description: str) -> str:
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


def build_llms_full(guide: str, examples: list[dict]) -> str:
    parts = [
        "# Oxeon documentation",
        "",
        f"Source: {ORIGIN}/ . This file is generated from the pages of oxeon.dev, for AI tools and offline reading.",
        f"Version: Oxeon {versions()[0]} (the `oxeon` crates), VS Code extension {versions()[1]}. Repository: {REPO}",
        "",
        strip_md_links(guide.split("\n", 1)[1].strip()),
        "",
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


def main() -> int:
    check = "--check" in sys.argv[1:]
    guide, title, description = read_guide()
    examples = tomllib.loads((CONTENT / "examples.toml").read_text())["example"]

    out = {
        "learn/index.html": build_learn(guide, title, description),
        "examples/index.html": build_example_index(examples),
        "llms.txt": build_llms_txt(examples, description),
        "llms-full.txt": build_llms_full(guide, examples),
        "sitemap.xml": build_sitemap(
            [
                ("/", last_changed("website/index.html")),
                ("/learn/", last_changed("website/content/guide.md")),
                ("/examples/", last_changed("website/content/examples.toml")),
                ("/play/", last_changed("playground")),
            ]
            + [
                (f"/examples/{e['slug']}/", last_changed("website/content/examples.toml", *example_files(e)))
                for e in examples
            ]
        ),
        "robots.txt": build_robots(),
    }
    for i, ex in enumerate(examples):
        prev = examples[i - 1] if i > 0 else None
        nxt = examples[i + 1] if i + 1 < len(examples) else None
        out[f"examples/{ex['slug']}/index.html"] = build_example(ex, prev, nxt)

    # Example pages that no longer have a source entry.
    stale = [p for p in (SITE / "examples").glob("*/index.html") if p.parent.name not in {e["slug"] for e in examples}]

    # `lastmod` dates come from git, so they move when a change is committed:
    # the check doesn't compare them.
    def same(path: str, text: str) -> bool:
        dest = SITE / path
        if not dest.exists():
            return False
        undated = lambda t: re.sub(r"<lastmod>[^<]*</lastmod>", "", t)
        return undated(dest.read_text()) == undated(text)

    if check:
        problems = [p for p, text in out.items() if not same(p, text)]
        problems += security_txt_problems()
        problems += [str(p.relative_to(SITE)) for p in stale]
        if problems:
            print("Generated website files are out of date:", *problems, sep="\n  ")
            print("Run `python3 scripts/build-website.py` and commit the result.")
            return 1
        print(f"website docs are up to date ({len(out)} files)")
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
