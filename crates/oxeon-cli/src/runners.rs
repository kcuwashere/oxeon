//! The runners `oxeon build --target` puts programs on for another
//! platform: the ones released with this version of oxeon (each GitHub
//! release `v<version>` has `oxeon-standalone-<triple>[.exe]`, and for
//! games `oxeon-game-<triple>[.exe]`), downloaded
//! once into `$OXEON_HOME/runners/<version>/<triple>/` (`~/.oxeon` by
//! default) and checked against the digests oxeon carries
//! (`runners.toml`, written by `scripts/runner-digests.sh` in a release's
//! pull request). A release's files can be replaced, but a published crate
//! can't: a runner is as trusted as the `oxeon` that downloads it.

use std::io::Write;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The SHA-256 of each runner released with this version, by target.
const DIGESTS: &str = include_str!("../runners.toml");

/// Where releases are downloaded from (`OXEON_RUNNER_URL` overrides it):
/// `<this>/v<version>/<file>`.
const RELEASES: &str = "https://github.com/kcuwashere/oxeon/releases/download";

/// The most a runner's download may be (`oxeon-standalone` is about 4 MB,
/// `oxeon-game`, with Bevy, about 40).
const LIMIT: u64 = 128 << 20;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The digest for `triple` in a `runners.toml` (`file`), in its table
/// `kind` (`sha256` for `oxeon-standalone`, `game-sha256` for
/// `oxeon-game`), if it's for `version`.
fn digest_in(file: &str, version: &str, kind: &str, triple: &str) -> Option<String> {
    let table: toml::Table = file.parse().ok()?;
    if table.get("version")?.as_str()? != version {
        return None;
    }
    Some(table.get(kind)?.get(triple)?.as_str()?.to_owned())
}

/// `bytes`' SHA-256, in lowercase hexadecimal.
pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The runner released with this version for `triple`, whose file is
/// `name`: from the cache, or downloaded into it. `None` if this version
/// wasn't released with one.
pub fn released(triple: &str, name: &str) -> Option<Result<PathBuf, String>> {
    released_kind("sha256", triple, name)
}

/// [`released`] for `oxeon-game`, the runner games are put on.
pub fn released_game(triple: &str, name: &str) -> Option<Result<PathBuf, String>> {
    released_kind("game-sha256", triple, name)
}

fn released_kind(kind: &str, triple: &str, name: &str) -> Option<Result<PathBuf, String>> {
    let base = std::env::var("OXEON_RUNNER_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| RELEASES.to_owned());
    released_from(
        DIGESTS,
        oxeon_package::git::oxeon_home,
        &base,
        kind,
        triple,
        name,
    )
}

/// [`released`], with the digests (a `runners.toml`, and which of its
/// tables), the home folder (`~/.oxeon`) and the releases' address given.
fn released_from(
    digests: &str,
    home: impl FnOnce() -> Result<PathBuf, String>,
    base: &str,
    kind: &str,
    triple: &str,
    name: &str,
) -> Option<Result<PathBuf, String>> {
    let want = digest_in(digests, VERSION, kind, triple)?;
    Some(home().and_then(|home| {
        fetch(
            base.trim_end_matches('/'),
            &cache(&home, triple),
            name,
            &want,
        )
    }))
}

/// The cache's folder for `triple`'s runner of this version, in `home`
/// (`~/.oxeon`).
fn cache(home: &Path, triple: &str) -> PathBuf {
    home.join("runners").join(VERSION).join(triple)
}

/// `dir/name` if it's there with the digest `want`; else downloads
/// `base/v<version>/name` into it, if its digest is `want`.
fn fetch(base: &str, dir: &Path, name: &str, want: &str) -> Result<PathBuf, String> {
    let path = dir.join(name);
    if let Ok(bytes) = std::fs::read(&path) {
        if sha256(&bytes) == want {
            return Ok(path);
        }
        eprintln!(
            "warning: the cached runner `{}` isn't the one released (its SHA-256 differs): downloading it again",
            path.display()
        );
    }
    let url = format!("{base}/v{VERSION}/{name}");
    eprintln!("{:>12} {url}", "Downloading");
    let bytes = download(&url)?;
    let got = sha256(&bytes);
    if got != want {
        return Err(format!(
            "the runner downloaded from {url} isn't the one oxeon {VERSION} was released with: its SHA-256 is {got}, not {want}"
        ));
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("could not make the folder `{}`: {e}", dir.display()))?;
    // Written beside it, then renamed: a download stopped half-way, or two
    // at once, never leave a part of one under its name.
    let part = dir.join(format!(".{name}.{}.part", std::process::id()));
    let written = std::fs::File::create(&part)
        .and_then(|mut f| f.write_all(&bytes))
        .and_then(|()| std::fs::rename(&part, &path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(format!("could not write `{}`: {e}", path.display()));
    }
    Ok(path)
}

/// The body of a `GET` of `url`, following redirects (GitHub's are to
/// another host), over HTTPS with Mozilla's roots.
fn download(url: &str) -> Result<Vec<u8>, String> {
    let mut response = ureq::get(url)
        .call()
        .map_err(|e| format!("could not download {url}: {e}"))?;
    response
        .body_mut()
        .with_config()
        .limit(LIMIT)
        .read_to_vec()
        .map_err(|e| format!("could not download {url}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// A server answering each request it gets (up to `n`) with `status`
    /// and `body`; its address.
    fn serve(n: usize, status: &'static str, body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(n) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        format!("http://{addr}")
    }

    fn fresh(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxeon-runners-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn digests_are_this_versions() {
        let file = "version = \"1.2.3\"\n\n[sha256]\n\"x86_64-apple-darwin\" = \"ab\"\n\n[game-sha256]\n\"x86_64-apple-darwin\" = \"cd\"\n";
        assert_eq!(
            digest_in(file, "1.2.3", "sha256", "x86_64-apple-darwin").as_deref(),
            Some("ab")
        );
        assert_eq!(
            digest_in(file, "1.2.3", "sha256", "aarch64-apple-darwin"),
            None
        );
        assert_eq!(
            digest_in(file, "1.2.4", "sha256", "x86_64-apple-darwin"),
            None
        );
        assert_eq!(
            digest_in(file, "1.2.3", "game-sha256", "x86_64-apple-darwin").as_deref(),
            Some("cd")
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// Downloaded once, checked, and kept: the next build uses the cache;
    /// a cached file that changed is downloaded again.
    #[test]
    fn downloads_once_into_the_cache() {
        assert_eq!(
            cache(Path::new("home"), "x86_64-apple-darwin"),
            Path::new("home/runners")
                .join(VERSION)
                .join("x86_64-apple-darwin")
        );
        let dir = fresh("cache");
        let runner = b"a runner".to_vec();
        let want = sha256(&runner);
        let base = serve(2, "200 OK", runner.clone());
        let path = fetch(&base, &dir, "oxeon-standalone-x", &want).unwrap();
        assert_eq!(path, dir.join("oxeon-standalone-x"));
        assert_eq!(std::fs::read(&path).unwrap(), runner);
        // No part left beside it.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // From the cache: nothing is served there.
        let offline = "http://127.0.0.1:9";
        assert_eq!(
            fetch(offline, &dir, "oxeon-standalone-x", &want).unwrap(),
            path
        );
        // Changed in the cache: downloaded again.
        std::fs::write(&path, b"changed").unwrap();
        assert!(fetch(offline, &dir, "oxeon-standalone-x", &want).is_err());
        fetch(&base, &dir, "oxeon-standalone-x", &want).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), runner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A runner this version was released with, by its `runners.toml`:
    /// from `<base>/v<version>/<file>` into `<home>/runners/<version>/
    /// <triple>/`; none for a target the file doesn't list.
    #[test]
    fn released_runners_by_their_digests() {
        let home = fresh("home");
        let runner = b"an aarch64 mac runner".to_vec();
        let digests = format!(
            "version = \"{VERSION}\"\n\n[sha256]\n\"aarch64-apple-darwin\" = \"{}\"\n",
            sha256(&runner)
        );
        let base = serve(1, "200 OK", runner.clone());
        let name = "oxeon-standalone-aarch64-apple-darwin";
        let got = released_from(
            &digests,
            || Ok(home.clone()),
            &format!("{base}/"),
            "sha256",
            "aarch64-apple-darwin",
            name,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            got,
            home.join("runners")
                .join(VERSION)
                .join("aarch64-apple-darwin")
                .join(name)
        );
        assert_eq!(std::fs::read(&got).unwrap(), runner);
        assert!(
            released_from(
                &digests,
                || Ok(home.clone()),
                &base,
                "sha256",
                "x86_64-apple-darwin",
                "x"
            )
            .is_none()
        );
        // A game runner's digest is in a table of its own.
        assert!(
            released_from(
                &digests,
                || Ok(home.clone()),
                &base,
                "game-sha256",
                "aarch64-apple-darwin",
                "oxeon-game-aarch64-apple-darwin"
            )
            .is_none()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A download whose digest isn't the released one is refused, and
    /// nothing is cached; a missing file says where it looked.
    #[test]
    fn refuses_another_runner() {
        let dir = fresh("refused");
        let base = serve(1, "200 OK", b"not the runner".to_vec());
        let want = sha256(b"the runner");
        let err = fetch(&base, &dir, "oxeon-standalone-x", &want).unwrap_err();
        assert!(
            err.contains(&format!(
                "isn't the one oxeon {VERSION} was released with: its SHA-256 is {}, not {want}",
                sha256(b"not the runner")
            )),
            "{err}"
        );
        assert!(!dir.exists());
        let base = serve(1, "404 Not Found", Vec::new());
        let err = fetch(&base, &dir, "oxeon-standalone-x", &want).unwrap_err();
        assert!(
            err.starts_with(&format!(
                "could not download {base}/v{VERSION}/oxeon-standalone-x: "
            )) && err.contains("404"),
            "{err}"
        );
        assert!(!dir.exists());
    }
}
