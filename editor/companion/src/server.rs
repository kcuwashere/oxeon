//! The companion's HTTP server: BRP's JSON-RPC, one request per connection,
//! every check made before a request reaches the game.
//!
//! Bevy's own server (`RemoteHttpPlugin`) has no place to check a request
//! before it runs, so the companion serves BRP itself. It is plain HTTP/1.1
//! with `Content-Length` bodies, enough for the editor, and small enough to
//! read in one sitting: it runs on its own threads, never on the game's.

use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_channel::{Sender, TryRecvError, TrySendError};
use bevy_remote::{BrpError, BrpMessage, BrpRequest, BrpResponse, error_codes};
use oxeon_editor_protocol::MAX_REQUEST;
use oxeon_editor_protocol::auth::{self, MAX_SKEW_MS, RequestAuth};

use crate::access::Access;
use serde_json::Value;

/// Connections served at once; more are closed at once.
const MAX_CONNECTIONS: usize = 8;
/// The most a request line and its headers may take.
const MAX_HEAD: u64 = 16 * 1024;
/// How long to wait after a failed `accept` (out of file descriptors, say)
/// before the next, so a failure doesn't spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// How long a refused request's client may still send before its
/// connection closes: a local client sends its body at once.
const REFUSED_DRAIN: Duration = Duration::from_millis(250);
/// How often to look for the game's answer while it hasn't come.
const ANSWER_POLL: Duration = Duration::from_millis(1);
/// The most nonces kept: requests within [`MAX_SKEW_MS`] past this many
/// are refused, not let in by forgetting one (only requests with the
/// token's MAC are kept, so only the editor fills it). A nonce is kept
/// for up to `2 * MAX_SKEW_MS` (a request's time may be ahead of the
/// clock): more than about 550 requests a second, sustained, fill it, and
/// requests are refused until it drains.
const MAX_NONCES: usize = 1 << 16;
/// What a request in the old form (`Bearer <token>`) is told.
const TOO_OLD: &str = "{\"error\":\"this game's Oxeon editor companion takes only signed requests (Oxeon-HMAC): the editor is older than the game's companion\"}";

/// How long a connection may hold one of the [`MAX_CONNECTIONS`] slots.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// For the client to send its whole request (and for the server to
    /// read what it sends after a refusal), in total.
    pub(crate) request: Duration,
    /// For the game to answer, between two of its frames.
    pub(crate) answer: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            request: Duration::from_secs(10),
            answer: Duration::from_secs(10),
        }
    }
}

struct Server {
    token: String,
    port: u16,
    limits: Limits,
    access: Access,
    sender: Sender<BrpMessage>,
    connections: AtomicUsize,
    nonces: Mutex<Nonces>,
}

/// The nonces of the requests let in, each with its time, kept while a
/// request with that time would be fresh: a request seen is refused again
/// (a replay).
#[derive(Default)]
struct Nonces {
    seen: BTreeSet<(u64, String)>,
    /// Requests older than this are refused: their nonces may be
    /// forgotten. It never goes back, also when the clock does.
    floor: u64,
}

impl Nonces {
    /// Keeps `auth`'s nonce, `now` being the companion's clock; whether it
    /// is new, fresh and there is room for it.
    fn admit(&mut self, auth: &RequestAuth, now: u64) -> bool {
        self.floor = self.floor.max(now.saturating_sub(MAX_SKEW_MS));
        // Forget what is older than the floor: such a request is refused
        // by its time now.
        let keep = self.seen.split_off(&(self.floor, String::new()));
        self.seen = keep;
        if auth.ts < self.floor || !auth.is_fresh(now) || self.seen.len() >= MAX_NONCES {
            return false;
        }
        self.seen.insert((auth.ts, auth.nonce.clone()))
    }
}

/// A stream whose reads all end by one deadline: each read waits only for
/// the time left, so a client sending a byte at a time can't hold a
/// connection past it.
struct Deadline {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buf)
    }
}

/// Starts serving `listener` on a thread of its own.
pub(crate) fn spawn(
    listener: TcpListener,
    token: String,
    limits: Limits,
    access: Access,
    sender: Sender<BrpMessage>,
) -> io::Result<()> {
    let port = listener.local_addr()?.port();
    let server = Arc::new(Server {
        token,
        port,
        limits,
        access,
        sender,
        connections: AtomicUsize::new(0),
        nonces: Mutex::default(),
    });
    std::thread::Builder::new()
        .name("oxeon-editor-companion".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    std::thread::sleep(ACCEPT_BACKOFF);
                    continue;
                };
                if server.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    server.connections.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let spawned = std::thread::Builder::new()
                    .name("oxeon-editor-companion-request".into())
                    .spawn({
                        let server = server.clone();
                        move || {
                            server.serve(stream);
                            server.connections.fetch_sub(1, Ordering::SeqCst);
                        }
                    });
                if spawned.is_err() {
                    server.connections.fetch_sub(1, Ordering::SeqCst);
                }
            }
        })?;
    Ok(())
}

/// Why a request isn't served.
enum Refusal {
    /// An HTTP status, with no body.
    Status(u16),
    /// An HTTP status, with no body, to a request whose `Authorization`
    /// parsed: signed for its nonce, so the editor can tell the game's
    /// refusal from a program's on its port. (Signing for a request the
    /// token didn't sign gives nothing away: the status is signed with
    /// the body, and the editor's nonces are fresh.)
    Signed(u16, String),
    /// A request in protocol 0's form, `Bearer <token>`: 401, saying so.
    TooOld,
}

impl From<u16> for Refusal {
    fn from(status: u16) -> Refusal {
        Refusal::Status(status)
    }
}

/// A request's head, as far as the checks need it.
struct Head {
    method: String,
    host: Option<String>,
    origin: bool,
    authorization: Option<String>,
    content_length: Option<String>,
    transfer_encoding: bool,
}

impl Server {
    fn serve(&self, stream: TcpStream) {
        let deadline = Instant::now() + self.limits.request;
        let _ = stream.set_write_timeout(Some(self.limits.request));
        let Ok(write_half) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(Deadline { stream, deadline });
        let (status, body, signature) = match self.handle(&mut reader) {
            Ok((body, nonce)) => {
                let signature =
                    auth::answer_authorization(&self.token, &nonce, 200, body.as_bytes());
                (200, body, Some(signature))
            }
            Err(Refusal::Signed(status, nonce)) => {
                let signature = auth::answer_authorization(&self.token, &nonce, status, b"");
                (status, String::new(), Some(signature))
            }
            // Before a nonce: nothing to sign for. The editor reads such an
            // answer as a refusal or another program's.
            Err(Refusal::TooOld) => (401, TOO_OLD.to_owned(), None),
            Err(Refusal::Status(status)) => (status, String::new(), None),
        };
        respond(write_half, status, &body, signature.as_deref());
        // Read what the client still sends (a refused request's body)
        // before closing, so the close doesn't reset the connection before
        // the client reads the answer; by the same deadline as the request,
        // or a short one after a refusal, so clients that are refused can't
        // keep the editor out by holding every slot.
        if status != 200 {
            let drain = &mut reader.get_mut().deadline;
            *drain = (*drain).min(Instant::now() + REFUSED_DRAIN);
        }
        let _ = io::copy(&mut reader.take(MAX_REQUEST as u64), &mut io::sink());
    }

    /// The response body and the request's nonce, or why the request is
    /// refused.
    fn handle(&self, reader: &mut BufReader<Deadline>) -> Result<(String, String), Refusal> {
        let head = read_head(reader)?;
        if head.method != "POST" {
            return Err(Refusal::Status(405));
        }
        if head.origin || !self.host_is_mine(head.host.as_deref()) {
            return Err(Refusal::Status(403));
        }
        // The form and the time first, so a request that can't be let in
        // is refused before its body is read; the MAC needs the body.
        let authorization = head.authorization.as_deref().unwrap_or_default();
        if authorization.starts_with("Bearer ") {
            return Err(Refusal::TooOld);
        }
        let auth = RequestAuth::parse(authorization).ok_or(401u16)?;
        // From here on a refusal is signed for the request's nonce.
        let refuse = |status: u16| Refusal::Signed(status, auth.nonce.clone());
        let now = auth::now_ms().ok_or_else(|| refuse(401))?;
        if !auth.is_fresh(now) {
            return Err(refuse(401));
        }
        // Both, or neither, is how requests get smuggled past a check.
        if head.transfer_encoding {
            return Err(refuse(400));
        }
        // Digits only: `usize::from_str` also takes a leading `+`.
        let length: usize = match head.content_length.as_deref() {
            None => return Err(refuse(411)),
            Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
                digits.parse().map_err(|_| refuse(413))?
            }
            Some(_) => return Err(refuse(400)),
        };
        if length > MAX_REQUEST {
            return Err(refuse(413));
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).map_err(|_| refuse(400))?;
        // Compared in constant time. The nonce is kept only for a request
        // the token signed, and the clock read again: the body may have
        // taken up to the request's time limit to come.
        let now = auth::now_ms().ok_or_else(|| refuse(401))?;
        if !auth.signs(&self.token, &body)
            || !self.nonces.lock().is_ok_and(|mut n| n.admit(&auth, now))
        {
            return Err(refuse(401));
        }
        Ok((self.call(&body), auth.nonce))
    }

    /// Whether `Host` names this companion: a loopback name with its port.
    /// A browser sends a page's own host name here, also when that name
    /// resolves to 127.0.0.1 (DNS rebinding).
    fn host_is_mine(&self, host: Option<&str>) -> bool {
        let Some((name, port)) = host.and_then(|h| h.rsplit_once(':')) else {
            return false;
        };
        port.parse() == Ok(self.port) && matches!(name, "127.0.0.1" | "localhost" | "[::1]")
    }

    /// Runs one JSON-RPC request in the game, between two of its frames.
    fn call(&self, body: &[u8]) -> String {
        let response = match serde_json::from_slice::<Value>(body) {
            Err(error) => error_response(None, error_codes::PARSE_ERROR, error.to_string()),
            Ok(Value::Array(_)) => error_response(
                None,
                error_codes::INVALID_REQUEST,
                "batches aren't supported".into(),
            ),
            Ok(request) => {
                let id = request.get("id").cloned();
                match serde_json::from_value::<BrpRequest>(request) {
                    Err(error) => {
                        error_response(id, error_codes::INVALID_REQUEST, error.to_string())
                    }
                    // Watches come with the API's events block.
                    Ok(request) if request.method.contains("+watch") => error_response(
                        request.id,
                        error_codes::INVALID_REQUEST,
                        "watches aren't supported yet".into(),
                    ),
                    // The game's limits, before anything runs in it.
                    Ok(request) => {
                        match self.access.check(&request.method, request.params.as_ref()) {
                            Err(refused) => BrpResponse::new(request.id, Err(refused)),
                            Ok(()) => self.run(request),
                        }
                    }
                }
            }
        };
        serde_json::to_string(&response).unwrap_or_default()
    }

    /// Hands `request` to the game and waits for its answer, until
    /// `limits.answer`: a game that doesn't run its schedule (paused at a
    /// breakpoint, stuck in a load) mustn't hold a connection forever.
    fn run(&self, request: BrpRequest) -> BrpResponse {
        let deadline = Instant::now() + self.limits.answer;
        let late = |id| {
            error_response(
                id,
                error_codes::INTERNAL_ERROR,
                format!(
                    "the game didn't run its schedule within {} s",
                    self.limits.answer.as_secs_f32()
                ),
            )
        };
        let (sender, receiver) = async_channel::bounded(1);
        let mut message = BrpMessage {
            method: request.method,
            params: request.params,
            sender,
        };
        // BRP's mailbox is bounded: it fills up while the game doesn't run.
        loop {
            match self.sender.try_send(message) {
                Ok(()) => break,
                Err(TrySendError::Closed(_)) => {
                    return error_response(
                        request.id,
                        error_codes::INTERNAL_ERROR,
                        "the game stopped".into(),
                    );
                }
                Err(TrySendError::Full(back)) => message = back,
            }
            if Instant::now() >= deadline {
                return late(request.id);
            }
            std::thread::sleep(ANSWER_POLL);
        }
        loop {
            match receiver.try_recv() {
                Ok(result) => {
                    return BrpResponse::new(request.id, result.map(|v| self.access.clean(v)));
                }
                Err(TryRecvError::Closed) => {
                    return error_response(
                        request.id,
                        error_codes::INTERNAL_ERROR,
                        "no answer".into(),
                    );
                }
                Err(TryRecvError::Empty) => {}
            }
            if Instant::now() >= deadline {
                return late(request.id);
            }
            std::thread::sleep(ANSWER_POLL);
        }
    }
}

fn error_response(id: Option<Value>, code: i16, message: String) -> BrpResponse {
    BrpResponse::new(
        id,
        Err(BrpError {
            code,
            message,
            data: None,
        }),
    )
}

/// Reads the request line and the headers.
fn read_head(reader: &mut BufReader<Deadline>) -> Result<Head, u16> {
    let mut limited = reader.by_ref().take(MAX_HEAD);
    let mut line = String::new();
    let mut next_line = |line: &mut String| -> Result<(), u16> {
        line.clear();
        match limited.read_line(line) {
            Ok(n) if n > 0 && line.ends_with('\n') => Ok(()),
            // Too long, cut off, not UTF-8, or timed out.
            _ => Err(400),
        }
    };
    next_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().ok_or(400u16)?.to_owned();
    let mut head = Head {
        method,
        host: None,
        origin: false,
        authorization: None,
        content_length: None,
        transfer_encoding: false,
    };
    loop {
        next_line(&mut line)?;
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            return Ok(head);
        }
        let (name, value) = header.split_once(':').ok_or(400u16)?;
        let value = value.trim().to_owned();
        // A header given twice is refused: which one counts is how checks
        // get fooled.
        let once = |slot: &mut Option<String>| match slot {
            Some(_) => Err(400u16),
            None => {
                *slot = Some(value.clone());
                Ok(())
            }
        };
        match name.to_ascii_lowercase().as_str() {
            "host" => once(&mut head.host)?,
            "authorization" => once(&mut head.authorization)?,
            "content-length" => once(&mut head.content_length)?,
            "origin" => head.origin = true,
            "transfer-encoding" => head.transfer_encoding = true,
            _ => {}
        }
    }
}

/// Answers `status` with `body`, signed by `signature` (the
/// [`auth::ANSWER_HEADER`]) when the request was let in.
fn respond(mut stream: TcpStream, status: u16, body: &str, signature: Option<&str>) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let signature = signature
        .map(|s| format!("{}: {s}\r\n", auth::ANSWER_HEADER))
        .unwrap_or_default();
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{signature}Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
}
