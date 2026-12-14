//! State a mod can't keep in statics: each call of a mod (a system, an
//! observer, an editor plugin's handler) starts from fresh memory, so a
//! `static mut`, a `static` that changes through `&` (an atomic, a
//! `Mutex`, a `OnceLock`, ...) and `thread_local!` would silently reset
//! after each call. They're refused, pointing to resources. Programs keep
//! theirs.

use oxeon_diagnostics::{Diagnostic, Span};
use oxeon_syntax::ast;
use oxeon_syntax::visit::{self, Visitor};
use oxeon_types::{DefKind, Resolution, TypeckResults};

const NOTE: &str =
    "each call of a mod starts from fresh memory, so what it holds would reset after every call";
const HELP: &str = "keep state in a resource of the mod's (`ResMut<T>`); a system's `Local<T>` isn't available to mods yet";

/// The mod's own `static mut`s, `static`s that change through `&`, and
/// `thread_local!`s, each an error.
pub fn refused(
    file: &ast::SourceFile,
    resolution: &Resolution,
    types: &TypeckResults,
    own_len: usize,
) -> Vec<Diagnostic> {
    let error = |message: String, span: Span| {
        Diagnostic::error(message, span)
            .with_code("static_in_mod")
            .with_note(NOTE)
            .with_help(HELP)
    };
    let mut out: Vec<(Span, Diagnostic)> = Vec::new();
    for def in types.static_types.keys() {
        let d = resolution.def(*def);
        if d.kind != DefKind::Static || d.name_span.start as usize >= own_len {
            continue;
        }
        let message = if d.mutable {
            format!("a mod can't keep state in `static mut {}`", d.name)
        } else if types.statics_changing.contains(def) {
            format!(
                "a mod can't keep state in `static {}`, which changes through `&`",
                d.name
            )
        } else {
            continue;
        };
        out.push((d.name_span, error(message, d.name_span)));
    }
    struct ThreadLocals(Vec<Span>);
    impl Visitor for ThreadLocals {
        fn visit_macro_call(&mut self, mac: &ast::MacroCall) {
            if mac
                .path
                .segments
                .last()
                .is_some_and(|s| s.ident.name == "thread_local")
            {
                self.0.push(mac.path.span);
            }
            visit::walk_macro_call(self, mac);
        }
    }
    let mut locals = ThreadLocals(Vec::new());
    locals.visit_file(file);
    for span in locals.0 {
        if (span.start as usize) < own_len {
            out.push((
                span,
                error("a mod can't keep state in `thread_local!`".to_owned(), span),
            ));
        }
    }
    out.sort_by_key(|(span, _)| span.start);
    out.into_iter().map(|(_, d)| d).collect()
}
