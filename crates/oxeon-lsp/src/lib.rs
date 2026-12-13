//! Language server for Oxeon.
//!
//! Speaks LSP over any [`lsp_server::Connection`] (stdio in the binary,
//! in-memory in tests). Current features:
//! - diagnostics from the lexer and parser, updated on every edit
//! - document outline (`textDocument/documentSymbol`)
//! - folding ranges
//! - go to definition, find references, document highlights and hover, from
//!   name resolution
//! - `oxeon/syntaxTree`: a debug dump of the parsed syntax tree, used by the
//!   VS Code extension's "Show Syntax Tree" command
//!
//! Documents are re-parsed in full on each change; the parser is fast enough
//! that incremental parsing can wait.

mod completion;
#[cfg(not(target_arch = "wasm32"))]
mod host;
mod line_index;
mod manifest;
mod navigation;
mod program;
mod rename;
mod selection;
mod semantic_tokens;
mod signature;
mod symbols;
mod workspace;

use std::cell::RefCell;
use std::collections::HashMap;
use std::error::Error;
use std::rc::Rc;

use line_index::LineIndex;
use lsp_server::{Connection, ExtractError, Message, Notification, Request, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, Notification as _,
    PublishDiagnostics,
};
use lsp_types::request::{
    DocumentHighlightRequest, DocumentSymbolRequest, FoldingRangeRequest, GotoDefinition,
    HoverRequest, References, Request as _,
};
use lsp_types::{
    Diagnostic, DiagnosticSeverity, DocumentSymbolResponse, PublishDiagnosticsParams,
    ServerCapabilities, ServerInfo, Uri,
};
use navigation::{Analysis, Analyzed};
use oxeon_diagnostics::Severity;

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// How many times this process has analyzed a text (parsed, resolved,
/// type-checked and borrow-checked it): for tests that an edit costs one.
pub fn analyses_run() -> usize {
    navigation::ANALYSES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Custom request returning the parsed syntax tree of a document as text.
pub enum SyntaxTreeRequest {}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyntaxTreeParams {
    pub text_document: lsp_types::TextDocumentIdentifier,
}

impl lsp_types::request::Request for SyntaxTreeRequest {
    type Params = SyntaxTreeParams;
    type Result = Option<String>;
    const METHOD: &'static str = "oxeon/syntaxTree";
}

pub fn capabilities() -> ServerCapabilities {
    use lsp_types::*;
    ServerCapabilities {
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![":".to_owned(), ".".to_owned()]),
            ..Default::default()
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".to_owned(), ",".to_owned()]),
            ..Default::default()
        }),
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        inlay_hint_provider: Some(OneOf::Left(true)),
        selection_range_provider: Some(SelectionRangeProviderCapability::Simple(true)),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
        type_definition_provider: Some(lsp_types::TypeDefinitionProviderCapability::Simple(true)),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                legend: semantic_tokens::legend(),
                full: Some(SemanticTokensFullOptions::Bool(true)),
                ..Default::default()
            },
        )),
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        document_symbol_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        hover_provider: Some(lsp_types::HoverProviderCapability::Simple(true)),
        document_formatting_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        call_hierarchy_provider: Some(CallHierarchyServerCapability::Simple(true)),
        code_lens_provider: Some(CodeLensOptions {
            resolve_provider: Some(false),
        }),
        ..Default::default()
    }
}

#[cfg(target_arch = "wasm32")]
pub mod web {
    //! The language server for a browser (a Web Worker): JSON-RPC
    //! messages in, JSON-RPC messages out.
    use wasm_bindgen::prelude::*;

    /// [`crate::LanguageServer`], for JavaScript.
    #[wasm_bindgen]
    pub struct WebLanguageServer(crate::LanguageServer);

    #[wasm_bindgen]
    impl WebLanguageServer {
        #[wasm_bindgen(constructor)]
        pub fn new() -> WebLanguageServer {
            WebLanguageServer(crate::LanguageServer::new())
        }

        /// Handles one JSON-RPC message, and returns the messages to send
        /// back to the editor, as JSON.
        pub fn handle(&mut self, message: &str) -> Vec<String> {
            self.0.handle_json(message)
        }
    }

    impl Default for WebLanguageServer {
        fn default() -> Self {
            Self::new()
        }
    }
}

/// The `initialize` result: what the server can do.
fn initialize_result() -> serde_json::Value {
    serde_json::json!({
        "capabilities": capabilities(),
        "serverInfo": ServerInfo { name: "oxeon-lsp".into(), version: Some(env!("CARGO_PKG_VERSION").into()) },
    })
}

/// Runs the initialize handshake and then the main loop until `exit`, over
/// a connection (stdio in the binary).
pub fn run(connection: Connection) -> Result<()> {
    connection
        .initialize_start()
        .and_then(|(id, _params)| connection.initialize_finish(id, initialize_result()))?;
    let mut server = LanguageServer::new();
    for message in &connection.receiver {
        if let Message::Request(request) = &message
            && connection.handle_shutdown(request)?
        {
            return Ok(());
        }
        for out in server.handle(message) {
            connection.sender.send(out)?;
        }
    }
    Ok(())
}

/// A custom notification: the game's bindings (the text of its
/// `oxeon-bindings.ox`), for editors without the file, like a playground
/// in a browser. Replaces the bindings file for every document.
pub enum SetBindings {}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBindingsParams {
    pub text: String,
}

impl lsp_types::notification::Notification for SetBindings {
    type Params = SetBindingsParams;
    const METHOD: &'static str = "oxeon/setBindings";
}

/// The language server, without a transport: each message in gives the
/// messages to send back (responses, and notifications such as
/// diagnostics). [`run`] drives it over a connection; a browser worker can
/// drive it directly.
pub struct LanguageServer {
    documents: HashMap<Uri, Document>,
    /// Open `Oxeon.toml` files, by their text.
    manifests: HashMap<Uri, String>,
    /// Bindings from [`SetBindings`], used instead of a bindings file.
    bindings: Option<String>,
    /// The texts analyzed last.
    analyses: Analyses,
    /// Messages to send, gathered while handling one.
    outbox: Vec<Message>,
}

impl Default for LanguageServer {
    fn default() -> Self {
        Self::new()
    }
}

/// An open document, and the preludes it's analyzed with.
#[derive(Clone)]
struct Document {
    text: String,
    /// The text followed by the preludes: what's analyzed.
    full: String,
    /// The program of several files the document is part of, if it is:
    /// then that's what's analyzed.
    view: Option<program::View>,
    /// On its own: a game's mod (its bindings were found), which can't
    /// reach the operating system, or a program.
    target: oxeon_compiler::Target,
}

/// The name of the file a game writes its bindings to (see
/// `OxeonPlugin::bindings_file`), looked for next to a mod and in the
/// folders above it.
pub const BINDINGS_FILE: &str = "oxeon-bindings.ox";

impl Document {
    fn new(uri: &Uri, text: String, bindings: Option<&str>) -> Self {
        let mut doc = Document {
            text,
            full: String::new(),
            view: None,
            target: oxeon_compiler::Target::Program,
        };
        doc.update(uri, bindings);
        doc
    }

    /// Recomputes `full` after the text (or the bindings) changed.
    fn update(&mut self, uri: &Uri, bindings: Option<&str>) {
        let (prelude, game) = prelude_for(uri, bindings);
        self.full = format!("{}\n{prelude}", self.text);
        self.target = if game {
            oxeon_compiler::Target::Mod
        } else {
            oxeon_compiler::Target::Program
        };
    }

    /// Its analysis: `analyses`' of the same text, if it has one.
    fn analysis(&self, analyses: &Analyses) -> Analysis<'_> {
        match &self.view {
            Some(v) => Analysis::of(
                analyses.of(&v.full, v.own_len, &v.experimental, v.target),
                &v.full,
                v.start,
                self.text.len() as u32,
                v.own_len,
                v.files.clone(),
            ),
            None => {
                let len = self.text.len() as u32;
                Analysis::of(
                    analyses.of(&self.full, len, &[], self.target),
                    &self.full,
                    0,
                    len,
                    len,
                    Vec::new(),
                )
            }
        }
    }

    /// For a mod, the length of its program's own text (before the
    /// preludes); `None` for a program.
    fn mod_len(&self) -> Option<u32> {
        match &self.view {
            Some(v) => (v.target == oxeon_compiler::Target::Mod).then_some(v.own_len),
            None => (self.target == oxeon_compiler::Target::Mod).then_some(self.text.len() as u32),
        }
    }

    /// What's analyzed, and where the document is in it.
    fn analyzed(&self) -> (&str, u32) {
        match &self.view {
            Some(v) => (&v.full, v.start),
            None => (&self.full, 0),
        }
    }
}

/// The texts analyzed last, and what analyzing each gave: an edit is
/// analyzed once, however many requests follow it, and the open files of
/// one program share their program's analysis.
#[derive(Default)]
struct Analyses {
    /// The least recently used first.
    recent: RefCell<Vec<KeptAnalysis>>,
}

/// A text [`Analyses`] keeps, and what analyzing it gave.
struct KeptAnalysis {
    text: String,
    /// The program's own length, before the prelude.
    own_len: u32,
    experimental: Vec<String>,
    target: oxeon_compiler::Target,
    analyzed: Rc<Analyzed>,
}

impl Analyses {
    /// How many texts it keeps: a mod or two open beside a program.
    const KEPT: usize = 4;

    /// What analyzing `text` gives, analyzed now if it isn't kept.
    fn of(
        &self,
        text: &str,
        own_len: u32,
        experimental: &[String],
        target: oxeon_compiler::Target,
    ) -> Rc<Analyzed> {
        let mut recent = self.recent.borrow_mut();
        let found = recent.iter().position(|k| {
            k.own_len == own_len
                && k.target == target
                && k.experimental.as_slice() == experimental
                && k.text == text
        });
        let entry = match found {
            Some(i) => recent.remove(i),
            None => KeptAnalysis {
                text: text.to_owned(),
                own_len,
                experimental: experimental.to_vec(),
                target,
                analyzed: Rc::new(Analyzed::new(text, own_len, experimental, target)),
            },
        };
        let analyzed = entry.analyzed.clone();
        recent.push(entry);
        if recent.len() > Self::KEPT {
            recent.remove(0);
        }
        analyzed
    }
}

/// What a mod is compiled with: the language's prelude, Bevy's types, and
/// the game's bindings: `bindings` if given, or a bindings file if one is
/// found. And whether there were the game's bindings: then the file is a
/// game's mod.
fn prelude_for(uri: &Uri, bindings: Option<&str>) -> (String, bool) {
    let mut prelude = format!(
        "{}{}",
        oxeon_types::prelude::core_prelude(),
        oxeon_types::prelude::bevy_prelude()
    );
    let mut game = true;
    if let Some(bindings) = bindings {
        prelude.push_str(bindings);
    } else if let Some(path) = file_path(uri)
        && let Some(bindings) = game_bindings(&path)
    {
        prelude.push_str(&bindings);
    } else {
        game = false;
    }
    (prelude, game)
}

/// The game's bindings for the mod at `path`: the bindings file the game
/// writes (`OxeonPlugin::bindings_file`), or the types read from the
/// game's Rust source, whichever is newer: the file is exact, but stale
/// once the Rust code changes.
fn game_bindings(path: &std::path::Path) -> Option<String> {
    let mut file = None;
    let mut dir = path.parent();
    while let Some(d) = dir {
        let candidate = d.join(BINDINGS_FILE);
        // The bindings file itself isn't analyzed with itself.
        if candidate != path && candidate.is_file() {
            file = Some(candidate);
            break;
        }
        dir = d.parent();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let file_time = file
            .as_ref()
            .and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
        let sources_time = host::sources_modified(path);
        let prefer_source = match (file_time, sources_time) {
            (Some(f), Some(s)) => s > f,
            (None, _) => true,
            (Some(_), None) => false,
        };
        if prefer_source && let Some(text) = host::bindings_for(path) {
            return Some(text);
        }
    }
    file.and_then(|f| std::fs::read_to_string(f).ok())
}

/// The local path of a `file:` URI.
fn file_path(uri: &Uri) -> Option<std::path::PathBuf> {
    if uri.scheme().map(|s| s.as_str()) != Some("file") {
        return None;
    }
    let raw = uri.path().as_str();
    // Percent-decoding (`%20` and the like).
    let mut bytes = Vec::with_capacity(raw.len());
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        if b == b'%' {
            let hex: Vec<u8> = iter.by_ref().take(2).collect();
            let value = std::str::from_utf8(&hex)
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())?;
            bytes.push(value);
        } else {
            bytes.push(b);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    // `file:///C:/x` on Windows.
    let path = match path.as_bytes() {
        [b'/', _, b':', ..] => path[1..].to_owned(),
        _ => path,
    };
    Some(std::path::PathBuf::from(path))
}

impl LanguageServer {
    pub fn new() -> Self {
        LanguageServer {
            documents: HashMap::new(),
            manifests: HashMap::new(),
            bindings: None,
            analyses: Analyses::default(),
            outbox: Vec::new(),
        }
    }

    /// Handles one message, and returns the messages to send back.
    ///
    /// Driven directly (not by [`run`]), the server also answers
    /// `initialize` and `shutdown` itself.
    pub fn handle(&mut self, message: Message) -> Vec<Message> {
        match message {
            Message::Request(request) => match request.method.as_str() {
                "initialize" => self.outbox.push(Message::Response(Response::new_ok(
                    request.id,
                    initialize_result(),
                ))),
                "shutdown" => self
                    .outbox
                    .push(Message::Response(Response::new_ok(request.id, ()))),
                _ => self.handle_request(request),
            },
            Message::Notification(notification) => self.handle_notification(notification),
            Message::Response(_) => {}
        }
        std::mem::take(&mut self.outbox)
    }

    /// [`LanguageServer::handle`] for a message as JSON text, giving JSON
    /// texts back. A message that isn't valid JSON-RPC is ignored.
    pub fn handle_json(&mut self, message: &str) -> Vec<String> {
        let Ok(message) = serde_json::from_str::<Message>(message) else {
            return Vec::new();
        };
        self.handle(message)
            .into_iter()
            .filter_map(|m| serde_json::to_string(&m).ok())
            .collect()
    }

    fn handle_request(&mut self, request: Request) {
        let response = match request.method.as_str() {
            DocumentSymbolRequest::METHOD => {
                self.respond::<DocumentSymbolRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    let parsed = oxeon_syntax::parse(&doc.text);
                    let index = LineIndex::new(&doc.text);
                    Some(DocumentSymbolResponse::Nested(symbols::document_symbols(
                        &parsed.file,
                        &doc.text,
                        &index,
                    )))
                })
            }
            lsp_types::request::Formatting::METHOD => {
                self.respond::<lsp_types::request::Formatting>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    // A file with syntax errors is left alone (no edits), so
                    // format on save doesn't get in the way while typing.
                    let edits = oxeon_syntax::fmt::edits(&doc.text).ok()?;
                    let index = LineIndex::new(&doc.text);
                    Some(
                        edits
                            .into_iter()
                            .map(|(span, new_text)| lsp_types::TextEdit {
                                range: index.range(span),
                                new_text,
                            })
                            .collect(),
                    )
                })
            }
            FoldingRangeRequest::METHOD => {
                self.respond::<FoldingRangeRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    let parsed = oxeon_syntax::parse(&doc.text);
                    Some(symbols::folding_ranges(
                        &parsed.file,
                        &LineIndex::new(&doc.text),
                    ))
                })
            }
            GotoDefinition::METHOD => self.respond::<GotoDefinition>(request, |s, params| {
                let p = params.text_document_position_params;
                let doc = s.documents.get(&p.text_document.uri)?;
                let location = doc
                    .analysis(&s.analyses)
                    .definition(&p.text_document.uri, p.position)?;
                Some(lsp_types::GotoDefinitionResponse::Scalar(location))
            }),
            References::METHOD => self.respond::<References>(request, |s, params| {
                let p = params.text_document_position;
                let doc = s.documents.get(&p.text_document.uri)?;
                let analysis = doc.analysis(&s.analyses);
                Some(analysis.references(
                    &p.text_document.uri,
                    p.position,
                    params.context.include_declaration,
                ))
            }),
            DocumentHighlightRequest::METHOD => {
                self.respond::<DocumentHighlightRequest>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    Some(doc.analysis(&s.analyses).highlights(p.position))
                })
            }
            HoverRequest::METHOD => self.respond::<HoverRequest>(request, |s, params| {
                let p = params.text_document_position_params;
                if let Some(text) = s.manifests.get(&p.text_document.uri) {
                    return manifest::hover(text, p.position);
                }
                let doc = s.documents.get(&p.text_document.uri)?;
                doc.analysis(&s.analyses).hover(p.position)
            }),
            lsp_types::request::Completion::METHOD => self
                .respond::<lsp_types::request::Completion>(request, |s, params| {
                    let p = params.text_document_position;
                    if let Some(text) = s.manifests.get(&p.text_document.uri) {
                        return Some(lsp_types::CompletionResponse::Array(manifest::completions(
                            text, p.position,
                        )));
                    }
                    let doc = s.documents.get(&p.text_document.uri)?;
                    let (text, start) = doc.analyzed();
                    Some(lsp_types::CompletionResponse::Array(
                        completion::completions(
                            text,
                            start,
                            doc.text.len() as u32,
                            p.position,
                            doc.mod_len(),
                        ),
                    ))
                }),
            lsp_types::request::SignatureHelpRequest::METHOD => {
                self.respond::<lsp_types::request::SignatureHelpRequest>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    doc.analysis(&s.analyses).signature_help(p.position)
                })
            }
            lsp_types::request::PrepareRenameRequest::METHOD => {
                self.respond::<lsp_types::request::PrepareRenameRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    doc.analysis(&s.analyses).prepare_rename(params.position)
                })
            }
            lsp_types::request::Rename::METHOD => self.handle_rename(request),
            lsp_types::request::InlayHintRequest::METHOD => {
                self.respond::<lsp_types::request::InlayHintRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    Some(doc.analysis(&s.analyses).inlay_hints(params.range))
                })
            }
            lsp_types::request::SelectionRangeRequest::METHOD => {
                self.respond::<lsp_types::request::SelectionRangeRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    let analysis = doc.analysis(&s.analyses);
                    Some(
                        params
                            .positions
                            .iter()
                            .map(|p| analysis.selection_range(*p))
                            .collect(),
                    )
                })
            }
            lsp_types::request::CodeActionRequest::METHOD => {
                self.respond::<lsp_types::request::CodeActionRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    let analysis = doc.analysis(&s.analyses);
                    let mut actions =
                        analysis.code_actions(&params.text_document.uri, params.range);
                    actions.extend(import_actions(
                        &analysis,
                        &doc.text,
                        &params.text_document.uri,
                        params.range,
                    ));
                    // Assists.
                    let offset = analysis.index.offset(params.range.start);
                    if let Some((at, text)) = analysis.missing_arms(offset) {
                        let at = analysis.index.position(at);
                        actions.push(lsp_types::CodeActionOrCommand::CodeAction(
                            lsp_types::CodeAction {
                                title: "Add missing match arms".to_owned(),
                                kind: Some(lsp_types::CodeActionKind::REFACTOR_REWRITE),
                                edit: Some(lsp_types::WorkspaceEdit {
                                    changes: Some(HashMap::from([(
                                        params.text_document.uri.clone(),
                                        vec![lsp_types::TextEdit {
                                            range: lsp_types::Range::new(at, at),
                                            new_text: text,
                                        }],
                                    )])),
                                    ..Default::default()
                                }),
                                ..Default::default()
                            },
                        ));
                    }
                    Some(actions)
                })
            }
            lsp_types::request::WorkspaceSymbolRequest::METHOD => {
                self.respond::<lsp_types::request::WorkspaceSymbolRequest>(request, |s, params| {
                    let mut seen = std::collections::HashSet::new();
                    let mut out = Vec::new();
                    for (uri, doc) in &s.documents {
                        for symbol in doc.analysis(&s.analyses).symbols(uri, &params.query) {
                            let key = (symbol.location.uri.to_string(), symbol.location.range);
                            if seen.insert(format!("{key:?}")) {
                                out.push(symbol);
                            }
                        }
                    }
                    out.truncate(500);
                    Some(lsp_types::WorkspaceSymbolResponse::Flat(out))
                })
            }
            lsp_types::request::CallHierarchyPrepare::METHOD => {
                self.respond::<lsp_types::request::CallHierarchyPrepare>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    doc.analysis(&s.analyses)
                        .prepare_call_hierarchy(&p.text_document.uri, p.position)
                })
            }
            lsp_types::request::CallHierarchyIncomingCalls::METHOD => {
                self.respond::<lsp_types::request::CallHierarchyIncomingCalls>(
                    request,
                    |s, params| {
                        let item = params.item;
                        let doc = s.document_for(&item.uri)?;
                        Some(
                            doc.analysis(&s.analyses)
                                .incoming_calls(&item.uri, item.selection_range.start),
                        )
                    },
                )
            }
            lsp_types::request::CallHierarchyOutgoingCalls::METHOD => {
                self.respond::<lsp_types::request::CallHierarchyOutgoingCalls>(
                    request,
                    |s, params| {
                        let item = params.item;
                        let doc = s.document_for(&item.uri)?;
                        Some(
                            doc.analysis(&s.analyses)
                                .outgoing_calls(&item.uri, item.selection_range.start),
                        )
                    },
                )
            }
            lsp_types::request::CodeLensRequest::METHOD => self
                .respond::<lsp_types::request::CodeLensRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    let uri = &params.text_document.uri;
                    let mut lenses = run_lenses(doc, uri);
                    lenses.extend(test_lenses(doc, uri));
                    Some(lenses)
                }),
            lsp_types::request::GotoTypeDefinition::METHOD => {
                self.respond::<lsp_types::request::GotoTypeDefinition>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    let locations = doc
                        .analysis(&s.analyses)
                        .type_definition(&p.text_document.uri, p.position);
                    (!locations.is_empty())
                        .then_some(lsp_types::GotoDefinitionResponse::Array(locations))
                })
            }
            lsp_types::request::GotoImplementation::METHOD => {
                self.respond::<lsp_types::request::GotoImplementation>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    let locations = doc
                        .analysis(&s.analyses)
                        .implementations(&p.text_document.uri, p.position);
                    Some(lsp_types::GotoDefinitionResponse::Array(locations))
                })
            }
            lsp_types::request::SemanticTokensFullRequest::METHOD => {
                self.respond::<lsp_types::request::SemanticTokensFullRequest>(
                    request,
                    |s, params| {
                        let doc = s.documents.get(&params.text_document.uri)?;
                        let data = semantic_tokens::semantic_tokens(&doc.analysis(&s.analyses));
                        Some(lsp_types::SemanticTokensResult::Tokens(
                            lsp_types::SemanticTokens {
                                result_id: None,
                                data,
                            },
                        ))
                    },
                )
            }
            SyntaxTreeRequest::METHOD => self.respond::<SyntaxTreeRequest>(request, |s, params| {
                let doc = s.documents.get(&params.text_document.uri)?;
                Some(format!("{:#?}", oxeon_syntax::parse(&doc.text).file))
            }),
            _ => Response::new_err(
                request.id,
                lsp_server::ErrorCode::MethodNotFound as i32,
                format!("unsupported request: {}", request.method),
            ),
        };
        self.outbox.push(Message::Response(response));
    }

    /// Rename can fail with a message for the user (an invalid new name).
    fn handle_rename(&self, request: Request) -> Response {
        let id = request.id.clone();
        let params = match request.extract::<lsp_types::RenameParams>("textDocument/rename") {
            Ok((_, params)) => params,
            Err(err) => {
                return Response::new_err(
                    id,
                    lsp_server::ErrorCode::InvalidParams as i32,
                    format!("invalid params for textDocument/rename: {err:?}"),
                );
            }
        };
        let p = params.text_document_position;
        let Some(doc) = self.documents.get(&p.text_document.uri) else {
            return Response::new_ok(id, None::<lsp_types::WorkspaceEdit>);
        };
        match doc.analysis(&self.analyses).rename(
            &p.text_document.uri,
            p.position,
            &params.new_name,
        ) {
            Ok(edit) => Response::new_ok(id, edit),
            Err(message) => {
                Response::new_err(id, lsp_server::ErrorCode::RequestFailed as i32, message)
            }
        }
    }

    /// Runs a request handler. Invalid parameters get an `InvalidParams`
    /// error response instead of stopping the server.
    fn respond<R>(
        &self,
        request: Request,
        handler: impl FnOnce(&Self, R::Params) -> R::Result,
    ) -> Response
    where
        R: lsp_types::request::Request,
        R::Params: serde::de::DeserializeOwned,
        R::Result: serde::Serialize,
    {
        let id = request.id.clone();
        match request.extract::<R::Params>(R::METHOD) {
            Ok((id, params)) => Response::new_ok(id, handler(self, params)),
            Err(ExtractError::JsonError { method, error }) => Response::new_err(
                id,
                lsp_server::ErrorCode::InvalidParams as i32,
                format!("invalid params for {method}: {error}"),
            ),
            Err(ExtractError::MethodMismatch(req)) => Response::new_err(
                id,
                lsp_server::ErrorCode::InternalError as i32,
                format!("unexpected method {}", req.method),
            ),
        }
    }

    fn handle_notification(&mut self, notification: Notification) {
        match notification.method.as_str() {
            SetBindings::METHOD => {
                let Ok(params) = serde_json::from_value::<SetBindingsParams>(notification.params)
                else {
                    return;
                };
                self.bindings = Some(params.text);
                // Every open document is analyzed with the new bindings.
                let uris: Vec<Uri> = self.documents.keys().cloned().collect();
                for uri in uris {
                    self.refresh(&uri);
                    self.publish_diagnostics(&uri);
                }
            }
            DidOpenTextDocument::METHOD => {
                // A notification that doesn't parse (a malformed URI, say)
                // is ignored: notifications get no reply, and one bad
                // message mustn't stop the server.
                let Ok(params) = serde_json::from_value::<lsp_types::DidOpenTextDocumentParams>(
                    notification.params,
                ) else {
                    return;
                };
                let uri = params.text_document.uri;
                if manifest::is_manifest(uri.path().as_str()) {
                    self.manifests
                        .insert(uri.clone(), params.text_document.text);
                    self.publish_manifest(&uri);
                    return;
                }
                let doc = Document::new(&uri, params.text_document.text, self.bindings.as_deref());
                self.documents.insert(uri.clone(), doc);
                self.changed(&uri);
            }
            DidChangeTextDocument::METHOD => {
                // A notification that doesn't parse (a malformed URI, say)
                // is ignored: notifications get no reply, and one bad
                // message mustn't stop the server.
                let Ok(params) = serde_json::from_value::<lsp_types::DidChangeTextDocumentParams>(
                    notification.params,
                ) else {
                    return;
                };
                let uri = &params.text_document.uri;
                if let Some(text) = self.manifests.get_mut(uri) {
                    if let Some(change) = params.content_changes.into_iter().last() {
                        *text = change.text;
                    }
                    let uri = uri.clone();
                    self.publish_manifest(&uri);
                    return;
                }
                // Full sync: the last change holds the whole document.
                if let (Some(change), Some(doc)) = (
                    params.content_changes.into_iter().last(),
                    self.documents.get_mut(&params.text_document.uri),
                ) {
                    doc.text = change.text;
                }
                self.changed(&params.text_document.uri);
            }
            DidCloseTextDocument::METHOD => {
                // A notification that doesn't parse (a malformed URI, say)
                // is ignored: notifications get no reply, and one bad
                // message mustn't stop the server.
                let Ok(params) = serde_json::from_value::<lsp_types::DidCloseTextDocumentParams>(
                    notification.params,
                ) else {
                    return;
                };
                let closed = self.documents.remove(&params.text_document.uri);
                self.manifests.remove(&params.text_document.uri);
                self.send_diagnostics(params.text_document.uri.clone(), Vec::new());
                // The rest of its program reads it from disk again.
                if closed.is_some_and(|d| d.view.is_some()) {
                    self.refresh_others(&params.text_document.uri);
                }
            }
            _ => {}
        }
    }

    /// Recomputes what's analyzed for `uri`: its program, if it's part of
    /// one (with the open documents' text), or the document and the
    /// preludes.
    fn refresh(&mut self, uri: &Uri) {
        let Some(text) = self.documents.get(uri).map(|d| d.text.clone()) else {
            return;
        };
        let view = self.view_for(uri, &text);
        let bindings = self.bindings.clone();
        let Some(doc) = self.documents.get_mut(uri) else {
            return;
        };
        doc.view = view;
        if doc.view.is_none() {
            doc.update(uri, bindings.as_deref());
        }
    }

    /// The program the document at `uri` (with `text`) is part of, read
    /// with the open documents' text.
    fn view_for(&self, uri: &Uri, text: &str) -> Option<program::View> {
        let open: HashMap<std::path::PathBuf, String> = self
            .documents
            .iter()
            .filter_map(|(u, d)| {
                let path = file_path(u)?;
                let path = oxeon_package::canonical(&path).unwrap_or(path);
                Some((path, d.text.clone()))
            })
            .collect();
        let path = file_path(uri)?;
        program::view(&path, text, &open, || {
            prelude_for(uri, self.bindings.as_deref())
        })
    }

    /// The open document at `uri`, or the file read from disk (for results
    /// in files that aren't open).
    fn document_for(&self, uri: &Uri) -> Option<std::borrow::Cow<'_, Document>> {
        if let Some(doc) = self.documents.get(uri) {
            return Some(std::borrow::Cow::Borrowed(doc));
        }
        let text = std::fs::read_to_string(file_path(uri)?).ok()?;
        let mut doc = Document::new(uri, text, self.bindings.as_deref());
        doc.view = self.view_for(uri, &doc.text);
        Some(std::borrow::Cow::Owned(doc))
    }

    /// After `uri` changed: it, and the open documents of its program.
    fn changed(&mut self, uri: &Uri) {
        self.refresh(uri);
        self.publish_diagnostics(uri);
        self.refresh_others(uri);
    }

    /// Refreshes and republishes the open documents whose program includes
    /// the file at `uri`.
    fn refresh_others(&mut self, uri: &Uri) {
        let Some(path) = file_path(uri) else {
            return;
        };
        let path = oxeon_package::canonical(&path).unwrap_or(path);
        let others: Vec<Uri> = self
            .documents
            .iter()
            .filter(|(u, d)| *u != uri && d.view.as_ref().is_some_and(|v| v.paths.contains(&path)))
            .map(|(u, _)| u.clone())
            .collect();
        for other in others {
            self.refresh(&other);
            self.publish_diagnostics(&other);
        }
    }

    fn publish_diagnostics(&mut self, uri: &Uri) {
        let Some(doc) = self.documents.get(uri) else {
            return;
        };
        // Part of a program: every file's problems, to each file.
        if let Some(view) = &doc.view {
            let analysis = doc.analysis(&self.analyses);
            let codegen = analysis.codegen_diagnostics();
            let all: Vec<&oxeon_diagnostics::Diagnostic> = analysis
                .own_diagnostics()
                .chain(&codegen)
                .chain(&view.load_errors)
                .collect();
            let mut windows = vec![(uri.clone(), view.start, doc.text.len() as u32)];
            windows.extend(view.files.iter().map(|f| (f.uri.clone(), f.start, f.len)));
            let mut out = Vec::new();
            // A label may be in another of the program's files.
            let locate = |span: oxeon_diagnostics::Span| {
                let (file, start, len) = windows
                    .iter()
                    .find(|(_, start, len)| *start <= span.start && span.start < start + len)?;
                Some(lsp_types::Location {
                    uri: file.clone(),
                    range: LineIndex::window(&view.full, *start, *len).range(span),
                })
            };
            for (file, start, len) in windows.iter().cloned() {
                let index = LineIndex::window(&view.full, start, len);
                let in_file = all
                    .iter()
                    .filter(|d| start <= d.span.start && d.span.start < start + len)
                    .map(|d| to_lsp_diagnostic_with(d, &index, &locate))
                    .collect();
                out.push((file, in_file));
            }
            for (file, diagnostics) in out {
                self.send_diagnostics(file, diagnostics);
            }
            return;
        }
        let analysis = doc.analysis(&self.analyses);
        let codegen = analysis.codegen_diagnostics();
        let diagnostics = analysis
            .diagnostics()
            .chain(&codegen)
            .map(|d| to_lsp_diagnostic(d, &analysis.index, uri))
            .collect();
        self.send_diagnostics(uri.clone(), diagnostics);
    }

    fn publish_manifest(&mut self, uri: &Uri) {
        let Some(text) = self.manifests.get(uri) else {
            return;
        };
        let index = LineIndex::new(text);
        let diagnostics = manifest::diagnostics(text, file_path(uri).as_deref())
            .iter()
            .map(|d| to_lsp_diagnostic(d, &index, uri))
            .collect();
        self.send_diagnostics(uri.clone(), diagnostics);
    }

    fn send_diagnostics(&mut self, uri: Uri, diagnostics: Vec<Diagnostic>) {
        let params = PublishDiagnosticsParams {
            uri,
            diagnostics,
            version: None,
        };
        let notification = Notification::new(PublishDiagnostics::METHOD.to_owned(), params);
        self.outbox.push(Message::Notification(notification));
    }
}

/// "Import `crate::path::Name`" for a name the document uses that isn't in
/// scope but is defined elsewhere in its program.
fn import_actions(
    analysis: &Analysis,
    text: &str,
    uri: &Uri,
    range: lsp_types::Range,
) -> Vec<lsp_types::CodeActionOrCommand> {
    let (start, end) = (
        analysis.index.offset(range.start),
        analysis.index.offset(range.end),
    );
    // After the last `use` at the top of the file, or at its start.
    let mut insert_line = 0;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with("use ") || t.starts_with("pub use ") {
            insert_line = i as u32 + 1;
        } else if t.starts_with("fn ")
            || t.starts_with("pub ")
            || t.starts_with("struct ")
            || t.starts_with("impl")
        {
            break;
        }
    }
    let mut actions = Vec::new();
    for d in analysis.diagnostics() {
        if !matches!(d.code, Some("E0425" | "E0412" | "E0433"))
            || d.span.end < start
            || d.span.start > end
        {
            continue;
        }
        let name = &analysis.text[d.span.range()];
        for path in analysis.import_paths(name) {
            let at = lsp_types::Position::new(insert_line, 0);
            let edit = lsp_types::TextEdit {
                range: lsp_types::Range::new(at, at),
                new_text: format!("use {path};\n"),
            };
            actions.push(lsp_types::CodeActionOrCommand::CodeAction(
                lsp_types::CodeAction {
                    title: format!("Import `{path}`"),
                    kind: Some(lsp_types::CodeActionKind::QUICKFIX),
                    diagnostics: Some(vec![to_lsp_diagnostic(d, &analysis.index, uri)]),
                    edit: Some(lsp_types::WorkspaceEdit {
                        changes: Some(HashMap::from([(uri.clone(), vec![edit])])),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ));
        }
    }
    actions
}

/// "Run" and "Check" above `main` in a package's `src/main.ox`, for the
/// editor to run `oxeon run` / `oxeon check` in the package's folder.
fn run_lenses(doc: &Document, uri: &Uri) -> Vec<lsp_types::CodeLens> {
    let Some(path) = file_path(uri) else {
        return Vec::new();
    };
    let is_main = doc.view.is_some()
        && path.file_name().is_some_and(|n| n == "main.ox")
        && path
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|n| n == "src");
    let Some(package) = path.parent().and_then(|p| p.parent()) else {
        return Vec::new();
    };
    if !is_main || !matches!(oxeon_package::manifest_in(package), Ok(Some(_))) {
        return Vec::new();
    }
    let parsed = oxeon_syntax::parse(&doc.text);
    let Some(main) = parsed.file.items.iter().find_map(|i| match &i.kind {
        oxeon_syntax::ast::ItemKind::Fn(f) if f.sig.name.name == "main" => Some(f.sig.name.span),
        _ => None,
    }) else {
        return Vec::new();
    };
    let range = LineIndex::new(&doc.text).range(main);
    let folder = serde_json::Value::String(package.display().to_string());
    [("▶ Run", "oxeon.run"), ("Check", "oxeon.check")]
        .into_iter()
        .map(|(title, command)| lsp_types::CodeLens {
            range,
            command: Some(lsp_types::Command {
                title: title.to_owned(),
                command: command.to_owned(),
                arguments: Some(vec![folder.clone()]),
            }),
            data: None,
        })
        .collect()
}

/// "Run test" above each `#[test]` function in a package's files, and "Run
/// tests" above a module of them (`#[cfg(test)] mod tests`), for the editor
/// to run `oxeon test` in the package's folder. Each lens's arguments: the
/// folder, the package's name, the filter (the test's path, as `oxeon test`
/// names it), whether it's exact, and whether to include ignored tests.
fn test_lenses(doc: &Document, uri: &Uri) -> Vec<lsp_types::CodeLens> {
    let Some(path) = file_path(uri) else {
        return Vec::new();
    };
    // The package whose `src/` the file is in, and the file's module path.
    let Some((package, prefix)) = path.ancestors().skip(1).find_map(|dir| {
        if dir.file_name()? != "src" {
            return None;
        }
        let package = dir.parent()?;
        let manifest = oxeon_package::manifest_in(package).ok()??;
        let name = oxeon_package::Manifest::read(&manifest).ok()?.package?.name;
        let rel = path.strip_prefix(dir).ok()?;
        let mut parts: Vec<String> = rel
            .iter()
            .map(|c| c.to_string_lossy().into_owned())
            .collect();
        let file = parts.pop()?;
        let stem = file.strip_suffix(".ox")?;
        if !(parts.is_empty() && matches!(stem, "lib" | "main") || stem == "mod") {
            parts.push(stem.to_owned());
        }
        let prefix: String = parts.iter().map(|p| format!("{p}::")).collect();
        Some(((package.to_path_buf(), name), prefix))
    }) else {
        return Vec::new();
    };
    let parsed = oxeon_syntax::parse(&doc.text);
    let index = LineIndex::new(&doc.text);
    let mut out = Vec::new();
    test_lenses_in(&parsed.file.items, &prefix, &package, &index, &mut out);
    out
}

/// The lenses for the tests in `items`, whose paths start with `prefix`;
/// `true` if there are any.
fn test_lenses_in(
    items: &[oxeon_syntax::ast::Item],
    prefix: &str,
    package: &(std::path::PathBuf, String),
    index: &LineIndex,
    out: &mut Vec<lsp_types::CodeLens>,
) -> bool {
    use oxeon_syntax::ast::ItemKind;
    let has = |item: &oxeon_syntax::ast::Item, name: &str| {
        item.attrs
            .iter()
            .any(|a| a.path.segments.len() == 1 && a.path.segments[0].ident.name == name)
    };
    let lens =
        |span, title: &str, filter: String, exact: bool, ignored: bool| lsp_types::CodeLens {
            range: index.range(span),
            command: Some(lsp_types::Command {
                title: title.to_owned(),
                command: "oxeon.test".to_owned(),
                arguments: Some(vec![
                    serde_json::Value::String(package.0.display().to_string()),
                    serde_json::Value::String(package.1.clone()),
                    serde_json::Value::String(filter),
                    serde_json::Value::Bool(exact),
                    serde_json::Value::Bool(ignored),
                ]),
            }),
            data: None,
        };
    let mut any = false;
    for item in items {
        match &item.kind {
            ItemKind::Fn(f) if has(item, "test") => {
                let name = format!("{prefix}{}", f.sig.name.name);
                out.push(lens(
                    f.sig.name.span,
                    "▶ Run test",
                    name,
                    true,
                    has(item, "ignore"),
                ));
                any = true;
            }
            ItemKind::Mod(m) => {
                let Some(inner) = &m.items else {
                    continue;
                };
                let at = out.len();
                let path = format!("{prefix}{}::", m.name.name);
                if test_lenses_in(inner, &path, package, index, out) {
                    out.insert(at, lens(m.name.span, "▶ Run tests", path, false, false));
                    any = true;
                }
            }
            _ => {}
        }
    }
    any
}

/// `d` for the editor, its labels (in the same document, `uri`) as related
/// information.
pub(crate) fn to_lsp_diagnostic(
    d: &oxeon_diagnostics::Diagnostic,
    index: &LineIndex,
    uri: &Uri,
) -> Diagnostic {
    to_lsp_diagnostic_with(d, index, &|span| {
        Some(lsp_types::Location {
            uri: uri.clone(),
            range: index.range(span),
        })
    })
}

/// Where the error index explains `code`, if `oxeon explain` does.
pub(crate) fn explanation_link(code: &str) -> Option<lsp_types::CodeDescription> {
    oxeon_diagnostics::explanation(code)?;
    let href = format!(
        "https://oxeon.dev/docs/latest/error-index/#{}",
        code.to_lowercase()
    );
    Some(lsp_types::CodeDescription {
        href: href.parse().ok()?,
    })
}

/// `d` for the editor: its labels as related information, where `locate`
/// puts them (another file of the program, perhaps), and its code linked
/// to its explanation in the error index.
pub(crate) fn to_lsp_diagnostic_with(
    d: &oxeon_diagnostics::Diagnostic,
    index: &LineIndex,
    locate: &dyn Fn(oxeon_diagnostics::Span) -> Option<lsp_types::Location>,
) -> Diagnostic {
    let severity = match d.severity {
        Severity::Error => DiagnosticSeverity::ERROR,
        Severity::Warning => DiagnosticSeverity::WARNING,
        Severity::Note => DiagnosticSeverity::INFORMATION,
    };
    let mut message = d.message.clone();
    for note in &d.notes {
        message.push_str("\nnote: ");
        message.push_str(note);
    }
    for help in &d.help {
        message.push_str("\nhelp: ");
        message.push_str(help);
    }
    // Unused code is shown faded, as rust-analyzer does.
    let tags =
        (d.code == Some("unused_variables")).then(|| vec![lsp_types::DiagnosticTag::UNNECESSARY]);
    let related: Vec<lsp_types::DiagnosticRelatedInformation> = d
        .labels
        .iter()
        .filter_map(|l| {
            Some(lsp_types::DiagnosticRelatedInformation {
                location: locate(l.span)?,
                message: l.message.clone(),
            })
        })
        .collect();
    Diagnostic {
        range: index.range(d.span),
        severity: Some(severity),
        code: d
            .code
            .map(|c| lsp_types::NumberOrString::String(c.to_owned())),
        code_description: d.code.and_then(explanation_link),
        source: Some("oxeon".to_owned()),
        message,
        related_information: (!related.is_empty()).then_some(related),
        tags,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(server: &mut LanguageServer, message: serde_json::Value) -> Vec<serde_json::Value> {
        server
            .handle_json(&message.to_string())
            .iter()
            .map(|m| serde_json::from_str(m).unwrap())
            .collect()
    }

    fn diagnostics(out: &[serde_json::Value]) -> Vec<String> {
        out.iter()
            .filter(|m| m["method"] == "textDocument/publishDiagnostics")
            .flat_map(|m| m["params"]["diagnostics"].as_array().unwrap().clone())
            .map(|d| d["message"].as_str().unwrap().to_owned())
            .collect()
    }

    /// A package of two files on disk: `main.ox` uses `shapes::area`.
    fn package(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("oxeon-lsp-pkg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Oxeon.toml"), "[package]\nname = \"shapes\"\n").unwrap();
        std::fs::write(
            dir.join("src/main.ox"),
            "mod shapes;\n\nfn main() {\n    let a = shapes::area(3);\n    println!(\"{a}\");\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/shapes.ox"),
            "/// A square's area.\npub fn area(side: i32) -> i32 {\n    side * side\n}\n\npub fn unused() -> bool {\n    1\n}\n",
        )
        .unwrap();
        oxeon_package::canonical(&dir).unwrap()
    }

    fn open(server: &mut LanguageServer, uri: &str, text: &str) -> Vec<serde_json::Value> {
        send(
            server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": uri, "languageId": "oxeon", "version": 1, "text": text
            }}}),
        )
    }

    /// Diagnostics by file name.
    fn diagnostics_by_file(out: &[serde_json::Value]) -> Vec<(String, Vec<String>)> {
        out.iter()
            .filter(|m| m["method"] == "textDocument/publishDiagnostics")
            .map(|m| {
                let uri = m["params"]["uri"].as_str().unwrap();
                let name = uri.rsplit('/').next().unwrap().to_owned();
                let messages = m["params"]["diagnostics"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|d| d["message"].as_str().unwrap().to_owned())
                    .collect();
                (name, messages)
            })
            .collect()
    }

    /// A diagnostic's labels are its related information, and its code
    /// links to its explanation in the error index, as rust-analyzer's do.
    #[test]
    fn diagnostics_carry_their_labels_and_code_links() {
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let uri = "file:///tmp/oxeon-lsp-related/mismatch.ox";
        let out = open(
            &mut server,
            uri,
            "fn main() {\n    let x: i32 = \"text\";\n}\n",
        );
        let d = out
            .iter()
            .filter(|m| m["method"] == "textDocument/publishDiagnostics")
            .flat_map(|m| m["params"]["diagnostics"].as_array().unwrap().clone())
            .find(|d| d["code"] == "E0308")
            .expect("a mismatched type");
        assert_eq!(
            d["codeDescription"]["href"],
            "https://oxeon.dev/docs/latest/error-index/#e0308"
        );
        let related = &d["relatedInformation"][0];
        assert_eq!(related["message"], "expected due to this");
        assert_eq!(related["location"]["uri"], uri);
        assert_eq!(
            related["location"]["range"]["start"],
            serde_json::json!({"line": 1, "character": 11})
        );
        // A code without an explanation (Oxeon's own) gets no link.
        assert!(explanation_link("unused_variables").is_none());
    }

    /// "Run test" above each `#[test]` and "Run tests" above a module of
    /// them, in the package's files: each names the test as `oxeon test`
    /// does (`tests::adds`, `shapes::tests::area`).
    #[test]
    fn tests_have_run_lenses() {
        let dir = std::env::temp_dir().join(format!("oxeon-lsp-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Oxeon.toml"), "[package]\nname = \"calc\"\n").unwrap();
        let lib = "mod shapes;\n\npub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[test]\nfn at_the_root() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::add(1, 2), 3);\n    }\n\n    #[test]\n    #[ignore]\n    fn slow() {}\n\n    mod deeper {\n        #[test]\n        fn deep() {}\n    }\n\n    fn helper() {}\n}\n\nmod empty {\n    fn f() {}\n}\n";
        let shapes = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn area() {}\n}\n";
        std::fs::write(dir.join("src/lib.ox"), lib).unwrap();
        std::fs::write(dir.join("src/shapes.ox"), shapes).unwrap();
        let dir = oxeon_package::canonical(&dir).unwrap();
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let lenses = |server: &mut LanguageServer, file: &str, text: &str| {
            let uri = program::file_uri(&dir.join(file)).unwrap().to_string();
            open(server, &uri, text);
            let out = send(
                server,
                serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/codeLens", "params": {"textDocument": {"uri": uri}}}),
            )
            .into_iter()
            .find(|m| m["id"] == 2)
            .unwrap()["result"]
                .clone();
            out.as_array()
                .unwrap()
                .iter()
                .map(|l| {
                    let c = &l["command"];
                    assert_eq!(c["command"], "oxeon.test");
                    // The same folder (on Windows, written with `/`).
                    assert_eq!(
                        std::path::Path::new(c["arguments"][0].as_str().unwrap()),
                        dir
                    );
                    assert_eq!(c["arguments"][1], "calc");
                    format!(
                        "{} {} {} exact={} ignored={}",
                        l["range"]["start"]["line"],
                        c["title"].as_str().unwrap(),
                        c["arguments"][2].as_str().unwrap(),
                        c["arguments"][3],
                        c["arguments"][4]
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            lenses(&mut server, "src/lib.ox", lib),
            [
                "7 ▶ Run test at_the_root exact=true ignored=false",
                "10 ▶ Run tests tests:: exact=false ignored=false",
                "12 ▶ Run test tests::adds exact=true ignored=false",
                "18 ▶ Run test tests::slow exact=true ignored=true",
                "20 ▶ Run tests tests::deeper:: exact=false ignored=false",
                "22 ▶ Run test tests::deeper::deep exact=true ignored=false",
            ]
        );
        assert_eq!(
            lenses(&mut server, "src/shapes.ox", shapes),
            [
                "1 ▶ Run tests shapes::tests:: exact=false ignored=false",
                "3 ▶ Run test shapes::tests::area exact=true ignored=false",
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A game's files are analyzed with Bevy's built-ins bound, its root
    /// module reaching the system as a program does, and needing `plugin`.
    #[test]
    fn a_game_is_analyzed_with_bevys_builtins() {
        let dir = std::env::temp_dir().join(format!("oxeon-lsp-game-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Oxeon.toml"),
            "[package]\nname = \"dodge\"\n\n[game]\ntitle = \"Dodge\"\n",
        )
        .unwrap();
        let text = "mod rules;\n\n#[derive(Component)]\nstruct Player;\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Startup, setup);\n}\n\nfn setup(mut commands: Commands) {\n    let best = std::fs::read_to_string(\"best.txt\").unwrap_or_default();\n    commands.spawn((Player, Sprite::from_color(Color::WHITE, Vec2::splat(rules::SIZE)), Text2d::new(best)));\n}\n";
        std::fs::write(dir.join("src/main.ox"), text).unwrap();
        std::fs::write(
            dir.join("src/rules.ox"),
            "pub const SIZE: f32 = 32.0;\n\npub fn start() -> Transform {\n    Transform::from_xyz(0.0, 0.0, 0.0)\n}\n",
        )
        .unwrap();
        let dir = oxeon_package::canonical(&dir).unwrap();
        let main = program::file_uri(&dir.join("src/main.ox"))
            .unwrap()
            .to_string();
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let out = open(&mut server, &main, text);
        assert!(
            diagnostics_by_file(&out).iter().all(|(_, m)| m.is_empty()),
            "{:?}",
            diagnostics_by_file(&out)
        );
        // Without `plugin`, the root module says so.
        let renamed = text.replace("pub fn plugin(", "pub fn setup_game(");
        let out = open(&mut server, &main, &renamed);
        let by_file = diagnostics_by_file(&out);
        assert!(
            by_file.iter().any(|(f, m)| f == "main.ox"
                && m.iter().any(|m| m.contains("`plugin` function not found"))),
            "{by_file:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An editor plugin (`[editor]`) is analyzed with the `editor`
    /// library and the app's bindings, as `oxeon check` checks it:
    /// `editor::` resolves, `editor::Theme` and the events too. Without
    /// `[editor]` it stays an unresolved path.
    #[test]
    fn an_editor_plugin_knows_the_editor_library() {
        let dir = std::env::temp_dir().join(format!("oxeon-lsp-editor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let text = "pub fn plugin(app: &mut App) {\n    app.add_systems(Update, paint);\n    app.add_observer(on_theme);\n}\n\npub fn sessions() -> usize {\n    match editor::session::list() {\n        Ok(v) => v.len(),\n        Err(e) => e.code.len(),\n    }\n}\n\nfn paint(theme: Res<editor::Theme>, mut q: Query<&mut BackgroundColor>) {\n    for mut b in &mut q {\n        b.0 = theme.accent;\n    }\n}\n\nfn on_theme(_e: On<editor::ThemeChanged>) {}\n";
        std::fs::write(dir.join("src/lib.ox"), text).unwrap();
        let dir = oxeon_package::canonical(&dir).unwrap();
        let lib = program::file_uri(&dir.join("src/lib.ox"))
            .unwrap()
            .to_string();
        for (manifest, errors) in [
            (
                "[package]\nname = \"p\"\nkind = \"mod\"\n\n[editor]\napi = 0\n",
                false,
            ),
            ("[package]\nname = \"p\"\nkind = \"mod\"\n", true),
        ] {
            std::fs::write(dir.join("Oxeon.toml"), manifest).unwrap();
            let mut server = LanguageServer::new();
            send(
                &mut server,
                serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
            );
            let by_file = diagnostics_by_file(&open(&mut server, &lib, text));
            let messages: Vec<&String> = by_file.iter().flat_map(|(_, m)| m).collect();
            assert_eq!(
                messages.iter().any(|m| m.contains("`editor`")),
                errors,
                "{manifest}: {by_file:?}"
            );
            if !errors {
                assert!(messages.is_empty(), "{by_file:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_package_is_analyzed_across_its_files() {
        let dir = package("across");
        let main = program::file_uri(&dir.join("src/main.ox"))
            .unwrap()
            .to_string();
        let shapes = program::file_uri(&dir.join("src/shapes.ox"))
            .unwrap()
            .to_string();
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let main_text = std::fs::read_to_string(dir.join("src/main.ox")).unwrap();
        // Opening main.ox reports the error in shapes.ox (not open).
        let out = open(&mut server, &main, &main_text);
        let by_file = diagnostics_by_file(&out);
        assert_eq!(by_file[0], ("main.ox".to_owned(), Vec::<String>::new()));
        assert!(
            by_file
                .iter()
                .any(|(f, m)| f == "shapes.ox" && m.iter().any(|m| m.contains("mismatched types"))),
            "{by_file:?}"
        );
        // Go to definition: `area` (line 3) is in shapes.ox.
        let def = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/definition", "params": {
                "textDocument": {"uri": main}, "position": {"line": 3, "character": 21}
            }}),
        );
        assert_eq!(def[0]["result"]["uri"], shapes);
        assert_eq!(
            def[0]["result"]["range"]["start"],
            serde_json::json!({"line": 1, "character": 7})
        );
        // Hover shows its docs.
        let hover = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "textDocument/hover", "params": {
                "textDocument": {"uri": main}, "position": {"line": 3, "character": 21}
            }}),
        );
        let shown = hover[0]["result"]["contents"]["value"].as_str().unwrap();
        assert!(
            shown.contains("pub fn area(side: i32) -> i32") && shown.contains("A square's area."),
            "{shown}"
        );
        // Opening shapes.ox with the fix (unsaved) clears its error.
        let fixed = std::fs::read_to_string(dir.join("src/shapes.ox"))
            .unwrap()
            .replace("    1\n", "    true\n");
        let out = open(&mut server, &shapes, &fixed);
        assert!(
            diagnostics_by_file(&out).iter().all(|(_, m)| m.is_empty()),
            "{:?}",
            diagnostics_by_file(&out)
        );
        // References to `area` from its definition: there, and in main.ox.
        let refs = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 4, "method": "textDocument/references", "params": {
                "textDocument": {"uri": shapes}, "position": {"line": 1, "character": 8},
                "context": {"includeDeclaration": true}
            }}),
        );
        let mut files: Vec<String> = refs[0]["result"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                l["uri"]
                    .as_str()
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        files.sort();
        assert_eq!(files, ["main.ox", "shapes.ox"]);
        // Rename edits both files.
        let rename = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 5, "method": "textDocument/rename", "params": {
                "textDocument": {"uri": shapes}, "position": {"line": 1, "character": 8}, "newName": "surface"
            }}),
        );
        let changes = rename[0]["result"]["changes"].as_object().unwrap();
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert_eq!(
            changes[&main][0]["range"]["start"],
            serde_json::json!({"line": 3, "character": 20})
        );
        // A module without a file.
        let out = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
                "textDocument": {"uri": main, "version": 2},
                "contentChanges": [{"text": format!("mod gone;\n{main_text}")}]
            }}),
        );
        let by_file = diagnostics_by_file(&out);
        assert!(
            by_file.iter().any(|(f, m)| f == "main.ox"
                && m.iter()
                    .any(|m| m.starts_with("file not found for module `gone`"))),
            "{by_file:?}"
        );
    }

    #[test]
    fn symbols_calls_lenses_and_imports_across_files() {
        let dir = package("workspace");
        let main = program::file_uri(&dir.join("src/main.ox"))
            .unwrap()
            .to_string();
        let shapes = program::file_uri(&dir.join("src/shapes.ox"))
            .unwrap()
            .to_string();
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let main_text = std::fs::read_to_string(dir.join("src/main.ox")).unwrap();
        open(&mut server, &main, &main_text);
        let request =
            |server: &mut LanguageServer, id: u32, method: &str, params: serde_json::Value| {
                send(
                server,
                serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
            )
            .into_iter()
            .find(|m| m["id"] == id)
            .unwrap()["result"]
                .clone()
            };
        // Symbols: `area` is in shapes.ox, which isn't open.
        let found = request(
            &mut server,
            2,
            "workspace/symbol",
            serde_json::json!({"query": "are"}),
        );
        let found: Vec<(String, String)> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["name"].as_str().unwrap().to_owned(),
                    s["location"]["uri"]
                        .as_str()
                        .unwrap()
                        .rsplit('/')
                        .next()
                        .unwrap()
                        .to_owned(),
                )
            })
            .collect();
        assert_eq!(found, [("area".to_owned(), "shapes.ox".to_owned())]);
        // Call hierarchy: `area`, called from `main`.
        let items = request(
            &mut server,
            3,
            "textDocument/prepareCallHierarchy",
            serde_json::json!({"textDocument": {"uri": main}, "position": {"line": 3, "character": 21}}),
        );
        let item = items[0].clone();
        assert_eq!(item["name"], "area");
        assert_eq!(item["uri"], shapes);
        let incoming = request(
            &mut server,
            4,
            "callHierarchy/incomingCalls",
            serde_json::json!({"item": item}),
        );
        assert_eq!(incoming[0]["from"]["name"], "main");
        assert_eq!(incoming[0]["from"]["uri"], main);
        assert_eq!(
            incoming[0]["fromRanges"][0]["start"],
            serde_json::json!({"line": 3, "character": 20})
        );
        let main_item = incoming[0]["from"].clone();
        let outgoing = request(
            &mut server,
            5,
            "callHierarchy/outgoingCalls",
            serde_json::json!({"item": main_item}),
        );
        let callees: Vec<&str> = outgoing
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["to"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(callees, ["area"]);
        // Run and Check above `main`.
        let lenses = request(
            &mut server,
            6,
            "textDocument/codeLens",
            serde_json::json!({"textDocument": {"uri": main}}),
        );
        let commands: Vec<&str> = lenses
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["command"]["command"].as_str().unwrap())
            .collect();
        assert_eq!(commands, ["oxeon.run", "oxeon.check"]);
        assert_eq!(lenses[0]["range"]["start"]["line"], 2);
        // `area(3)` without its module: an import fixes it.
        let unqualified = main_text.replace("shapes::area(3)", "area(3)");
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
                "textDocument": {"uri": main, "version": 2},
                "contentChanges": [{"text": unqualified}]
            }}),
        );
        let actions = request(
            &mut server,
            7,
            "textDocument/codeAction",
            serde_json::json!({
                "textDocument": {"uri": main},
                "range": {"start": {"line": 3, "character": 12}, "end": {"line": 3, "character": 12}},
                "context": {"diagnostics": []}
            }),
        );
        let titles: Vec<&str> = actions
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["title"].as_str().unwrap())
            .collect();
        assert!(
            titles.contains(&"Import `crate::shapes::area`"),
            "{titles:?}"
        );
        let import = actions
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["title"] == "Import `crate::shapes::area`")
            .unwrap();
        assert_eq!(
            import["edit"]["changes"][&main][0]["newText"],
            "use crate::shapes::area;\n"
        );
    }

    #[test]
    fn missing_fields_and_match_arms_get_filled_in() {
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let uri = "inmemory://test/fill.ox";
        let text = "struct P {\n    x: i32,\n    y: i32,\n}\n\nenum Dir {\n    Up,\n    Down(i32),\n    Side { far: bool },\n}\n\nfn f(d: Dir) -> i32 {\n    let p = P { x: 1 };\n    match d {\n        Dir::Up => p.x,\n    }\n}\n";
        open(&mut server, uri, text);
        let actions = |server: &mut LanguageServer, id: u32, line: u32, character: u32| {
            let out = send(
                server,
                serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "textDocument/codeAction", "params": {
                    "textDocument": {"uri": uri},
                    "range": {"start": {"line": line, "character": character}, "end": {"line": line, "character": character}},
                    "context": {"diagnostics": []}
                }}),
            );
            out.into_iter().find(|m| m["id"] == id).unwrap()["result"].clone()
        };
        let edit = |action: &serde_json::Value| action["edit"]["changes"][uri][0].clone();
        // `P { x: 1 }` gets `, y: todo!()` after its last field.
        let fields = actions(&mut server, 2, 12, 14);
        let fill = fields
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["title"] == "Add the missing fields")
            .expect("a fix");
        assert_eq!(edit(fill)["newText"], ", y: todo!()");
        assert_eq!(
            edit(fill)["range"]["start"],
            serde_json::json!({"line": 12, "character": 20})
        );
        // The match gets the two other variants, before its `}`.
        let arms = actions(&mut server, 3, 13, 6);
        let add = arms
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["title"] == "Add missing match arms")
            .expect("an assist");
        assert_eq!(
            edit(add)["newText"],
            "        Dir::Down(..) => todo!(),\n        Dir::Side { .. } => todo!(),\n"
        );
        assert_eq!(
            edit(add)["range"]["start"],
            serde_json::json!({"line": 15, "character": 0})
        );
    }

    #[test]
    fn oxeon_toml_gets_diagnostics_completion_and_hover() {
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let uri = "file:///tmp/game/Oxeon.toml";
        let open = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": uri, "languageId": "toml", "version": 1,
                "text": "[package]\nname = \"game\"\n\n[sandbox]\ndeny = [\"files\"]\n"
            }}}),
        );
        assert_eq!(
            diagnostics(&open),
            [
                "unknown capability `files` (known: log, random, commands, messages, resources, assets)"
            ]
        );
        let fixed = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
                "textDocument": {"uri": uri, "version": 2},
                "contentChanges": [{"text": "[package]\nname = \"game\"\n\n[sandbox]\n"}]
            }}),
        );
        assert_eq!(diagnostics(&fixed), Vec::<String>::new());
        let completion = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/completion", "params": {
                "textDocument": {"uri": uri}, "position": {"line": 4, "character": 0}
            }}),
        );
        let labels: Vec<&str> = completion[0]["result"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["label"].as_str().unwrap())
            .collect();
        assert_eq!(
            labels,
            [
                "fuel",
                "max_memory",
                "seed",
                "allow",
                "deny",
                "env",
                "fs",
                "net",
                "threads",
                "process",
                "editor"
            ]
        );
        let hover = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "textDocument/hover", "params": {
                "textDocument": {"uri": uri}, "position": {"line": 0, "character": 2}
            }}),
        );
        assert!(
            hover[0]["result"]["contents"]["value"]
                .as_str()
                .unwrap()
                .starts_with("**[package]**"),
            "{hover:?}"
        );
    }

    /// Driven without a transport, as a browser worker does: `initialize`,
    /// then the game's bindings arrive as a notification instead of a file.
    #[test]
    fn works_without_a_transport_and_takes_bindings_as_a_notification() {
        let mut server = LanguageServer::new();
        let init = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        assert_eq!(init[0]["id"], 1);
        assert!(init[0]["result"]["capabilities"]["hoverProvider"] == true);
        // A field of `Ship` the game hasn't described yet: unknown, so no
        // error, but nothing known about it either.
        let uri = "inmemory://playground/mods/ship.ox";
        let open = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": uri, "languageId": "oxeon", "version": 1,
                "text": "fn f(s: Ship) -> u32 { let x: u32 = s.speed; x }"
            }}}),
        );
        assert_eq!(diagnostics(&open), Vec::<String>::new());
        // The game's bindings say `speed` is an `f32`: now it's an error.
        let bound = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "oxeon/setBindings", "params": {
                "text": "pub struct Ship { pub speed: f32 }"
            }}),
        );
        let errors = diagnostics(&bound);
        assert!(
            errors.iter().any(|e| e.contains("mismatched types")),
            "{errors:?}"
        );
        // Hover knows the game's type too.
        let hover = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/hover", "params": {
                "textDocument": {"uri": uri}, "position": {"line": 0, "character": 9}
            }}),
        );
        assert!(
            hover[0]["result"]["contents"].to_string().contains("Ship"),
            "{hover:?}"
        );
        let shutdown = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown"}),
        );
        assert_eq!(shutdown[0]["id"], 3);
        // Not JSON-RPC: ignored.
        assert!(server.handle_json("not json").is_empty());
    }

    /// A game's mod isn't offered the operating system it can't use
    /// (`std::fs`, `std::env`, `std::net`, `std::thread`, `std::process`);
    /// a program is.
    #[test]
    fn mods_are_not_offered_the_operating_system() {
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let uri = "inmemory://playground/mods/os.ox";
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": uri, "languageId": "oxeon", "version": 1,
                "text": "fn f() { std:: }"
            }}}),
        );
        let labels = |server: &mut LanguageServer, id: u32| -> Vec<String> {
            let out = send(
                server,
                serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "textDocument/completion", "params": {
                    "textDocument": {"uri": uri}, "position": {"line": 0, "character": 14}
                }}),
            );
            out[0]["result"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["label"].as_str().unwrap().to_owned())
                .collect()
        };
        let program = labels(&mut server, 2);
        for name in ["fs", "env", "collections"] {
            assert!(program.iter().any(|l| l == name), "{name}: {program:?}");
        }
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "oxeon/setBindings", "params": {
                "text": "pub struct Ship { pub speed: f32 }"
            }}),
        );
        let in_mod = labels(&mut server, 3);
        assert!(in_mod.iter().any(|l| l == "collections"), "{in_mod:?}");
        for name in ["fs", "env", "net", "thread", "process"] {
            assert!(!in_mod.iter().any(|l| l == name), "{name}: {in_mod:?}");
        }
    }

    /// A game's mod (one with the game's bindings) is shown the compiler's
    /// refusal of the operating system as you type; a file without them
    /// isn't a mod, and isn't.
    #[test]
    fn mods_are_shown_the_operating_system_refused() {
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let open = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": "inmemory://playground/mods/env.ox", "languageId": "oxeon", "version": 1,
                "text": "fn f() -> usize { std::env::var(\"HOME\").map(|v| v.len()).unwrap_or(0) }"
            }}}),
        );
        assert_eq!(diagnostics(&open), Vec::<String>::new());
        let bound = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "oxeon/setBindings", "params": {
                "text": "pub struct Ship { pub speed: f32 }"
            }}),
        );
        let errors = diagnostics(&bound);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with(
                "`std::env` isn't available to mods: they reach the game only through its systems"
            ),
            "{errors:?}"
        );
    }

    /// `textDocument/formatting`: small whitespace edits, or none for a file
    /// that doesn't parse.
    #[test]
    fn formats_documents() {
        let mut server = LanguageServer::new();
        let init = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        assert_eq!(
            init[0]["result"]["capabilities"]["documentFormattingProvider"],
            true
        );
        let open = |server: &mut LanguageServer, uri: &str, text: &str| {
            send(
                server,
                serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                    "uri": uri, "languageId": "oxeon", "version": 1, "text": text
                }}}),
            );
        };
        let format = |server: &mut LanguageServer, uri: &str| {
            send(
                server,
                serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting", "params": {
                    "textDocument": {"uri": uri}, "options": {"tabSize": 4, "insertSpaces": true}
                }}),
            )[0]["result"]
                .clone()
        };
        open(&mut server, "file:///a.ox", "fn f()->u32{\n1+2\n}\n");
        let edits = format(&mut server, "file:///a.ox");
        let edits = edits.as_array().unwrap();
        // `()->`, `->u32`, `u32{`, the indent, `1+`, `+2`.
        assert_eq!(edits.len(), 6, "{edits:?}");
        assert_eq!(edits[0]["newText"], " ");
        assert_eq!(edits[3]["newText"], "\n    ");
        open(&mut server, "file:///b.ox", "fn f( {");
        assert!(format(&mut server, "file:///b.ox").is_null());
    }

    /// The editor shows what code generation says: a function that isn't
    /// compiled yet, and a system that won't run because of it.
    #[test]
    fn shows_functions_that_wont_compile() {
        let mut server = LanguageServer::new();
        send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        );
        let open = send(
            &mut server,
            serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": "file:///m.ox", "languageId": "oxeon", "version": 1,
                "text": "fn tick(time: Res<Time>) { m!(); }\npub fn plugin(app: &mut App) { app.add_systems(Update, tick); }\n"
            }}}),
        );
        let messages = diagnostics(&open);
        assert!(
            messages
                .iter()
                .any(|m| m.starts_with("`tick` is added to `Update` but won't run")),
            "{messages:?}"
        );
    }
}
