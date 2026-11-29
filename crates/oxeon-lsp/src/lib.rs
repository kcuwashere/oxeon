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

mod line_index;
mod navigation;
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
    Diagnostic, DiagnosticSeverity, DocumentSymbolResponse, FoldingRangeProviderCapability, OneOf,
    PublishDiagnosticsParams, ServerCapabilities, ServerInfo, TextDocumentSyncCapability,
    TextDocumentSyncKind, Uri,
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
    ServerCapabilities {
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

struct Document {
    text: String,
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
                let location =
                    Analysis::new(&doc.text).definition(&p.text_document.uri, p.position)?;
                Some(lsp_types::GotoDefinitionResponse::Scalar(location))
            }),
            References::METHOD => self.handle::<References>(request, |s, params| {
                let p = params.text_document_position;
                let doc = s.documents.get(&p.text_document.uri)?;
                let analysis = Analysis::new(&doc.text);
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
                    Some(Analysis::new(&doc.text).highlights(p.position))
                })
            }
            HoverRequest::METHOD => self.handle::<HoverRequest>(request, |s, params| {
                let p = params.text_document_position_params;
                let doc = s.documents.get(&p.text_document.uri)?;
                Analysis::new(&doc.text).hover(p.position)
            }),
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
                let params: lsp_types::DidOpenTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                let uri = params.text_document.uri;
                self.documents.insert(
                    uri.clone(),
                    Document {
                        text: params.text_document.text,
                    },
                );
                self.publish_diagnostics(&uri)?;
            }
            DidChangeTextDocument::METHOD => {
                let params: lsp_types::DidChangeTextDocumentParams =
                    serde_json::from_value(notification.params)?;
                // Full sync: the last change holds the whole document.
                if let (Some(change), Some(doc)) = (
                    params.content_changes.into_iter().last(),
                    self.documents.get_mut(&params.text_document.uri),
                ) {
                    doc.text = change.text;
                }
                self.publish_diagnostics(&params.text_document.uri)?;
            }
            DidCloseTextDocument::METHOD => {
                let params: lsp_types::DidCloseTextDocumentParams =
                    serde_json::from_value(notification.params)?;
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
        let analysis = Analysis::new(&doc.text);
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

fn to_lsp_diagnostic(d: &oxeon_diagnostics::Diagnostic, index: &LineIndex) -> Diagnostic {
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
    Diagnostic {
        range: index.range(d.span),
        severity: Some(severity),
        source: Some("oxeon".to_owned()),
        message,
        ..Default::default()
    }
}
