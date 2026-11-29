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
mod line_index;
mod navigation;
mod rename;
mod selection;
mod semantic_tokens;
mod signature;
mod symbols;

use std::collections::HashMap;
use std::error::Error;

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
use navigation::Analysis;
use oxeon_diagnostics::Severity;

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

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
        ..Default::default()
    }
}

/// Runs the initialize handshake and then the main loop until `exit`.
pub fn run(connection: Connection) -> Result<()> {
    let init = serde_json::json!({
        "capabilities": capabilities(),
        "serverInfo": ServerInfo { name: "oxeon-lsp".into(), version: Some(env!("CARGO_PKG_VERSION").into()) },
    });
    connection
        .initialize_start()
        .and_then(|(id, _params)| connection.initialize_finish(id, init))?;
    Server {
        connection: &connection,
        documents: HashMap::new(),
    }
    .main_loop()
}

/// An open document, and the preludes it's analyzed with.
struct Document {
    text: String,
    /// The text followed by the preludes: what's analyzed.
    full: String,
}

/// The name of the file a game writes its bindings to (see
/// `OxeonPlugin::bindings_file`), looked for next to a mod and in the
/// folders above it.
pub const BINDINGS_FILE: &str = "oxeon-bindings.ox";

impl Document {
    fn new(uri: &Uri, text: String) -> Self {
        let mut doc = Document {
            text,
            full: String::new(),
        };
        doc.update(uri);
        doc
    }

    /// Recomputes `full` after the text changed.
    fn update(&mut self, uri: &Uri) {
        self.full = format!("{}\n{}", self.text, prelude_for(uri));
    }

    fn analysis(&self) -> Analysis<'_> {
        Analysis::with_prelude(&self.full, self.text.len())
    }
}

/// What a mod is compiled with: the language's prelude, Bevy's types, and
/// the game's bindings if a bindings file is found.
fn prelude_for(uri: &Uri) -> String {
    let mut prelude = format!(
        "{}{}",
        oxeon_types::prelude::core_prelude(),
        oxeon_types::prelude::bevy_prelude()
    );
    if let Some(path) = file_path(uri) {
        let mut dir = path.parent();
        while let Some(d) = dir {
            let candidate = d.join(BINDINGS_FILE);
            // The bindings file itself isn't analyzed with itself.
            if candidate != path
                && let Ok(bindings) = std::fs::read_to_string(&candidate)
            {
                prelude.push_str(&bindings);
                break;
            }
            dir = d.parent();
        }
    }
    prelude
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

struct Server<'c> {
    connection: &'c Connection,
    documents: HashMap<Uri, Document>,
}

impl Server<'_> {
    fn main_loop(&mut self) -> Result<()> {
        for message in &self.connection.receiver {
            match message {
                Message::Request(request) => {
                    if self.connection.handle_shutdown(&request)? {
                        return Ok(());
                    }
                    self.handle_request(request)?;
                }
                Message::Notification(notification) => self.handle_notification(notification)?,
                Message::Response(_) => {}
            }
        }
        Ok(())
    }

    fn handle_request(&mut self, request: Request) -> Result<()> {
        let response = match request.method.as_str() {
            DocumentSymbolRequest::METHOD => {
                self.handle::<DocumentSymbolRequest>(request, |s, params| {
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
            FoldingRangeRequest::METHOD => {
                self.handle::<FoldingRangeRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    let parsed = oxeon_syntax::parse(&doc.text);
                    Some(symbols::folding_ranges(
                        &parsed.file,
                        &LineIndex::new(&doc.text),
                    ))
                })
            }
            GotoDefinition::METHOD => self.handle::<GotoDefinition>(request, |s, params| {
                let p = params.text_document_position_params;
                let doc = s.documents.get(&p.text_document.uri)?;
                let location = doc
                    .analysis()
                    .definition(&p.text_document.uri, p.position)?;
                Some(lsp_types::GotoDefinitionResponse::Scalar(location))
            }),
            References::METHOD => self.handle::<References>(request, |s, params| {
                let p = params.text_document_position;
                let doc = s.documents.get(&p.text_document.uri)?;
                let analysis = doc.analysis();
                Some(analysis.references(
                    &p.text_document.uri,
                    p.position,
                    params.context.include_declaration,
                ))
            }),
            DocumentHighlightRequest::METHOD => {
                self.handle::<DocumentHighlightRequest>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    Some(doc.analysis().highlights(p.position))
                })
            }
            HoverRequest::METHOD => self.handle::<HoverRequest>(request, |s, params| {
                let p = params.text_document_position_params;
                let doc = s.documents.get(&p.text_document.uri)?;
                doc.analysis().hover(p.position)
            }),
            lsp_types::request::Completion::METHOD => self
                .handle::<lsp_types::request::Completion>(request, |s, params| {
                    let p = params.text_document_position;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    Some(lsp_types::CompletionResponse::Array(
                        completion::completions(&doc.full, p.position),
                    ))
                }),
            lsp_types::request::SignatureHelpRequest::METHOD => {
                self.handle::<lsp_types::request::SignatureHelpRequest>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    doc.analysis().signature_help(p.position)
                })
            }
            lsp_types::request::PrepareRenameRequest::METHOD => {
                self.handle::<lsp_types::request::PrepareRenameRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    doc.analysis().prepare_rename(params.position)
                })
            }
            lsp_types::request::Rename::METHOD => self.handle_rename(request),
            lsp_types::request::InlayHintRequest::METHOD => {
                self.handle::<lsp_types::request::InlayHintRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    Some(doc.analysis().inlay_hints(params.range))
                })
            }
            lsp_types::request::SelectionRangeRequest::METHOD => {
                self.handle::<lsp_types::request::SelectionRangeRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    let analysis = doc.analysis();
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
                self.handle::<lsp_types::request::CodeActionRequest>(request, |s, params| {
                    let doc = s.documents.get(&params.text_document.uri)?;
                    Some(
                        doc.analysis()
                            .code_actions(&params.text_document.uri, params.range),
                    )
                })
            }
            lsp_types::request::GotoImplementation::METHOD => {
                self.handle::<lsp_types::request::GotoImplementation>(request, |s, params| {
                    let p = params.text_document_position_params;
                    let doc = s.documents.get(&p.text_document.uri)?;
                    let locations = doc
                        .analysis()
                        .implementations(&p.text_document.uri, p.position);
                    Some(lsp_types::GotoDefinitionResponse::Array(locations))
                })
            }
            lsp_types::request::SemanticTokensFullRequest::METHOD => {
                self.handle::<lsp_types::request::SemanticTokensFullRequest>(
                    request,
                    |s, params| {
                        let doc = s.documents.get(&params.text_document.uri)?;
                        let data = semantic_tokens::semantic_tokens(&doc.analysis());
                        Some(lsp_types::SemanticTokensResult::Tokens(
                            lsp_types::SemanticTokens {
                                result_id: None,
                                data,
                            },
                        ))
                    },
                )
            }
            SyntaxTreeRequest::METHOD => self.handle::<SyntaxTreeRequest>(request, |s, params| {
                let doc = s.documents.get(&params.text_document.uri)?;
                Some(format!("{:#?}", oxeon_syntax::parse(&doc.text).file))
            }),
            _ => Response::new_err(
                request.id,
                lsp_server::ErrorCode::MethodNotFound as i32,
                format!("unsupported request: {}", request.method),
            ),
        };
        self.connection.sender.send(Message::Response(response))?;
        Ok(())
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
        match doc
            .analysis()
            .rename(&p.text_document.uri, p.position, &params.new_name)
        {
            Ok(edit) => Response::new_ok(id, edit),
            Err(message) => {
                Response::new_err(id, lsp_server::ErrorCode::RequestFailed as i32, message)
            }
        }
    }

    /// Runs a request handler. Invalid parameters get an `InvalidParams`
    /// error response instead of stopping the server.
    fn handle<R>(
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

    fn handle_notification(&mut self, notification: Notification) -> Result<()> {
        match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                // A notification that doesn't parse (a malformed URI, say)
                // is ignored: notifications get no reply, and one bad
                // message mustn't stop the server.
                let Ok(params) = serde_json::from_value::<lsp_types::DidOpenTextDocumentParams>(
                    notification.params,
                ) else {
                    return Ok(());
                };
                let uri = params.text_document.uri;
                let doc = Document::new(&uri, params.text_document.text);
                self.documents.insert(uri.clone(), doc);
                self.publish_diagnostics(&uri)?;
            }
            DidChangeTextDocument::METHOD => {
                // A notification that doesn't parse (a malformed URI, say)
                // is ignored: notifications get no reply, and one bad
                // message mustn't stop the server.
                let Ok(params) = serde_json::from_value::<lsp_types::DidChangeTextDocumentParams>(
                    notification.params,
                ) else {
                    return Ok(());
                };
                // Full sync: the last change holds the whole document.
                if let (Some(change), Some(doc)) = (
                    params.content_changes.into_iter().last(),
                    self.documents.get_mut(&params.text_document.uri),
                ) {
                    doc.text = change.text;
                    doc.update(&params.text_document.uri);
                }
                self.publish_diagnostics(&params.text_document.uri)?;
            }
            DidCloseTextDocument::METHOD => {
                // A notification that doesn't parse (a malformed URI, say)
                // is ignored: notifications get no reply, and one bad
                // message mustn't stop the server.
                let Ok(params) = serde_json::from_value::<lsp_types::DidCloseTextDocumentParams>(
                    notification.params,
                ) else {
                    return Ok(());
                };
                self.documents.remove(&params.text_document.uri);
                self.send_diagnostics(params.text_document.uri, Vec::new())?;
            }
            _ => {}
        }
        Ok(())
    }

    fn publish_diagnostics(&self, uri: &Uri) -> Result<()> {
        let Some(doc) = self.documents.get(uri) else {
            return Ok(());
        };
        let analysis = doc.analysis();
        let diagnostics = analysis
            .diagnostics()
            .map(|d| to_lsp_diagnostic(d, &analysis.index))
            .collect();
        self.send_diagnostics(uri.clone(), diagnostics)
    }

    fn send_diagnostics(&self, uri: Uri, diagnostics: Vec<Diagnostic>) -> Result<()> {
        let params = PublishDiagnosticsParams {
            uri,
            diagnostics,
            version: None,
        };
        let notification = Notification::new(PublishDiagnostics::METHOD.to_owned(), params);
        self.connection
            .sender
            .send(Message::Notification(notification))?;
        Ok(())
    }
}

pub(crate) fn to_lsp_diagnostic(
    d: &oxeon_diagnostics::Diagnostic,
    index: &LineIndex,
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
    Diagnostic {
        range: index.range(d.span),
        severity: Some(severity),
        code: d
            .code
            .map(|c| lsp_types::NumberOrString::String(c.to_owned())),
        source: Some("oxeon".to_owned()),
        message,
        tags,
        ..Default::default()
    }
}
