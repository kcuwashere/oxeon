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

pub fn completions(text: &str, position: Position) -> Vec<CompletionItem> {
    let offset = LineIndex::new(text).offset(position) as usize;
    let before = &text[..offset];
    let word_start = before.trim_end_matches(is_ident_char).len();
    // `value.` needs the value's type.
    if before[..word_start].ends_with('.') && !before[..word_start].ends_with("..") {
        return Vec::new();
    }
    let (probe_text, probe_offset) = if word_start < offset {
        (text.to_owned(), word_start)
    } else {
        (format!("{before}{MARKER}{}", &text[offset..]), offset)
    };

    let parsed = oxeon_syntax::parse(&probe_text);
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
        DefKind::Struct => CompletionItemKind::STRUCT,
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
