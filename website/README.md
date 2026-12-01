# oxeon.dev

The Oxeon website: plain HTML and CSS with no build step.

```sh
python3 -m http.server 8000 --directory website   # preview at http://localhost:8000
```

The pages use root-relative paths (`/style.css`), so preview them through a server rather than opening the files directly.

| File | Purpose |
|---|---|
| `index.html`, `style.css` | The home page |
| `404.html` | Not-found page |
| `logo.svg`, `favicon.svg`, `apple-touch-icon.png` | Brand mark and icons, shared with the VS Code extension |
| `og.png` | Preview image for links shared on social media and chat |
| `content/guide.md` | Source of the language guide (`/learn/`) |
| `content/examples.toml` | Source of the example pages (`/examples/`): explanation and status for each example; the code comes from the `.ox` files in the repo |
| `learn/`, `examples/`, `llms.txt`, `llms-full.txt`, `sitemap.xml` | **Generated** by `scripts/build-website.py` from `content/` and the example `.ox` files. Don't edit them by hand |
| `play/` | **Built** by `scripts/build-playground.sh` from `playground/` (the game, the language server and the page). Not in git: build it before deploying, which `deploy-website.sh` checks |
| `robots.txt` | Search engines and AI crawlers: everything is allowed |
| `<32 hex chars>.txt` | IndexNow key (proves we own the site). `deploy-website.sh` pings IndexNow with it after each deploy |
| `BingSiteAuth.xml` | Bing Webmaster Tools ownership verification. Keep it, or Bing un-verifies the site |

## Deployment

The site runs on the project VPS behind Cloudflare:

```text
visitor ──https──▶ Cloudflare (oxeon.dev, proxied) ──Origin Rule: port 8443──▶ VPS: oxeon-web (nginx) ──▶ /srv/oxeon/site
```

- `deploy/deploy-website.sh` uploads this folder. Run it after changing the site. It uploads a minified copy made by `scripts/minify-website.py` (whitespace, comments and optional quotes removed from HTML, CSS and SVG), so edit the readable files here and never minify them in place.
- Images: run `python3 scripts/optimize-png.py <file>.png` on a new or changed PNG before committing it. It recompresses losslessly and refuses to write a file whose pixels would change.
- `deploy/oxeon-web/` holds the server setup: a standalone nginx instance (`oxeon-web.service`) that listens only on port 8443 and only accepts connections from Cloudflare. It's separate from the VPS's other services; port 443 belongs to another site, and port 80 is kept free for its certificate renewals.
- To set the server up again, copy `deploy/oxeon-web/` to the VPS and run `install.sh` as root. It's safe to re-run, and it also refreshes Cloudflare's IP ranges.
- Caching: pages, `llms.txt` and other text are revalidated on every visit (a cheap 304 when unchanged), so a deploy shows up on the next load. The stylesheet and images are referenced with a content hash (`/style.css?v=…`, added to the staged copy by `scripts/minify-website.py`) and cached for a year; a changed file gets a new URL. The playground's assets have hashes in their names and are cached for good too. Changing `nginx.conf` takes a re-run of `install.sh` on the server.

## Docs pages and AI tools

The guide and the examples are written once, in `content/`, and `scripts/build-website.py` turns them into HTML pages and into `llms.txt` and `llms-full.txt` ([llms.txt](https://llmstxt.org): plain-text summaries that AI assistants and coding tools read). After changing `content/`, an example `.ox` file, a mod in `crates/oxeon/examples/assets/mods/` or the game it runs in (`crates/oxeon/examples/<name>.rs`), or `docs/ROADMAP.md` (the home page's roadmap), run:

```sh
python3 scripts/build-website.py
```

CI and `deploy-website.sh` run it with `--check` and fail if the generated files are out of date.

Each example has a `status` and a `works` line saying what compiles today. Keep them honest: AI tools learn from these pages, and code they write follows what the pages say works. `oxeon build <file>` prints a note for every function it can't compile yet.

Keep feature statuses (the pills and the roadmap) in sync with `docs/ROADMAP.md`.
