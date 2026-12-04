//! Name completion: what's in scope, members after `path::`, keywords and
//! primitive types. Completion after `.` needs types and comes later.

use lsp_types::{
    CompletionItem, CompletionItemKind, Documentation, MarkupContent, MarkupKind, Position,
};
use oxeon_types::DefKind;

use crate::line_index::LineIndex;

/// Inserted at the cursor so incomplete code (`util::|`) still parses into a
/// path the resolver can look at, as rust-analyzer does.
const MARKER: &str = "oxeonCompletionMarker";

const EXPR_KEYWORDS: &[&str] = &[
    "let", "if", "else", "match", "for", "in", "while", "loop", "break", "continue", "return",
    "true", "false", "mut", "ref", "move", "async", "await", "unsafe", "self", "Self", "crate",
    "super",
];
const ITEM_KEYWORDS: &[&str] = &[
    "fn", "struct", "enum", "trait", "impl", "mod", "use", "const", "static", "type", "pub",
    "unsafe", "async",
];
const PRIMITIVES: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
    "i128", "isize", "f32", "f64",
];

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Completions at `position` in the document at `doc_start..doc_start +
/// doc_len` of `text` (with the prelude after it).
/// `mod_len`: for a mod, the length of its own text (before the preludes),
/// so the operating system it can't use isn't offered.
pub fn completions(
    text: &str,
    doc_start: u32,
    doc_len: u32,
    position: Position,
    mod_len: Option<u32>,
) -> Vec<CompletionItem> {
    let offset = LineIndex::window(text, doc_start, doc_len).offset(position) as usize;
    let before = &text[..offset];
    let word_start = before.trim_end_matches(is_ident_char).len();
    let after_dot = before[..word_start].ends_with('.') && !before[..word_start].ends_with("..");
    let (probe_text, probe_offset) = if word_start < offset {
        (text.to_owned(), word_start)
    } else {
        (format!("{before}{MARKER}{}", &text[offset..]), offset)
    };

    let parsed = oxeon_syntax::parse(&probe_text);
    if after_dot {
        return member_completions(&parsed, &probe_text, probe_offset as u32, mod_len);
    }
    let (resolution, completion) =
        oxeon_types::complete_at(&parsed.file, &probe_text, probe_offset as u32);
    let Some(completion) = completion else {
        // Not inside a path: offer what can start an item.
        return keywords(ITEM_KEYWORDS);
    };

    let mut items: Vec<CompletionItem> = completion
        .candidates
        .iter()
        .filter(|(name, _)| name != MARKER)
        // A mod isn't offered what it can't use (`std::fs`, `std::env`, ...).
        .filter(|(_, id)| {
            mod_len.is_none_or(|len| {
                !oxeon_compiler::sandbox::reaches_os(&resolution, *id, len as usize)
            })
        })
        .map(|(name, id)| {
            let def = resolution.def(*id);
            let decl = probe_text[def.decl.range()]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let docs: Vec<&str> = def
                .docs
                .iter()
                .map(|l| l.strip_prefix(' ').unwrap_or(l))
                .collect();
            CompletionItem {
                label: if def.kind == DefKind::Macro {
                    format!("{name}!")
                } else {
                    name.clone()
                },
                kind: Some(item_kind(def.kind)),
                detail: Some(decl),
                documentation: (!docs.is_empty()).then(|| {
                    Documentation::MarkupContent(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: docs.join("\n"),
                    })
                }),
                // Variables first, then items, then keywords.
                sort_text: Some(format!(
                    "{}{name}",
                    if matches!(def.kind, DefKind::Local | DefKind::Param) {
                        0
                    } else {
                        1
                    }
                )),
                ..Default::default()
            }
        })
        .collect();

    if !completion.qualified {
        if completion.in_type_position {
            items.extend(keywords(PRIMITIVES).into_iter().map(|mut i| {
                i.kind = Some(CompletionItemKind::STRUCT);
                i
            }));
        } else {
            items.extend(keywords(EXPR_KEYWORDS));
        }
    }
    items
}

fn keywords(words: &[&str]) -> Vec<CompletionItem> {
    words
        .iter()
        .map(|w| CompletionItem {
            label: (*w).to_owned(),
            kind: Some(CompletionItemKind::KEYWORD),
            sort_text: Some(format!("2{w}")),
            ..Default::default()
        })
        .collect()
}

fn item_kind(kind: DefKind) -> CompletionItemKind {
    match kind {
        DefKind::Module => CompletionItemKind::MODULE,
        DefKind::Function | DefKind::Macro => CompletionItemKind::FUNCTION,
        DefKind::Method => CompletionItemKind::METHOD,
        DefKind::Struct | DefKind::Primitive => CompletionItemKind::STRUCT,
        DefKind::Enum => CompletionItemKind::ENUM,
        DefKind::Variant => CompletionItemKind::ENUM_MEMBER,
        DefKind::Trait => CompletionItemKind::INTERFACE,
        DefKind::TypeAlias | DefKind::AssocType => CompletionItemKind::CLASS,
        DefKind::GenericParam => CompletionItemKind::TYPE_PARAMETER,
        DefKind::Const | DefKind::Static | DefKind::AssocConst => CompletionItemKind::CONSTANT,
        DefKind::Field => CompletionItemKind::FIELD,
        DefKind::Local | DefKind::Param => CompletionItemKind::VARIABLE,
    }
}

/// After `value.`: the fields and methods of the value's type.
fn member_completions(
    parsed: &oxeon_syntax::Parse,
    text: &str,
    offset: u32,
    mod_len: Option<u32>,
) -> Vec<CompletionItem> {
    use oxeon_syntax::ast::{Expr, ExprKind};
    use oxeon_syntax::visit::{self, Visitor};
    use oxeon_types::Ty;

    /// The receiver of the `.name` being typed.
    struct Receiver {
        offset: u32,
        span: Option<oxeon_diagnostics::Span>,
    }
    impl Visitor for Receiver {
        fn visit_expr(&mut self, e: &Expr) {
            let (receiver, name) = match &e.kind {
                ExprKind::Field { expr, name } => (expr, name),
                ExprKind::MethodCall {
                    receiver, method, ..
                } => (receiver, method),
                _ => return visit::walk_expr(self, e),
            };
            if name.span.start <= self.offset && self.offset <= name.span.end {
                self.span = Some(receiver.span);
            }
            visit::walk_expr(self, e);
        }
    }

    let resolution = oxeon_types::resolve(&parsed.file, text);
    let types = oxeon_types::check(&parsed.file, &resolution);
    let mut finder = Receiver { offset, span: None };
    finder.visit_file(&parsed.file);
    let Some(mut ty) = finder.span.and_then(|s| types.expr_types.get(&s)) else {
        return Vec::new();
    };
    while let Ty::Ref(_, inner) = ty {
        ty = inner;
    }
    let owner = match ty {
        Ty::Adt(d, _) | Ty::Param(d) => *d,
        Ty::Tuple(ts) => {
            return (0..ts.len())
                .map(|i| CompletionItem {
                    label: i.to_string(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(ts[i].display(&resolution)),
                    ..Default::default()
                })
                .collect();
        }
        _ => return Vec::new(),
    };
    // Fields and methods of the type, and methods of traits it implements.
    let mut owners = vec![owner];
    owners.extend(
        resolution
            .impls
            .iter()
            .filter(|i| i.self_ty == Some(owner))
            .filter_map(|i| i.trait_),
    );
    let mut seen = std::collections::HashSet::new();
    resolution
        .defs
        .iter()
        .enumerate()
        // A mod isn't offered what reaches the operating system
        // (`path.exists()`).
        .filter(|&(i, _)| {
            mod_len.is_none_or(|len| {
                !oxeon_compiler::sandbox::reaches_os(
                    &resolution,
                    oxeon_types::DefId(i as u32),
                    len as usize,
                )
            })
        })
        .map(|(_, d)| d)
        .filter(|d| d.parent.is_some_and(|p| owners.contains(&p)))
        .filter(|d| matches!(d.kind, DefKind::Field | DefKind::Method))
        // Only methods that take `self` can be called with `.`.
        .filter(|d| {
            d.kind == DefKind::Field
                || d.params
                    .first()
                    .is_some_and(|p| p.name.as_deref() == Some("self"))
        })
        .filter(|d| seen.insert(d.name.clone()))
        .map(|d| {
            let decl = text[d.decl.range()]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let is_field = d.kind == DefKind::Field;
            CompletionItem {
                label: d.name.clone(),
                kind: Some(if is_field {
                    CompletionItemKind::FIELD
                } else {
                    CompletionItemKind::METHOD
                }),
                detail: Some(decl),
                sort_text: Some(format!("{}{}", if is_field { 0 } else { 1 }, d.name)),
                ..Default::default()
            }
        })
        .collect()
}
