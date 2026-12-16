//! The passes run on a function's MIR once it's built, in order.
//!
//! Analyses read MIR and report what's wrong with the program (the borrow
//! checker); lowering passes change MIR into what code generation compiles
//! (drop elaboration). A new pass is added to one of the lists.

use oxeon_diagnostics::Diagnostic;

use crate::{Body, Context, borrowck, drops, moves};

/// A pass that reports problems without changing the MIR.
pub struct Analysis {
    pub name: &'static str,
    pub run: fn(&Context, &Body) -> Vec<Diagnostic>,
}

/// A pass that changes the MIR on its way to code generation. It fails
/// when the function can't be compiled.
pub struct Lowering {
    pub name: &'static str,
    pub run: fn(&Context, &mut Body) -> Result<(), String>,
}

/// The analyses `check` runs on each of the program's functions, in order.
pub const ANALYSES: &[Analysis] = &[Analysis {
    name: "borrow checking",
    run: |cx, body| {
        borrowck::check(
            body,
            cx.res,
            cx.types,
            &cx.adts,
            &|id, generics| crate::drops::closure_moves_out(cx, id, generics),
            &|id, generics| borrowck::closure_stores(cx, id, generics),
        )
    },
}];

/// The lowering passes run on each function before code generation, in
/// order.
pub const LOWERINGS: &[Lowering] = &[
    Lowering {
        name: "query borrows",
        run: remove_query_borrows,
    },
    Lowering {
        name: "moves through temporaries",
        run: moves::collapse,
    },
    Lowering {
        name: "drop elaboration",
        run: drops::elaborate,
    },
];

/// Removes the borrows of query parameters only the borrow checker reads
/// ([`crate::StatementKind::QueryBorrow`]): a query has no address.
fn remove_query_borrows(_: &Context, body: &mut Body) -> Result<(), String> {
    for block in &mut body.blocks {
        if !block
            .info
            .iter()
            .any(|i| i.kind == crate::StatementKind::QueryBorrow)
        {
            continue;
        }
        let (statements, info) = std::mem::take(&mut block.statements)
            .into_iter()
            .zip(std::mem::take(&mut block.info))
            .filter(|(_, i)| i.kind != crate::StatementKind::QueryBorrow)
            .unzip();
        block.statements = statements;
        block.info = info;
    }
    Ok(())
}

/// Runs every analysis on `body`.
pub fn analyze(cx: &Context, body: &Body) -> Vec<Diagnostic> {
    ANALYSES.iter().flat_map(|a| (a.run)(cx, body)).collect()
}

/// Runs every lowering pass on `body`, stopping at the first that fails.
pub fn lower(cx: &Context, body: &mut Body) -> Result<(), String> {
    LOWERINGS.iter().try_for_each(|p| (p.run)(cx, body))
}
