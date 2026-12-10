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
        // Generous: Windows runners have taken more than 5 s to answer.
        self.conn
            .receiver
            .recv_timeout(Duration::from_secs(30))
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

/// Whether published diagnostics contain no errors (warnings are fine).
fn no_errors(diagnostics: &[Value]) -> bool {
    diagnostics.iter().all(|d| d["severity"] != 1)
}

/// A program's own macros are expanded for its diagnostics, as the
/// compiler expands them: what a macro writes is known (no error for the
/// struct `point!` makes), and an error in an expansion is at the call.
#[test]
fn diagnostics_see_macro_expansions() {
    let client = Client::start();
    let src = "macro_rules! point {\n    ($name:ident) => {\n        struct $name {\n            x: i32,\n        }\n    };\n}\n\
point!(Pos);\n\
macro_rules! add {\n    ($a:expr, $b:expr) => {\n        $a + $b\n    };\n}\n\
fn main() {\n    let p = Pos { x: add!(1, 2) };\n    let y: i32 = add!(p.x, true);\n    println!(\"{y}\");\n}\n";
    client.open(URI, src);
    let diags = client.diagnostics();
    let errors: Vec<&Value> = diags.iter().filter(|d| d["severity"] == 1).collect();
    assert_eq!(errors.len(), 1, "{diags:#?}");
    let line = src
        .lines()
        .position(|l| l.contains("add!(p.x, true)"))
        .unwrap();
    let col = src.lines().nth(line).unwrap().find("add!").unwrap();
    assert_eq!(
        errors[0]["range"]["start"],
        json!({ "line": line, "character": col })
    );
}

#[test]
fn reports_and_clears_diagnostics() {
    let client = Client::start();
    client.open(URI, "fn main() {\n    let x = 1\n    let y = 2;\n}\n");
    let diags = client.diagnostics();
    assert_eq!(diags.len(), 1);
    assert_eq!(
        diags[0]["message"],
        "expected `;`, found `let`\nhelp: add `;` here"
    );
    // Right after `1`, where the `;` goes.
    assert_eq!(
        diags[0]["range"]["start"],
        json!({ "line": 1, "character": 13 })
    );
    assert_eq!(diags[0]["severity"], 1);

    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": URI, "version": 2 },
            "contentChanges": [{ "text": "fn main() {\n    let x = 1;\n}\n" }],
        }),
    );
    assert!(no_errors(&client.diagnostics()));

    client.notify(
        "textDocument/didClose",
        json!({ "textDocument": { "uri": URI } }),
    );
    assert!(no_errors(&client.diagnostics()));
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
    assert!(no_errors(&client.diagnostics()));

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
    let response = client.raw_request("textDocument/linkedEditingRange", json!({}));
    assert_eq!(response.response_result.unwrap_err().code, -32601); // MethodNotFound
}

#[test]
fn invalid_params_get_an_error_and_the_server_keeps_running() {
    let mut client = Client::start();
    let response = client.raw_request("textDocument/hover", json!({}));
    assert_eq!(response.response_result.unwrap_err().code, -32602); // InvalidParams
    // Still serving afterwards.
    client.open(URI, "fn f() {}");
    assert!(no_errors(&client.diagnostics()));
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
    assert!(no_errors(&client.diagnostics()));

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
    assert_eq!(hover["contents"]["value"], "```oxeon\nlet rate: f32\n```");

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

const FEATURES_SRC: &str = "/// A light.\n\
struct Lamp {\n    level: u8,\n}\n\
\n\
trait Describe {\n    fn describe(&self) -> u8;\n}\n\
\n\
impl Lamp {\n    /// Makes a lamp.\n    fn new(level: u8, warm: bool) -> Self {\n        Lamp { level }\n    }\n}\n\
\n\
impl Describe for Lamp {\n    fn describe(&self) -> u8 {\n        0\n    }\n}\n\
\n\
fn main() {\n    let mut brightness = 3;\n    brightness += 1;\n    let lamp = Lamp::new(brightness, true);\n    let unused = 1;\n}\n";

fn open_features(client: &mut Client) {
    client.open(URI, FEATURES_SRC);
    client.diagnostics();
}

fn labels(items: &Value) -> Vec<String> {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["label"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn completion_in_scope_and_after_paths() {
    let mut client = Client::start();
    let src = "enum Shape { Circle, Square }\nimpl Shape { fn area(&self) {} }\nfn helper() {}\nfn f(param: u8) {\n    let local = 1;\n    \n    Shape::\n}\n";
    client.open(URI, src);
    client.diagnostics();

    // On the blank line: locals, params, items and keywords.
    let items = client.request(
        "textDocument/completion",
        json!({ "textDocument": { "uri": URI }, "position": { "line": 5, "character": 4 } }),
    );
    let l = labels(&items);
    for expected in ["local", "param", "helper", "Shape", "let", "match"] {
        assert!(
            l.contains(&expected.to_owned()),
            "{expected} missing from {l:?}"
        );
    }
    let local = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "local")
        .unwrap();
    assert_eq!(local["kind"], 6); // Variable
    assert_eq!(local["detail"], "let local");

    // After `Shape::`: variants and associated functions only.
    let items = client.request(
        "textDocument/completion",
        json!({ "textDocument": { "uri": URI }, "position": { "line": 6, "character": 11 } }),
    );
    assert_eq!(labels(&items), ["Circle", "Square", "area"]);
}

#[test]
fn signature_help_tracks_the_active_argument() {
    let mut client = Client::start();
    open_features(&mut client);
    // Cursor just after `Lamp::new(brightness, `.
    let line = FEATURES_SRC
        .lines()
        .position(|l| l.contains("Lamp::new("))
        .unwrap();
    let col = FEATURES_SRC
        .lines()
        .nth(line)
        .unwrap()
        .find("true")
        .unwrap();
    let help = client.request(
        "textDocument/signatureHelp",
        json!({ "textDocument": { "uri": URI }, "position": { "line": line, "character": col } }),
    );
    let sig = &help["signatures"][0];
    assert_eq!(sig["label"], "fn new(level: u8, warm: bool) -> Self");
    assert_eq!(help["activeParameter"], 1);
    assert_eq!(sig["parameters"][1]["label"], json!([18, 28])); // `warm: bool`
    assert_eq!(sig["documentation"]["value"], "Makes a lamp.");
}

#[test]
fn rename_variables_fields_and_shorthand() {
    let mut client = Client::start();
    open_features(&mut client);

    // Renaming the parameter `level` keeps the field in `Lamp { level }`.
    let mut params = at(FEATURES_SRC, "level", 2);
    params["newName"] = json!("lvl");
    let edit = client.request("textDocument/rename", params);
    let mut texts: Vec<&str> = edit["changes"][URI]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["newText"].as_str().unwrap())
        .collect();
    texts.sort();
    assert_eq!(texts, ["level: lvl", "lvl"]);

    // Renaming the field keeps the variable instead.
    let mut params = at(FEATURES_SRC, "level", 0);
    params["newName"] = json!("brightness_level");
    let edit = client.request("textDocument/rename", params);
    let mut texts: Vec<&str> = edit["changes"][URI]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["newText"].as_str().unwrap())
        .collect();
    texts.sort();
    assert_eq!(texts, ["brightness_level", "brightness_level: level"]);

    // Invalid names are refused with a message.
    let mut params = at(FEATURES_SRC, "brightness", 0);
    params["newName"] = json!("match");
    let response = client.raw_request("textDocument/rename", params);
    assert_eq!(
        response.response_result.unwrap_err().message,
        "`match` is not a valid identifier"
    );

    // `Self` can't be renamed from where it's written.
    assert!(
        client
            .request("textDocument/prepareRename", at(FEATURES_SRC, "Self", 0))
            .is_null()
    );
    let prepared = client.request(
        "textDocument/prepareRename",
        at(FEATURES_SRC, "brightness", 1),
    );
    assert_eq!(prepared["placeholder"], "brightness");
}

#[test]
fn inlay_hints_for_parameter_names() {
    let mut client = Client::start();
    open_features(&mut client);
    let hints = client.request(
        "textDocument/inlayHint",
        json!({ "textDocument": { "uri": URI }, "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 99, "character": 0 } } }),
    );
    let labels: Vec<&str> = hints
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["label"].as_str().unwrap())
        .collect();
    // Types for variables without a written type (`brightness` is `u8`
    // because it's passed as `level: u8`), then parameter names.
    assert_eq!(labels, [": u8", ": Lamp", ": i32", "level:", "warm:"]);
}

#[test]
fn unused_variables_warn_and_quick_fixes_apply() {
    let client = Client::start();
    client.open(URI, FEATURES_SRC);
    let diags = client.diagnostics();
    let unused: Vec<&Value> = diags
        .iter()
        .filter(|d| d["code"] == "unused_variables")
        .collect();
    let names: Vec<&str> = unused
        .iter()
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        names.iter().filter(|m| m.contains("`unused`")).count(),
        1,
        "{names:?}"
    );
    assert!(names.iter().any(|m| m.contains("`warm`")));
    assert!(names.iter().any(|m| m.contains("`lamp`")));
    assert_eq!(unused[0]["severity"], 2);
    assert_eq!(unused[0]["tags"], json!([1])); // Unnecessary: shown faded
}

#[test]
fn code_actions_offer_fixes() {
    let mut client = Client::start();
    let src = "enum Shape { Circle, Square }\nfn f() { Shape::Sqare; let spare = 1; }\n";
    client.open(URI, src);
    client.diagnostics();
    let range = |needle: &str| {
        let p = pos(src, needle, 0);
        json!({ "start": p, "end": p })
    };
    let actions = client.request(
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": URI }, "range": range("Sqare"), "context": { "diagnostics": [] } }),
    );
    assert_eq!(actions[0]["title"], "Replace with `Square`");
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[0]["edit"]["changes"][URI][0]["newText"], "Square");

    let actions = client.request(
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": URI }, "range": range("spare"), "context": { "diagnostics": [] } }),
    );
    assert_eq!(actions[0]["title"], "Rename to `_spare`");
}

#[test]
fn go_to_implementation() {
    let mut client = Client::start();
    open_features(&mut client);
    let locations = client.request("textDocument/implementation", at(FEATURES_SRC, "Lamp", 0));
    let lines: Vec<&Value> = locations
        .as_array()
        .unwrap()
        .iter()
        .map(|l| &l["range"]["start"]["line"])
        .collect();
    assert_eq!(lines.len(), 2); // `impl Lamp` and `impl Describe for Lamp`
    let locations = client.request(
        "textDocument/implementation",
        at(FEATURES_SRC, "Describe", 0),
    );
    assert_eq!(locations.as_array().unwrap().len(), 1);
}

const TYPE_DEF_SRC: &str = "struct Enemy {\n    hp: u8,\n}\n\
struct Player {\n    hp: u8,\n    foe: Enemy,\n}\n\
fn pair(p: &Player) -> Option<(Player, Enemy)> {\n    None\n}\n\
fn main() {\n    let player = Player { hp: 3, foe: Enemy { hp: 1 } };\n    let found = pair(&player);\n    println!(\"{} {}\", player.hp, player.foe.hp);\n}\n";

#[test]
fn go_to_type_definition() {
    let mut client = Client::start();
    client.open(URI, TYPE_DEF_SRC);
    assert!(no_errors(&client.diagnostics()));
    let starts = |v: Value| -> Vec<Value> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|l| l["range"]["start"].clone())
            .collect()
    };
    let player = pos(TYPE_DEF_SRC, "Player", 0);
    let enemy = pos(TYPE_DEF_SRC, "Enemy", 0);
    // A variable: its type's declaration.
    let v = client.request("textDocument/typeDefinition", at(TYPE_DEF_SRC, "player", 0));
    assert_eq!(starts(v), std::slice::from_ref(&player));
    // A parameter, behind a reference.
    let v = client.request("textDocument/typeDefinition", at(TYPE_DEF_SRC, "p", 0));
    assert_eq!(starts(v), std::slice::from_ref(&player));
    // Each named type in `Option<(Player, Enemy)>`; `Option` is the library's.
    let v = client.request("textDocument/typeDefinition", at(TYPE_DEF_SRC, "found", 0));
    assert_eq!(starts(v), [player, enemy.clone()]);
    // An expression: `player.foe` is an `Enemy`.
    let v = client.request("textDocument/typeDefinition", at(TYPE_DEF_SRC, "foe", 2));
    assert_eq!(starts(v), [enemy]);
    // `player.hp` is a `u8`, declared nowhere in the file.
    assert!(
        client
            .request("textDocument/typeDefinition", at(TYPE_DEF_SRC, "hp", 4))
            .is_null()
    );
}

#[test]
fn semantic_tokens_classify_names() {
    let mut client = Client::start();
    open_features(&mut client);
    let tokens = client.request(
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": URI } }),
    );
    let data: Vec<u64> = tokens["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert_eq!(data.len() % 5, 0);
    // Decode into (line, col, length, type, modifiers).
    let legend = oxeon_lsp::capabilities();
    let Some(lsp_types::SemanticTokensServerCapabilities::SemanticTokensOptions(opts)) =
        legend.semantic_tokens_provider
    else {
        panic!("semantic tokens advertised")
    };
    let type_name = |i: u64| opts.legend.token_types[i as usize].as_str().to_owned();
    let (mut line, mut col) = (0u64, 0u64);
    let mut decoded = Vec::new();
    for t in data.chunks(5) {
        if t[0] > 0 {
            line += t[0];
            col = t[1];
        } else {
            col += t[1];
        }
        let text: String = FEATURES_SRC
            .lines()
            .nth(line as usize)
            .unwrap()
            .chars()
            .skip(col as usize)
            .take(t[2] as usize)
            .collect();
        decoded.push((text, type_name(t[3]), t[4]));
    }
    let find = |name: &str| decoded.iter().find(|(t, ..)| t == name).cloned().unwrap();
    assert_eq!(find("Lamp").1, "struct");
    assert_eq!(find("Describe").1, "interface");
    assert_eq!(find("level").1, "property");
    assert_eq!(find("describe").1, "method");
    let brightness = find("brightness");
    assert_eq!(brightness.1, "variable");
    assert_eq!(brightness.2 & 0b1001, 0b1001, "declaration + mutable");
}

#[test]
fn selection_expands_outwards() {
    let mut client = Client::start();
    open_features(&mut client);
    let p = pos(FEATURES_SRC, "brightness", 1);
    let ranges = client.request(
        "textDocument/selectionRange",
        json!({ "textDocument": { "uri": URI }, "positions": [p] }),
    );
    let mut sizes = Vec::new();
    let mut node = &ranges[0];
    while !node.is_null() {
        let r = &node["range"];
        sizes.push((
            r["start"]["line"].as_u64().unwrap(),
            r["end"]["line"].as_u64().unwrap(),
            r["start"]["character"].as_u64().unwrap(),
            r["end"]["character"].as_u64().unwrap(),
        ));
        node = &node["parent"];
    }
    // Word, then the `brightness += 1` expression, ... up to the whole file.
    assert!(sizes.len() >= 5, "{sizes:?}");
    assert_eq!(sizes[0].3 - sizes[0].2, "brightness".len() as u64);
    assert_eq!(sizes.last().unwrap().0, 0);
}

#[test]
fn completion_after_a_dot_lists_fields_and_methods() {
    let mut client = Client::start();
    let src = "struct Lamp { level: u8, warm: bool }\nimpl Lamp { fn toggle(&mut self) {} fn new() -> Self { todo!() } }\nfn f(lamp: &Lamp) {\n    lamp.\n}\n";
    client.open(URI, src);
    client.diagnostics();
    let items = client.request(
        "textDocument/completion",
        json!({ "textDocument": { "uri": URI }, "position": { "line": 3, "character": 9 } }),
    );
    // Fields first, then methods that take `self` (not `new`).
    assert_eq!(labels(&items), ["level", "warm", "toggle"]);
    assert_eq!(items[0]["detail"], "level: u8");
}

#[test]
fn fields_after_a_dot_navigate_and_type_errors_are_reported() {
    let mut client = Client::start();
    let src = "struct Lamp { level: u8 }\nfn f(lamp: Lamp) -> u8 {\n    let on: bool = 1;\n    lamp.level\n}\n";
    client.open(URI, src);
    let diags = client.diagnostics();
    let messages: Vec<&str> = diags
        .iter()
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.starts_with("mismatched types: expected `bool`"))
            .count(),
        1,
        "{messages:?}"
    );

    // `.level` goes to the field.
    let loc = client.request("textDocument/definition", at(src, "level", 1));
    assert_eq!(loc["range"]["start"], pos(src, "level", 0));
}

const PRELUDE_SRC: &str = "fn half(x: i32) -> Option<i32> {\n    if x % 2 == 0 { Some(x / 2) } else { None }\n}\n\
\n\
fn twice(x: i32) -> i32 {\n    let quarter = half(x).unwrap_or(0);\n    quarter * 2\n}\n\
\n\
fn wave(mut commands: Commands) {\n    let spawned = commands.spawn(1u8).id();\n}\n";

/// Mods are analyzed with the preludes they're compiled with, so the
/// editor knows `Option`, its methods and Bevy's types, without pointing
/// into text that isn't in the file.
#[test]
fn built_in_types_are_known() {
    let mut client = Client::start();
    client.open(URI, PRELUDE_SRC);
    let diagnostics = client.diagnostics();
    assert!(no_errors(&diagnostics), "{diagnostics:?}");

    // Types inferred through prelude methods and types.
    let hover = client.request("textDocument/hover", at(PRELUDE_SRC, "quarter", 0));
    assert_eq!(
        hover["contents"]["value"],
        "```oxeon\nlet quarter: i32\n```"
    );
    let hover = client.request("textDocument/hover", at(PRELUDE_SRC, "spawned", 0));
    assert_eq!(
        hover["contents"]["value"],
        "```oxeon\nlet spawned: Entity\n```"
    );

    // Hover shows the prelude declaration and its docs...
    let hover = client.request("textDocument/hover", at(PRELUDE_SRC, "Option", 0));
    let value = hover["contents"]["value"].as_str().unwrap();
    assert!(value.starts_with("```oxeon\npub enum Option<T>"), "{value}");
    assert!(value.contains("An optional value"), "{value}");

    // ...but there's no file to go to, and built-in names can't be renamed.
    assert!(
        client
            .request("textDocument/definition", at(PRELUDE_SRC, "Option", 0))
            .is_null()
    );
    assert!(
        client
            .request("textDocument/prepareRename", at(PRELUDE_SRC, "Some", 0))
            .is_null()
    );
    let refs = client.request(
        "textDocument/references",
        json!({ "textDocument": { "uri": URI }, "position": pos(PRELUDE_SRC, "half", 0), "context": { "includeDeclaration": true } }),
    );
    assert_eq!(
        refs.as_array().unwrap().len(),
        2,
        "only references in the file"
    );

    // Completion offers prelude names.
    let items = client.request("textDocument/completion", at(PRELUDE_SRC, "quarter", 1));
    let names = labels(&items);
    assert!(names.iter().any(|n| n == "Some"), "{names:?}");
}

/// A `file:` URI for a local path (`file:///C:/...` on Windows).
fn file_uri(path: &std::path::Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path.replace(' ', "%20");
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        format!("file:///{path}")
    }
}

/// A malformed notification (here, a Windows path pasted into a URI) is
/// ignored, and the server keeps running.
#[test]
fn malformed_notifications_dont_stop_the_server() {
    let mut client = Client::start();
    client.open("file://C:\\mods\\bad.ox", "fn f() {}");
    client.open(URI, "fn g() {}");
    assert!(no_errors(&client.diagnostics()));
    let symbols = client.request(
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": URI } }),
    );
    assert_eq!(symbols[0]["name"], "g");
}

/// A game's generated bindings (`oxeon-bindings.ox`, written by the plugin)
/// are found in the mod's folder or a folder above it.
#[test]
fn game_bindings_file_is_found() {
    let root = std::env::temp_dir().join(format!("oxeon-lsp-bindings-{}", std::process::id()));
    let mods = root.join("assets").join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    std::fs::write(
        root.join("assets").join("oxeon-bindings.ox"),
        "/// The game's `Health` component.\npub struct Health(pub f32);\n",
    )
    .unwrap();
    let path = mods.join("heal.ox");
    let uri = file_uri(&path);
    let src = "fn heal() {\n    let hp = Health(3.0);\n}\n";

    let mut client = Client::start();
    client.open(&uri, src);
    assert!(no_errors(&client.diagnostics()));
    let hover = client.request(
        "textDocument/hover",
        json!({ "textDocument": { "uri": uri }, "position": pos(src, "hp", 0) }),
    );
    assert_eq!(hover["contents"]["value"], "```oxeon\nlet hp: Health\n```");
    let hover = client.request(
        "textDocument/hover",
        json!({ "textDocument": { "uri": uri }, "position": pos(src, "Health", 0) }),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("The game's `Health` component."),
        "{hover}"
    );
    std::fs::remove_dir_all(&root).ok();
}

/// A mod package's files are analyzed as `oxeon build` compiles them:
/// with Bevy's types, the game's bindings found above the package, and the
/// package's dependencies.
#[test]
fn mod_package_has_bevy_and_the_games_bindings() {
    let root = std::env::temp_dir().join(format!("oxeon-lsp-mod-package-{}", std::process::id()));
    let heal = root.join("heal");
    std::fs::create_dir_all(heal.join("src")).unwrap();
    std::fs::create_dir_all(root.join("util/src")).unwrap();
    std::fs::write(
        root.join("oxeon-bindings.ox"),
        "pub struct Health {\n    pub current: f32,\n}\n",
    )
    .unwrap();
    std::fs::write(root.join("util/Oxeon.toml"), "[package]\nname = \"util\"\n").unwrap();
    std::fs::write(
        root.join("util/src/lib.ox"),
        "pub fn twice(x: f32) -> f32 {\n    x * 2.0\n}\n",
    )
    .unwrap();
    std::fs::write(
        heal.join("Oxeon.toml"),
        "[package]\nname = \"heal\"\nkind = \"mod\"\n\n[dependencies]\nutil = { path = \"../util\" }\n",
    )
    .unwrap();
    let src = "fn heal(time: Res<Time>, mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        let gain = util::twice(time.delta_secs());\n        h.current += gain;\n    }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, heal);\n}\n";
    let path = heal.join("src").join("lib.ox");
    std::fs::write(&path, src).unwrap();
    let uri = file_uri(&path);

    let mut client = Client::start();
    client.open(&uri, src);
    let diagnostics = client.diagnostics();
    assert!(no_errors(&diagnostics), "{diagnostics:?}");
    let hover = client.request(
        "textDocument/hover",
        json!({ "textDocument": { "uri": uri }, "position": pos(src, "gain", 0) }),
    );
    assert_eq!(hover["contents"]["value"], "```oxeon\nlet gain: f32\n```");
    std::fs::remove_dir_all(&root).ok();
}

/// A mod package is analyzed with the bindings file `oxeon build` uses,
/// even when the game's Rust source is newer: the editor and the CLI agree.
#[test]
fn mod_package_uses_the_bindings_file_as_the_cli_does() {
    let root = std::env::temp_dir().join(format!("oxeon-lsp-mod-cli-{}", std::process::id()));
    let heal = root.join("heal");
    std::fs::create_dir_all(heal.join("src")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let bindings = root.join("oxeon-bindings.ox");
    std::fs::write(&bindings, "pub struct Health {\n    pub current: f32,\n}\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&bindings)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();
    // The game's Rust source, newer, exposes something else.
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"game\"\n").unwrap();
    std::fs::write(
        root.join("src/main.rs"),
        "use bevy::prelude::*;\n#[derive(Component, Reflect)]\n#[reflect(Component)]\nstruct Mana { points: f32 }\nfn main() {\n    App::new().expose_to_mods::<Mana>();\n}\n",
    )
    .unwrap();
    std::fs::write(
        heal.join("Oxeon.toml"),
        "[package]\nname = \"heal\"\nkind = \"mod\"\n",
    )
    .unwrap();
    let src = "fn heal(mut q: Query<&mut Health>) {\n    for mut h in &mut q {\n        h.current += 1.0;\n    }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, heal);\n}\n";
    let path = heal.join("src").join("lib.ox");
    std::fs::write(&path, src).unwrap();

    let client = Client::start();
    client.open(&file_uri(&path), src);
    let diagnostics = client.diagnostics();
    assert!(no_errors(&diagnostics), "{diagnostics:?}");
    std::fs::remove_dir_all(&root).ok();
}

/// Borrow checker errors appear as you type, once the file type-checks.
#[test]
fn borrow_errors_are_published() {
    let client = Client::start();
    let src = "fn f() {\n    let x = 1;\n    x = 2;\n}\n";
    client.open(URI, src);
    let diagnostics = client.diagnostics();
    let messages: Vec<&str> = diagnostics
        .iter()
        .map(|d| d["message"].as_str().unwrap())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("cannot assign twice to immutable variable `x`")),
        "{messages:?}"
    );
}
