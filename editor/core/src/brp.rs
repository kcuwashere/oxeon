//! Bevy's remote protocol, as the companion serves it: JSON-RPC over HTTP
//! on a loopback address, with the game's token.
//!
//! A small HTTP/1.1 client over `std::net`, one request per connection:
//! the companion is always local and answers with a `Content-Length` body,
//! so the editor needs no HTTP library.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::{Value, json};

/// How long a game may take to answer: BRP answers between two frames.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The most of an answer the editor reads.
const MAX_RESPONSE: u64 = 64 << 20;

/// What went wrong with a request.
#[derive(Debug)]
pub enum BrpFailure {
    /// No answer: the game isn't there (any more).
    Unreachable(String),
    /// The companion refused the token.
    Refused,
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

    /// Calls `method` with `params`; its result.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, BrpFailure> {
        let body =
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        let (status, response) = self.post(&body)?;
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

    fn post(&self, body: &str) -> Result<(u16, Vec<u8>), BrpFailure> {
        let unreachable = |e: std::io::Error| BrpFailure::Unreachable(e.to_string());
        let mut stream = TcpStream::connect_timeout(&self.addr, TIMEOUT).map_err(unreachable)?;
        stream
            .set_read_timeout(Some(TIMEOUT))
            .map_err(unreachable)?;
        stream
            .set_write_timeout(Some(TIMEOUT))
            .map_err(unreachable)?;
        let request = format!(
            "POST / HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.addr,
            self.token,
            body.len()
        );
        stream.write_all(request.as_bytes()).map_err(unreachable)?;
        let mut response = Vec::new();
        stream
            .take(MAX_RESPONSE)
            .read_to_end(&mut response)
            .map_err(unreachable)?;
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
