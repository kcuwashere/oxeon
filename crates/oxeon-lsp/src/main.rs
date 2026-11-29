//! `oxeon-lsp`: the Oxeon language server, speaking LSP over stdio.

fn main() -> oxeon_lsp::Result<()> {
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("oxeon-lsp {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (connection, io_threads) = lsp_server::Connection::stdio();
    oxeon_lsp::run(connection)?;
    io_threads.join()?;
    Ok(())
}
