//! Bevy's remote protocol, as the companion serves it: JSON-RPC over HTTP
//! on a loopback address, with the game's token.
//!
//! A small HTTP/1.1 client over `std::net`, one request per connection:
//! the companion is always local and answers with a `Content-Length` body,
//! so the editor needs no HTTP library.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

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
    /// The companion refused the token.
    Refused,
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
        let (status, response) = self.post(&body, timeout)?;
        match status {
            200 => {}
            401 => return Err(BrpFailure::Refused),
            other => return Err(BrpFailure::Http(format!("HTTP {other}"))),
        }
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

    fn post(&self, body: &str, timeout: Duration) -> Result<(u16, Vec<u8>), BrpFailure> {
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
        let request = format!(
            "POST / HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.addr,
            self.token,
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
        parse_response(&response)
            .ok_or_else(|| BrpFailure::Unreachable("not an HTTP answer".into()))
    }
}

/// The status and the body of an HTTP/1.1 answer that ends with the
/// connection.
fn parse_response(response: &[u8]) -> Option<(u16, Vec<u8>)> {
    let end = response.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&response[..end]).ok()?;
    let status = head.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
    Some((status, response[end + 4..].to_vec()))
}
