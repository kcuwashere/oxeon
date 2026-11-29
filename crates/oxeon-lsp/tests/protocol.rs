//! Drives the server over an in-memory connection, as an editor would.

use std::thread;
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId};
use serde_json::{Value, json};

struct Client {
    conn: Connection,
    next_id: i32,
    server: Option<thread::JoinHandle<()>>,
}

impl Client {
    fn start() -> Self {
        let (server_conn, conn) = Connection::memory();
        let server =
            thread::spawn(move || oxeon_lsp::run(server_conn).expect("server ran cleanly"));
        let mut client = Client {
            conn,
            next_id: 0,
            server: Some(server),
        };
        let init = client.request("initialize", json!({ "capabilities": {} }));
        assert_eq!(init["serverInfo"]["name"], "oxeon-lsp");
        assert_eq!(init["capabilities"]["documentSymbolProvider"], true);
        client.notify("initialized", json!({}));
        client
    }

    fn notify(&self, method: &str, params: Value) {
        self.conn
            .sender
            .send(Message::Notification(Notification::new(
                method.into(),
                params,
            )))
            .unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.conn
            .sender
            .send(Message::Request(Request::new(
                id.clone(),
                method.into(),
                params,
            )))
            .unwrap();
        loop {
            match self.recv() {
                Message::Response(response) if response.id == id => {
                    return response.response_result.expect("request succeeded");
                }
                _ => continue,
            }
        }
    }

    fn recv(&self) -> Message {
        self.conn
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("server replied in time")
    }

    /// Waits for the next `publishDiagnostics` and returns its diagnostics.
    fn diagnostics(&self) -> Vec<Value> {
        loop {
            if let Message::Notification(n) = self.recv()
                && n.method == "textDocument/publishDiagnostics"
            {
                return n.params["diagnostics"].as_array().unwrap().clone();
            }
        }
    }

    fn open(&self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": uri, "languageId": "oxeon", "version": 1, "text": text } }),
        );
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }
        self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        self.server.take().unwrap().join().unwrap();
    }
}

const URI: &str = "file:///mods/test.ox";

#[test]
fn reports_and_clears_diagnostics() {
    let client = Client::start();
    client.open(URI, "fn main() {\n    let x = 1\n    let y = 2;\n}\n");
    let diags = client.diagnostics();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["message"], "expected `;`, found `let`");
    assert_eq!(
        diags[0]["range"]["start"],
        json!({ "line": 2, "character": 4 })
    );
    assert_eq!(diags[0]["severity"], 1);

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 2 },
            "contentChanges": [{ "text": "fn main() {\n    let x = 1;\n}\n" }],
        }),
    );
    assert!(client.diagnostics().is_empty());

    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": URI } }),
    );
    assert!(client.diagnostics().is_empty());
}

#[test]
fn document_symbols_outline() {
    let mut client = Client::start();
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/syntax/02_structs_enums.ox"
    ))
    .unwrap();
    client.open(URI, &text);
    assert!(client.diagnostics().is_empty());

    let symbols = client.request(
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": URI } }),
    );
    let names: Vec<&str> = symbols
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Vec2",
            "impl Vec2",
            "Meters",
            "Marker",
            "Shape",
            "impl Shape",
            "update_syntax"
        ]
    );

    let vec2 = &symbols[0];
    let fields: Vec<&str> = vec2["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(fields, ["x", "y"]);

    let impl_vec2 = &symbols[1];
    let methods: Vec<&str> = impl_vec2["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(methods, ["ZERO", "new", "length", "scale"]);
    assert_eq!(
        impl_vec2["children"][1]["detail"],
        "fn new(x: f32, y: f32) -> Self"
    );
}

#[test]
fn folding_ranges() {
    let mut client = Client::start();
    client.open(URI, "use a::b;\nuse c::d;\n\nfn f() {\n    x();\n}\n");
    client.diagnostics();
    let ranges = client.request(
        "textDocument/foldingRange",
        json!({ "textDocument": { "uri": URI } }),
    );
    assert_eq!(
        ranges,
        json!([
            { "startLine": 0, "endLine": 1, "kind": "imports" },
            { "startLine": 3, "endLine": 5 },
        ])
    );
}

#[test]
fn unknown_requests_get_an_error_not_a_crash() {
    let mut client = Client::start();
    client.next_id += 1;
    let id = RequestId::from(client.next_id);
    client
        .conn
        .sender
        .send(Message::Request(Request::new(
            id.clone(),
            "textDocument/hover".into(),
            json!({}),
        )))
        .unwrap();
    let Message::Response(response) = client.recv() else {
        panic!("expected a response")
    };
    assert_eq!(response.id, id);
    assert!(response.response_result.is_err());
}

#[test]
fn syntax_tree_request() {
    let mut client = Client::start();
    client.open(URI, "fn answer() -> i32 { 42 }");
    client.diagnostics();
    let tree = client.request(
        "oxeon/syntaxTree",
        json!({ "textDocument": { "uri": URI } }),
    );
    let tree = tree.as_str().expect("tree is a string");
    assert!(tree.contains("name: \"answer\""), "{tree}");
    assert!(tree.contains("text: \"42\""), "{tree}");

    let missing = client.request(
        "oxeon/syntaxTree",
        json!({ "textDocument": { "uri": "file:///nope.ox" } }),
    );
    assert!(missing.is_null());
}
