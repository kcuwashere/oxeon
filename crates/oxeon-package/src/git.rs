//! Git dependencies: fetched with the `git` command (as Cargo's
//! `net.git-fetch-with-cli`), into a cache shared by every project:
//!
//! ```text
//! $OXEON_HOME/git/db/<name>-<hash of the URL>/          a bare repository
//! $OXEON_HOME/git/checkouts/<name>-<hash>/<commit>/     the files at a commit
//! ```
//!
//! `OXEON_HOME` is `~/.oxeon` unless it's set. Folder names come from the
//! dependency's name (checked like a package's) and a hash of the URL, never
//! from the URL's text.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Which commit of a repository a dependency wants.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GitRef {
    /// The repository's default branch (its `HEAD`).
    DefaultBranch,
    Branch(String),
    Tag(String),
    /// A commit, or anything `git rev-parse` takes.
    Rev(String),
}

/// A git dependency's repository and reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GitSource {
    pub url: String,
    pub reference: GitRef,
}

impl GitSource {
    /// How `Oxeon.lock` names it: `git+<url>`, with `?branch=..`, `?tag=..`
    /// or `?rev=..` (as `Cargo.lock` does).
    pub fn key(&self) -> String {
        let query = match &self.reference {
            GitRef::DefaultBranch => String::new(),
            GitRef::Branch(b) => format!("?branch={b}"),
            GitRef::Tag(t) => format!("?tag={t}"),
            GitRef::Rev(r) => format!("?rev={r}"),
        };
        format!("git+{}{query}", self.url)
    }
}

/// Where git dependencies are kept: `$OXEON_HOME`, or `~/.oxeon`.
pub fn oxeon_home() -> Result<PathBuf, String> {
    if let Some(home) = std::env::var_os("OXEON_HOME").filter(|h| !h.is_empty()) {
        // Absolute: a relative one would move with the current folder,
        // into a package's.
        return std::path::absolute(home).map_err(|e| format!("`OXEON_HOME`: {e}"));
    }
    std::env::home_dir()
        .map(|h| h.join(".oxeon"))
        .ok_or_else(|| "could not find the home folder: set `OXEON_HOME`".to_owned())
}

/// A stable hash of `text` (FNV-1a), as 16 hex digits: the same in every
/// version of oxeon, unlike `std`'s hashers.
fn stable_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The cache folders' name for dependency `name` from `url`.
fn folder(name: &str, url: &str) -> String {
    format!("{name}-{}", stable_hash(url))
}

/// The bare repository `url` is fetched into.
pub fn db_dir(home: &Path, name: &str, url: &str) -> PathBuf {
    home.join("git").join("db").join(folder(name, url))
}

/// Whether `commit` is a whole commit id: 40 hex digits (or 64, for a
/// repository with SHA-256 ids).
pub fn is_commit_id(commit: &str) -> bool {
    matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Runs `git` with `args`, never asking for a password (a private
/// repository fails instead of waiting), and with the `ext::` transport,
/// which runs commands, refused. Its output, trimmed, or why it failed.
fn git(dir: Option<&Path>, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .args(["-c", "protocol.ext.allow=never"])
        .args(["-c", "core.hooksPath="]);
    if let Some(dir) = dir {
        cmd.arg("-C").arg(dir);
    }
    let out = cmd.args(args).output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            "git isn't installed: git dependencies are fetched with the `git` command".to_owned()
        }
        _ => format!("could not run git: {e}"),
    })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("it failed");
        Err(err.trim().to_owned())
    }
}

/// Checks a branch or tag name or a revision: one that `git` could take for
/// an option, or that has a space or control character, isn't one.
fn check_name(what: &str, name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.starts_with('-')
        || name.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!("`{name}` isn't a {what}"));
    }
    Ok(())
}

/// Checks a dependency's URL: `git` could take one starting with `-` for
/// an option.
pub fn check_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.starts_with('-') || url.chars().any(|c| c.is_control()) {
        return Err(format!("`{url}` isn't a repository's URL"));
    }
    Ok(())
}

/// Fetches `source`'s branches and tags into the bare repository `db`
/// (made if it doesn't exist), and the commit a `rev` names if no branch or
/// tag has it.
pub fn fetch(db: &Path, source: &GitSource) -> Result<(), String> {
    check_url(&source.url)?;
    let url = source.url.as_str();
    let failed = |e: String| format!("could not fetch `{url}`: {e}");
    if !db.join("HEAD").is_file() {
        std::fs::create_dir_all(db).map_err(|e| failed(e.to_string()))?;
        let db_text = db.to_string_lossy();
        git(None, &["init", "--quiet", "--bare", "--", &db_text]).map_err(failed)?;
    }
    git(
        Some(db),
        &[
            "fetch",
            "--quiet",
            "--force",
            "--no-recurse-submodules",
            "--",
            url,
            "+refs/heads/*:refs/remotes/origin/*",
            "+refs/tags/*:refs/tags/*",
        ],
    )
    .map_err(failed)?;
    // The default branch, from the server's `HEAD`.
    let head = git(Some(db), &["ls-remote", "--symref", "--", url, "HEAD"]).map_err(failed)?;
    let branch = head.lines().find_map(|l| {
        l.strip_prefix("ref: refs/heads/")
            .and_then(|rest| rest.split_whitespace().next())
    });
    if let Some(branch) = branch {
        git(
            Some(db),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                &format!("refs/remotes/origin/{branch}"),
            ],
        )
        .map_err(failed)?;
    }
    // A commit no branch or tag has: by its id, kept by a ref of its own.
    if let GitRef::Rev(rev) = &source.reference
        && is_commit_id(rev)
        && !has_commit(db, rev)
    {
        git(
            Some(db),
            &[
                "fetch",
                "--quiet",
                "--no-recurse-submodules",
                "--",
                url,
                rev,
            ],
        )
        .map_err(failed)?;
        git(Some(db), &["update-ref", &format!("refs/oxeon/{rev}"), rev]).map_err(failed)?;
    }
    Ok(())
}

/// Whether the repository `db` has the commit `commit`.
pub fn has_commit(db: &Path, commit: &str) -> bool {
    is_commit_id(commit)
        && db.join("HEAD").is_file()
        && git(
            Some(db),
            &[
                "cat-file",
                "-e",
                "--end-of-options",
                &format!("{commit}^{{commit}}"),
            ],
        )
        .is_ok()
}

/// The commit `reference` names in the repository `db` (fetched).
pub fn resolve(db: &Path, reference: &GitRef) -> Result<String, String> {
    let (spec, what) = match reference {
        GitRef::DefaultBranch => (
            "refs/remotes/origin/HEAD".to_owned(),
            "its default branch".to_owned(),
        ),
        GitRef::Branch(b) => {
            check_name("branch", b)?;
            (format!("refs/remotes/origin/{b}"), format!("branch `{b}`"))
        }
        GitRef::Tag(t) => {
            check_name("tag", t)?;
            (format!("refs/tags/{t}"), format!("tag `{t}`"))
        }
        GitRef::Rev(r) => {
            check_name("revision", r)?;
            (r.clone(), format!("revision `{r}`"))
        }
    };
    let commit = git(
        Some(db),
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{spec}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("the repository has no {what}"))?;
    if !is_commit_id(&commit) {
        return Err(format!("the repository has no {what}"));
    }
    Ok(commit)
}

/// Where dependency `name` from `url` is checked out at `commit`.
fn checkout_dir(home: &Path, name: &str, url: &str, commit: &str) -> PathBuf {
    home.join("git")
        .join("checkouts")
        .join(folder(name, url))
        .join(&commit[..12])
}

/// The checkout of dependency `name` from `url` at `commit`, if it's
/// already whole: nothing to run `git` for.
pub fn checked_out(home: &Path, name: &str, url: &str, commit: &str) -> Option<PathBuf> {
    let dir = checkout_dir(home, name, url, commit);
    (is_commit_id(commit) && dir.join(".oxeon-ok").is_file()).then_some(dir)
}

/// The files of the repository `db` at `commit`, checked out once into the
/// cache (by a clone that shares `db`'s objects), for dependency `name`
/// from `url`.
pub fn checkout(
    home: &Path,
    name: &str,
    url: &str,
    db: &Path,
    commit: &str,
) -> Result<PathBuf, String> {
    if !is_commit_id(commit) {
        return Err(format!("`{commit}` isn't a commit id"));
    }
    let dir = checkout_dir(home, name, url, commit);
    let done = dir.join(".oxeon-ok");
    if done.is_file() {
        return Ok(dir);
    }
    let failed = |e: String| format!("could not check out `{url}` at {commit}: {e}");
    // What an interrupted checkout left.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.parent().expect("a parent")).map_err(|e| failed(e.to_string()))?;
    let (db_text, dir_text) = (db.to_string_lossy(), dir.to_string_lossy());
    git(
        None,
        &[
            "clone",
            "--quiet",
            "--shared",
            "--no-checkout",
            "--",
            &db_text,
            &dir_text,
        ],
    )
    .map_err(failed)?;
    git(
        Some(&dir),
        &["checkout", "--quiet", "--detach", commit, "--"],
    )
    .map_err(failed)?;
    std::fs::write(&done, "").map_err(|e| failed(e.to_string()))?;
    Ok(dir)
}

/// Whether anything was fetched for dependency `name` from `url` (the
/// language server, which never fetches, says when nothing was).
pub fn is_fetched(name: &str, url: &str) -> bool {
    oxeon_home().is_ok_and(|home| db_dir(&home, name, url).join("HEAD").is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_names() {
        let source = |reference| GitSource {
            url: "https://example.com/semver".to_owned(),
            reference,
        };
        assert_eq!(
            source(GitRef::DefaultBranch).key(),
            "git+https://example.com/semver"
        );
        assert_eq!(
            source(GitRef::Branch("dev".to_owned())).key(),
            "git+https://example.com/semver?branch=dev"
        );
        assert_eq!(
            source(GitRef::Tag("v1".to_owned())).key(),
            "git+https://example.com/semver?tag=v1"
        );
        // Stable across versions: a cache made by one is found by the next.
        assert_eq!(
            stable_hash("https://example.com/semver"),
            "8ed9205ed1a05450"
        );
        assert_eq!(
            folder("semver", "https://example.com/semver"),
            "semver-8ed9205ed1a05450"
        );
        assert!(is_commit_id(&"a1".repeat(20)));
        assert!(!is_commit_id("a1b2c3"));
        assert!(!is_commit_id(&"g1".repeat(20)));
        assert!(check_url("--upload-pack=touch x").is_err());
        assert!(check_url("https://example.com/x").is_ok());
        assert!(check_name("branch", "-x").is_err());
        assert!(check_name("branch", "a b").is_err());
        assert!(check_name("branch", "feature/x").is_ok());
    }
}
