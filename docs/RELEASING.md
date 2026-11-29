# Releasing

Every release updates **three things together**: the version, the changelog, and the website. CI (`release-sync.yml`) fails a pull request whose versions don't match what oxeon.dev shows.

## Crates (`oxeon`, `oxeon-*`)

1. Bump `version` under `[workspace.package]` in `Cargo.toml`, and the matching `version = "…"` of each internal crate under `[workspace.dependencies]`.
2. Update the website (see below).
3. Merge, then publish from a clean checkout of `main`: `cargo publish --workspace`. New crate names are rate-limited by crates.io, about one per ten minutes.

## VS Code extension

1. Bump `version` in `editors/vscode/package.json`, and turn the `Unreleased` section of `editors/vscode/CHANGELOG.md` into that version.
2. Update the website (see below).
3. Merge, then run **Actions → Release VS Code extension → Run workflow**. It publishes to the Visual Studio Marketplace (Trusted Publishing) and Open VSX.

## Website (every release)

In `website/index.html`:

- [ ] `data-version="crates"`: the crate version (hero badge)
- [ ] `data-version="vscode"`: the extension version (Get started → Editor support)
- [ ] Feature cards: status pills and descriptions reflect what's released
- [ ] Roadmap: completed and current milestones match `docs/ROADMAP.md`

Check locally with `python3 scripts/check-website-versions.py`, then deploy once the release is out:

```sh
OXEON_VPS=user@host OXEON_SSH_KEY=~/.ssh/key deploy/deploy-website.sh
```
