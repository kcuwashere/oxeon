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

    /// Sends a request and returns the raw response, error or not.
    fn raw_request(&mut self, method: &str, params: Value) -> lsp_server::Response {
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
            if let Message::Response(response) = self.recv()
                && response.id == id
            {
                return response;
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
    let response = client.raw_request("textDocument/codeLens", json!({}));
    assert_eq!(response.response_result.unwrap_err().code, -32601); // MethodNotFound
}

#[test]
fn invalid_params_get_an_error_and_the_server_keeps_running() {
    let mut client = Client::start();
    let response = client.raw_request("textDocument/hover", json!({}));
    assert_eq!(response.response_result.unwrap_err().code, -32602); // InvalidParams
    // Still serving afterwards.
    client.open(URI, "fn f() {}");
    assert!(client.diagnostics().is_empty());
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

const NAV_SRC: &str = "/// Health regenerated per second.\n\
struct Regen {\n    per_sec: f32,\n}\n\
\n\
mod util {\n    pub fn clamp01(x: f32) -> f32 { x }\n}\n\
\n\
fn regen(r: Regen) -> f32 {\n    let rate = util::clamp01(r.per_sec);\n    rate * 2.0\n}\n";

/// LSP position (line, UTF-16 column) of the `n`th whole-word occurrence of
/// `needle`.
fn pos(src: &str, needle: &str, n: usize) -> Value {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let offset = src
        .match_indices(needle)
        .filter(|(i, _)| {
            !src[..*i].chars().next_back().is_some_and(is_ident)
                && !src[i + needle.len()..].chars().next().is_some_and(is_ident)
        })
        .nth(n)
        .expect("needle")
        .0;
    let line = src[..offset].matches('\n').count();
    let col = src[..offset]
        .rsplit('\n')
        .next()
        .unwrap()
        .encode_utf16()
        .count();
    json!({ "line": line, "character": col })
}

fn at(src: &str, needle: &str, n: usize) -> Value {
    json!({ "textDocument": { "uri": URI }, "position": pos(src, needle, n) })
}

#[test]
fn go_to_definition() {
    let mut client = Client::start();
    client.open(URI, NAV_SRC);
    assert!(client.diagnostics().is_empty());

    // `Regen` in `r: Regen` -> the struct name.
    let loc = client.request("textDocument/definition", at(NAV_SRC, "Regen", 1));
    assert_eq!(loc["uri"], URI);
    assert_eq!(loc["range"]["start"], pos(NAV_SRC, "Regen", 0));

    // `clamp01` in a module path -> the function in `mod util`.
    let loc = client.request("textDocument/definition", at(NAV_SRC, "clamp01", 1));
    assert_eq!(loc["range"]["start"], pos(NAV_SRC, "clamp01", 0));

    // A local variable.
    let loc = client.request("textDocument/definition", at(NAV_SRC, "rate", 1));
    assert_eq!(loc["range"]["start"], pos(NAV_SRC, "rate", 0));

    // Nothing to resolve: `f32` comes from outside the file.
    assert!(
        client
            .request("textDocument/definition", at(NAV_SRC, "f32", 0))
            .is_null()
    );
}

#[test]
fn references_and_highlights() {
    let mut client = Client::start();
    client.open(URI, NAV_SRC);
    client.diagnostics();

    let mut params = at(NAV_SRC, "rate", 0);
    params["context"] = json!({ "includeDeclaration": true });
    let refs = client.request("textDocument/references", params.clone());
    let starts: Vec<&Value> = refs
        .as_array()
        .unwrap()
        .iter()
        .map(|l| &l["range"]["start"])
        .collect();
    assert_eq!(starts, [&pos(NAV_SRC, "rate", 0), &pos(NAV_SRC, "rate", 1)]);

    params["context"] = json!({ "includeDeclaration": false });
    let refs = client.request("textDocument/references", params);
    assert_eq!(refs.as_array().unwrap().len(), 1);

    let highlights = client.request("textDocument/documentHighlight", at(NAV_SRC, "Regen", 1));
    let kinds: Vec<&Value> = highlights
        .as_array()
        .unwrap()
        .iter()
        .map(|h| &h["kind"])
        .collect();
    assert_eq!(kinds, [&json!(3), &json!(2)]); // declaration (write), use (read)
}

#[test]
fn hover_shows_declaration_and_docs() {
    let mut client = Client::start();
    client.open(URI, NAV_SRC);
    client.diagnostics();

    let hover = client.request("textDocument/hover", at(NAV_SRC, "Regen", 1));
    assert_eq!(hover["contents"]["kind"], "markdown");
    assert_eq!(
        hover["contents"]["value"],
        "```oxeon\nstruct Regen\n```\n\n---\n\nHealth regenerated per second."
    );
    assert_eq!(hover["range"]["start"], pos(NAV_SRC, "Regen", 1));

    let hover = client.request("textDocument/hover", at(NAV_SRC, "clamp01", 1));
    assert_eq!(
        hover["contents"]["value"],
        "```oxeon\npub fn clamp01(x: f32) -> f32\n```"
    );

    let hover = client.request("textDocument/hover", at(NAV_SRC, "rate", 1));
    assert_eq!(hover["contents"]["value"], "```oxeon\nlet rate\n```");

    assert!(
        client
            .request("textDocument/hover", at(NAV_SRC, "f32", 0))
            .is_null()
    );
}

#[test]
fn resolution_errors_are_published_once_the_file_parses() {
    let client = Client::start();
    client.open(URI, "enum Shape { Circle }\nfn f() { Shape::Circel; }\n");
    let diags = client.diagnostics();
    assert_eq!(diags.len(), 1);
    assert_eq!(
        diags[0]["message"],
        "no variant or associated item named `Circel` found for enum `Shape`\nhelp: a similar name exists: `Circle`"
    );

    // With a syntax error too, only the syntax error is shown.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 2 },
            "contentChanges": [{ "text": "enum Shape { Circle }\nfn f() { Shape::Circel }\nfn g( {}\n" }],
        }),
    );
    let diags = client.diagnostics();
    assert!(
        diags
            .iter()
            .all(|d| !d["message"].as_str().unwrap().contains("Circel")),
        "{diags:?}"
    );
}
