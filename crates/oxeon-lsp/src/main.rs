//! `oxeon-lsp`: the Oxeon language server, speaking LSP over stdio.

/// The stack the server (and the compiler it runs) works on: the compiler's
/// passes recurse, and some platforms' main threads are small (Windows
/// gives 1 MiB).
const STACK: usize = 64 << 20;

fn main() -> oxeon_lsp::Result<()> {
    std::thread::Builder::new()
        .name("oxeon-lsp".to_owned())
        .stack_size(STACK)
        .spawn(serve)?
        .join()
        .map_err(|_| "the server panicked")?
}

fn serve() -> oxeon_lsp::Result<()> {
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("oxeon-lsp {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (connection, io_threads) = lsp_server::Connection::stdio();
    oxeon_lsp::run(connection)?;
    io_threads.join()?;
    Ok(())
}
