//! Picks a version of each package a project wants from an index of
//! published versions: the newest that meets each requirement, as a package
//! manager does (without the dependencies' own requirements). Reference
//! program 9 (docs/PROGRAMS.md): a library with tests and a dependency,
//! `semver`, from a git repository.
//!
//! An index has a line per package, `name: 1.0.0 1.2.0 2.0.0-rc.1`, and
//! what's wanted a line per package, `name ^1.2`.

use semver::{Req, Version};

/// The versions published of each package.
pub struct Index {
    packages: Vec<(String, Vec<Version>)>,
}

impl Index {
    /// An index's text: `name: version version ..` lines; blank lines and
    /// `#` comments are skipped.
    pub fn parse(text: &str) -> Result<Index, String> {
        let mut packages = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((name, list)) = line.split_once(':') else {
                return Err(format!("line {}: expected `name: versions`", n + 1));
            };
            let mut versions = Vec::new();
            for text in list.split_whitespace() {
                match Version::parse(text) {
                    Ok(v) => versions.push(v),
                    Err(e) => return Err(format!("line {}: `{}`: {}", n + 1, text, e)),
                }
            }
            packages.push((name.trim().to_string(), versions));
        }
        Ok(Index { packages })
    }

    /// The versions of `name`, if it's published.
    pub fn versions(&self, name: &str) -> Option<&[Version]> {
        for (n, versions) in &self.packages {
            if n == name {
                return Some(versions);
            }
        }
        None
    }
}

/// A package and the version picked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub name: String,
    pub version: Version,
}

/// The newest version of each package `wants` names (`name req` lines)
/// that meets its requirement, in the order they're named.
pub fn pick(index: &Index, wants: &str) -> Result<Vec<Picked>, String> {
    let mut out: Vec<Picked> = Vec::new();
    for line in wants.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, req_text) = match line.split_once(' ') {
            Some((name, req)) => (name, req.trim()),
            None => (line, "*"),
        };
        if out.iter().any(|p| p.name == name) {
            return Err(format!("`{}` is wanted twice", name));
        }
        let versions = index
            .versions(name)
            .ok_or_else(|| format!("`{}` isn't published", name))?;
        let req = if req_text == "*" {
            Req::GreaterEq(Version::new(0, 0, 0))
        } else {
            let parsed = Req::parse(req_text);
            parsed.map_err(|e| format!("`{}`: {}", name, e))?
        };
        match semver::newest(&req, versions) {
            Some(v) => out.push(Picked {
                name: name.to_string(),
                version: v.clone(),
            }),
            None => return Err(format!("no version of `{}` meets `{}`", name, req_text)),
        }
    }
    Ok(out)
}

/// The picked versions, a line each: `name 1.2.0`.
pub fn summary(picked: &[Picked]) -> String {
    let mut out = String::new();
    for p in picked {
        out.push_str(&format!("{} {}\n", p.name, p.version));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = "
# Published versions.
log: 0.3.9 0.4.0 0.4.20 0.5.0-beta.1
serde: 1.0.0 1.0.190 1.1.0 2.0.0-rc.1
rand: 0.8.5 0.9.0
";

    fn index() -> Index {
        Index::parse(INDEX).unwrap()
    }

    #[test]
    fn picks_the_newest_that_fits() {
        let picked = pick(&index(), "serde ^1.0\nlog ~0.4\nrand\n").unwrap();
        assert_eq!(summary(&picked), "serde 1.1.0\nlog 0.4.20\nrand 0.9.0\n");
    }

    #[test]
    fn prereleases_only_when_named() {
        let picked = pick(&index(), "log >=0.4.0").unwrap();
        assert_eq!(picked[0].version.to_string(), "0.4.20");
        let picked = pick(&index(), "serde ^2.0.0-rc.1").unwrap();
        assert_eq!(picked[0].version.to_string(), "2.0.0-rc.1");
    }

    #[test]
    fn says_what_cant_be_picked() {
        assert_eq!(
            pick(&index(), "tokio ^1").unwrap_err(),
            "`tokio` isn't published"
        );
        assert_eq!(
            pick(&index(), "rand ^0.7").unwrap_err(),
            "no version of `rand` meets `^0.7`"
        );
        assert_eq!(
            pick(&index(), "rand ?1").unwrap_err(),
            "`rand`: unknown operator `?`"
        );
        assert_eq!(
            pick(&index(), "rand\nrand ^0.8").unwrap_err(),
            "`rand` is wanted twice"
        );
    }

    #[test]
    fn bad_indexes() -> Result<(), String> {
        let e = Index::parse("log 0.4.0").err().ok_or("parsed")?;
        assert_eq!(e, "line 1: expected `name: versions`");
        let e = Index::parse("\nlog: 0.4.0 0.04.1").err().ok_or("parsed")?;
        assert_eq!(e, "line 2: `0.04.1`: the minor part has a leading zero");
        Ok(())
    }

    #[test]
    #[should_panic(expected = "isn't published")]
    fn unwrapping_a_missing_package_panics() {
        pick(&index(), "nope").unwrap();
    }
}
