//! Document outline and folding ranges, built from the syntax tree.

use crate::line_index::LineIndex;
use lsp_types::{DocumentSymbol, FoldingRange, FoldingRangeKind, SymbolKind};
use oxeon_diagnostics::Span;
use oxeon_syntax::ast::*;

pub fn document_symbols(file: &SourceFile, source: &str, index: &LineIndex) -> Vec<DocumentSymbol> {
    file.items
        .iter()
        .filter_map(|item| item_symbol(item, source, index))
        .collect()
}

#[allow(deprecated)] // `DocumentSymbol::deprecated` must still be initialized
fn symbol(
    name: String,
    detail: Option<String>,
    kind: SymbolKind,
    span: Span,
    name_span: Span,
    children: Vec<DocumentSymbol>,
    index: &LineIndex,
) -> DocumentSymbol {
    DocumentSymbol {
        name,
        detail,
        kind,
        tags: None,
        deprecated: None,
        range: index.range(span),
        selection_range: index.range(name_span),
        children: if children.is_empty() {
            None
        } else {
            Some(children)
        },
    }
}

fn text(source: &str, span: Span) -> String {
    // Collapse whitespace so multi-line signatures read well in the outline.
    source[span.range()]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn item_symbol(item: &Item, source: &str, index: &LineIndex) -> Option<DocumentSymbol> {
    let (kind, detail, children) = match &item.kind {
        ItemKind::Fn(f) => (
            SymbolKind::FUNCTION,
            Some(text(source, f.sig.span)),
            Vec::new(),
        ),
        ItemKind::Struct(s) => (SymbolKind::STRUCT, None, fields(&s.fields, index)),
        ItemKind::Enum(e) => {
            let variants = e
                .variants
                .iter()
                .map(|v| {
                    symbol(
                        v.name.name.clone(),
                        None,
                        SymbolKind::ENUM_MEMBER,
                        v.span,
                        v.name.span,
                        fields(&v.fields, index),
                        index,
                    )
                })
                .collect();
            (SymbolKind::ENUM, None, variants)
        }
        ItemKind::Trait(t) => (
            SymbolKind::INTERFACE,
            None,
            assoc_items(&t.items, source, index),
        ),
        ItemKind::Impl(i) => {
            let name = match &i.trait_ref {
                Some(trait_ref) => format!(
                    "impl {} for {}",
                    text(source, trait_ref.span),
                    text(source, i.self_ty.span)
                ),
                None => format!("impl {}", text(source, i.self_ty.span)),
            };
            let name_span = i.trait_ref.as_ref().map_or(i.self_ty.span, |t| t.span);
            let children = assoc_items(&i.items, source, index);
            return Some(symbol(
                name,
                None,
                SymbolKind::OBJECT,
                item.span,
                name_span,
                children,
                index,
            ));
        }
        ItemKind::Mod(m) => {
            let children = m
                .items
                .iter()
                .flatten()
                .filter_map(|i| item_symbol(i, source, index))
                .collect();
            (SymbolKind::MODULE, None, children)
        }
        ItemKind::Const(_) => (SymbolKind::CONSTANT, None, Vec::new()),
        ItemKind::Static(_) => (SymbolKind::VARIABLE, None, Vec::new()),
        ItemKind::TypeAlias(_) => (SymbolKind::TYPE_PARAMETER, None, Vec::new()),
        ItemKind::MacroRules { .. } => (
            SymbolKind::FUNCTION,
            Some("macro_rules!".to_owned()),
            Vec::new(),
        ),
        ItemKind::Use(_) | ItemKind::MacroCall(_) => return None,
    };
    let name = item.name()?;
    Some(symbol(
        name.name.clone(),
        detail,
        kind,
        item.span,
        name.span,
        children,
        index,
    ))
}

fn fields(data: &VariantData, index: &LineIndex) -> Vec<DocumentSymbol> {
    match data {
        VariantData::Named(fields) => fields
            .iter()
            .filter_map(|f| {
                let name = f.name.as_ref()?;
                Some(symbol(
                    name.name.clone(),
                    None,
                    SymbolKind::FIELD,
                    f.span,
                    name.span,
                    Vec::new(),
                    index,
                ))
            })
            .collect(),
        VariantData::Tuple(_) | VariantData::Unit => Vec::new(),
    }
}

fn assoc_items(items: &[AssocItem], source: &str, index: &LineIndex) -> Vec<DocumentSymbol> {
    items
        .iter()
        .filter_map(|item| {
            let name = item.name()?;
            let (kind, detail) = match &item.kind {
                AssocItemKind::Fn(f) => (SymbolKind::METHOD, Some(text(source, f.sig.span))),
                AssocItemKind::Const { .. } => (SymbolKind::CONSTANT, None),
                AssocItemKind::Type { .. } => (SymbolKind::TYPE_PARAMETER, None),
                AssocItemKind::MacroCall(_) => return None,
            };
            Some(symbol(
                name.name.clone(),
                detail,
                kind,
                item.span,
                name.span,
                Vec::new(),
                index,
            ))
        })
        .collect()
}

/// Folding ranges for every multi-line item, nested items, and runs of `use`s.
pub fn folding_ranges(file: &SourceFile, index: &LineIndex) -> Vec<FoldingRange> {
    let mut ranges = Vec::new();
    collect_item_folds(&file.items, index, &mut ranges);
    ranges
}

fn fold(
    span: Span,
    kind: Option<FoldingRangeKind>,
    index: &LineIndex,
    out: &mut Vec<FoldingRange>,
) {
    let start_line = index.line(span.start);
    let end_line = index.line(span.end);
    if end_line > start_line {
        out.push(FoldingRange {
            start_line,
            start_character: None,
            end_line,
            end_character: None,
            kind,
            collapsed_text: None,
        });
    }
}

fn collect_item_folds(items: &[Item], index: &LineIndex, out: &mut Vec<FoldingRange>) {
    let mut use_run: Option<Span> = None;
    for item in items {
        if let ItemKind::Use(_) = item.kind {
            use_run = Some(use_run.map_or(item.span, |run| run.to(item.span)));
            continue;
        }
        if let Some(run) = use_run.take() {
            fold(run, Some(FoldingRangeKind::Imports), index, out);
        }
        fold(item.span, None, index, out);
        match &item.kind {
            ItemKind::Mod(ModItem {
                items: Some(items), ..
            }) => collect_item_folds(items, index, out),
            ItemKind::Impl(ImplItem { items, .. }) | ItemKind::Trait(TraitItem { items, .. }) => {
                for assoc in items {
                    fold(assoc.span, None, index, out);
                }
            }
            _ => {}
        }
    }
    if let Some(run) = use_run {
        fold(run, Some(FoldingRangeKind::Imports), index, out);
    }
}
