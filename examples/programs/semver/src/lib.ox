//! Semantic versions (`1.4.2`, `2.0.0-beta.1`) and the requirements
//! packages put on them (`^1.2`, `~0.3.1`, `>=1.0.0`, `=2.1.0`): parsing,
//! ordering, bumping and matching. Reference program 9 (docs/PROGRAMS.md):
//! a library with tests, run by `oxeon test` and by `cargo test`.

use std::cmp::Ordering;
use std::fmt;

/// A version: `major.minor.patch`, with an optional pre-release
/// (`-alpha.1`), which comes before the release it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
}

/// Why a version or a requirement didn't parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Empty,
    /// A part that isn't a number: which part, and what was there.
    NotANumber(&'static str, String),
    /// A number with a leading zero (`01`), which semver forbids.
    LeadingZero(&'static str),
    /// Fewer or more than three numbers.
    Parts(usize),
    /// An operator other than `^`, `~`, `=`, `>`, `>=`, `<`, `<=`.
    Operator(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Empty => write!(f, "empty version"),
            Error::NotANumber(part, s) => write!(f, "the {} part `{}` isn't a number", part, s),
            Error::LeadingZero(part) => write!(f, "the {} part has a leading zero", part),
            Error::Parts(n) => write!(f, "expected 3 numbers, found {}", n),
            Error::Operator(op) => write!(f, "unknown operator `{}`", op),
        }
    }
}

const PARTS: [&str; 3] = ["major", "minor", "patch"];

fn number(part: &'static str, text: &str) -> Result<u64, Error> {
    if text.len() > 1 && text.starts_with('0') {
        return Err(Error::LeadingZero(part));
    }
    match text.parse::<u64>() {
        Ok(n) => Ok(n),
        Err(_) => Err(Error::NotANumber(part, text.to_string())),
    }
}

impl Version {
    pub fn new(major: u64, minor: u64, patch: u64) -> Version {
        Version {
            major,
            minor,
            patch,
            pre: Vec::new(),
        }
    }

    /// Parses `1.2.3` or `1.2.3-rc.1`.
    pub fn parse(text: &str) -> Result<Version, Error> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::Empty);
        }
        let (core, pre) = match text.find('-') {
            Some(at) => (&text[..at], &text[at + 1..]),
            None => (text, ""),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.len() != 3 {
            return Err(Error::Parts(parts.len()));
        }
        let mut numbers = [0u64; 3];
        for i in 0..3 {
            numbers[i] = number(PARTS[i], parts[i])?;
        }
        let mut version = Version::new(numbers[0], numbers[1], numbers[2]);
        if !pre.is_empty() {
            for id in pre.split('.') {
                version.pre.push(id.to_string());
            }
        }
        Ok(version)
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    /// The next version of `part` (`major`, `minor` or `patch`): the parts
    /// after it start again at 0, and the pre-release goes.
    pub fn bump(&self, part: &str) -> Version {
        match part {
            "major" => Version::new(self.major + 1, 0, 0),
            "minor" => Version::new(self.major, self.minor + 1, 0),
            "patch" => Version::new(self.major, self.minor, self.patch + 1),
            other => panic!("no part named `{}`", other),
        }
    }

    /// Orders two versions as semver does: by their numbers, then a
    /// pre-release before its release, then the pre-release identifiers,
    /// numeric ones before others.
    pub fn compare(&self, other: &Version) -> Ordering {
        let mine = [self.major, self.minor, self.patch];
        let theirs = [other.major, other.minor, other.patch];
        for i in 0..3 {
            if mine[i] != theirs[i] {
                return mine[i].cmp(&theirs[i]);
            }
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            (false, false) => {}
        }
        let n = self.pre.len().min(other.pre.len());
        for i in 0..n {
            let order = compare_ids(&self.pre[i], &other.pre[i]);
            if order != Ordering::Equal {
                return order;
            }
        }
        self.pre.len().cmp(&other.pre.len())
    }
}

fn compare_ids(a: &str, b: &str) -> Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

/// A requirement: an operator and a version, whose missing parts are 0
/// (`^1.2` is `^1.2.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Req {
    /// `^1.2.3`: the same leftmost non-zero part, at least this version.
    Caret(Version),
    /// `~1.2.3`: the same major and minor, at least this version.
    Tilde(Version),
    Exact(Version),
    Greater(Version),
    GreaterEq(Version),
    Less(Version),
    LessEq(Version),
}

impl Req {
    pub fn parse(text: &str) -> Result<Req, Error> {
        let text = text.trim();
        // The operator is what comes before the first digit.
        let digit = text.find(|c: char| c.is_ascii_digit());
        let split = digit.unwrap_or(text.len());
        let (op, rest) = (text[..split].trim(), &text[split..]);
        let mut version = rest.to_string();
        let dots = rest.split('-').next().unwrap_or("").matches('.').count();
        for _ in dots..2 {
            version.push_str(".0");
        }
        let v = Version::parse(&version)?;
        match op {
            "" | "^" => Ok(Req::Caret(v)),
            "~" => Ok(Req::Tilde(v)),
            "=" => Ok(Req::Exact(v)),
            ">" => Ok(Req::Greater(v)),
            ">=" => Ok(Req::GreaterEq(v)),
            "<" => Ok(Req::Less(v)),
            "<=" => Ok(Req::LessEq(v)),
            other => Err(Error::Operator(other.to_string())),
        }
    }

    /// Whether `v` meets the requirement. A pre-release meets it only if
    /// the requirement names a pre-release of the same numbers, as Cargo
    /// has it.
    pub fn matches(&self, v: &Version) -> bool {
        let base = self.version();
        if v.is_prerelease()
            && !(base.is_prerelease()
                && (base.major, base.minor, base.patch) == (v.major, v.minor, v.patch))
        {
            return false;
        }
        let order = v.compare(base);
        match self {
            Req::Caret(b) => {
                order != Ordering::Less
                    && if b.major > 0 {
                        v.major == b.major
                    } else if b.minor > 0 {
                        v.major == 0 && v.minor == b.minor
                    } else {
                        v.major == 0 && v.minor == 0 && v.patch == b.patch
                    }
            }
            Req::Tilde(b) => order != Ordering::Less && v.major == b.major && v.minor == b.minor,
            Req::Exact(_) => order == Ordering::Equal,
            Req::Greater(_) => order == Ordering::Greater,
            Req::GreaterEq(_) => order != Ordering::Less,
            Req::Less(_) => order == Ordering::Less,
            Req::LessEq(_) => order != Ordering::Greater,
        }
    }

    fn version(&self) -> &Version {
        match self {
            Req::Caret(v)
            | Req::Tilde(v)
            | Req::Exact(v)
            | Req::Greater(v)
            | Req::GreaterEq(v)
            | Req::Less(v)
            | Req::LessEq(v) => v,
        }
    }
}

/// The newest of `versions` that meets `req`, as a package manager picks a
/// dependency's version.
pub fn newest<'a>(req: &Req, versions: &'a [Version]) -> Option<&'a Version> {
    let mut best: Option<&Version> = None;
    for v in versions {
        if req.matches(v) {
            best = match best {
                Some(b) if b.compare(v) != Ordering::Less => Some(b),
                _ => Some(v),
            };
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn req(text: &str) -> Req {
        Req::parse(text).unwrap()
    }

    #[test]
    fn parses_versions() {
        assert_eq!(v("1.4.2"), Version::new(1, 4, 2));
        assert_eq!(v(" 0.0.13 ").to_string(), "0.0.13");
        let beta = v("2.0.0-beta.11");
        assert_eq!(beta.pre, vec!["beta".to_string(), "11".to_string()]);
        assert_eq!(beta.to_string(), "2.0.0-beta.11");
    }

    #[test]
    fn rejects_bad_versions() {
        assert_eq!(Version::parse(""), Err(Error::Empty));
        assert_eq!(Version::parse("1.2"), Err(Error::Parts(2)));
        assert_eq!(
            Version::parse("1.x.3"),
            Err(Error::NotANumber("minor", "x".to_string()))
        );
        assert_eq!(Version::parse("1.02.3"), Err(Error::LeadingZero("minor")));
        assert_eq!(
            Version::parse("1.2.three").unwrap_err().to_string(),
            "the patch part `three` isn't a number"
        );
    }

    #[test]
    fn orders_versions() {
        let mut list = vec![
            v("1.0.0"),
            v("1.0.0-alpha.1"),
            v("0.9.12"),
            v("1.0.0-alpha"),
            v("1.0.0-beta"),
            v("1.0.0-alpha.beta"),
            v("1.10.0"),
            v("1.2.0"),
        ];
        // A selection sort, by `compare`.
        for i in 0..list.len() {
            let mut least = i;
            for j in i + 1..list.len() {
                if list[j].compare(&list[least]) == Ordering::Less {
                    least = j;
                }
            }
            list.swap(i, least);
        }
        let shown: Vec<String> = list.iter().map(|x| x.to_string()).collect();
        assert_eq!(
            shown.join(" < "),
            "0.9.12 < 1.0.0-alpha < 1.0.0-alpha.1 < 1.0.0-alpha.beta < 1.0.0-beta < 1.0.0 < 1.2.0 < 1.10.0"
        );
    }

    #[test]
    fn bumps() {
        let x = v("1.4.2-rc.1");
        assert_eq!(x.bump("patch").to_string(), "1.4.3");
        assert_eq!(x.bump("minor").to_string(), "1.5.0");
        assert_eq!(x.bump("major").to_string(), "2.0.0");
    }

    #[test]
    #[should_panic(expected = "no part named `build`")]
    fn bumping_an_unknown_part_panics() {
        v("1.0.0").bump("build");
    }

    #[test]
    fn caret_and_tilde() {
        assert!(req("^1.2").matches(&v("1.9.0")));
        assert!(!req("^1.2").matches(&v("2.0.0")));
        assert!(!req("^1.2").matches(&v("1.1.9")));
        assert!(req("0.3.1").matches(&v("0.3.7")));
        assert!(!req("^0.3.1").matches(&v("0.4.0")));
        assert!(!req("^0.0.3").matches(&v("0.0.4")));
        assert!(req("~1.2.3").matches(&v("1.2.9")));
        assert!(!req("~1.2.3").matches(&v("1.3.0")));
    }

    #[test]
    fn comparisons() -> Result<(), Error> {
        assert!(Req::parse(">=1.0.0")?.matches(&v("1.0.0")));
        assert!(Req::parse(">1.0.0")?.matches(&v("1.0.1")));
        assert!(!Req::parse("<1.0.0")?.matches(&v("1.0.0")));
        assert!(Req::parse("<=1.0")?.matches(&v("1.0.0")));
        assert!(Req::parse("=2.1.0")?.matches(&v("2.1.0")));
        assert_eq!(Req::parse("!1.0"), Err(Error::Operator("!".to_string())));
        Ok(())
    }

    #[test]
    fn prereleases_only_when_asked_for() {
        assert!(!req("^1.0").matches(&v("1.1.0-beta")));
        assert!(req("^1.1.0-alpha").matches(&v("1.1.0-beta")));
        assert!(!req("^1.1.0-alpha").matches(&v("1.2.0-beta")));
    }

    #[test]
    fn picks_the_newest() {
        let published = [
            v("0.9.0"),
            v("1.0.0"),
            v("1.3.2"),
            v("1.4.0-rc.1"),
            v("2.0.0"),
        ];
        assert_eq!(newest(&req("^1.0"), &published), Some(&published[2]));
        assert_eq!(newest(&req("~0.9"), &published), Some(&published[0]));
        assert_eq!(newest(&req(">=3"), &published), None);
    }

    /// Every version up to 2.19.19 (ignored: it's slow, as exhaustive
    /// tests are; `--include-ignored` runs it).
    #[test]
    #[ignore = "exhaustive"]
    fn every_version_round_trips() {
        for major in 0..3 {
            for minor in 0..20 {
                for patch in 0..20 {
                    let x = Version::new(major, minor, patch);
                    assert_eq!(v(&x.to_string()), x);
                }
            }
        }
    }
}
