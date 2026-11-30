//! The values of literals.

/// Parses an integer literal: underscores, `0x`/`0o`/`0b` prefixes and a
/// type suffix are allowed.
pub fn parse_int(text: &str) -> Option<u128> {
    let text = text.replace('_', "");
    let (digits, radix) = match text.get(..2) {
        Some("0x") => (&text[2..], 16),
        Some("0o") => (&text[2..], 8),
        Some("0b") => (&text[2..], 2),
        _ => (&text[..], 10),
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    u128::from_str_radix(&digits[..end], radix).ok()
}

/// The value of a character literal like `'a'`, `'\n'` or `'\u{1F600}'`.
pub fn unescape_char(text: &str) -> Option<char> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    let mut chars = inner.chars();
    match chars.next()? {
        '\\' => match chars.next()? {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            '0' => Some('\0'),
            '\\' => Some('\\'),
            '\'' => Some('\''),
            '"' => Some('"'),
            'x' => u32::from_str_radix(chars.as_str(), 16)
                .ok()
                .and_then(char::from_u32),
            'u' => {
                let hex = chars.as_str().strip_prefix('{')?.strip_suffix('}')?;
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            }
            _ => None,
        },
        c => Some(c),
    }
}
