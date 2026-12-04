//! The server analyzes a text once, however many requests ask about it:
//! an edit, then what an editor asks after one (diagnostics, semantic
//! tokens, inlay hints, code lenses, the outline, hover), is one analysis.
//! A file of its own, as the count is the process's (its tests run one at
//! a time: see `ONE_AT_A_TIME`).

use lsp_server::{Message, Notification, Request, RequestId};
use oxeon_lsp::LanguageServer;
use serde_json::{Value, json};

const URI: &str = "file:///mods/count.ox";

/// The count is the process's, so the tests take turns.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn notify(server: &mut LanguageServer, method: &str, params: Value) {
    server.handle(Message::Notification(Notification::new(
        method.into(),
        params,
    )));
}

fn request(server: &mut LanguageServer, id: i32, method: &str, params: Value) {
    let out = server.handle(Message::Request(Request::new(
        RequestId::from(id),
        method.into(),
        params,
    )));
    assert!(
        out.iter()
            .any(|m| matches!(m, Message::Response(r) if r.response_result.is_ok())),
        "{method}: {out:?}"
    );
}

/// What an editor asks about a document after each change.
fn after_an_edit(server: &mut LanguageServer, id: &mut i32) {
    asked_about(server, id, URI);
}

fn asked_about(server: &mut LanguageServer, id: &mut i32, uri: &str) {
    let doc = json!({ "uri": uri });
    let whole =
        json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 9, "character": 0 } });
    let at = json!({ "line": 1, "character": 9 });
    for (method, params) in [
        (
            "textDocument/semanticTokens/full",
            json!({ "textDocument": doc }),
        ),
        (
            "textDocument/inlayHint",
            json!({ "textDocument": doc, "range": whole }),
        ),
        ("textDocument/codeLens", json!({ "textDocument": doc })),
        (
            "textDocument/documentSymbol",
            json!({ "textDocument": doc }),
        ),
        ("textDocument/foldingRange", json!({ "textDocument": doc })),
        (
            "textDocument/hover",
            json!({ "textDocument": doc, "position": at }),
        ),
        (
            "textDocument/documentHighlight",
            json!({ "textDocument": doc, "position": at }),
        ),
    ] {
        *id += 1;
        request(server, *id, method, params);
    }
}

#[test]
fn one_analysis_per_edit() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut server = LanguageServer::new();
    let mut id = 0;
    let before = oxeon_lsp::analyses_run();
    let text = "fn main() {\n    let total = add(1, 2);\n    info!(\"{}\", total);\n}\n\nfn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
    notify(
        &mut server,
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": URI, "languageId": "oxeon", "version": 1, "text": text } }),
    );
    after_an_edit(&mut server, &mut id);
    assert_eq!(oxeon_lsp::analyses_run() - before, 1, "opening it");
    for version in 2..5 {
        let text = text.replace("1, 2", &format!("1, {}", version * 10));
        notify(
            &mut server,
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": URI, "version": version },
                "contentChanges": [{ "text": text }],
            }),
        );
        after_an_edit(&mut server, &mut id);
    }
    assert_eq!(oxeon_lsp::analyses_run() - before, 4, "three edits more");
}

/// The open files of one package share their program's analysis: an edit
/// in one is one analysis, for both.
#[test]
fn one_analysis_per_edit_in_a_package() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("oxeon-lsp-analyses-{}", std::process::id()));
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("Oxeon.toml"), "[package]\nname = \"count\"\n").unwrap();
    let main = "mod util;\n\nfn main() {\n    let total = util::add(1, 2);\n    println!(\"{}\", total);\n}\n";
    let util = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
    std::fs::write(root.join("src/main.ox"), main).unwrap();
    std::fs::write(root.join("src/util.ox"), util).unwrap();
    let uri = |file: &str| file_uri(&root.join("src").join(file));
    let mut server = LanguageServer::new();
    let mut id = 0;
    for (file, text) in [("main.ox", main), ("util.ox", util)] {
        notify(
            &mut server,
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": uri(file), "languageId": "oxeon", "version": 1, "text": text } }),
        );
    }
    let before = oxeon_lsp::analyses_run();
    for version in 2..5 {
        let text = util.replace("a + b", &format!("a + b * {version}"));
        notify(
            &mut server,
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri("util.ox"), "version": version },
                "contentChanges": [{ "text": text }],
            }),
        );
        asked_about(&mut server, &mut id, &uri("util.ox"));
        asked_about(&mut server, &mut id, &uri("main.ox"));
    }
    assert_eq!(oxeon_lsp::analyses_run() - before, 3);
    std::fs::remove_dir_all(root).unwrap();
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
