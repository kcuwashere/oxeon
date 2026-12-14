//! Requests and answers signed with the game's token, which never goes over
//! the wire (`docs/editor/API.md`, "The companion").
//!
//! The editor sends each request with a fresh random nonce, its clock's
//! time and a MAC over both and the body ([`request_authorization`]); the
//! companion checks the MAC, the time, and that it hasn't seen the nonce.
//! It answers with a MAC over the nonce, its answer's status and body
//! ([`answer_authorization`]), which the editor checks before reading the
//! answer: a program that took the game's port (before the game started or
//! after it ended) learns no token from a request, can't replay one to the
//! game, and can't answer as the game.

use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// The `Authorization` scheme of the editor's requests:
/// `Oxeon-HMAC nonce=<64 hex>, ts=<unix ms>, mac=<64 hex>`.
pub const SCHEME: &str = "Oxeon-HMAC";

/// The header of the companion's answer that signs it: `mac=<64 hex>`.
pub const ANSWER_HEADER: &str = "X-Oxeon-Auth";

/// How far a request's time may be from the companion's clock, either way,
/// in milliseconds; and so how long the companion keeps a nonce it saw.
pub const MAX_SKEW_MS: u64 = 60_000;

/// A nonce's bytes (sent as twice as many hex digits).
pub const NONCE_LEN: usize = 32;

const REQUEST_LABEL: &[u8] = b"oxeon-editor-request\n";
const ANSWER_LABEL: &[u8] = b"oxeon-editor-answer\n";

/// A fresh nonce, from the operating system's random source, in hex; none
/// without one.
pub fn nonce() -> Option<String> {
    let mut bytes = [0; NONCE_LEN];
    getrandom::fill(&mut bytes).ok()?;
    Some(hex(&bytes))
}

/// The time now, in milliseconds since the Unix epoch.
pub fn now_ms() -> Option<u64> {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

fn keyed(token: &str) -> HmacSha256 {
    // HMAC takes a key of any length.
    HmacSha256::new_from_slice(token.as_bytes()).expect("HMAC takes any key")
}

fn request_mac(token: &str, nonce: &str, ts: u64, body: &[u8]) -> HmacSha256 {
    let mut mac = keyed(token);
    mac.update(REQUEST_LABEL);
    mac.update(nonce.as_bytes());
    mac.update(b"\n");
    mac.update(ts.to_string().as_bytes());
    mac.update(b"\n");
    mac.update(body);
    mac
}

fn answer_mac(token: &str, nonce: &str, status: u16, body: &[u8]) -> HmacSha256 {
    let mut mac = keyed(token);
    mac.update(ANSWER_LABEL);
    mac.update(nonce.as_bytes());
    mac.update(b"\n");
    mac.update(status.to_string().as_bytes());
    mac.update(b"\n");
    mac.update(body);
    mac
}

/// The `Authorization` value of a request with `body`, signed with `token`.
pub fn request_authorization(token: &str, nonce: &str, ts: u64, body: &[u8]) -> String {
    let mac = request_mac(token, nonce, ts, body).finalize().into_bytes();
    format!("{SCHEME} nonce={nonce}, ts={ts}, mac={}", hex(&mac))
}

/// The [`ANSWER_HEADER`] value of an answer with HTTP `status` and `body`
/// to the request that sent `nonce`.
pub fn answer_authorization(token: &str, nonce: &str, status: u16, body: &[u8]) -> String {
    let mac = answer_mac(token, nonce, status, body)
        .finalize()
        .into_bytes();
    format!("mac={}", hex(&mac))
}

/// Whether `header` (the answer's [`ANSWER_HEADER`], if it had one) signs
/// `status` and `body` as the answer to the request that sent `nonce`,
/// compared in constant time.
pub fn answer_is_signed(
    token: &str,
    nonce: &str,
    status: u16,
    header: Option<&str>,
    body: &[u8],
) -> bool {
    let Some(mac) = header
        .and_then(|h| h.strip_prefix("mac="))
        .and_then(unhex::<32>)
    else {
        return false;
    };
    answer_mac(token, nonce, status, body)
        .verify_slice(&mac)
        .is_ok()
}

/// A request's `Authorization`, read but not yet checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestAuth {
    /// [`NONCE_LEN`] bytes, as lowercase hex.
    pub nonce: String,
    /// The editor's clock when it sent the request, in Unix milliseconds.
    pub ts: u64,
    mac: [u8; 32],
}

impl RequestAuth {
    /// Reads `Oxeon-HMAC nonce=.., ts=.., mac=..`, exactly so: no other
    /// order, spacing or case, nothing more.
    pub fn parse(value: &str) -> Option<RequestAuth> {
        let rest = value.strip_prefix(SCHEME)?.strip_prefix(' ')?;
        let mut parts = rest.split(", ");
        let nonce = parts.next()?.strip_prefix("nonce=")?;
        let ts = parts.next()?.strip_prefix("ts=")?;
        let mac = parts.next()?.strip_prefix("mac=")?;
        if parts.next().is_some() {
            return None;
        }
        unhex::<NONCE_LEN>(nonce)?;
        // Digits only (`u64::from_str` takes a `+`), at most u64's, no
        // leading `0`: what's on the wire is what was signed.
        if ts.is_empty()
            || ts.len() > 20
            || (ts.len() > 1 && ts.starts_with('0'))
            || !ts.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        Some(RequestAuth {
            nonce: nonce.to_owned(),
            ts: ts.parse().ok()?,
            mac: unhex(mac)?,
        })
    }

    /// Whether the MAC signs `body` with `token`, compared in constant
    /// time.
    pub fn signs(&self, token: &str, body: &[u8]) -> bool {
        request_mac(token, &self.nonce, self.ts, body)
            .verify_slice(&self.mac)
            .is_ok()
    }

    /// Whether `ts` is within [`MAX_SKEW_MS`] of `now`, either way.
    pub fn is_fresh(&self, now: u64) -> bool {
        self.ts.abs_diff(now) <= MAX_SKEW_MS
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `N` bytes from exactly `2 * N` lowercase hex digits.
fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != 2 * N {
        return None;
    }
    let digit = |d: u8| match d {
        b'0'..=b'9' => Some(d - b'0'),
        b'a'..=b'f' => Some(d - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0; N];
    let (pairs, _) = digits.as_chunks::<2>();
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = digit(*high)? << 4 | digit(*low)?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "a-token-of-the-game-0123";

    #[test]
    fn a_request_signed_with_the_token_checks() {
        let nonce = nonce().unwrap();
        let value = request_authorization(TOKEN, &nonce, 1_700_000_000_000, b"{}");
        assert!(!value.contains(TOKEN));
        let auth = RequestAuth::parse(&value).unwrap();
        assert_eq!(auth.nonce, nonce);
        assert_eq!(auth.ts, 1_700_000_000_000);
        assert!(auth.signs(TOKEN, b"{}"));
        assert!(!auth.signs(TOKEN, b"{ }"));
        assert!(!auth.signs("another-token-of-a-game", b"{}"));
        assert!(!auth.signs(&TOKEN[..TOKEN.len() - 1], b"{}"));
    }

    #[test]
    fn the_time_and_nonce_are_signed() {
        let nonce = nonce().unwrap();
        let value = request_authorization(TOKEN, &nonce, 5_000, b"{}");
        let later = value.replace("ts=5000", "ts=5001");
        assert!(!RequestAuth::parse(&later).unwrap().signs(TOKEN, b"{}"));
        let other = nonce.replace(&nonce[..1], if &nonce[..1] == "0" { "1" } else { "0" });
        let moved = value.replace(&nonce, &other);
        assert!(!RequestAuth::parse(&moved).unwrap().signs(TOKEN, b"{}"));
    }

    #[test]
    fn only_the_exact_form_parses() {
        let nonce = nonce().unwrap();
        let value = request_authorization(TOKEN, &nonce, 5_000, b"{}");
        assert!(RequestAuth::parse(&value).is_some());
        for bad in [
            format!("Bearer {TOKEN}"),
            value.replace("Oxeon-HMAC ", "oxeon-hmac "),
            value.replace(", ", ","),
            value.replace("ts=5000", "ts=+5000"),
            value.replace("ts=5000", "ts="),
            value.replace("ts=5000", "ts=05000"),
            value.replace("ts=5000", "ts=00"),
            value.replace("ts=5000", "ts=99999999999999999999999"),
            value.replace(&nonce, &nonce.to_uppercase()),
            value.replace(&nonce, &nonce[2..]),
            format!("{value}, extra=1"),
            value[..value.len() - 1].to_owned(),
        ] {
            assert_eq!(RequestAuth::parse(&bad), None, "{bad}");
        }
        let zero = request_authorization(TOKEN, &nonce, 0, b"{}");
        assert_eq!(RequestAuth::parse(&zero).map(|auth| auth.ts), Some(0));
    }

    #[test]
    fn freshness_is_either_way() {
        let auth = RequestAuth::parse(&request_authorization(
            TOKEN,
            &nonce().unwrap(),
            100_000,
            b"",
        ))
        .unwrap();
        assert!(auth.is_fresh(100_000 + MAX_SKEW_MS));
        assert!(auth.is_fresh(100_000 - MAX_SKEW_MS));
        assert!(!auth.is_fresh(100_000 + MAX_SKEW_MS + 1));
        assert!(!auth.is_fresh(100_000 - MAX_SKEW_MS - 1));
    }

    #[test]
    fn an_answer_is_signed_for_its_request() {
        let nonce = nonce().unwrap();
        let header = answer_authorization(TOKEN, &nonce, 200, b"{\"result\":1}");
        assert!(answer_is_signed(
            TOKEN,
            &nonce,
            200,
            Some(&header),
            b"{\"result\":1}"
        ));
        assert!(!answer_is_signed(
            TOKEN,
            &nonce,
            200,
            None,
            b"{\"result\":1}"
        ));
        assert!(!answer_is_signed(
            TOKEN,
            &nonce,
            200,
            Some(&header),
            b"{\"result\":2}"
        ));
        let other = super::nonce().unwrap();
        assert!(!answer_is_signed(
            TOKEN,
            &other,
            200,
            Some(&header),
            b"{\"result\":1}"
        ));
        assert!(!answer_is_signed(
            "another-token-of-a-game",
            &nonce,
            200,
            Some(&header),
            b"{\"result\":1}"
        ));
        // The status is signed too: a refusal's signature doesn't make a
        // 200 of the same body, nor a 200's a refusal.
        assert!(!answer_is_signed(
            TOKEN,
            &nonce,
            401,
            Some(&header),
            b"{\"result\":1}"
        ));
        let refusal = answer_authorization(TOKEN, &nonce, 401, b"");
        assert!(answer_is_signed(TOKEN, &nonce, 401, Some(&refusal), b""));
        assert!(!answer_is_signed(TOKEN, &nonce, 200, Some(&refusal), b""));
        // A request's MAC isn't an answer's, though both are the token's.
        let request = request_authorization(TOKEN, &nonce, 0, b"{\"result\":1}");
        let request_mac = request.rsplit_once("mac=").unwrap().1;
        let echoed = format!("mac={request_mac}");
        assert!(!answer_is_signed(
            TOKEN,
            &nonce,
            200,
            Some(&echoed),
            b"{\"result\":1}"
        ));
    }
}
