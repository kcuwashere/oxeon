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
| `robots.txt`, `sitemap.xml` | Search engines. Add new pages to the sitemap and bump `<lastmod>` when content changes |
| `<32 hex chars>.txt` | IndexNow key (proves we own the site). `deploy-website.sh` pings IndexNow with it after each deploy |
| `BingSiteAuth.xml` | Bing Webmaster Tools ownership verification. Keep it, or Bing un-verifies the site |

## Deployment

The site runs on the project VPS behind Cloudflare:

```text
visitor ──https──▶ Cloudflare (oxeon.dev, proxied) ──Origin Rule: port 8443──▶ VPS: oxeon-web (nginx) ──▶ /srv/oxeon/site
```

- `deploy/deploy-website.sh` uploads this folder. Run it after changing the site.
- `deploy/oxeon-web/` holds the server setup: a standalone nginx instance (`oxeon-web.service`) that listens only on port 8443 and only accepts connections from Cloudflare. It's separate from the VPS's other services; port 443 belongs to another site, and port 80 is kept free for its certificate renewals.
- To set the server up again, copy `deploy/oxeon-web/` to the VPS and run `install.sh` as root. It's safe to re-run, and it also refreshes Cloudflare's IP ranges.

Keep feature statuses (the pills and the roadmap) in sync with `docs/ROADMAP.md`.
