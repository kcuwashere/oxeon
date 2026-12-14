//! Bevy's remote protocol, as the companion serves it: JSON-RPC over HTTP
//! on a loopback address, each request and answer signed with the game's
//! token ([`oxeon_editor_protocol::auth`]), which isn't sent.
//!
//! A small HTTP/1.1 client over `std::net`, one request per connection:
//! the companion is always local and answers with a `Content-Length` body,
//! so the editor needs no HTTP library.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use oxeon_editor_protocol::auth;
use serde_json::{Value, json};

/// How long a game may take to answer the user's request, from connecting
/// to the answer's end: BRP answers between two frames.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// How long it may take to answer a plugin's: the editor's frame waits
/// for it, and the plugin's call's own time limit (the app's
/// `CALL_TIME_LIMIT`, 250 ms) counts it (`oxeon::editor::MAX_TIME_PER_FRAME`
/// then stops the plugin's next calls that frame).
pub const PLUGIN_TIMEOUT: Duration = Duration::from_millis(100);
/// The most of an answer the editor reads.
const MAX_RESPONSE: u64 = 64 << 20;

/// What went wrong with a request.
#[derive(Debug)]
pub enum BrpFailure {
    /// No answer: the game isn't there (any more).
    Unreachable(String),
    /// No answer within the time given.
    TimedOut(Duration),
    /// The game refused the request, signing its refusal: the token is
    /// right, the request's time or nonce isn't (or it has too many).
    Refused,
    /// A 200 not signed with the token for this request: not the game's
    /// (another program may hold its port). Nothing of it is read.
    NotTheGame,
    /// Another status, not signed with the token for this request: the
    /// game's refusal before it could sign (a wrong token, an older
    /// companion), or another program's. Nothing of it but the status is
    /// read.
    Unsigned(u16),
    /// The token isn't one ([`oxeon_editor_protocol::is_token`]): nothing
    /// was sent.
    BadToken,
    /// An HTTP answer other than the token's refusal.
    Http(String),
    /// The method's own error.
    Rpc { code: i64, message: String },
}

pub struct Client {
    addr: SocketAddr,
    token: String,
}

impl Client {
    pub fn new(addr: SocketAddr, token: String) -> Client {
        Client { addr, token }
    }

    /// Calls `method` with `params`, answered within `timeout`; its
    /// result.
    pub fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, BrpFailure> {
        let body =
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let response = self.post(&body, timeout)?;
        // Before anything of the answer is acted on, its status too: a
        // program on the game's port can't sign one, as it doesn't have
        // the token.
        let signed = auth::answer_is_signed(
            &self.token,
            &response.nonce,
            response.status,
            response.signature.as_deref(),
            &response.body,
        );
        match (response.status, signed) {
            (200, true) => {}
            (200, false) => return Err(BrpFailure::NotTheGame),
            (_, false) => return Err(BrpFailure::Unsigned(response.status)),
            (401, true) => return Err(BrpFailure::Refused),
            (other, true) => return Err(BrpFailure::Http(format!("HTTP {other}"))),
        }
        let response = response.body;
        let mut response: Value = serde_json::from_slice(&response)
            .map_err(|e| BrpFailure::Http(format!("not JSON: {e}")))?;
        if let Some(error) = response.get("error") {
            return Err(BrpFailure::Rpc {
                code: error["code"].as_i64().unwrap_or(0),
                message: error["message"].as_str().unwrap_or_default().to_owned(),
            });
        }
        Ok(response["result"].take())
    }

    fn post(&self, body: &str, timeout: Duration) -> Result<Answer, BrpFailure> {
        // `attach` refuses such a token first: this keeps any other caller
        // from writing its own bytes into the request.
        if !oxeon_editor_protocol::is_token(&self.token) {
            return Err(BrpFailure::BadToken);
        }
        let unreachable = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                BrpFailure::TimedOut(timeout)
            }
            _ => BrpFailure::Unreachable(e.to_string()),
        };
        // The whole request, not each read: a game answering a byte at a
        // time still ends at `timeout`.
        let deadline = Instant::now() + timeout;
        let left = || {
            deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or(BrpFailure::TimedOut(timeout))
        };
        let mut stream = TcpStream::connect_timeout(&self.addr, left()?).map_err(unreachable)?;
        stream
            .set_write_timeout(Some(left()?))
            .map_err(unreachable)?;
        // The token signs the request; only the nonce, the time and the
        // MAC go over the wire.
        let nonce = auth::nonce()
            .ok_or_else(|| BrpFailure::Unreachable("no random source for a nonce".into()))?;
        let now = auth::now_ms()
            .ok_or_else(|| BrpFailure::Unreachable("the clock is before 1970".into()))?;
        let authorization = auth::request_authorization(&self.token, &nonce, now, body.as_bytes());
        let request = format!(
            "POST / HTTP/1.1\r\nHost: {}\r\nAuthorization: {authorization}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.addr,
            body.len()
        );
        stream.write_all(request.as_bytes()).map_err(unreachable)?;
        let mut response = Vec::new();
        let mut buffer = vec![0; 64 << 10];
        while (response.len() as u64) < MAX_RESPONSE {
            stream
                .set_read_timeout(Some(left()?))
                .map_err(unreachable)?;
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    let room = (MAX_RESPONSE - response.len() as u64).min(n as u64) as usize;
                    response.extend_from_slice(&buffer[..room]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(unreachable(e)),
            }
        }
        // (Cut, it can't be checked against its signature: as an unsigned
        // answer, it isn't taken for the game's, so a program on the
        // game's port can't keep a session attached by sending too much.)
        if response.len() as u64 >= MAX_RESPONSE {
            return Err(BrpFailure::NotTheGame);
        }
        parse_response(&response, nonce)
            .ok_or_else(|| BrpFailure::Unreachable("not an HTTP answer".into()))
    }
}

/// An HTTP answer, not yet checked.
struct Answer {
    status: u16,
    /// Its [`auth::ANSWER_HEADER`], if it has one (and only one).
    signature: Option<String>,
    body: Vec<u8>,
    /// The request's nonce, which the signature must be for.
    nonce: String,
}

/// An HTTP/1.1 answer that ends with the connection.
fn parse_response(response: &[u8], nonce: String) -> Option<Answer> {
    let end = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&response[..end]).ok()?;
    let status = head.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
    // A header given twice signs nothing: which one counts is how checks
    // get fooled.
    let mut signatures = head.split("\r\n").skip(1).filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case(auth::ANSWER_HEADER)
            .then(|| value.trim().to_owned())
    });
    let signature = signatures.next().filter(|_| signatures.next().is_none());
    Some(Answer {
        status,
        signature,
        body: response[end + 4..].to_vec(),
        nonce,
    })
}
