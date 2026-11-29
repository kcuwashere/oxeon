//! Semantic highlighting: colors names by what they refer to, on top of the
//! TextMate grammar's syntax-based colors.

use crate::navigation::Analysis;
use lsp_types::{SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};
use oxeon_diagnostics::Span;
use oxeon_types::{Def, DefKind};

const TYPES: &[SemanticTokenType] = &[
    SemanticTokenType::NAMESPACE,
    SemanticTokenType::TYPE,
    SemanticTokenType::STRUCT,
    SemanticTokenType::ENUM,
    SemanticTokenType::ENUM_MEMBER,
    SemanticTokenType::INTERFACE,
    SemanticTokenType::TYPE_PARAMETER,
    SemanticTokenType::PARAMETER,
    SemanticTokenType::VARIABLE,
    SemanticTokenType::PROPERTY,
    SemanticTokenType::FUNCTION,
    SemanticTokenType::METHOD,
    SemanticTokenType::MACRO,
];

/// `mutable` isn't a standard LSP modifier; rust-analyzer uses the same name,
/// and the VS Code extension declares it.
const MODIFIERS: &[&str] = &["declaration", "readonly", "static", "mutable"];
const DECLARATION: u32 = 1 << 0;
const READONLY: u32 = 1 << 1;
const STATIC: u32 = 1 << 2;
const MUTABLE: u32 = 1 << 3;

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TYPES.to_vec(),
        token_modifiers: MODIFIERS
            .iter()
            .map(|m| SemanticTokenModifier::new(m))
            .collect(),
    }
}

fn token_type(kind: DefKind) -> SemanticTokenType {
    match kind {
        DefKind::Module => SemanticTokenType::NAMESPACE,
        DefKind::Struct => SemanticTokenType::STRUCT,
        DefKind::Enum => SemanticTokenType::ENUM,
        DefKind::Variant => SemanticTokenType::ENUM_MEMBER,
        DefKind::Trait => SemanticTokenType::INTERFACE,
        DefKind::TypeAlias | DefKind::AssocType | DefKind::Primitive => SemanticTokenType::TYPE,
        DefKind::GenericParam => SemanticTokenType::TYPE_PARAMETER,
        DefKind::Param => SemanticTokenType::PARAMETER,
        DefKind::Local | DefKind::Const | DefKind::Static | DefKind::AssocConst => {
            SemanticTokenType::VARIABLE
        }
        DefKind::Field => SemanticTokenType::PROPERTY,
        DefKind::Function => SemanticTokenType::FUNCTION,
        DefKind::Method => SemanticTokenType::METHOD,
        DefKind::Macro => SemanticTokenType::MACRO,
    }
}

fn modifiers(def: &Def) -> u32 {
    let mut bits = 0;
    if matches!(
        def.kind,
        DefKind::Const | DefKind::Static | DefKind::AssocConst
    ) {
        bits |= READONLY;
    }
    if def.kind == DefKind::Static {
        bits |= STATIC;
    }
    if def.mutable {
        bits |= MUTABLE;
    }
    bits
}

pub fn semantic_tokens(analysis: &Analysis) -> Vec<SemanticToken> {
    let res = &analysis.resolution;
    let mut entries: Vec<(Span, DefKind, u32)> = Vec::new();
    for def in &res.defs {
        // `self` parameters are keywords, colored by the grammar.
        if def.name == "self" {
            continue;
        }
        entries.push((def.name_span, def.kind, modifiers(def) | DECLARATION));
    }
    for r in &res.references {
        let def = res.def(r.def);
        if &analysis.text[r.span.range()] == "self" {
            continue;
        }
        entries.push((r.span, def.kind, modifiers(def)));
    }
    // One token per span. In shorthand like `Point { x }` the span is both a
    // field and a variable; the variable is the more useful color.
    entries.retain(|(span, ..)| analysis.in_doc(*span));
    entries.sort_by_key(|(span, kind, _)| (span.start, *kind == DefKind::Field));
    entries.dedup_by_key(|(span, _, _)| span.start);

    let mut tokens = Vec::with_capacity(entries.len());
    let (mut prev_line, mut prev_start) = (0, 0);
    for (span, kind, mods) in entries {
        let start = analysis.index.position(span.start);
        let length = analysis.text[span.range()].encode_utf16().count() as u32;
        let type_index = TYPES
            .iter()
            .position(|t| *t == token_type(kind))
            .expect("type in legend") as u32;
        let delta_line = start.line - prev_line;
        let delta_start = if delta_line == 0 {
            start.character - prev_start
        } else {
            start.character
        };
        tokens.push(SemanticToken {
            delta_line,
            delta_start,
            length,
            token_type: type_index,
            token_modifiers_bitset: mods,
        });
        (prev_line, prev_start) = (start.line, start.character);
    }
    tokens
}
