//! The companion's checks, against a headless game: nothing runs without a
//! request signed with the token, from a foreign `Host` or with an `Origin`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use bevy_app::{App, ScheduleRunnerPlugin, TaskPoolPlugin};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon_editor_companion::{CompanionAddress, OxeonEditorCompanion, StableId};
use oxeon_editor_protocol::auth;
use serde_json::{Value, json};

const TOKEN: &str = "test-token-0123456789";

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Score(u32);

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Secret(u32);

/// Its type path (`renamed::Hushed`) differs from its Rust type name
/// (`companion::Hushed`), which is what `world.list_components` lists.
#[derive(Component, Reflect)]
#[reflect(Component)]
#[type_path = "renamed"]
struct Hushed(u32);

#[derive(Resource, Reflect)]
#[reflect(Resource)]
struct Level(u32);

#[derive(Resource, Reflect)]
#[reflect(Resource)]
struct Seed(u64);

/// An entity with an item held by an unreflected relationship that
/// despawns with its target (`linked_spawn`), and the item.
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Holder;

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Item;

#[derive(Component)]
#[relationship(relationship_target = Holds)]
struct HeldBy(Entity);

#[derive(Component)]
#[relationship_target(relationship = HeldBy, linked_spawn)]
struct Holds(Vec<Entity>);

/// An entity and its child (`ChildOf`, immutable in Bevy 0.20).
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Branch;

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Leaf;

/// A reflected relationship of the game's own, as `ChildOf` but not it.
#[derive(Component, Reflect)]
#[reflect(Component)]
#[relationship(relationship_target = LikedBy)]
struct Likes(Entity);

/// A component holding a set of entities (as a `linked_spawn` target
/// holding an `EntityHashSet` would).
#[derive(Component, Reflect)]
#[reflect(Component)]
struct Watches(bevy_ecs::entity::EntityHashSet);

#[derive(Component, Reflect)]
#[reflect(Component)]
#[relationship_target(relationship = Likes)]
struct LikedBy(Vec<Entity>);

const SCORE: &str = "companion::Score";
const SECRET: &str = "companion::Secret";
const SEED: &str = "companion::Seed";

/// Starts a headless game with the companion on a free port; returns its
/// address. The game runs until the test process ends.
fn start_game() -> SocketAddr {
    start_limited_game(|companion| companion)
}

/// [`start_game`], with the companion's limits set by `limit`.
fn start_limited_game(
    limit: impl FnOnce(OxeonEditorCompanion) -> OxeonEditorCompanion + Send + 'static,
) -> SocketAddr {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            ScheduleRunnerPlugin::run_loop(Duration::from_millis(2)),
            limit(
                OxeonEditorCompanion::default()
                    .with_port(0)
                    .with_token(TOKEN),
            ),
        ));
        app.register_type::<Score>()
            .register_type::<Secret>()
            .register_type::<Hushed>()
            .register_type::<Level>()
            .register_type::<Seed>()
            .register_type::<Holder>()
            .register_type::<Item>()
            .register_type::<Branch>()
            .register_type::<Leaf>()
            .register_type::<ChildOf>()
            .register_type::<Likes>()
            .register_type::<LikedBy>()
            .register_type::<Watches>()
            .register_type::<bevy_ecs::resource::IsResource>()
            .insert_resource(Level(3))
            .insert_resource(Seed(42))
            // An observer, an entity of Bevy's (as are BRP's methods,
            // registered systems).
            .add_observer(|_: On<Add<Score>>| {});
        app.world_mut().spawn((
            Score(7),
            Secret(99),
            Hushed(5),
            StableId("player".to_owned()),
        ));
        let holder = app.world_mut().spawn(Holder).id();
        app.world_mut().spawn((Item, HeldBy(holder)));
        let branch = app.world_mut().spawn(Branch).id();
        app.world_mut().spawn((Leaf, ChildOf(branch)));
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

/// Sends `request`, signed ([`signed`]); the status code and the body.
fn send_raw(addr: SocketAddr, request: &str) -> (u16, String) {
    let (status, _, body) = send_exactly(addr, &signed(request));
    (status, body)
}

/// Sends `request` as it is; the status code, the head and the body.
fn send_exactly(addr: SocketAddr, request: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let status = response[9..12].parse().unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    (status, head.to_owned(), body.to_owned())
}

/// Where [`head`] puts the `Authorization` of a request signed with a
/// token: `SIGN`, the token, then `END`.
const SIGN: &str = "\u{1}sign:";
const END: char = '\u{2}';

/// `request` with its [`SIGN`] marker (if any) replaced by a signature of
/// its body with the marker's token, a fresh nonce and the time now.
fn signed(request: &str) -> String {
    signed_at(request, auth::now_ms().unwrap()).0
}

/// [`signed`], with the time `ts`; also the nonce.
fn signed_at(request: &str, ts: u64) -> (String, String) {
    let nonce = auth::nonce().unwrap();
    let Some((before, rest)) = request.split_once(SIGN) else {
        return (request.to_owned(), nonce);
    };
    let (token, after) = rest.split_once(END).unwrap();
    let body = after.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    let value = auth::request_authorization(token, &nonce, ts, body.as_bytes());
    (format!("{before}{value}{after}"), nonce)
}

/// `head` and `body` as a whole request, signed with the token at `ts`;
/// also the nonce.
fn request_at(addr: SocketAddr, body: &str, ts: u64) -> (String, String) {
    let request = format!(
        "{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        head(addr, Some(TOKEN), ""),
        body.len()
    );
    signed_at(&request, ts)
}

fn rpc(method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string()
}

fn head(addr: SocketAddr, auth: Option<&str>, extra: &str) -> String {
    let mut head = format!("POST / HTTP/1.1\r\nHost: {addr}");
    if let Some(token) = auth {
        head += &format!("\r\nAuthorization: {SIGN}{token}{END}");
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
    assert_eq!(
        body["result"],
        json!({ "protocol": 1, "bevy": "0.20", "read_only": false })
    );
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
    // Signed for another body.
    let now = auth::now_ms().unwrap();
    let (request, nonce) = request_at(addr, &hello, now);
    let changed = request.replace("oxeon.hello", "oxeon.hellp");
    assert_eq!(send_exactly(addr, &changed).0, 401);
    // The same refusal, with nothing in it, for each; signed for the
    // request's nonce once there is one, so the editor can tell it from a
    // program's on the game's port.
    let (status, answer, body) = send_exactly(addr, &changed);
    assert_eq!((status, body.as_str()), (401, ""));
    assert!(
        auth::answer_is_signed(TOKEN, &nonce, 401, answer_signature(&answer), b""),
        "{answer}"
    );
    let unsigned = send_exactly(
        addr,
        &format!(
            "{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{hello}",
            head(addr, None, ""),
            hello.len()
        ),
    );
    assert_eq!((unsigned.0, unsigned.2.as_str()), (401, ""));
    assert!(!unsigned.1.contains(auth::ANSWER_HEADER), "{}", unsigned.1);
}

/// The answer's [`auth::ANSWER_HEADER`] value, if it has one.
fn answer_signature(head: &str) -> Option<&str> {
    head.split("\r\n")
        .find_map(|line| line.strip_prefix(auth::ANSWER_HEADER)?.strip_prefix(": "))
}

#[test]
fn the_token_itself_is_refused() {
    // Protocol 0's form: the token in the request, which anyone holding
    // the game's port would read. A companion takes only signed requests,
    // and says so (an older editor sends this).
    let addr = start_game();
    let hello = rpc("oxeon.hello", json!(null));
    let bearer = format!("POST / HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {TOKEN}");
    let (status, body) = send(addr, &bearer, &hello);
    assert_eq!(status, 401);
    assert!(body.contains("older"), "{body}");
}

#[test]
fn answers_are_signed_for_their_request() {
    let addr = start_game();
    let hello = rpc("oxeon.hello", json!(null));
    let (request, nonce) = request_at(addr, &hello, auth::now_ms().unwrap());
    let (status, head, body) = send_exactly(addr, &request);
    assert_eq!(status, 200, "{body}");
    let signature = head
        .split("\r\n")
        .find_map(|line| line.strip_prefix(&format!("{}: ", auth::ANSWER_HEADER)));
    assert!(
        auth::answer_is_signed(TOKEN, &nonce, 200, signature, body.as_bytes()),
        "{head}"
    );
    assert!(!auth::answer_is_signed(
        "another-token-0123",
        &nonce,
        200,
        signature,
        body.as_bytes()
    ));
    let other = auth::nonce().unwrap();
    assert!(!auth::answer_is_signed(
        TOKEN,
        &other,
        200,
        signature,
        body.as_bytes()
    ));
}

#[test]
fn a_replayed_request_is_refused() {
    // What a program on the game's port caught, sent to the game later.
    let addr = start_game();
    let hello = rpc("oxeon.hello", json!(null));
    let (request, nonce) = request_at(addr, &hello, auth::now_ms().unwrap());
    assert_eq!(send_exactly(addr, &request).0, 200);
    let (status, head, body) = send_exactly(addr, &request);
    assert_eq!(status, 401);
    // The game's refusal, signed: the editor tells it from an impostor's.
    assert!(
        auth::answer_is_signed(TOKEN, &nonce, 401, answer_signature(&head), body.as_bytes()),
        "{head}"
    );
    assert_eq!(send_exactly(addr, &request).0, 401);
    // A new nonce is a new request.
    let (again, _) = request_at(addr, &hello, auth::now_ms().unwrap());
    assert_eq!(send_exactly(addr, &again).0, 200);
}

#[test]
fn a_request_from_another_time_is_refused() {
    let addr = start_game();
    let hello = rpc("oxeon.hello", json!(null));
    let now = auth::now_ms().unwrap();
    let skew = auth::MAX_SKEW_MS;
    for ts in [now - skew - 5_000, now + skew + 5_000, 0, u64::MAX] {
        let (request, _) = request_at(addr, &hello, ts);
        assert_eq!(send_exactly(addr, &request).0, 401, "{ts}");
    }
    // Within the window, either way.
    for ts in [now - skew / 2, now + skew / 2] {
        let (request, _) = request_at(addr, &hello, ts);
        assert_eq!(send_exactly(addr, &request).0, 200, "{ts}");
    }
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
        "POST / HTTP/1.1\r\nHost: evil.example:{}\r\nAuthorization: {SIGN}{TOKEN}{END}",
        addr.port()
    );
    assert_eq!(send(addr, &foreign_host, &hello).0, 403);
    let other_port = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {SIGN}{TOKEN}{END}",
        addr.port().wrapping_add(1)
    );
    assert_eq!(send(addr, &other_port, &hello).0, 403);
    let no_host = format!("POST / HTTP/1.1\r\nAuthorization: {SIGN}{TOKEN}{END}");
    assert_eq!(send(addr, &no_host, &hello).0, 403);
    let localhost = format!(
        "POST / HTTP/1.1\r\nHost: localhost:{}\r\nAuthorization: {SIGN}{TOKEN}{END}",
        addr.port()
    );
    assert_eq!(send(addr, &localhost, &hello).0, 200);
}

#[test]
fn only_post_and_bounded_bodies() {
    let addr = start_game();
    let get = format!("GET / HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {SIGN}{TOKEN}{END}");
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
fn a_token_the_editor_cant_send_is_refused() {
    // Long enough, but with a space: the editor sends only printable ASCII
    // without spaces, so the companion takes a random token instead.
    let addr = start_limited_game(|companion| companion.with_token("a token with spaces"));
    let hello = rpc("oxeon.hello", json!(null));
    let auth = Some("a token with spaces");
    assert_eq!(send(addr, &head(addr, auth, ""), &hello).0, 401);
}

#[test]
fn refused_requests_free_their_slots_soon() {
    // Every slot taken by a refused request whose client then sends
    // nothing more: the answer (401) comes at once, and the server stops
    // reading the rest well before the request's deadline (10 s here).
    // Half are refused by their head (a request from long ago, its body
    // never sent), half by their MAC (a wrong token, over the whole body).
    let addr = start_game();
    let stale = format!(
        "{}\r\nContent-Length: 1000\r\n\r\n",
        head(addr, Some(TOKEN), "")
    );
    let wrong = format!(
        "{}\r\nContent-Length: 10\r\n\r\n0123456789",
        head(addr, Some("wrong-token-wrong-token"), "")
    );
    let held: Vec<TcpStream> = (0..8)
        .map(|i| {
            let refused = if i % 2 == 0 {
                signed_at(&stale, 1).0
            } else {
                signed(&wrong)
            };
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(refused.as_bytes()).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(30)))
                .unwrap();
            let mut answer = [0; 12];
            stream.read_exact(&mut answer).unwrap();
            assert_eq!(&answer[9..12], b"401");
            stream
        })
        .collect();
    let start = Instant::now();
    let hello = rpc("oxeon.hello", json!(null));
    loop {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let request = format!(
            "{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{hello}",
            head(addr, Some(TOKEN), ""),
            hello.len()
        );
        let _ = stream.write_all(signed(&request).as_bytes());
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response);
        if response.starts_with("HTTP/1.1 200") {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "slots held for {:?}",
            start.elapsed()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(held);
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
    let request = signed(&format!(
        "{}\r\nContent-Length: 2\r\n\r\n{{}}",
        head(addr, Some(TOKEN), "")
    ));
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

/// Calls `method` with the token; the JSON-RPC answer.
fn call(addr: SocketAddr, method: &str, params: Value) -> Value {
    let (status, body) = send(addr, &head(addr, Some(TOKEN), ""), &rpc(method, params));
    assert_eq!(status, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn player(addr: SocketAddr) -> u64 {
    let rows = call(
        addr,
        "world.query",
        json!({ "data": {}, "filter": { "with": ["oxeon_editor_companion::StableId"] } }),
    );
    rows["result"][0]["entity"].as_u64().unwrap()
}

#[test]
fn timing_counts_frames_and_brps_share() {
    let addr = start_game();
    let start = Instant::now();
    let timing = loop {
        let timing = call(addr, "oxeon.timing", json!(null))["result"].clone();
        if timing["frames"].as_u64().unwrap() >= 3 {
            break timing;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "{timing}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let field = |name: &str| timing[name].as_u64().unwrap();
    // The runner waits 2 ms between frames.
    assert!(field("frame_us") >= 1_000, "{timing}");
    assert!(field("remote_us") <= field("frame_us"), "{timing}");
    assert!(field("frame_total_us") >= field("frame_us"), "{timing}");
    assert!(
        field("remote_total_us") <= field("frame_total_us"),
        "{timing}"
    );
    let later = call(addr, "oxeon.timing", json!(null))["result"].clone();
    assert!(
        later["frames"].as_u64().unwrap() > field("frames"),
        "{later}"
    );
}

#[test]
fn read_only_serves_reads_and_refuses_the_rest() {
    let addr = start_limited_game(OxeonEditorCompanion::read_only);
    let hello = call(addr, "oxeon.hello", json!(null));
    assert_eq!(hello["result"]["read_only"], json!(true));
    let entity = player(addr);
    let read = call(
        addr,
        "world.get_components",
        json!({ "entity": entity, "components": [SCORE] }),
    );
    assert_eq!(read["result"]["components"][SCORE], json!(7), "{read}");
    assert!(call(addr, "oxeon.timing", json!(null))["result"].is_object());
    assert!(call(addr, "world.list_resources", json!(null))["result"].is_array());

    for (method, params) in [
        (
            "world.insert_components",
            json!({ "entity": entity, "components": { SCORE: 8 } }),
        ),
        (
            "world.mutate_components",
            json!({ "entity": entity, "component": SCORE, "path": ".0", "value": 8 }),
        ),
        ("world.despawn_entity", json!({ "entity": entity })),
        ("world.spawn_entity", json!({ "components": {} })),
        (
            "world.insert_resources",
            json!({ "resource": SEED, "value": 1 }),
        ),
        ("a_method_of_the_game", json!(null)),
    ] {
        let answer = call(addr, method, params);
        assert_eq!(answer["error"]["code"], json!(-23902), "{method}: {answer}");
    }
    // Nothing changed.
    let read = call(
        addr,
        "world.get_components",
        json!({ "entity": entity, "components": [SCORE] }),
    );
    assert_eq!(read["result"]["components"][SCORE], json!(7), "{read}");
}

#[test]
fn hidden_types_are_refused_and_left_out() {
    let addr = start_limited_game(|c| c.hide_component::<Secret>().hide_resource::<Seed>());
    let entity = player(addr);
    let refused = |method: &str, params: Value| {
        let answer = call(addr, method, params);
        assert_eq!(answer["error"]["code"], json!(-23901), "{method}: {answer}");
    };
    refused(
        "world.get_components",
        json!({ "entity": entity, "components": [SCORE, SECRET] }),
    );
    refused(
        "world.query",
        json!({ "data": {}, "filter": { "with": [SECRET] } }),
    );
    refused(
        "world.insert_components",
        json!({ "entity": entity, "components": { SECRET: 1 } }),
    );
    refused("world.get_resources", json!({ "resource": SEED }));

    let listed = call(addr, "world.list_components", json!({ "entity": entity }));
    let listed = listed["result"].as_array().unwrap();
    assert!(listed.contains(&json!(SCORE)), "{listed:?}");
    assert!(!listed.contains(&json!(SECRET)), "{listed:?}");

    let resources = call(addr, "world.list_resources", json!(null));
    let resources = resources["result"].as_array().unwrap();
    assert!(
        resources.contains(&json!("companion::Level")),
        "{resources:?}"
    );
    assert!(!resources.contains(&json!(SEED)), "{resources:?}");

    let all = call(
        addr,
        "world.query",
        json!({ "data": { "option": "all" }, "filter": { "with": [SCORE] } }),
    );
    let row = &all["result"][0]["components"];
    assert_eq!(row[SCORE], json!(7), "{all}");
    assert!(row.get(SECRET).is_none(), "{all}");

    let schema = call(addr, "registry.schema", json!(null));
    assert!(schema["result"].get(SCORE).is_some());
    assert!(schema["result"].get(SECRET).is_none());
    assert!(schema["result"].get(SEED).is_none());
}

#[test]
fn a_hidden_type_is_left_out_under_its_rust_name_too() {
    let addr = start_limited_game(|c| c.hide_type_path("renamed::Hushed"));
    let entity = player(addr);
    let listed = call(addr, "world.list_components", json!({ "entity": entity }));
    let listed = listed["result"].as_array().unwrap();
    assert!(listed.contains(&json!(SCORE)), "{listed:?}");
    assert!(
        !listed
            .iter()
            .any(|name| name.as_str().unwrap().contains("Hushed")),
        "{listed:?}"
    );
}

/// `oxeon.to_ron` and `oxeon.from_ron` with `type_path` and the value.
fn translate(addr: SocketAddr, method: &str, type_path: &str, field: &str, value: Value) -> Value {
    call(
        addr,
        method,
        json!({ "type_path": type_path, field: value }),
    )
}

#[test]
fn ron_translations() {
    let addr = start_game();
    let ron = translate(addr, "oxeon.to_ron", SCORE, "value", json!(7));
    assert_eq!(ron["result"], json!("(7)"), "{ron}");
    let back = translate(addr, "oxeon.from_ron", SCORE, "ron", json!("(7)"));
    assert_eq!(back["result"], json!(7), "{back}");
    let invalid = -32602;
    for (method, field, value) in [
        ("oxeon.from_ron", "ron", json!("(7")),
        ("oxeon.from_ron", "ron", json!("(7) 8")),
        ("oxeon.from_ron", "ron", json!(7)),
        ("oxeon.to_ron", "value", json!("seven")),
    ] {
        let answer = translate(addr, method, SCORE, field, value.clone());
        assert_eq!(answer["error"]["code"], json!(invalid), "{value}: {answer}");
    }
    let unknown = translate(addr, "oxeon.to_ron", "no::Such", "value", json!(1));
    assert_eq!(unknown["error"]["code"], json!(invalid), "{unknown}");
}

#[test]
fn ron_translations_in_a_read_only_game() {
    let addr = start_limited_game(OxeonEditorCompanion::read_only);
    let ron = translate(addr, "oxeon.to_ron", SCORE, "value", json!(7));
    assert_eq!(ron["result"], json!("(7)"), "{ron}");
    let back = translate(addr, "oxeon.from_ron", SCORE, "ron", json!("(7)"));
    assert_eq!(back["result"], json!(7), "{back}");
}

#[test]
fn ron_translations_refuse_hidden_types() {
    let addr = start_limited_game(|c| c.hide_component::<Secret>());
    for (method, field, value) in [
        ("oxeon.to_ron", "value", json!(1)),
        ("oxeon.from_ron", "ron", json!("(1)")),
    ] {
        let answer = translate(addr, method, SECRET, field, value);
        assert_eq!(answer["error"]["code"], json!(-23901), "{method}: {answer}");
    }
}

const INTERNAL: &str = oxeon_editor_protocol::INTERNAL_TYPE_PATH;
const OBSERVER: &str = "bevy_ecs::observer::distributed_storage::Observer";
const SYSTEM: &str = "bevy_ecs::system::system_registry::SystemIdMarker";

/// The entities `world.query` lists with `filter`.
fn entities(addr: SocketAddr, filter: Value) -> Vec<u64> {
    let rows = call(addr, "world.query", json!({ "data": {}, "filter": filter }));
    let rows = rows["result"]
        .as_array()
        .unwrap_or_else(|| panic!("{rows}"));
    let mut entities: Vec<u64> = rows
        .iter()
        .map(|row| row["entity"].as_u64().unwrap())
        .collect();
    entities.sort();
    entities
}

/// Whether `world.list_components` lists `name` for `entity`.
fn has(addr: SocketAddr, entity: u64, name: &str) -> bool {
    let list = call(addr, "world.list_components", json!({ "entity": entity }));
    list["result"]
        .as_array()
        .unwrap_or_else(|| panic!("{list}"))
        .iter()
        .any(|c| c == name)
}

/// The companion marks Bevy's observers and registered systems with
/// `Internal`, and only them, so BRP's `without` filter leaves them out;
/// the editor can't insert or read the marker, and one taken off is back
/// the next frame.
#[test]
fn observers_and_systems_are_marked_internal() {
    let addr = start_game();
    let all = entities(addr, json!({}));
    let engine: Vec<u64> = all
        .iter()
        .copied()
        .filter(|&e| has(addr, e, OBSERVER) || has(addr, e, SYSTEM))
        .collect();
    assert!(engine.iter().any(|&e| has(addr, e, OBSERVER)), "{all:?}");
    assert!(engine.iter().any(|&e| has(addr, e, SYSTEM)), "{all:?}");
    assert_eq!(entities(addr, json!({ "with": [INTERNAL] })), engine);
    let game = entities(addr, json!({ "without": [INTERNAL] }));
    assert!(game.contains(&player(addr)), "{game:?}");
    assert!(game.iter().all(|e| !engine.contains(e)), "{game:?}");

    // No writing method may name it: BRP has no `ReflectComponent` for it,
    // so an insert would panic the game, and a removal would list an
    // observer until the next frame. Refused before BRP, the game runs on.
    for (method, params) in [
        (
            "world.insert_components",
            json!({ "entity": player(addr), "components": { INTERNAL: {} } }),
        ),
        (
            "world.spawn_entity",
            json!({ "components": { INTERNAL: {} } }),
        ),
        (
            "world.remove_components",
            json!({ "entity": engine[0], "components": [INTERNAL] }),
        ),
    ] {
        let refused = call(addr, method, params);
        assert_eq!(
            refused["error"]["code"],
            json!(-32602),
            "{method}: {refused}"
        );
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains(INTERNAL),
            "{refused}"
        );
    }
    assert_eq!(entities(addr, json!({ "with": [INTERNAL] })), engine);
    // Reading it gets no value.
    let read = call(
        addr,
        "world.get_components",
        json!({ "entity": engine[0], "components": [INTERNAL], "strict": true }),
    );
    assert!(read.get("error").is_some(), "{read}");
    let data = call(
        addr,
        "world.query",
        json!({ "data": { "components": [INTERNAL] }, "strict": true }),
    );
    // As data, it gets no value (BRP has no `ReflectComponent` to read).
    let data = data["result"]
        .as_array()
        .unwrap_or_else(|| panic!("{data}"));
    assert!(
        data.iter()
            .all(|row| row["components"].get(INTERNAL).is_none()),
        "{data:?}"
    );
}

/// The bits of the entity with the component `path`.
fn entity_with(addr: SocketAddr, path: &str) -> Option<Value> {
    let rows = call(
        addr,
        "world.query",
        json!({ "data": {}, "filter": { "with": [path] } }),
    );
    rows["result"]
        .as_array()
        .unwrap()
        .first()
        .map(|row| row["entity"].clone())
}

/// `oxeon.despawn_unlinked` refuses an entity with a relationship target
/// that despawns its sources (an unreflected one too), nothing despawned;
/// despawns one without; answers BRP's error for no entity; and is refused
/// by a read-only game.
#[test]
fn despawn_unlinked_refuses_linked_entities() {
    use oxeon_editor_protocol::{DESPAWN_UNLINKED_METHOD, LINKED_CODE, READ_ONLY_CODE};
    let addr = start_game();
    let holder = entity_with(addr, "companion::Holder").unwrap();
    let answer = call(addr, DESPAWN_UNLINKED_METHOD, json!({ "entity": holder }));
    assert_eq!(answer["error"]["code"], json!(LINKED_CODE), "{answer}");
    assert_eq!(entity_with(addr, "companion::Holder"), Some(holder.clone()));
    let item = entity_with(addr, "companion::Item").unwrap();

    let answer = call(addr, DESPAWN_UNLINKED_METHOD, json!({ "entity": item }));
    assert_eq!(answer["result"], Value::Null, "{answer}");
    assert_eq!(entity_with(addr, "companion::Item"), None);
    let answer = call(addr, DESPAWN_UNLINKED_METHOD, json!({ "entity": item }));
    assert_eq!(
        answer["error"]["code"],
        json!(bevy_remote::error_codes::ENTITY_NOT_FOUND),
        "{answer}"
    );
    // The item gone, Bevy removed the holder's empty target.
    let answer = call(addr, DESPAWN_UNLINKED_METHOD, json!({ "entity": holder }));
    assert_eq!(answer["result"], Value::Null, "{answer}");
    assert_eq!(entity_with(addr, "companion::Holder"), None);

    let addr = start_limited_game(|c| c.read_only());
    let holder = entity_with(addr, "companion::Holder").unwrap();
    let answer = call(addr, DESPAWN_UNLINKED_METHOD, json!({ "entity": holder }));
    assert_eq!(answer["error"]["code"], json!(READ_ONLY_CODE), "{answer}");
}

const CHILD_OF: &str = "bevy_ecs::hierarchy::ChildOf";

/// A change in place of an immutable component (`ChildOf`) is refused
/// before BRP, whose `reflect_mut` would panic the game: the game goes on
/// answering, and the leaf keeps its parent. Mutable ones are still served.
#[test]
fn immutable_components_are_refused_in_place() {
    use oxeon_editor_protocol::IMMUTABLE_CODE;
    let addr = start_game();
    let leaf = entity_with(addr, "companion::Leaf").unwrap();
    let branch = entity_with(addr, "companion::Branch").unwrap();
    let player = player(addr);
    let refused = call(
        addr,
        "world.mutate_components",
        json!({ "entity": leaf, "component": CHILD_OF, "path": ".0", "value": player }),
    );
    assert_eq!(refused["error"]["code"], json!(IMMUTABLE_CODE), "{refused}");
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(
        message.contains(CHILD_OF) && message.contains("immutable"),
        "{message}"
    );
    let read = call(
        addr,
        "world.get_components",
        json!({ "entity": leaf, "components": [CHILD_OF], "strict": true }),
    );
    assert_eq!(read["result"][CHILD_OF], branch, "{read}");
    let changed = call(
        addr,
        "world.mutate_components",
        json!({ "entity": player, "component": SCORE, "path": ".0", "value": 8 }),
    );
    assert_eq!(changed["result"], Value::Null, "{changed}");
    let changed = call(
        addr,
        "world.mutate_resources",
        json!({ "resource": SEED, "path": ".0", "value": 43 }),
    );
    assert_eq!(changed["result"], Value::Null, "{changed}");
}

/// A `ChildOf` naming one of Bevy's own entities (an observer, marked
/// `Internal`, or a resource's entity) is refused in a spawn, an insert
/// and a reparent: Bevy would write `Children` onto a hidden entity.
#[test]
fn a_hidden_entity_cant_be_a_parent() {
    let addr = start_game();
    let observer = entities(addr, json!({ "with": [INTERNAL] }))[0];
    let resource = entities(addr, json!({ "with": ["bevy_ecs::resource::IsResource"] }))[0];
    let leaf = entity_with(addr, "companion::Leaf").unwrap();
    let branch = entity_with(addr, "companion::Branch").unwrap();
    for hidden in [observer, resource] {
        for (method, params) in [
            (
                "world.spawn_entity",
                json!({ "components": { CHILD_OF: hidden } }),
            ),
            (
                "world.insert_components",
                json!({ "entity": leaf, "components": { CHILD_OF: hidden } }),
            ),
            (
                "world.reparent_entities",
                json!({ "entities": [leaf], "parent": hidden }),
            ),
        ] {
            let refused = call(addr, method, params);
            assert_eq!(
                refused["error"]["code"],
                json!(-32602),
                "{method}: {refused}"
            );
            assert!(
                refused["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("can't be a parent"),
                "{refused}"
            );
        }
        assert!(!has(addr, hidden, "bevy_ecs::hierarchy::Children"));
    }
    // A game entity still can.
    let spawned = call(
        addr,
        "world.spawn_entity",
        json!({ "components": { CHILD_OF: branch } }),
    );
    assert!(spawned["result"]["entity"].is_u64(), "{spawned}");
}

/// A change in place of a component on an entity that is gone answers
/// BRP's entity-not-found error, where BRP's `entity_mut` would panic the
/// game; the game goes on answering.
#[test]
fn mutating_a_despawned_entity_is_refused() {
    let addr = start_game();
    let spawned = call(addr, "world.spawn_entity", json!({ "components": {} }));
    let gone = spawned["result"]["entity"].as_u64().unwrap();
    let answer = call(addr, "world.despawn_entity", json!({ "entity": gone }));
    assert_eq!(answer["result"], Value::Null, "{answer}");
    let refused = call(
        addr,
        "world.mutate_components",
        json!({ "entity": gone, "component": SCORE, "path": ".0", "value": 8 }),
    );
    assert_eq!(
        refused["error"]["code"],
        json!(bevy_remote::error_codes::ENTITY_NOT_FOUND),
        "{refused}"
    );
    assert!(player(addr) > 0);
}

/// A reparent naming a child that is gone answers BRP's entity-not-found
/// error naming it, where Bevy's `add_child` would panic the game; nothing
/// is reparented.
#[test]
fn reparenting_a_despawned_child_is_refused() {
    let addr = start_game();
    let branch = entity_with(addr, "companion::Branch").unwrap();
    let spawned = call(addr, "world.spawn_entity", json!({ "components": {} }));
    let gone = spawned["result"]["entity"].as_u64().unwrap();
    call(addr, "world.despawn_entity", json!({ "entity": gone }));
    let player = player(addr);
    let refused = call(
        addr,
        "world.reparent_entities",
        json!({ "entities": [player, gone], "parent": branch }),
    );
    assert_eq!(
        refused["error"]["code"],
        json!(bevy_remote::error_codes::ENTITY_NOT_FOUND),
        "{refused}"
    );
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(message.contains("not found"), "{message}");
    assert!(!has(addr, player, CHILD_OF));
}

/// One of Bevy's own entities can't be reparented either: Bevy would put
/// `ChildOf` on it, or take it off.
#[test]
fn a_hidden_entity_cant_be_a_child() {
    let addr = start_game();
    let observer = entities(addr, json!({ "with": [INTERNAL] }))[0];
    let resource = entities(addr, json!({ "with": ["bevy_ecs::resource::IsResource"] }))[0];
    let branch = entity_with(addr, "companion::Branch").unwrap();
    for hidden in [observer, resource] {
        for parent in [branch.clone(), Value::Null] {
            let refused = call(
                addr,
                "world.reparent_entities",
                json!({ "entities": [hidden], "parent": parent }),
            );
            assert_eq!(refused["error"]["code"], json!(-32602), "{refused}");
            assert!(
                refused["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("can't be reparented"),
                "{refused}"
            );
        }
        assert!(!has(addr, hidden, CHILD_OF));
    }
}

/// Any relationship, not only `ChildOf`, naming one of Bevy's own entities
/// is refused in a spawn and an insert: Bevy would write its target there.
#[test]
fn a_relationship_cant_name_a_hidden_entity() {
    const LIKES: &str = "companion::Likes";
    let addr = start_game();
    let observer = entities(addr, json!({ "with": [INTERNAL] }))[0];
    let leaf = entity_with(addr, "companion::Leaf").unwrap();
    let branch = entity_with(addr, "companion::Branch").unwrap();
    for (method, params) in [
        (
            "world.spawn_entity",
            json!({ "components": { LIKES: observer } }),
        ),
        (
            "world.insert_components",
            json!({ "entity": leaf, "components": { LIKES: observer } }),
        ),
    ] {
        let refused = call(addr, method, params);
        assert_eq!(
            refused["error"]["code"],
            json!(-32602),
            "{method}: {refused}"
        );
        let message = refused["error"]["message"].as_str().unwrap();
        assert!(message.contains(LIKES), "{message}");
    }
    assert!(!has(addr, observer, "companion::LikedBy"));
    assert!(!has(addr, leaf.as_u64().unwrap(), LIKES));
    let spawned = call(
        addr,
        "world.spawn_entity",
        json!({ "components": { LIKES: branch } }),
    );
    assert!(spawned["result"]["entity"].is_u64(), "{spawned}");
}

/// An entity in a set (`EntityHashSet`) naming one of Bevy's own entities
/// is refused on spawn as well; one naming a game entity is not.
#[test]
fn a_set_cant_name_a_hidden_entity() {
    const WATCHES: &str = "companion::Watches";
    let addr = start_game();
    let observer = entities(addr, json!({ "with": [INTERNAL] }))[0];
    let branch = entity_with(addr, "companion::Branch").unwrap();
    let refused = call(
        addr,
        "world.spawn_entity",
        json!({ "components": { WATCHES: [branch, observer] } }),
    );
    assert_eq!(refused["error"]["code"], json!(-32602), "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains(WATCHES),
        "{refused}"
    );
    let spawned = call(
        addr,
        "world.spawn_entity",
        json!({ "components": { WATCHES: [branch] } }),
    );
    assert!(spawned["result"]["entity"].is_u64(), "{spawned}");
}
