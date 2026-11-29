//! Oxeon's language server for the playground's editor: built for wasm32,
//! it runs in a Web Worker (see `playground/web/src/lsp-worker.js`).

#[cfg(target_arch = "wasm32")]
pub use oxeon_lsp::web::WebLanguageServer;
