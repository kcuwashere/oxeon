# Releasing

Every release updates **three things together**: the version, the changelog, and the website. CI (`release-sync.yml`) fails a pull request whose versions don't match what oxeon.dev shows.

## Crates (`oxeon`, `oxeon-*`)

1. Bump `version` under `[workspace.package]` in `Cargo.toml`, and the matching `version = "…"` of each internal crate under `[workspace.dependencies]`.
   Then update the playground's lock file, which has its own: `(cd playground && cargo update --offline -w)` (`scripts/build-playground.sh` builds with `--locked`).
   `crates/oxeon-game` (the game runner, outside the workspace) has its own version and lock file too: bump its `version` and its path dependencies' `version`s to the same (a test in `crates/oxeon-cli/tests/games.rs` checks them), then `(cd crates/oxeon-game && cargo update --offline -w)`.
2. Bump the crates outside the workspace too: `crates/oxeon-game` and `extensions/sqlite` (it pins `oxeon-host`), and update their lock files and `examples/programs/dodge/Cargo.lock` (it pins `oxeon-game`; the dodge test builds it `--locked`).
3. Update the website (see below).
4. Merge, then publish from a clean checkout of `main`: `cargo publish --workspace`. New crate names are rate-limited by crates.io, about one per ten minutes. `oxeon-standalone` (the runner `oxeon build` uses) is published with the rest; `oxeon build` needs the runner of its own version. Then `cargo publish --manifest-path crates/oxeon-game/Cargo.toml`: `oxeon run` needs `oxeon-game` of its own version for games (it doesn't fetch it from crates.io yet: the first release that publishes it can turn that on). It's published with its default features, without the compiler (`oxeon run` and `oxeon build` give it native code); `oxeon build` puts games on it, of its own version.
   Before publishing it, play `examples/programs/dodge` in a window on a machine with a display (`OXEON_GAME_RUNNER=<the runner> oxeon run` there, and the executable `oxeon build` makes): CI runs games headless only, with no graphics card, so a window opening, drawing the sprites and the text, and taking keys is checked by hand.

## Runners for other platforms

`oxeon build --target` puts programs on the runner (`oxeon-standalone`) of the target's platform, and `oxeon` carries the SHA-256 of each of its version's runners in `crates/oxeon-cli/runners.toml`. In the release's pull request, after the version bump:

1. Run **Actions → Runners → Run workflow** on the pull request's branch. It builds the five runners with the `runner` profile, each on its platform's machine, and runs programs built on Linux for every platform.
2. `scripts/runner-digests.sh <run-id>` downloads that run's runners and writes `runners.toml` (all five, of the new version, each for its platform). Commit it. `oxeon-standalone` doesn't depend on `oxeon-cli`, so the commit doesn't change the runners.
3. After the merge, make the GitHub release `v<version>` (its tag on the merge commit) with that run's five runner files, as `oxeon-standalone-<triple>` (`.exe` for Windows): `oxeon build --target` downloads them from there. Releases before 0.0.15 have none.

## VS Code extension

1. Bump `version` in `editors/vscode/package.json`, and turn the `Unreleased` section of `editors/vscode/CHANGELOG.md` into that version.
2. Update the website (see below).
3. Merge, then run **Actions → Release VS Code extension → Run workflow**. It publishes to the Visual Studio Marketplace (Trusted Publishing) and Open VSX.

## Changelog (every release)

Unreleased entries are files in `website/content/docs/changes/`, one per change. Run `python3 scripts/fold-changes.py` to move them into `website/content/docs/changelog.md` (where its `{{unreleased}}` marker is), then turn the entries under "Unreleased" into the release's section, keeping the marker under an empty "Unreleased".

## Website (every release)

In `website/content/index.html`:

- [ ] `data-version="crates"`: the crate version (hero badge)
- [ ] `data-version="vscode"`: the extension version (Get started → Editor support)
- [ ] Feature cards: status pills and descriptions reflect what's released
- [ ] Roadmap: completed and current milestones match `docs/ROADMAP.md`

Then run `python3 scripts/build-website.py` and commit `website/docs/<version>/`. After the version bump, its first run writes the docs' copy for the new version (`website/docs/<version>/`), and the previous version's copy gets a banner pointing at the latest docs. A version's copy is kept as released from then on: later changes only go to `website/docs/latest/`. To change the copy within the release's pull request (after the first run), use `--release`.

Check locally with `python3 scripts/check-website-versions.py`, then deploy once the release is out:

```sh
OXEON_VPS=user@host OXEON_SSH_KEY=~/.ssh/key deploy/deploy-website.sh
```
