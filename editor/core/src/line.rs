//! The command line's syntax: a command's name and its arguments, separated
//! by spaces; `"..."` around an argument with spaces, `\"` and `\\` inside.

use crate::api::ApiError;

/// Splits a line into words. A leading `:` is ignored.
pub fn words(line: &str) -> Result<Vec<String>, ApiError> {
    let line = line.trim();
    let line = line.strip_prefix(':').unwrap_or(line);
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(&first) = chars.peek() else {
            return Ok(words);
        };
        let mut word = String::new();
        if first == '"' {
            chars.next();
            loop {
                match chars.next() {
                    None => return Err(ApiError::new("bad_argument", "a quote isn't closed")),
                    Some('"') => break,
                    // A backslash is literal unless it escapes `"` or `\`
                    // (Windows paths: `"C:\a\b"`).
                    Some('\\') => match chars.next_if(|&c| c == '"' || c == '\\') {
                        Some(c) => word.push(c),
                        None => word.push('\\'),
                    },
                    Some(c) => word.push(c),
                }
            }
            if chars.peek().is_some_and(|c| !c.is_whitespace()) {
                return Err(ApiError::new(
                    "bad_argument",
                    "a quoted argument ends with a space",
                ));
            }
        } else {
            while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                word.push(c);
            }
        }
        words.push(word);
    }
}

/// Whether `name` is `namespace.name`: lowercase ASCII letters, digits and
/// `_`, each part starting with a letter.
pub fn valid_name(name: &str) -> bool {
    let part = |p: &str| {
        p.starts_with(|c: char| c.is_ascii_lowercase())
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    matches!(name.split_once('.'), Some((ns, n)) if part(ns) && part(n))
}

/// Whether `c` would make text shown differ from what it holds, or reach a
/// terminal as more than text: control characters (C0, DEL, C1, so the
/// escape sequences), and the format characters that hide or reorder text
/// (zero-width ones, bidirectional marks, overrides and isolates,
/// invisible operators, line and paragraph separators, the byte order
/// mark).
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{061C}'
                | '\u{2028}'
                | '\u{2029}'
        )
}

/// `text` with every [`hidden`] character escaped as Rust's `escape_debug`
/// writes it (`\n`, `\u{1b}`, `\u{202e}`): one line that shows what it
/// holds, for text from a game or a plugin printed to a terminal or shown
/// in the centre.
pub fn printable(text: &str) -> String {
    if !text.chars().any(hidden) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if hidden(c) => out.extend(c.escape_unicode()),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn printable_escapes_controls_and_hidden_formats() {
        assert_eq!(printable("plain é"), "plain é");
        assert_eq!(
            printable("a\nb\u{1b}]52;c;x\u{7}\u{202e}\u{9b}"),
            "a\\nb\\u{1b}]52;c;x\\u{7}\\u{202e}\\u{9b}"
        );
    }

    use super::*;

    #[test]
    fn splits_words() {
        assert_eq!(
            words(":core.get 12v0  Transform").unwrap(),
            ["core.get", "12v0", "Transform"]
        );
        assert_eq!(
            words(r#"attach a "the \"token\" \\ x""#).unwrap(),
            ["attach", "a", r#"the "token" \ x"#]
        );
        assert_eq!(words(r#"say """#).unwrap(), ["say", ""]);
        assert!(words("").unwrap().is_empty());
        assert!(words(":").unwrap().is_empty());
        assert_eq!(words(r#"say "open"#).unwrap_err().code, "bad_argument");
        assert_eq!(words(r#"say "a"b"#).unwrap_err().code, "bad_argument");
        // Any other backslash is literal.
        assert_eq!(words(r#"say "a\nb""#).unwrap(), ["say", r"a\nb"]);
        assert_eq!(
            words(r#":scene "C:\a\b.scn.ron""#).unwrap(),
            ["scene", r"C:\a\b.scn.ron"]
        );
        assert_eq!(words(r#"say "C:\a\\""#).unwrap(), ["say", r"C:\a\"]);
    }

    #[test]
    fn names() {
        for good in ["core.get", "my_plugin.do_it2", "a.b"] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "get",
            "core.",
            ".get",
            "Core.get",
            "core.get.x",
            "1a.b",
            "a._b",
            "a.b-c",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
