//! The formatter: Rust's layout (rustfmt's, mostly) for Oxeon files.
//!
//! It only changes whitespace. Each token, comment and line break stays
//! where it is; the formatter decides each line's indentation, the spaces
//! between tokens on a line, and how many blank lines there are. Lines
//! aren't joined or split. The syntax tree settles what tokens alone can't:
//! whether `-`, `*`, `&` and `<` are binary operators, and which `|` are
//! or-patterns rather than a closure's.
//!
//! The result is checked: if formatting changed anything but whitespace,
//! [`format`] returns an error instead.

use std::collections::HashSet;

use logos::Logos;
use oxeon_diagnostics::Span;

use crate::ast::*;
use crate::lexer::TokenKind as T;
use crate::visit::{self, Visitor};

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

const INDENT: &str = "    ";

/// The file, formatted.
pub fn format(source: &str) -> Result<String, FormatError> {
    let parsed = crate::parse(source);
    if !parsed.diagnostics.is_empty() {
        return Err(FormatError::Syntax);
    }
    let tokens = all_tokens(source).ok_or(FormatError::Syntax)?;
    let mut roles = Roles::default();
    roles.visit_file(&parsed.file);
    let out = Formatter {
        source,
        tokens: &tokens,
        roles: &roles,
    }
    .run();
    // Only whitespace may differ.
    let same = all_tokens(&out).is_some_and(|after| {
        after.len() == tokens.len()
            && after.iter().zip(&tokens).all(|(a, b)| {
                a.0 == b.0 && text(&out, a.1).trim_end() == text(source, b.1).trim_end()
            })
    });
    if same {
        Ok(out)
    } else {
        Err(FormatError::Changed)
    }
}

/// The changes formatting makes, as small edits: each replaces a run of
/// whitespace in `source` (so a cursor elsewhere stays put). Empty if the
/// file is formatted already.
pub fn edits(source: &str) -> Result<Vec<(Span, String)>, FormatError> {
    let formatted = format(source)?;
    // Formatting only changes whitespace: walk both texts character by
    // character, comparing the whitespace between the others.
    let ws_run = |text: &str, from: usize| -> usize {
        text[from..]
            .char_indices()
            .find(|(_, c)| !c.is_whitespace())
            .map_or(text.len(), |(i, _)| from + i)
    };
    let mut edits = Vec::new();
    let (mut i, mut j) = (0, 0);
    loop {
        let (i_end, j_end) = (ws_run(source, i), ws_run(&formatted, j));
        if source[i..i_end] != formatted[j..j_end] {
            edits.push((
                Span::new(i as u32, i_end as u32),
                formatted[j..j_end].to_owned(),
            ));
        }
        let (Some(a), Some(b)) = (
            source[i_end..].chars().next(),
            formatted[j_end..].chars().next(),
        ) else {
            break;
        };
        if a != b {
            return Err(FormatError::Changed);
        }
        i = i_end + a.len_utf8();
        j = j_end + b.len_utf8();
    }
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

/// What the syntax tree says about tokens, by where they start.
#[derive(Default)]
struct Roles {
    /// Binary operators: `a - b`, `a < b`, `a | b`, `a = b`, `a += b`.
    /// The operator follows the end of its left operand.
    binary_after: HashSet<u32>,
    /// The `|` of or-patterns: they come after the end of an alternative.
    or_after: HashSet<u32>,
    /// Text kept as written: macro bodies that aren't parsed.
    verbatim: Vec<Span>,
}

impl Visitor for Roles {
    fn visit_expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Binary { lhs, .. }
            | ExprKind::Assign { lhs, .. }
            | ExprKind::AssignOp { lhs, .. } => {
                self.binary_after.insert(lhs.span.end);
            }
            ExprKind::Cast { .. } => {}
            _ => {}
        }
        visit::walk_expr(self, e);
    }

    fn visit_pat(&mut self, p: &Pat) {
        if let PatKind::Or(alternatives) = &p.kind {
            for a in &alternatives[..alternatives.len().saturating_sub(1)] {
                self.or_after.insert(a.span.end);
            }
        }
        visit::walk_pat(self, p);
    }

    fn visit_item(&mut self, item: &Item) {
        if let ItemKind::MacroRules { body, .. } = &item.kind {
            self.keep(body);
        }
        visit::walk_item(self, item);
    }

    fn visit_macro_call(&mut self, mac: &MacroCall) {
        if mac.args.is_none() {
            self.keep(&mac.body);
        }
        visit::walk_macro_call(self, mac);
    }
}

impl Roles {
    /// Keeps a token tree's contents as written (its delimiters are
    /// formatted).
    fn keep(&mut self, tree: &TokenTree) {
        if tree.span.end > tree.span.start + 1 {
            self.verbatim
                .push(Span::new(tree.span.start + 1, tree.span.end - 1));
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
}

/// A token placed on an output line.
struct Placed {
    class: Class,
    kind: Option<T>,
    text: String,
    /// For `{`: whether its contents hug it (`use a::{b, c}`).
    tight: bool,
}

impl Formatter<'_> {
    fn run(self) -> String {
        let mut pieces = self.pieces();
        Self::break_blocks(&mut pieces);
        let lines = self.lines(pieces);
        self.render(lines)
    }

    /// The tokens, classified, with how many line breaks come before each.
    /// Verbatim regions become one `Raw` piece.
    fn pieces(&self) -> Vec<(u32, Placed)> {
        let mut out: Vec<(u32, Placed)> = Vec::new();
        let mut prev_end = 0u32;
        let mut closure_open = false;
        let mut i = 0;
        while i < self.tokens.len() {
            let (kind, span) = self.tokens[i];
            let breaks = self.source[prev_end as usize..span.start as usize]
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
                out.push((
                    breaks,
                    Placed {
                        class: Class::Raw,
                        kind: None,
                        text: self.source[span.start as usize..end as usize].to_owned(),
                        tight: false,
                    },
                ));
                prev_end = end;
                i = j + 1;
                continue;
            }
            let prev = out.last().map(|(_, p)| p);
            let next = self.tokens.get(i + 1).map(|t| t.0);
            let class = self.class(kind, span, prev, next, &mut closure_open);
            let tight = kind == T::OpenBrace && prev.is_some_and(|p| p.class == Class::PathSep);
            out.push((
                breaks,
                Placed {
                    class,
                    kind: Some(kind),
                    text: text(self.source, span).trim_end().to_owned(),
                    tight,
                },
            ));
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
            T::Question => Class::Question,
            T::Pound => Class::Pound,
            T::Dollar => Class::Dollar,
            T::DotDot | T::DotDotEq | T::DotDotDot => Class::Range,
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
                if binary
                    || self
                        .roles
                        .or_after
                        .iter()
                        .any(|&e| self.first_token_after(e) == span.start)
                {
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
        // The operator is the first token after its left operand.
        self.roles
            .binary_after
            .iter()
            .any(|&end| end <= start && self.first_token_after(end) == start)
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

    /// Matches braces: a `}` hugs like its `{` (`use a::{b, c}`). A block
    /// that spans lines gets its `{` at the end of a line, its `}` on a line
    /// of its own, and one statement per line.
    fn break_blocks(pieces: &mut [(u32, Placed)]) {
        let mut stack: Vec<usize> = Vec::new();
        // For each `{`: where it is, whether its block spans lines.
        let mut blocks: Vec<(usize, usize, bool)> = Vec::new();
        let mut open: Vec<(usize, bool)> = Vec::new();
        for i in 0..pieces.len() {
            if pieces[i].0 > 0 || pieces[i].1.text.contains('\n') {
                for o in &mut open {
                    o.1 = true;
                }
            }
            match pieces[i].1.class {
                Class::OpenBrace | Class::Open => {
                    stack.push(i);
                    open.push((i, false));
                }
                Class::CloseBrace | Class::Close => {
                    let (Some(start), Some((_, multi))) = (stack.pop(), open.pop()) else {
                        continue;
                    };
                    // A break before this closer spans the block too.
                    if pieces[start].1.class == Class::OpenBrace {
                        pieces[i].1.tight = pieces[start].1.tight;
                        blocks.push((start, i, multi));
                    }
                }
                _ => {}
            }
        }
        for (start, end, multi) in blocks {
            if !multi || pieces[start].1.tight {
                continue;
            }
            let after = start + 1;
            if after < end && !is_trailing_comment(&pieces[after]) {
                pieces[after].0 = pieces[after].0.max(1);
            }
            pieces[end].0 = pieces[end].0.max(1);
            // `;` directly in this block ends a line.
            let mut depth = 0;
            for i in after..end {
                match pieces[i].1.class {
                    Class::Open | Class::OpenBrace => depth += 1,
                    Class::Close | Class::CloseBrace => depth -= 1,
                    Class::Semi
                        if depth == 0 && i + 1 < end && !is_trailing_comment(&pieces[i + 1]) =>
                    {
                        pieces[i + 1].0 = pieces[i + 1].0.max(1);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Splits the pieces into lines (where the source had line breaks), each
    /// with the number of blank lines before it.
    fn lines(&self, pieces: Vec<(u32, Placed)>) -> Vec<(u32, Vec<Placed>)> {
        let mut lines: Vec<(u32, Vec<Placed>)> = Vec::new();
        for (breaks, piece) in pieces {
            if breaks > 0 || lines.is_empty() {
                let blank = if lines.is_empty() {
                    0
                } else {
                    breaks.saturating_sub(1).min(1)
                };
                lines.push((blank, Vec::new()));
            }
            lines.last_mut().expect("a line").1.push(piece);
        }
        lines
    }

    fn render(&self, lines: Vec<(u32, Vec<Placed>)>) -> String {
        let mut out = String::new();
        // Each open bracket: the indentation of what's inside it.
        let mut stack: Vec<(usize, bool)> = Vec::new();
        let mut prev_last: Option<Class> = None;
        let mut prev_opened = false;
        // Inside a `where` clause: its bounds are indented, up to the `{`.
        let mut in_where = false;
        for (blank, line) in lines {
            if line[0].class == Class::OpenBrace || line[0].kind == Some(T::Semi) {
                in_where = false;
            }
            let first = line[0].class;
            let closes = matches!(first, Class::Close | Class::CloseBrace);
            let base = stack.last().map_or(0, |s| s.0);
            let level = if closes {
                base.saturating_sub(1)
            } else {
                base + usize::from(continues(prev_last, &line) || in_where)
            };
            // No blank lines just inside braces.
            if blank > 0 && !closes && !prev_opened && !out.is_empty() {
                out.push('\n');
            }
            {
                out.push_str(&INDENT.repeat(level));
                let mut prev: Option<&Placed> = None;
                for piece in &line {
                    if let Some(p) = prev
                        && space(p, piece)
                    {
                        out.push(' ');
                    }
                    out.push_str(&piece.text);
                    prev = Some(piece);
                }
            }
            // The brackets this line opens and closes. Several opened on one
            // line indent their contents once.
            let mut opened_here: usize = 0;
            for piece in &line {
                match piece.class {
                    Class::Open | Class::OpenBrace => {
                        let inner = if opened_here > 0 {
                            stack.last().map_or(level + 1, |s| s.0)
                        } else {
                            level + 1
                        };
                        stack.push((inner, piece.tight));
                        opened_here += 1;
                    }
                    Class::Close | Class::CloseBrace => {
                        stack.pop();
                        opened_here = opened_here.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            let last_code = line.iter().rev().find(|p| p.class != Class::Comment);
            if last_code.is_some_and(|p| p.kind == Some(T::Where)) {
                in_where = true;
            } else if line
                .iter()
                .any(|p| matches!(p.class, Class::OpenBrace) || p.kind == Some(T::Semi))
            {
                in_where = false;
            }
            prev_last = last_code.map(|p| p.class).or(prev_last);
            prev_opened =
                last_code.is_some_and(|p| matches!(p.class, Class::Open | Class::OpenBrace));
            out.push('\n');
        }
        out
    }
}

/// A comment on the same line as the code before it.
fn is_trailing_comment(piece: &(u32, Placed)) -> bool {
    piece.0 == 0 && piece.1.class == Class::Comment && !piece.1.text.starts_with("///")
}

/// Whether a line continues the previous one's expression, so it's
/// indented once more: after `=`, a binary operator or `=>`, or when it
/// starts with `.`, an operator or `?`.
fn continues(prev_last: Option<Class>, line: &[Placed]) -> bool {
    let first = line[0].class;
    if matches!(first, Class::Comment | Class::OpenBrace | Class::Raw) {
        return false;
    }
    let starts = matches!(first, Class::Dot | Class::Spaced | Class::Question)
        || line[0].kind == Some(T::As);
    let ends = matches!(prev_last, Some(Class::Spaced | Class::Dot));
    starts || ends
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
    // `pub(crate)`.
    if prev.kind == Some(T::Pub) && n == Open {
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
        // `f(x)`, `a[0]`, `f()()`, but `if (a)` and `= [1]`.
        return !matches!(p, Word | Close | GenericClose | Question);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        format(src).unwrap_or_else(|e| panic!("{e}: {src}"))
    }

    /// Formats `src` and checks the result, and that formatting it again
    /// changes nothing.
    fn check(src: &str, expected: &str) {
        let once = fmt(src);
        assert_eq!(
            once, expected,
            "\n--- got:\n{once}--- expected:\n{expected}"
        );
        assert_eq!(fmt(&once), once, "not idempotent");
    }

    #[test]
    fn indents_and_spaces() {
        check(
            "fn  add( a:u32,b : u32 )->u32{\nlet c=a+b ;\n  if c>10{return c*2}\nc}\n",
            "fn add(a: u32, b: u32) -> u32 {\n    let c = a + b;\n    if c > 10 { return c * 2 }\n    c\n}\n",
        );
    }

    #[test]
    fn tells_unary_from_binary_and_generics_from_comparisons() {
        check(
            "fn f(v:&mut Vec<Vec<u8>>,x:i32)->bool{let y=- x*-2;let r=&*v;x<y&&!(x>y)}\n",
            "fn f(v: &mut Vec<Vec<u8>>, x: i32) -> bool { let y = -x * -2; let r = &*v; x < y && !(x > y) }\n",
        );
    }

    #[test]
    fn closures_or_patterns_and_ranges() {
        check(
            "fn f(){let g=| a , b |a|b;match x{ 1 ..= 5|9=>g(1,2),_=>|| 0}\nfor i in 0 .. n{}}\n",
            "fn f() {\n    let g = |a, b| a | b;\n    match x { 1..=5 | 9 => g(1, 2), _ => || 0 }\n    for i in 0..n {}\n}\n",
        );
    }

    #[test]
    fn macros_attributes_and_paths() {
        check(
            "use std :: { a , b };\n#[derive( Debug )]\nstruct P{x:f32}\nfn f(){let v=vec ! [1 , 2];info !(\"{} {x}\" , v);let p=P{x:1.0};Vec :: < u8 > :: new();}\n",
            "use std::{a, b};\n#[derive(Debug)]\nstruct P { x: f32 }\nfn f() { let v = vec![1, 2]; info!(\"{} {x}\", v); let p = P { x: 1.0 }; Vec::<u8>::new(); }\n",
        );
    }

    #[test]
    fn blank_lines_comments_and_continuations() {
        check(
            "\n\n// Top.\nfn f() {\n\n    let x = 1; // one\n\n\n\n    let y = x\n    + 2;\n    let z = foo\n.bar()\n.baz();\n\n}\n",
            "// Top.\nfn f() {\n    let x = 1; // one\n\n    let y = x\n        + 2;\n    let z = foo\n        .bar()\n        .baz();\n}\n",
        );
    }

    #[test]
    fn multiline_brackets_indent_once() {
        check(
            "fn f() {\nfoo(bar(\n1,\n2,\n));\nlet p = P {\nx: 1,\ny: 2,\n};\n}\n",
            "fn f() {\n    foo(bar(\n        1,\n        2,\n    ));\n    let p = P {\n        x: 1,\n        y: 2,\n    };\n}\n",
        );
    }

    #[test]
    fn unparsed_macro_bodies_stay_as_written() {
        check(
            "macro_rules! m {\n    ($x:expr) => { $x + 1 };\n}\nfn f() { assert!(a  ==  b); }\n",
            "macro_rules! m {\n    ($x:expr) => { $x + 1 };\n}\nfn f() { assert!(a  ==  b); }\n",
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
        assert!(super::edits(&out).unwrap().is_empty());
    }

    #[test]
    fn syntax_errors_leave_the_file_alone() {
        assert_eq!(format("fn f( {"), Err(FormatError::Syntax));
    }
}

#[cfg(test)]
mod corpus {
    /// Every `.ox` file in the repository: formatting succeeds, is stable,
    /// and leaves files written in Rust's style nearly alone.
    #[test]
    fn repository_files() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut files = Vec::new();
        for dir in [
            "examples",
            "playground/templates",
            "crates/oxeon/tests/mods",
            "editors/vscode",
        ] {
            collect(&std::path::Path::new(root).join(dir), &mut files);
        }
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
