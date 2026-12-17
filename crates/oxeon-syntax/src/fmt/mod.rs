//! The formatter: rustfmt's layout for Oxeon files.
//!
//! Lines are laid out the way rustfmt lays out Rust: what fits on a line
//! stays on one (within rustfmt's limits for calls, struct literals,
//! arrays and chains), and what doesn't breaks one item per line with a
//! trailing comma; blocks always break. Comments and blank lines (up to
//! one) are kept. The syntax tree says what tokens alone can't: which
//! `-`, `*`, `&` and `<` are binary operators, which `|` are or-patterns,
//! where statements end, and what each bracket holds.
//!
//! The result is checked: if formatting changed anything but whitespace
//! and trailing commas, [`format`] returns an error instead.

mod layout;

use std::collections::{HashMap, HashSet};

use logos::Logos;
use oxeon_diagnostics::Span;

use crate::ast::*;
use crate::lexer::TokenKind as T;
use crate::visit::{self, Visitor};
use layout::Kind;

/// Why a file wasn't formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// The file doesn't parse; formatting would guess.
    Syntax,
    /// A bug: formatting would have changed more than whitespace.
    Changed,
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FormatError::Syntax => "the file has syntax errors; fix them to format it",
            FormatError::Changed => {
                "formatting would change more than whitespace (a formatter bug)"
            }
        })
    }
}

impl std::error::Error for FormatError {}

/// The file, formatted.
pub fn format(source: &str) -> Result<String, FormatError> {
    Ok(format_checked(source)?.0)
}

/// The file, formatted, its tokens and the formatted file's, paired up.
#[allow(clippy::type_complexity)]
fn format_checked(
    source: &str,
) -> Result<(String, Vec<(T, Span)>, Vec<(T, Span)>, Vec<(usize, usize)>), FormatError> {
    let parsed = crate::parse_as_written(source);
    if !parsed.diagnostics.is_empty() {
        return Err(FormatError::Syntax);
    }
    let tokens = all_tokens(source).ok_or(FormatError::Syntax)?;
    let mut roles = Roles::default();
    roles.visit_file(&parsed.file);
    let pieces = Formatter::new(source, &tokens, &roles).pieces();
    let (out, removed) = layout::format(source, pieces, &roles).ok_or(FormatError::Changed)?;
    // Only whitespace, commas and the braces left out may differ, and the
    // result must parse.
    let after = all_tokens(&out).ok_or(FormatError::Changed)?;
    let pairs = align(source, &tokens, &out, &after, &removed).ok_or(FormatError::Changed)?;
    if !crate::parse(&out).diagnostics.is_empty() {
        return Err(FormatError::Changed);
    }
    Ok((out, tokens, after, pairs))
}

/// Pairs up the tokens of `a` and `b` that are the same, skipping commas
/// one of them has and the other doesn't, and the tokens of `a` starting at
/// `removed`; `None` if anything else differs. (Comments compare without
/// trailing whitespace.)
fn align(
    a_src: &str,
    a: &[(T, Span)],
    b_src: &str,
    b: &[(T, Span)],
    removed: &HashSet<u32>,
) -> Option<Vec<(usize, usize)>> {
    let mut pairs = Vec::with_capacity(a.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let same = i < a.len()
            && j < b.len()
            && a[i].0 == b[j].0
            && text(a_src, a[i].1).trim_end() == text(b_src, b[j].1).trim_end();
        if same {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if i < a.len() && (a[i].0 == T::Comma || removed.contains(&a[i].1.start)) {
            i += 1;
        } else if j < b.len() && b[j].0 == T::Comma {
            j += 1;
        } else {
            return None;
        }
    }
    Some(pairs)
}

/// The changes formatting makes, as small edits: each replaces the text
/// between two tokens in `source` (whitespace, and commas added or
/// removed), so a cursor elsewhere stays put. Empty if the file is
/// formatted already.
pub fn edits(source: &str) -> Result<Vec<(Span, String)>, FormatError> {
    let (formatted, a, b, pairs) = format_checked(source)?;
    let mut edits = Vec::new();
    let (mut src_from, mut out_from) = (0u32, 0u32);
    let gap = |edits: &mut Vec<(Span, String)>, from: (u32, u32), to: (u32, u32)| {
        let old = &source[from.0 as usize..to.0 as usize];
        let new = &formatted[from.1 as usize..to.1 as usize];
        if old != new {
            edits.push((Span::new(from.0, to.0), new.to_owned()));
        }
    };
    for (i, j) in pairs {
        let (sa, sb) = (a[i].1, b[j].1);
        gap(&mut edits, (src_from, out_from), (sa.start, sb.start));
        // A comment's trailing whitespace goes.
        let kept = sa.start + (sb.end - sb.start);
        if kept < sa.end {
            edits.push((Span::new(kept, sa.end), String::new()));
        }
        src_from = sa.end;
        out_from = sb.end;
    }
    gap(
        &mut edits,
        (src_from, out_from),
        (source.len() as u32, formatted.len() as u32),
    );
    Ok(edits)
}

fn text(source: &str, span: Span) -> &str {
    &source[span.range()]
}

/// Every token, comments included; `None` if the file doesn't lex.
fn all_tokens(source: &str) -> Option<Vec<(T, Span)>> {
    let mut lexer = T::lexer(source);
    let mut out = Vec::new();
    while let Some(kind) = lexer.next() {
        out.push((kind.ok()?, Span::from(lexer.span())));
    }
    Some(out)
}

/// For a format-like macro, the arguments before its format string
/// (rustfmt's `SPECIAL_CASE_MACROS`).
fn format_args_before(name: &str) -> Option<usize> {
    Some(match name {
        "eprint" | "eprintln" | "format" | "format_args" | "print" | "println" | "panic"
        | "unreachable" | "debug" | "error" | "info" | "warn" | "trace" => 0,
        "assert" | "debug_assert" | "write" | "writeln" => 1,
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
        _ => return None,
    })
}

/// Whether rustfmt counts `e` as simple (its `is_simple_expr`): a format
/// macro's arguments share a line only when each one is.
fn is_simple_expr(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Lit(_) => true,
        ExprKind::Path(p) => p.segments.len() <= 1,
        ExprKind::Ref { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Field { expr, .. }
        | ExprKind::Try(expr)
        | ExprKind::Unary { expr, .. } => is_simple_expr(expr),
        ExprKind::Index { expr, index } => is_simple_expr(expr) && is_simple_expr(index),
        ExprKind::ArrayRepeat { value, count } => is_simple_expr(value) && is_simple_expr(count),
        _ => false,
    }
}

/// What the syntax tree says about tokens, by where they start or end.
#[derive(Default)]
struct Roles {
    /// Binary operators: `a - b`, `a < b`, `a | b`, `a = b`, `a += b`.
    /// The operator follows the end of its left operand.
    binary_after: HashSet<u32>,
    /// The `|` of or-patterns: they come after the end of an alternative.
    or_after: HashSet<u32>,
    /// Text kept as written: macro bodies that aren't parsed.
    verbatim: Vec<Span>,
    /// What each bracketed group holds, by where its closing bracket is.
    groups: HashMap<u32, Kind>,
    /// Tuples, by where their `)` is: `(a,)` keeps its comma.
    tuples: HashSet<u32>,
    /// Macro arguments in `(..)`, by where their `)` is.
    macro_args: HashSet<u32>,
    /// Where lists keep a trailing comma only as written, as in rustfmt:
    /// inside a macro's arguments (`vec![..]` only within another macro),
    /// from its opening bracket to its closing one, and not inside a
    /// block there (`(start, end, inside)`, `inside` false for a block).
    macro_spans: Vec<(u32, u32, bool)>,
    /// Inside a macro's arguments, outside the blocks there.
    in_macro: bool,
    /// Format-like macros' arguments (`println!`, `write!`, `assert_eq!`),
    /// by where their `)` is: how many arguments come before the format
    /// string, as rustfmt's special cases say.
    format_macros: HashMap<u32, usize>,
    /// `match` arm bodies `{ x }` that may print as `x`, by where their `}`
    /// is.
    arm_blocks: HashSet<u32>,
    /// Where function names end; their parameters follow.
    fn_names: Vec<u32>,
    /// Where items, statements and match arms end.
    ends: HashSet<u32>,
    /// Runs that may stay on one line within a width, from their start to
    /// their end: `if a { b } else { c }` values and `let .. else { .. }`.
    inline: HashMap<u32, (u32, usize)>,
    /// The blocks of those runs, by where their `}` is.
    simple_blocks: HashSet<u32>,
    /// `if`s that are statements, which always break.
    statement_ifs: HashSet<u32>,
}

/// A block holding one expression (no `;`): `{ x }`.
fn is_simple(block: &Block) -> bool {
    matches!(
        &block.stmts[..],
        [Stmt {
            kind: StmtKind::Expr { semi: false, .. },
            ..
        }]
    )
}

impl Visitor for Roles {
    fn visit_file(&mut self, file: &SourceFile) {
        for attr in &file.attrs {
            self.ends.insert(attr.span.end);
        }
        visit::walk_file(self, file);
    }

    fn visit_item(&mut self, item: &Item) {
        self.ends.insert(item.span.end);
        let close = item.span.end.saturating_sub(1);
        match &item.kind {
            ItemKind::MacroRules { body, .. } => self.keep(body),
            ItemKind::Fn(f) => self.fn_names.push(f.sig.name.span.end),
            ItemKind::Struct(s) => {
                if matches!(s.fields, VariantData::Named(_)) {
                    self.groups.insert(close, Kind::Fields);
                }
            }
            ItemKind::Enum(e) => {
                self.groups.insert(close, Kind::Fields);
                for v in &e.variants {
                    if matches!(v.fields, VariantData::Named(_)) && v.discriminant.is_none() {
                        self.groups.insert(v.span.end - 1, Kind::Variant);
                    }
                }
            }
            ItemKind::Trait(_) | ItemKind::Impl(_) => {
                self.groups.insert(close, Kind::Items);
            }
            ItemKind::Mod(m) => {
                if m.items.is_some() {
                    self.groups.insert(close, Kind::Items);
                }
            }
            ItemKind::Use(tree) => self.use_tree(tree),
            _ => {}
        }
        visit::walk_item(self, item);
    }

    fn visit_assoc_item(&mut self, item: &AssocItem) {
        self.ends.insert(item.span.end);
        if let AssocItemKind::Fn(f) = &item.kind {
            self.fn_names.push(f.sig.name.span.end);
        }
        visit::walk_assoc_item(self, item);
    }

    fn visit_block(&mut self, block: &Block) {
        self.groups
            .insert(block.span.end.saturating_sub(1), Kind::Block);
        let last = block.stmts.len().saturating_sub(1);
        for (k, stmt) in block.stmts.iter().enumerate() {
            self.ends.insert(stmt.span.end);
            match &stmt.kind {
                // Only the block's value may stay on one line.
                StmtKind::Expr { expr, semi } if *semi || k != last => {
                    self.statement_ifs.insert(expr.span.start);
                }
                StmtKind::Let(l) => {
                    if let (Some(_), Some(b)) = (&l.init, &l.else_block)
                        && is_simple(b)
                    {
                        self.inline
                            .insert(stmt.span.start, (b.span.end, layout::SINGLE_LINE_WIDTH));
                        self.simple_blocks.insert(b.span.end - 1);
                    }
                }
                _ => {}
            }
        }
        if self.in_macro {
            self.macro_spans
                .push((block.span.start, block.span.end, false));
            self.in_macro = false;
            visit::walk_block(self, block);
            self.in_macro = true;
        } else {
            visit::walk_block(self, block);
        }
    }

    fn visit_expr(&mut self, e: &Expr) {
        let close = e.span.end.saturating_sub(1);
        match &e.kind {
            ExprKind::Binary { lhs, .. }
            | ExprKind::Assign { lhs, .. }
            | ExprKind::AssignOp { lhs, .. } => {
                self.binary_after.insert(lhs.span.end);
            }
            ExprKind::Call { .. } | ExprKind::MethodCall { .. } => {
                self.groups.insert(close, Kind::Args);
            }
            ExprKind::Tuple(_) => {
                self.groups.insert(close, Kind::Args);
                self.tuples.insert(close);
            }
            ExprKind::Array(_) | ExprKind::ArrayRepeat { .. } => {
                self.groups.insert(close, Kind::Array);
            }
            ExprKind::Index { .. } => {
                self.groups.insert(close, Kind::Index);
            }
            ExprKind::Paren(_) => {
                self.groups.insert(close, Kind::Paren);
            }
            ExprKind::Struct { .. } => {
                self.groups.insert(close, Kind::StructLit);
            }
            ExprKind::Match { arms, .. } => {
                self.groups.insert(close, Kind::Arms);
                for arm in arms {
                    self.ends.insert(arm.span.end);
                    if let ExprKind::Block { block, label: None } = &arm.body.kind
                        && is_simple(block)
                        && !matches!(
                            &block.stmts[0].kind,
                            StmtKind::Expr {
                                expr: Expr {
                                    kind: ExprKind::MacroCall(_),
                                    ..
                                },
                                ..
                            }
                        )
                    {
                        self.arm_blocks.insert(block.span.end - 1);
                    }
                }
            }
            ExprKind::Unsafe(block) | ExprKind::Const(block) | ExprKind::Async { block, .. }
                if is_simple(block) =>
            {
                self.inline
                    .insert(e.span.start, (block.span.end, usize::MAX));
                self.simple_blocks.insert(block.span.end - 1);
            }
            ExprKind::If { then, else_, .. } => {
                if !self.statement_ifs.contains(&e.span.start)
                    && let Some(else_) = else_
                    && let ExprKind::Block { block, label: None } = &else_.kind
                    && is_simple(then)
                    && is_simple(block)
                {
                    self.inline
                        .insert(e.span.start, (e.span.end, layout::SINGLE_LINE_WIDTH));
                    self.simple_blocks.insert(then.span.end - 1);
                    self.simple_blocks.insert(block.span.end - 1);
                }
            }
            _ => {}
        }
        visit::walk_expr(self, e);
    }

    fn visit_pat(&mut self, p: &Pat) {
        let close = p.span.end.saturating_sub(1);
        match &p.kind {
            PatKind::Or(alternatives) => {
                for a in &alternatives[..alternatives.len().saturating_sub(1)] {
                    self.or_after.insert(a.span.end);
                }
            }
            PatKind::Struct { .. } => {
                self.groups.insert(close, Kind::StructLit);
            }
            PatKind::Tuple(_) => {
                self.groups.insert(close, Kind::Args);
                self.tuples.insert(close);
            }
            PatKind::TupleStruct { .. } => {
                self.groups.insert(close, Kind::Args);
            }
            PatKind::Paren(_) => {
                self.groups.insert(close, Kind::Paren);
            }
            _ => {}
        }
        visit::walk_pat(self, p);
    }

    fn visit_ty(&mut self, t: &Ty) {
        if let TyKind::Tuple(_) = &t.kind {
            let close = t.span.end.saturating_sub(1);
            self.groups.insert(close, Kind::Args);
            self.tuples.insert(close);
        }
        visit::walk_ty(self, t);
    }

    fn visit_macro_call(&mut self, mac: &MacroCall) {
        if mac.args.is_none() {
            self.keep(&mac.body);
        } else {
            let close = mac.body.span.end - 1;
            let kind = match mac.body.delimiter {
                Delimiter::Bracket => Kind::Array,
                _ => Kind::Args,
            };
            if mac.body.delimiter == Delimiter::Paren {
                self.macro_args.insert(close);
                let name = mac.path.segments.last().map(|s| s.ident.name.as_str());
                // Its arguments share a line only if each is simple (those
                // of the macros whose arguments aren't parsed are taken to
                // be).
                let simple = match &mac.args {
                    Some(MacroArgs::Format(f)) => f.args.iter().all(is_simple_expr),
                    _ => true,
                };
                if let Some(n) = name.and_then(format_args_before)
                    && simple
                {
                    self.format_macros.insert(close, n);
                }
            }
            self.groups.insert(close, kind);
        }
        // rustfmt formats `vec![..]` as an array, other macros' arguments
        // with trailing commas only as written, down to their blocks.
        let is_vec = mac.path.segments.last().map(|s| s.ident.name.as_str()) == Some("vec");
        let outer = self.in_macro;
        if !is_vec || outer {
            self.macro_spans
                .push((mac.body.span.start, mac.body.span.end, true));
            self.in_macro = true;
        }
        visit::walk_macro_call(self, mac);
        self.in_macro = outer;
        // `children![a]` is parsed as a tuple `(a,)`, but its brackets are
        // the macro's: no comma is added.
        if mac.args.is_some() {
            self.tuples.remove(&(mac.body.span.end - 1));
        }
    }
}

impl Roles {
    /// Whether the list closing at `close` is inside a macro's arguments,
    /// where rustfmt keeps a trailing comma only as written.
    fn in_macro_args(&self, close: u32) -> bool {
        self.macro_spans
            .iter()
            .filter(|&&(start, end, _)| start < close && close < end)
            .max_by_key(|&&(start, ..)| start)
            .is_some_and(|&(.., inside)| inside)
    }

    /// Keeps a token tree's contents as written (its delimiters are
    /// formatted).
    fn keep(&mut self, tree: &TokenTree) {
        if tree.span.end > tree.span.start + 1 {
            self.verbatim
                .push(Span::new(tree.span.start + 1, tree.span.end - 1));
        }
    }

    fn use_tree(&mut self, tree: &UseTree) {
        if let UseTreeKind::Nested { trees, .. } = &tree.kind {
            self.groups.insert(tree.span.end - 1, Kind::Use);
            for t in trees {
                self.use_tree(t);
            }
        }
    }
}

/// How a token behaves for spacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// Identifiers, literals, keywords, lifetimes.
    Word,
    /// A keyword like `if` or `in`: `if (..)` keeps its space.
    Keyword,
    Open,
    Close,
    OpenBrace,
    CloseBrace,
    Comma,
    Semi,
    Colon,
    PathSep,
    Dot,
    Question,
    Pound,
    Dollar,
    /// `..`, `..=`: tight (`0..n`).
    Range,
    /// Spaced on both sides: `a + b`, `x = 1`, `->`, `=>`.
    Spaced,
    /// Unary: `-x`, `*p`, `&x`, `!b`.
    Prefix,
    /// `vec!`, `info!`.
    MacroBang,
    GenericOpen,
    GenericClose,
    ClosureOpen,
    ClosureClose,
    /// `||` as a closure without parameters.
    EmptyClosure,
    Comment,
    /// Text kept as written.
    Raw,
}

struct Formatter<'a> {
    source: &'a str,
    tokens: &'a [(T, Span)],
    roles: &'a Roles,
    /// Where binary operators start.
    binary_ops: HashSet<u32>,
    /// Where the `|` of or-patterns start.
    or_ops: HashSet<u32>,
}

/// A token, classified.
struct Placed {
    class: Class,
    kind: Option<T>,
    text: String,
    span: Span,
    /// Line breaks between it and the token before.
    nl: u32,
    /// A binary operator, or the `|` between a pattern's alternatives.
    binary: bool,
    /// The `|` between a pattern's alternatives.
    or_bar: bool,
    /// For `{` and `}`: whether the contents hug them (`use a::{b, c}`).
    tight: bool,
}

impl<'a> Formatter<'a> {
    fn new(source: &'a str, tokens: &'a [(T, Span)], roles: &'a Roles) -> Self {
        let mut f = Formatter {
            source,
            tokens,
            roles,
            binary_ops: HashSet::new(),
            or_ops: HashSet::new(),
        };
        // An operator is the first token after its left operand.
        f.binary_ops = roles
            .binary_after
            .iter()
            .map(|&end| f.first_token_after(end))
            .collect();
        f.or_ops = roles
            .or_after
            .iter()
            .map(|&end| f.first_token_after(end))
            .collect();
        f
    }

    /// The tokens, classified. Verbatim regions become one `Raw` piece.
    fn pieces(&self) -> Vec<Placed> {
        let mut out: Vec<Placed> = Vec::new();
        let mut prev_end = 0u32;
        let mut closure_open = false;
        let mut i = 0;
        while i < self.tokens.len() {
            let (kind, span) = self.tokens[i];
            let nl = self.source[prev_end as usize..span.start as usize]
                .matches('\n')
                .count() as u32;
            if let Some(region) = self
                .roles
                .verbatim
                .iter()
                .find(|r| r.start <= span.start && span.start < r.end)
            {
                // From this token to the region's last token.
                let mut j = i;
                while j + 1 < self.tokens.len() && self.tokens[j + 1].1.start < region.end {
                    j += 1;
                }
                let end = self.tokens[j].1.end;
                out.push(Placed {
                    class: Class::Raw,
                    kind: None,
                    text: self.source[span.start as usize..end as usize].to_owned(),
                    span: Span::new(span.start, end),
                    nl,
                    binary: false,
                    or_bar: false,
                    tight: false,
                });
                prev_end = end;
                i = j + 1;
                continue;
            }
            let prev = out.last();
            let next = self.tokens.get(i + 1).map(|t| t.0);
            let class = self.class(kind, span, prev, next, &mut closure_open);
            let tight = kind == T::OpenBrace && prev.is_some_and(|p| p.class == Class::PathSep);
            out.push(Placed {
                class,
                kind: Some(kind),
                text: text(self.source, span).trim_end().to_owned(),
                span,
                nl,
                binary: class == Class::Spaced
                    && (self.binary(span.start) || self.or_ops.contains(&span.start)),
                or_bar: self.or_ops.contains(&span.start),
                tight,
            });
            prev_end = span.end;
            i += 1;
        }
        out
    }

    fn class(
        &self,
        kind: T,
        span: Span,
        prev: Option<&Placed>,
        next: Option<T>,
        closure_open: &mut bool,
    ) -> Class {
        let binary = self.binary(span.start);
        match kind {
            T::LineComment | T::BlockComment | T::OuterDocComment | T::InnerDocComment => {
                Class::Comment
            }
            T::OpenParen | T::OpenBracket => Class::Open,
            T::CloseParen | T::CloseBracket => Class::Close,
            T::OpenBrace => Class::OpenBrace,
            T::CloseBrace => Class::CloseBrace,
            T::Comma => Class::Comma,
            T::Semi => Class::Semi,
            T::Colon => Class::Colon,
            T::PathSep => Class::PathSep,
            T::Dot => Class::Dot,
            // `T: ?Sized`, `A + ?Sized`: a bound's `?` is a prefix.
            T::Question
                if prev.is_some_and(|p| {
                    matches!(p.kind, Some(T::Colon | T::Plus | T::Comma | T::Lt))
                }) =>
            {
                Class::Prefix
            }
            T::Question => Class::Question,
            T::Pound => Class::Pound,
            T::Dollar => Class::Dollar,
            T::DotDot | T::DotDotEq | T::DotDotDot => Class::Range,
            // `-> !`: the never type, a type like any other.
            T::Not if prev.is_some_and(|p| p.kind == Some(T::RArrow)) => Class::Word,
            T::Not => {
                let after_word = prev.is_some_and(|p| p.kind == Some(T::Ident));
                let delimiter = matches!(next, Some(T::OpenParen | T::OpenBracket | T::OpenBrace));
                if after_word && delimiter {
                    Class::MacroBang
                } else if after_word && next == Some(T::Ident) {
                    // `macro_rules! name`: like `?`, hugs what's before it.
                    Class::Question
                } else if prev.is_some_and(|p| p.class == Class::Pound) {
                    // `#![attr]`
                    Class::Pound
                } else {
                    Class::Prefix
                }
            }
            T::Minus | T::Star | T::And | T::AndAnd => {
                if binary {
                    Class::Spaced
                } else if kind == T::Star && prev.is_some_and(|p| p.class == Class::PathSep) {
                    // `use a::*`
                    Class::Word
                } else {
                    Class::Prefix
                }
            }
            T::Lt | T::Shl => {
                if binary {
                    Class::Spaced
                } else {
                    Class::GenericOpen
                }
            }
            T::Gt | T::Shr => {
                if binary {
                    Class::Spaced
                } else {
                    Class::GenericClose
                }
            }
            T::Or | T::OrOr => {
                if binary || self.or_ops.contains(&span.start) {
                    Class::Spaced
                } else if kind == T::OrOr {
                    Class::EmptyClosure
                } else {
                    *closure_open = !*closure_open;
                    if *closure_open {
                        Class::ClosureOpen
                    } else {
                        Class::ClosureClose
                    }
                }
            }
            T::Eq
            | T::EqEq
            | T::Ne
            | T::Le
            | T::Ge
            | T::Plus
            | T::Slash
            | T::Percent
            | T::Caret
            | T::PlusEq
            | T::MinusEq
            | T::StarEq
            | T::SlashEq
            | T::PercentEq
            | T::CaretEq
            | T::AndEq
            | T::OrEq
            | T::ShlEq
            | T::ShrEq
            | T::RArrow
            | T::FatArrow
            | T::At => Class::Spaced,
            T::As
            | T::Async
            | T::Await
            | T::Break
            | T::Const
            | T::Continue
            | T::Dyn
            | T::Else
            | T::Enum
            | T::Extern
            | T::Fn
            | T::For
            | T::If
            | T::Impl
            | T::In
            | T::Let
            | T::Loop
            | T::Match
            | T::Mod
            | T::Move
            | T::Mut
            | T::Pub
            | T::Ref
            | T::Return
            | T::Static
            | T::Struct
            | T::Trait
            | T::Type
            | T::Unsafe
            | T::Use
            | T::Where
            | T::While => Class::Keyword,
            _ => Class::Word,
        }
    }

    /// Whether the token at `start` is a binary operator.
    fn binary(&self, start: u32) -> bool {
        self.binary_ops.contains(&start)
    }

    /// Where the first token (comments aside) at or after `offset` starts.
    fn first_token_after(&self, offset: u32) -> u32 {
        let i = self.tokens.partition_point(|t| t.1.start < offset);
        self.tokens[i..]
            .iter()
            .find(|t| {
                !matches!(
                    t.0,
                    T::LineComment | T::BlockComment | T::OuterDocComment | T::InnerDocComment
                )
            })
            .map_or(u32::MAX, |t| t.1.start)
    }
}

/// Whether there's a space between two tokens on a line.
fn space(prev: &Placed, next: &Placed) -> bool {
    use Class::*;
    let (p, n) = (prev.class, next.class);
    if n == Comment || p == Comment {
        return true;
    }
    if n == CloseBrace {
        return p != OpenBrace && !next.tight;
    }
    if p == OpenBrace {
        return !prev.tight;
    }
    // `vec![..]`, but `components! { .. }`.
    if p == MacroBang {
        return n == OpenBrace;
    }
    // `pub(crate)`, and a function pointer's `fn(u32) -> u32`.
    if matches!(prev.kind, Some(T::Pub | T::Fn)) && n == Open {
        return false;
    }
    if matches!(
        p,
        Open | Dot | PathSep | Pound | Dollar | Prefix | GenericOpen | ClosureOpen
    ) {
        return false;
    }
    if n == Range {
        // `a..b` and `x[..]`, but `, ..` and `= ..`.
        return !matches!(p, Word | Close | GenericClose | Range);
    }
    if p == Range {
        // `0.. {`
        return n == OpenBrace;
    }
    if matches!(
        n,
        Close
            | Comma
            | Semi
            | Dot
            | PathSep
            | Question
            | Colon
            | GenericOpen
            | GenericClose
            | ClosureClose
            | MacroBang
    ) {
        return false;
    }
    if n == Open {
        // `f(x)`, `a[0]`, `f()()`, but `if (a)`, `= [1]` and `&'a [u8]`.
        return prev.kind == Some(T::Lifetime)
            || !matches!(p, Word | Close | GenericClose | Question);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        format(src).unwrap_or_else(|e| panic!("{e}: {src}"))
    }

    /// Formats `src` and checks the result, that formatting it again
    /// changes nothing, and (where rustfmt is installed) that the expected
    /// result is rustfmt's.
    fn check(src: &str, expected: &str) {
        if let Some(theirs) = super::corpus::rustfmt(expected) {
            assert_eq!(theirs, expected, "not rustfmt's layout");
        }
        check_ours(src, expected);
    }

    /// [`check`], for layouts rustfmt doesn't make.
    fn check_ours(src: &str, expected: &str) {
        let once = fmt(src);
        assert_eq!(
            once, expected,
            "\n--- got:\n{once}--- expected:\n{expected}"
        );
        assert_eq!(fmt(&once), once, "not idempotent");
    }

    /// A function pointer's type has no space before its parameters.
    #[test]
    fn function_pointers() {
        check(
            "fn f() { let h: fn (u32) -> u32 = g; }\n",
            "fn f() {\n    let h: fn(u32) -> u32 = g;\n}\n",
        );
    }

    /// A lifetime before a slice or tuple type keeps its space
    /// (`&'a [u8]`), and a condition whose last line is indented further
    /// than its statement puts the `{` below it, as rustfmt does.
    #[test]
    fn lifetimes_and_braces_after_long_conditions() {
        check(
            "struct P<'a> { bytes: &'a [u8], pair: &'a (u8, u8) }\n",
            "struct P<'a> {\n    bytes: &'a [u8],\n    pair: &'a (u8, u8),\n}\n",
        );
        check(
            "fn f(p: &P) {\n    while p.bytes.len() > 100000000 && some_function_name(argument_number_one, argument_number_two, argument_three, argument_four_is_long) { g(); }\n    if some_function_name(argument_number_one, argument_number_two, argument_three, argument_four_is_long, five) { g(); }\n}\n",
            "fn f(p: &P) {\n    while p.bytes.len() > 100000000\n        && some_function_name(\n            argument_number_one,\n            argument_number_two,\n            argument_three,\n            argument_four_is_long,\n        )\n    {\n        g();\n    }\n    if some_function_name(\n        argument_number_one,\n        argument_number_two,\n        argument_three,\n        argument_four_is_long,\n        five,\n    ) {\n        g();\n    }\n}\n",
        );
    }

    /// An `if .. else if ..` chain or a `match`, as a call's only argument,
    /// overflows from the call's line (`out.push(if x == 0 {`), conditions
    /// with operators too, as rustfmt does.
    #[test]
    fn control_flow_as_the_last_argument() {
        check(
            "fn main() {\n    out.push(if x == 0 { '#' } else if x == 1 { '@' } else if y == 2 { '*' } else { ' ' });\n    out.push(match x { 0 => \"a long branch text here\", 1 => \"another long branch here\", _ => \"x\" });\n}\n",
            "fn main() {\n    out.push(if x == 0 {\n        '#'\n    } else if x == 1 {\n        '@'\n    } else if y == 2 {\n        '*'\n    } else {\n        ' '\n    });\n    out.push(match x {\n        0 => \"a long branch text here\",\n        1 => \"another long branch here\",\n        _ => \"x\",\n    });\n}\n",
        );
    }

    /// A broken chain's short root (`self`) keeps its first link at the
    /// start of a line, and not after `x = `, as rustfmt does.
    #[test]
    fn short_chain_roots() {
        check(
            "impl Lcg {\n    fn next(&mut self) -> u64 {\n        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);\n        self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407).count()\n    }\n}\n",
            "impl Lcg {\n    fn next(&mut self) -> u64 {\n        self.0 = self\n            .0\n            .wrapping_mul(6364136223846793005)\n            .wrapping_add(1442695040888963407);\n        self.0\n            .wrapping_mul(6364136223846793005)\n            .wrapping_add(1442695040888963407)\n            .count()\n    }\n}\n",
        );
    }

    /// A chain whose root is broken over lines, ending in its closing
    /// brackets at the chain's indent (`App.insert_resource(S {\n ..\n})`),
    /// goes on at that indent (`.add_systems(..)`), as rustfmt has it.
    #[test]
    fn chains_after_a_broken_root() {
        check(
            "fn main() {\n    let app = App.insert_resource(Settings { width: 1280, height: 720, title: String::from(\"a long window title here\"), fullscreen: false }).add_systems(1, 2).run();\n    app.commands().spawn((Transform::from_xyz(1.0, 2.0, 3.0), Sprite::from_color(Color::srgb(1.0, 0.0, 0.0), Vec2::new(10.0, 10.0)))).insert(Marker).id();\n    let total: i32 = values.iter().map(|v| { let doubled = v * 2; doubled + 1 }).filter(|v| *v > 3).sum();\n    foo(bar(1, 2), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26]).len();\n}\n",
            "fn main() {\n    let app = App\n        .insert_resource(Settings {\n            width: 1280,\n            height: 720,\n            title: String::from(\"a long window title here\"),\n            fullscreen: false,\n        })\n        .add_systems(1, 2)\n        .run();\n    app.commands()\n        .spawn((\n            Transform::from_xyz(1.0, 2.0, 3.0),\n            Sprite::from_color(Color::srgb(1.0, 0.0, 0.0), Vec2::new(10.0, 10.0)),\n        ))\n        .insert(Marker)\n        .id();\n    let total: i32 = values\n        .iter()\n        .map(|v| {\n            let doubled = v * 2;\n            doubled + 1\n        })\n        .filter(|v| *v > 3)\n        .sum();\n    foo(\n        bar(1, 2),\n        [\n            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,\n            25, 26,\n        ],\n    )\n    .len();\n}\n",
        );
    }

    /// Format-like macros whose arguments don't fit on one line: the
    /// arguments before the format string on one line, the format string,
    /// then the rest on one line, as rustfmt does.
    #[test]
    fn format_macro_arguments() {
        check(
            "fn f() {\n    println!(\"{} {} {} the totals of everything, all of it\", alpha_value, beta_value, gamma_value);\n    assert_eq!(alpha_value, beta_value, \"the values should match: {} {}\", alpha_value, beta_value);\n}\n",
            "fn f() {\n    println!(\n        \"{} {} {} the totals of everything, all of it\",\n        alpha_value, beta_value, gamma_value\n    );\n    assert_eq!(\n        alpha_value, beta_value,\n        \"the values should match: {} {}\",\n        alpha_value, beta_value\n    );\n}\n",
        );
        // Only when each one is simple (a name, a literal, a field, ..):
        // a call or an operator puts each on a line of its own.
        check(
            "fn f() {\n    println!(\"totals of everything, and all of it: {} {} {}\", stats.done, stats.bytes[0], &stats.checksum);\n    println!(\"totals of everything, and all of it: {} {}\", stats.done, service.closed.get());\n    println!(\"totals of everything, and all of it: {} {}\", ticks, start.elapsed() >= tick);\n}\n",
            "fn f() {\n    println!(\n        \"totals of everything, and all of it: {} {} {}\",\n        stats.done, stats.bytes[0], &stats.checksum\n    );\n    println!(\n        \"totals of everything, and all of it: {} {}\",\n        stats.done,\n        service.closed.get()\n    );\n    println!(\n        \"totals of everything, and all of it: {} {}\",\n        ticks,\n        start.elapsed() >= tick\n    );\n}\n",
        );
    }

    /// A call too wide for a call's width breaks its last argument's
    /// arguments, a tuple excepted; a format string wider than the line
    /// keeps the arguments after it together (rustfmt's output).
    #[test]
    fn calls_in_calls_and_long_format_strings() {
        check(
            "fn f() {\n    return Err(format!(\"the body ended after {} of {} bytes\", rest.len(), length));\n    commands.spawn((Health { current: max, max }, Regen { per_sec: 1.0 }, Minion));\n    let text = format!(\"GET {} HTTP/1.1\\r\\nHost: {}\\r\\nUser-Agent: fetch/1.0\\r\\nAccept: */*\\r\\nConnection: close\\r\\n\\r\\n\", request.path, host);\n}\n",
            "fn f() {\n    return Err(format!(\n        \"the body ended after {} of {} bytes\",\n        rest.len(),\n        length\n    ));\n    commands.spawn((Health { current: max, max }, Regen { per_sec: 1.0 }, Minion));\n    let text = format!(\n        \"GET {} HTTP/1.1\\r\\nHost: {}\\r\\nUser-Agent: fetch/1.0\\r\\nAccept: */*\\r\\nConnection: close\\r\\n\\r\\n\",\n        request.path, host\n    );\n}\n",
        );
    }

    /// `-> !` is spaced as any return type is (rustfmt's output).
    #[test]
    fn the_never_type() {
        check(
            "fn f()->!{loop{}}\nfn g(code:i32)->! {std::process::exit(code)}\n",
            "fn f() -> ! {\n    loop {}\n}\nfn g(code: i32) -> ! {\n    std::process::exit(code)\n}\n",
        );
    }

    #[test]
    fn indents_and_spaces() {
        check(
            "fn  add( a:u32,b : u32 )->u32{\nlet c=a+b ;\n  if c>10{return c*2;}\nc}\n",
            "fn add(a: u32, b: u32) -> u32 {\n    let c = a + b;\n    if c > 10 {\n        return c * 2;\n    }\n    c\n}\n",
        );
    }

    #[test]
    fn tells_unary_from_binary_and_generics_from_comparisons() {
        check(
            "fn f(v:&mut Vec<Vec<u8>>,x:i32)->bool{let y=- x*-2;let r=&*v;x<y&&!(x>y)}\n",
            "fn f(v: &mut Vec<Vec<u8>>, x: i32) -> bool {\n    let y = -x * -2;\n    let r = &*v;\n    x < y && !(x > y)\n}\n",
        );
    }

    /// A pattern's alternatives that don't fit on the line: each on a line
    /// of its own, starting with `|`, at the arm's indent.
    #[test]
    fn long_or_patterns() {
        check(
            "fn f(r: R) -> u32 {\nmatch r { R::Caret(v) | R::Tilde(v) | R::Exact(v) | R::Greater(v) | R::GreaterEq(v) | R::Less(v) | R::LessEq(v) => v, Some(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa) | Some(bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb) => 0, A(x) | B(x) => x }\n}\n",
            "fn f(r: R) -> u32 {\n    match r {\n        R::Caret(v)\n        | R::Tilde(v)\n        | R::Exact(v)\n        | R::Greater(v)\n        | R::GreaterEq(v)\n        | R::Less(v)\n        | R::LessEq(v) => v,\n        Some(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)\n        | Some(bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb) => 0,\n        A(x) | B(x) => x,\n    }\n}\n",
        );
    }

    /// An `if` or a `match` after a binary operator that doesn't fit: the
    /// operator starts a line, and the `if` or `match` follows it there;
    /// a closure's block stays on the line.
    #[test]
    fn control_flow_after_an_operator() {
        check(
            "fn f() -> bool {\n    order != Ordering::Less && match b.major { 0 => v.major == b.major, _ => v.major == 0 && v.minor == b.minor }\n}\nfn g() -> bool {\n    order != Ordering::Less && if b.major > 0 { v.major == b.major } else { v.major == 0 && v.minor == b.minor && v.patch == b.patch }\n}\nfn h() -> bool {\n    x && items.iter().any(|item| { let y = item.value * 2; y > threshold_value_with_long_name })\n}\n",
            "fn f() -> bool {\n    order != Ordering::Less\n        && match b.major {\n            0 => v.major == b.major,\n            _ => v.major == 0 && v.minor == b.minor,\n        }\n}\nfn g() -> bool {\n    order != Ordering::Less\n        && if b.major > 0 {\n            v.major == b.major\n        } else {\n            v.major == 0 && v.minor == b.minor && v.patch == b.patch\n        }\n}\nfn h() -> bool {\n    x && items.iter().any(|item| {\n        let y = item.value * 2;\n        y > threshold_value_with_long_name\n    })\n}\n",
        );
    }

    #[test]
    fn closures_or_patterns_and_ranges() {
        check(
            "fn f(){let g=| a , b |a|b;match x{ 1 ..= 5|9=>g(1,2),_=>|| 0}\nfor i in 0 .. n{}}\n",
            "fn f() {\n    let g = |a, b| a | b;\n    match x {\n        1..=5 | 9 => g(1, 2),\n        _ => || 0,\n    }\n    for i in 0..n {}\n}\n",
        );
    }

    #[test]
    fn macros_attributes_and_paths() {
        check(
            "use std :: { a , b };\n#[derive( Debug )]\nstruct P{x:f32}\nfn f(){let v=vec ! [1 , 2];info !(\"{} {x}\" , v);let p=P{x:1.0};Vec :: < u8 > :: new();}\n",
            "use std::{a, b};\n#[derive(Debug)]\nstruct P {\n    x: f32,\n}\nfn f() {\n    let v = vec![1, 2];\n    info!(\"{} {x}\", v);\n    let p = P { x: 1.0 };\n    Vec::<u8>::new();\n}\n",
        );
    }

    /// Inside a macro's arguments (but not a block there), rustfmt adds
    /// no trailing comma when it breaks a list; `vec![..]` is an array.
    #[test]
    fn macro_arguments_keep_commas_as_written() {
        check(
            "fn f() {\n    commands.spawn((Text::new(\"list\"), children![Text::new(\"one\"), (Text::new(\"two\"), TextFont::from_font_size(12.0).with_font_size(14.0)), (Text::new(\"three\"), children![Text::new(\"nested\"), (Text::new(\"deeper\"), children![])])]));\n    commands.spawn((Text::new(\"swap\"), children![Text::new(\"old\")]));\n    let v = vec![(first_value_with_a_long_name, second_value_with_a_long_name, third_value_with_long_name)];\n    let w = vec![(first_value_with_a_long_name, second_value_with_a_long_name), (third_value_with_long_name, 1)];\n    commands.spawn(children![(Text::new(\"block\"), g(|x| { h(first_value_with_a_long_name, second_value_with_a_long_name, x) }))]);\n}\n",
            "fn f() {\n    commands.spawn((\n        Text::new(\"list\"),\n        children![\n            Text::new(\"one\"),\n            (\n                Text::new(\"two\"),\n                TextFont::from_font_size(12.0).with_font_size(14.0)\n            ),\n            (\n                Text::new(\"three\"),\n                children![Text::new(\"nested\"), (Text::new(\"deeper\"), children![])]\n            )\n        ],\n    ));\n    commands.spawn((Text::new(\"swap\"), children![Text::new(\"old\")]));\n    let v = vec![(\n        first_value_with_a_long_name,\n        second_value_with_a_long_name,\n        third_value_with_long_name,\n    )];\n    let w = vec![\n        (first_value_with_a_long_name, second_value_with_a_long_name),\n        (third_value_with_long_name, 1),\n    ];\n    commands.spawn(children![(\n        Text::new(\"block\"),\n        g(|x| {\n            h(\n                first_value_with_a_long_name,\n                second_value_with_a_long_name,\n                x,\n            )\n        })\n    )]);\n}\n",
        );
    }

    #[test]
    fn blank_lines_and_comments() {
        check(
            "\n\n// Top.\nfn f() {\n\n    let x = 1; // one\n\n\n\n    let y = x\n    + 2;\n\n}\n",
            "// Top.\nfn f() {\n    let x = 1; // one\n\n    let y = x + 2;\n}\n",
        );
        // Comments stay where they are, by the code they're about.
        check(
            "#[derive(Debug)] // why\nstruct A {\n    a: u32, // after a\n    // before b\n    b: u32,\n}\nfn f() {\n    let x = foo(\n        a, // why\n        b,\n    );\n    let s = S { a: 1, /* inline */ b: 2 };\n}\n",
            "#[derive(Debug)] // why\nstruct A {\n    a: u32, // after a\n    // before b\n    b: u32,\n}\nfn f() {\n    let x = foo(\n        a, // why\n        b,\n    );\n    let s = S {\n        a: 1,\n        /* inline */ b: 2,\n    };\n}\n",
        );
    }

    /// What doesn't fit (or is past rustfmt's width for its kind) breaks:
    /// one item per line with a trailing comma, the last argument
    /// overflowing, chains one call per line, operators and `=` at the
    /// start of the next line.
    #[test]
    fn long_lines_break_like_rustfmt() {
        check(
            "fn f() {\ncommands.spawn((Transform::from_xyz(0.0, 0.0, 0.0), Player { speed: 200.0 }, Visibility::default()));\nlet total = first_value_with_a_long_name + second_value_with_a_long_name + third_value_with_long_name;\nlet v: Vec<u32> = items.iter().map(|x| x * 2).filter(|x| *x > 10).map(|x| x + 1).collect();\nquery.iter().for_each(|x| { x.go(); });\nlet p = P { x: 1, y: 2, };\nlet q = Point { x: 1.0, y: 2.0, z: 3.0 };\n}\n",
            "fn f() {\n    commands.spawn((\n        Transform::from_xyz(0.0, 0.0, 0.0),\n        Player { speed: 200.0 },\n        Visibility::default(),\n    ));\n    let total =\n        first_value_with_a_long_name + second_value_with_a_long_name + third_value_with_long_name;\n    let v: Vec<u32> = items\n        .iter()\n        .map(|x| x * 2)\n        .filter(|x| *x > 10)\n        .map(|x| x + 1)\n        .collect();\n    query.iter().for_each(|x| {\n        x.go();\n    });\n    let p = P { x: 1, y: 2 };\n    let q = Point {\n        x: 1.0,\n        y: 2.0,\n        z: 3.0,\n    };\n}\n",
        );
    }

    #[test]
    fn short_values_stay_on_one_line() {
        check(
            "fn f(x: u32) -> u32 {\nlet a = if x > 1 { 2 } else { 3 };\nlet b = if x > 1 { first_branch_value } else { second_branch_value };\nlet Some(y) = g(x) else { return 0 };\nmatch x { 0 => {} 1 => { a }, _ => b }\n}\n",
            "fn f(x: u32) -> u32 {\n    let a = if x > 1 { 2 } else { 3 };\n    let b = if x > 1 {\n        first_branch_value\n    } else {\n        second_branch_value\n    };\n    let Some(y) = g(x) else { return 0 };\n    match x {\n        0 => {}\n        1 => a,\n        _ => b,\n    }\n}\n",
        );
    }

    #[test]
    fn where_clauses_variants_and_arrays() {
        check(
            "fn largest<T>(v: &[T]) -> T where T: PartialOrd + Copy { v[0] }\nenum E { A { x: u32 }, B(u32), C }\nenum F { A { x: u32 }, B { first: u32, second: u32, third: u32, fourth: u32 } }\nconst N: [u8; 30] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30];\n",
            "fn largest<T>(v: &[T]) -> T\nwhere\n    T: PartialOrd + Copy,\n{\n    v[0]\n}\nenum E {\n    A { x: u32 },\n    B(u32),\n    C,\n}\nenum F {\n    A {\n        x: u32,\n    },\n    B {\n        first: u32,\n        second: u32,\n        third: u32,\n        fourth: u32,\n    },\n}\nconst N: [u8; 30] = [\n    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,\n    27, 28, 29, 30,\n];\n",
        );
    }

    #[test]
    fn unparsed_macro_bodies_stay_as_written() {
        // (A macro of the program's own: its arguments are only tokens.)
        check_ours(
            "macro_rules! m {\n    ($x:expr) => { $x + 1 };\n}\nfn f() { m!(a  ==  b); }\n",
            "macro_rules! m {\n    ($x:expr) => { $x + 1 };\n}\nfn f() {\n    m!(a  ==  b);\n}\n",
        );
    }

    #[test]
    fn edits_touch_only_whitespace() {
        let src = "fn f(){\nlet x=1;\n}\n";
        let mut out = src.to_owned();
        let edits = edits(src).unwrap();
        for (span, text) in edits.iter().rev() {
            out.replace_range(span.start as usize..span.end as usize, text);
        }
        assert_eq!(out, fmt(src));
        assert!(edits.iter().all(|(span, _)| {
            src[span.start as usize..span.end as usize]
                .trim()
                .is_empty()
        }));
        // Commas added and removed are edits too.
        let src = "fn f() { g(1, 2,); let p = Point { x: 1.0, y: 2.0, z: 3.0 }; }\n";
        let mut out = src.to_owned();
        for (span, text) in super::edits(src).unwrap().iter().rev() {
            out.replace_range(span.start as usize..span.end as usize, text);
        }
        assert_eq!(out, fmt(src));
        assert!(super::edits(&out).unwrap().is_empty());
    }

    #[test]
    fn syntax_errors_leave_the_file_alone() {
        assert_eq!(format("fn f( {"), Err(FormatError::Syntax));
    }

    /// A call with `?` after it is no chain: rustfmt's chain width (60)
    /// doesn't hold it to one line, the line's does.
    #[test]
    fn a_question_mark_is_no_chain_link() {
        check(
            "fn all(conn: &Connection) -> Result<()> {\n    let mut stmt = conn.prepare(\"SELECT id, title, body, tag FROM notes ORDER BY id\")?;\n    let n = stmt\n        .query_map([], note)?\n        .collect::<rusqlite::Result<Vec<_>>>()?;\n    Ok(())\n}\n",
            "fn all(conn: &Connection) -> Result<()> {\n    let mut stmt = conn.prepare(\"SELECT id, title, body, tag FROM notes ORDER BY id\")?;\n    let n = stmt\n        .query_map([], note)?\n        .collect::<rusqlite::Result<Vec<_>>>()?;\n    Ok(())\n}\n",
        );
    }

    /// `?Sized` in a bound is a prefix (`T: Show + ?Sized`), and `?` after
    /// an expression the operator (`f()?`).
    #[test]
    fn maybe_bounds_keep_their_question_mark() {
        check(
            "fn f<T: Show+?Sized, U: ?Sized>(t: &T, u: &U) -> Option<()> {\n    g(t)?;\n    None\n}\nstruct W<T: ?Sized>(Box<T>);\nfn h<T>(t: &T) where T: Clone + ?Sized { g(t); }\n",
            "fn f<T: Show + ?Sized, U: ?Sized>(t: &T, u: &U) -> Option<()> {\n    g(t)?;\n    None\n}\nstruct W<T: ?Sized>(Box<T>);\nfn h<T>(t: &T)\nwhere\n    T: Clone + ?Sized,\n{\n    g(t);\n}\n",
        );
    }
}

#[cfg(test)]
mod corpus {
    /// Every `.ox` file in the repository: formatting succeeds, is stable,
    /// and leaves files written in Rust's style nearly alone.
    #[test]
    fn repository_files() {
        let files = repository();
        assert!(files.len() > 10, "{files:?}");
        let mut changed = Vec::new();
        for path in files {
            let source = std::fs::read_to_string(&path).unwrap();
            if !crate::parse(&source).diagnostics.is_empty() {
                continue;
            }
            let once = super::format(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(
                super::format(&once).unwrap(),
                once,
                "{}: not stable",
                path.display()
            );
            // Without any indentation, it comes back the same (where
            // nothing is kept as written).
            if !source.contains("macro_rules") && !source.contains("/*") && !source.contains("! {")
            {
                let flat: String = source
                    .lines()
                    .map(|l| format!("{}\n", l.trim_start()))
                    .collect();
                let rebuilt = super::format(&flat).unwrap();
                assert_eq!(rebuilt, once, "{}: indentation not rebuilt", path.display());
            }
            let lines = once
                .lines()
                .zip(source.lines())
                .filter(|(a, b)| a != b)
                .map(|(a, b)| format!("  - {b}\n  + {a}"))
                .collect::<Vec<_>>();
            if !lines.is_empty() {
                changed.push(format!("{}:\n{}", path.display(), lines.join("\n")));
            }
        }
        if std::env::var("SHOW_FMT").is_ok() {
            println!("{}", changed.join("\n"));
        }
    }

    /// Where rustfmt is installed, our layout is rustfmt's: every file it
    /// formats comes out the same.
    #[test]
    fn same_as_rustfmt() {
        let Ok(version) = std::process::Command::new("rustfmt")
            .arg("--version")
            .output()
        else {
            eprintln!("rustfmt isn't installed; skipped");
            return;
        };
        if !version.status.success() {
            return;
        }
        let mut differ = Vec::new();
        for path in repository() {
            let source = std::fs::read_to_string(&path).unwrap();
            let Some(theirs) = rustfmt(&source) else {
                continue;
            };
            let ours = super::format(&source).unwrap();
            if ours != theirs && !only_import_order(&ours, &theirs) {
                differ.push(format!("{}:\n{}", path.display(), diff(&theirs, &ours)));
            }
        }
        assert!(
            differ.is_empty(),
            "differs from rustfmt:\n{}",
            differ.join("\n")
        );
    }

    /// rustfmt's output, or `None` where it doesn't take the file (Oxeon
    /// syntax that isn't Rust).
    pub(super) fn rustfmt(source: &str) -> Option<String> {
        use std::io::Write;
        let mut child = std::process::Command::new("rustfmt")
            .args(["--edition", "2024", "--emit", "stdout"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        child.stdin.take()?.write_all(source.as_bytes()).ok()?;
        let out = child.wait_with_output().ok()?;
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).ok())
            .flatten()
    }

    /// rustfmt also sorts `use` items, which we leave in their order.
    fn only_import_order(a: &str, b: &str) -> bool {
        fn split(s: &str) -> (Vec<&str>, Vec<&str>) {
            let (mut uses, mut rest): (Vec<&str>, Vec<&str>) =
                s.lines().partition(|l| l.trim_start().starts_with("use "));
            uses.sort();
            rest.retain(|l| !l.is_empty());
            (uses, rest)
        }
        split(a) == split(b)
    }

    /// The lines that differ, for a test failure.
    pub(super) fn diff(expected: &str, got: &str) -> String {
        let (a, b): (Vec<&str>, Vec<&str>) = (expected.lines().collect(), got.lines().collect());
        let first = a
            .iter()
            .zip(&b)
            .position(|(x, y)| x != y)
            .unwrap_or(a.len().min(b.len()));
        let from = first.saturating_sub(2);
        let show = |lines: &[&str]| {
            lines
                .iter()
                .skip(from)
                .take(12)
                .map(|l| format!("    {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        format!(
            "  line {}:\n  rustfmt:\n{}\n  ours:\n{}",
            first + 1,
            show(&a),
            show(&b)
        )
    }

    fn repository() -> Vec<std::path::PathBuf> {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut files = Vec::new();
        for dir in [
            "examples",
            "playground/templates",
            "crates/oxeon/tests/mods",
            "crates/oxeon/examples/assets/mods",
            "editors/vscode",
        ] {
            collect(&std::path::Path::new(root).join(dir), &mut files);
        }
        files.sort();
        files
    }

    fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !path.ends_with("node_modules") {
                collect(&path, out);
            } else if path.extension().is_some_and(|e| e == "ox") {
                out.push(path);
            }
        }
    }
}
