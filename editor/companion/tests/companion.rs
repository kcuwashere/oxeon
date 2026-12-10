//! The companion's checks, against a headless game: nothing runs without the
//! token, from a foreign `Host` or with an `Origin`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use bevy_app::{App, ScheduleRunnerPlugin, TaskPoolPlugin};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon_editor_companion::{CompanionAddress, OxeonEditorCompanion, StableId};
use serde_json::{Value, json};

const TOKEN: &str = "test-token-0123456789";

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Score(u32);

/// Starts a headless game with the companion on a free port; returns its
/// address. The game runs until the test process ends.
fn start_game() -> SocketAddr {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            ScheduleRunnerPlugin::run_loop(Duration::from_millis(2)),
            OxeonEditorCompanion::default()
                .with_port(0)
                .with_token(TOKEN),
        ));
        app.register_type::<Score>();
        app.world_mut()
            .spawn((Score(7), StableId("player".to_owned())));
        app.finish();
        app.cleanup();
        tx.send(app.world().resource::<CompanionAddress>().0)
            .unwrap();
        app.run();
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

/// Sends `head` (request line and headers, without the blank line) and
/// `body`; returns the status code and the body.
fn send(addr: SocketAddr, head: &str, body: &str) -> (u16, String) {
    let request = format!(
        "{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    send_raw(addr, &request)
}

fn send_raw(addr: SocketAddr, request: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let status = response[9..12].parse().unwrap();
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    (status, body)
}

fn rpc(method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string()
}

fn head(addr: SocketAddr, auth: Option<&str>, extra: &str) -> String {
    let mut head = format!("POST / HTTP/1.1\r\nHost: {addr}");
    if let Some(token) = auth {
        head += &format!("\r\nAuthorization: Bearer {token}");
    }
    head + extra
}

#[test]
fn hello_with_the_token() {
    let addr = start_game();
    let (status, body) = send(
        addr,
        &head(addr, Some(TOKEN), ""),
        &rpc("oxeon.hello", json!(null)),
    );
    assert_eq!(status, 200, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["result"], json!({ "protocol": 0, "bevy": "0.20" }));
}

#[test]
fn brp_methods_with_the_token() {
    let addr = start_game();
    let query = rpc(
        "world.query",
        json!({ "data": { "components": ["oxeon_editor_companion::StableId"] } }),
    );
    let (status, body) = send(addr, &head(addr, Some(TOKEN), ""), &query);
    assert_eq!(status, 200, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    let rows = body["result"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{body}");
    assert_eq!(
        rows[0]["components"]["oxeon_editor_companion::StableId"],
        json!("player")
    );
}

#[test]
fn no_token_no_request() {
    let addr = start_game();
    let hello = rpc("oxeon.hello", json!(null));
    assert_eq!(send(addr, &head(addr, None, ""), &hello).0, 401);
    assert_eq!(send(addr, &head(addr, Some("wrong"), ""), &hello).0, 401);
    let other_scheme = format!("POST / HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Basic {TOKEN}");
    assert_eq!(send(addr, &other_scheme, &hello).0, 401);
    // A token that starts like the right one isn't it.
    let prefix = &TOKEN[..TOKEN.len() - 1];
    assert_eq!(send(addr, &head(addr, Some(prefix), ""), &hello).0, 401);
}

#[test]
fn a_browser_request_is_refused() {
    let addr = start_game();
    let hello = rpc("oxeon.hello", json!(null));
    // With the token too: a page must not get anywhere even if it learnt it.
    let origin = head(addr, Some(TOKEN), "\r\nOrigin: http://example.com");
    assert_eq!(send(addr, &origin, &hello).0, 403);
    let null_origin = head(addr, Some(TOKEN), "\r\nOrigin: null");
    assert_eq!(send(addr, &null_origin, &hello).0, 403);
    // DNS rebinding: a page's own name pointing at 127.0.0.1.
    let foreign_host = format!(
        "POST / HTTP/1.1\r\nHost: evil.example:{}\r\nAuthorization: Bearer {TOKEN}",
        addr.port()
    );
    assert_eq!(send(addr, &foreign_host, &hello).0, 403);
    let other_port = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {TOKEN}",
        addr.port().wrapping_add(1)
    );
    assert_eq!(send(addr, &other_port, &hello).0, 403);
    let no_host = format!("POST / HTTP/1.1\r\nAuthorization: Bearer {TOKEN}");
    assert_eq!(send(addr, &no_host, &hello).0, 403);
    let localhost = format!(
        "POST / HTTP/1.1\r\nHost: localhost:{}\r\nAuthorization: Bearer {TOKEN}",
        addr.port()
    );
    assert_eq!(send(addr, &localhost, &hello).0, 200);
}

#[test]
fn only_post_and_bounded_bodies() {
    let addr = start_game();
    let get = format!("GET / HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {TOKEN}");
    assert_eq!(send(addr, &get, "").0, 405);
    let options = format!("OPTIONS / HTTP/1.1\r\nHost: {addr}");
    assert_eq!(send(addr, &options, "").0, 405);
    // Refused from its Content-Length, before the body is read.
    let big = format!(
        "{}\r\nContent-Length: {}\r\n\r\n",
        head(addr, Some(TOKEN), ""),
        oxeon_editor_protocol::MAX_REQUEST + 1
    );
    assert_eq!(send_raw(addr, &big).0, 413);
    let chunked = head(addr, Some(TOKEN), "\r\nTransfer-Encoding: chunked");
    assert_eq!(send(addr, &chunked, "").0, 400);
}

#[test]
fn watches_and_batches_are_refused() {
    let addr = start_game();
    let watch = rpc(
        "world.get_components+watch",
        json!({ "entity": 0, "components": [] }),
    );
    let (status, body) = send(addr, &head(addr, Some(TOKEN), ""), &watch);
    assert_eq!(status, 200);
    assert!(body.contains("\"error\""), "{body}");
    let batch = format!("[{}]", rpc("oxeon.hello", json!(null)));
    let (status, body) = send(addr, &head(addr, Some(TOKEN), ""), &batch);
    assert_eq!(status, 200);
    assert!(body.contains("\"error\""), "{body}");
}

#[test]
fn content_length_is_digits_only() {
    let addr = start_game();
    let hello = rpc("oxeon.hello", json!(null));
    // `usize::from_str` takes a leading `+`; HTTP doesn't.
    let plus = format!(
        "{}\r\nContent-Length: +{}\r\nConnection: close\r\n\r\n{hello}",
        head(addr, Some(TOKEN), ""),
        hello.len()
    );
    assert_eq!(send_raw(addr, &plus).0, 400);
    let missing = format!(
        "{}\r\nConnection: close\r\n\r\n{hello}",
        head(addr, Some(TOKEN), "")
    );
    assert_eq!(send_raw(addr, &missing).0, 411);
}

#[test]
fn a_short_token_is_refused() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            ScheduleRunnerPlugin::run_loop(Duration::from_millis(2)),
            OxeonEditorCompanion::default()
                .with_port(0)
                .with_token("short"),
        ));
        app.finish();
        app.cleanup();
        tx.send(app.world().resource::<CompanionAddress>().0)
            .unwrap();
        app.run();
    });
    let addr = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    // The companion runs, with a random token instead.
    let hello = rpc("oxeon.hello", json!(null));
    assert_eq!(send(addr, &head(addr, Some("short"), ""), &hello).0, 401);
}

#[test]
fn a_game_that_stops_its_schedule_answers_in_time() {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        OxeonEditorCompanion::default()
            .with_port(0)
            .with_token(TOKEN)
            .with_answer_timeout(Duration::from_millis(500)),
    ));
    app.finish();
    app.cleanup();
    // One frame starts the server; then the game stops running frames.
    app.update();
    let addr = app.world().resource::<CompanionAddress>().0;
    let start = Instant::now();
    let (status, body) = send(
        addr,
        &head(addr, Some(TOKEN), ""),
        &rpc("oxeon.hello", json!(null)),
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("didn't run its schedule within"), "{body}");
    assert!(start.elapsed() < Duration::from_secs(10));
    drop(app);
}

#[test]
fn a_slow_client_gets_a_total_deadline() {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        OxeonEditorCompanion::default()
            .with_port(0)
            .with_token(TOKEN)
            .with_request_timeout(Duration::from_secs(1)),
    ));
    app.finish();
    app.cleanup();
    app.update();
    let addr = app.world().resource::<CompanionAddress>().0;
    let request = format!(
        "{}\r\nContent-Length: 2\r\n\r\n{{}}",
        head(addr, Some(TOKEN), "")
    );
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut reader = stream.try_clone().unwrap();
    // One byte every 100 ms: each read is quick, the request never ends
    // in time.
    std::thread::spawn(move || {
        for byte in request.bytes().cycle() {
            if stream.write_all(&[byte]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let start = Instant::now();
    let mut response = Vec::new();
    let _ = reader.read_to_end(&mut response);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "held for {:?}",
        start.elapsed()
    );
}
