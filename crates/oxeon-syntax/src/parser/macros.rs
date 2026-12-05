//! `macro_rules!`: macros by example, expanded before parsing.
//!
//! Each call of a macro the program defines (`name!(..)`, `name![..]`,
//! `name! {..}`, or by path, `crate::name!(..)`) is matched against the
//! macro's rules in order, and replaced by the first matching rule's
//! transcription. Fragments (`$e:expr`, `$t:ty`, ...) are matched by the
//! parser itself. The result is the program's text with each call replaced
//! by its expansion ([`Expansion`]), which the compiler compiles: every
//! expression in it has a place of its own, and a place in an expansion
//! leads back to its call.
//!
//! As in Rust:
//! - a macro is used after its definition, or anywhere by path;
//! - an expression the call is used as is one expression (`2 * add!(1, 2)`
//!   is 6), and so is an `$e:expr` in the transcription;
//! - a call as a statement or an item (`name!(..);`, `name! {..}`) may
//!   expand to several.
//!
//! Unlike Rust, names aren't hygienic: a `let` in a macro's transcription
//! can be seen by the code it's given, and the other way round.

use std::collections::HashMap;
use std::rc::Rc;

use oxeon_diagnostics::{Diagnostic, Span};

use super::path::PathMode;
use super::{Parser, T};
use crate::lexer::{Token, lex_detailed};

/// How deep macros may call macros (Rust's default `recursion_limit`).
const RECURSION_LIMIT: usize = 128;

/// The most expansions one file may make, against runaway recursion that
/// stays shallow (a macro calling itself twice at each level).
const EXPANSION_LIMIT: usize = 100_000;

/// A source with its macros' calls expanded.
#[derive(Debug, Clone, PartialEq)]
pub struct Expansion {
    /// The source, each call replaced by its expansion.
    pub text: String,
    /// What's wrong with the macros and their calls, in the source.
    pub diagnostics: Vec<Diagnostic>,
    /// Each call replaced, in order: where it was in the source, and where
    /// its expansion is in [`Self::text`].
    pub calls: Vec<(Span, Span)>,
}

impl Expansion {
    /// Where `offset` in [`Self::text`] comes from in the source: the call,
    /// for a place in an expansion.
    pub fn to_source(&self, offset: u32) -> u32 {
        let mut shift: i64 = 0;
        for &(call, expanded) in &self.calls {
            if offset < expanded.start {
                break;
            }
            if offset < expanded.end {
                return call.start;
            }
            shift = i64::from(call.end) - i64::from(expanded.end);
        }
        (i64::from(offset) + shift) as u32
    }

    /// A diagnostic about [`Self::text`], placed in the source: what's in
    /// a macro's expansion, at its call. A fix of an expansion's text can't
    /// be made to the source, so it goes.
    pub fn place(&self, mut d: Diagnostic) -> Diagnostic {
        d.fixes
            .retain(|f| f.edits.iter().all(|e| !self.expanded(e.span)));
        for fix in &mut d.fixes {
            for edit in &mut fix.edits {
                edit.span = self.span_to_source(edit.span);
            }
        }
        d.span = self.span_to_source(d.span);
        for label in &mut d.labels {
            label.span = self.span_to_source(label.span);
        }
        d
    }

    /// Whether `span` (in [`Self::text`]) is in an expansion.
    pub fn expanded(&self, span: Span) -> bool {
        self.calls
            .iter()
            .any(|(_, e)| e.start <= span.start && span.start < e.end)
    }

    /// [`Self::to_source`] for a span: a span in an expansion becomes its
    /// call's.
    pub fn span_to_source(&self, span: Span) -> Span {
        for &(call, expanded) in &self.calls {
            if expanded.start <= span.start && span.end <= expanded.end && !expanded.is_empty() {
                return call;
            }
        }
        Span::new(
            self.to_source(span.start),
            self.to_source(span.end).max(self.to_source(span.start)),
        )
    }
}

/// `source` with the calls of the macros it defines (`macro_rules!`)
/// expanded, or `None` when it calls none.
pub fn expand_macros(source: &str) -> Option<Expansion> {
    if !source.contains("macro_rules") {
        return None;
    }
    let tokens = lex_detailed(source).tokens;
    let mut x = Expander {
        source,
        macros: HashMap::new(),
        diagnostics: Vec::new(),
        expansions: 0,
        replaced: Vec::new(),
    };
    // Every definition first, for calls by path before it (`crate::m!`).
    x.collect(&tokens);
    x.stream(&tokens, 0);
    if x.replaced.is_empty() && x.diagnostics.is_empty() {
        return None;
    }
    let mut text = String::with_capacity(source.len());
    let mut calls = Vec::with_capacity(x.replaced.len());
    let mut at = 0;
    for (call, expansion) in &x.replaced {
        text.push_str(&source[at..call.start as usize]);
        let start = text.len() as u32;
        text.push_str(expansion);
        calls.push((*call, Span::new(start, text.len() as u32)));
        at = call.end as usize;
    }
    text.push_str(&source[at..]);
    Some(Expansion {
        text,
        diagnostics: x.diagnostics,
        calls,
    })
}

struct Expander<'s> {
    source: &'s str,
    macros: HashMap<String, Rc<Macro>>,
    diagnostics: Vec<Diagnostic>,
    expansions: usize,
    /// The calls in the source replaced (with the `;` after one that's
    /// items), and their expansions' text, in order.
    replaced: Vec<(Span, String)>,
}

struct Macro {
    rules: Vec<Rule>,
}

struct Rule {
    matcher: Vec<Matcher>,
    transcriber: Vec<Transcriber>,
}

/// A rule's pattern.
enum Matcher {
    /// A token the call must have.
    Token(Token),
    /// A delimited group: its opening delimiter, and what's inside.
    Group(T, Vec<Matcher>),
    /// `$name:kind`.
    Fragment(String, Fragment),
    /// `$( .. ) sep op`.
    Repeat(Vec<Matcher>, Option<Token>, Repeat),
}

/// A rule's transcription.
enum Transcriber {
    Token(Token),
    /// `$name`, and where it is.
    Var(String, Span),
    /// `$( .. ) sep op`.
    Repeat(Vec<Transcriber>, Option<Token>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Repeat {
    /// `*`
    Any,
    /// `+`
    Some,
    /// `?`
    Optional,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fragment {
    Expr,
    Ty,
    Pat,
    PatParam,
    Path,
    Ident,
    Literal,
    Lifetime,
    Block,
    Stmt,
    Item,
    Tt,
    Vis,
    Meta,
}

impl Fragment {
    fn named(name: &str) -> Option<Fragment> {
        Some(match name {
            "expr" | "expr_2021" => Fragment::Expr,
            "ty" => Fragment::Ty,
            "pat" => Fragment::Pat,
            "pat_param" => Fragment::PatParam,
            "path" => Fragment::Path,
            "ident" => Fragment::Ident,
            "literal" => Fragment::Literal,
            "lifetime" => Fragment::Lifetime,
            "block" => Fragment::Block,
            "stmt" => Fragment::Stmt,
            "item" => Fragment::Item,
            "tt" => Fragment::Tt,
            "vis" => Fragment::Vis,
            "meta" => Fragment::Meta,
            _ => return None,
        })
    }
}

/// What a fragment of a rule matched.
#[derive(Clone)]
enum Binding {
    One(Vec<Token>, Fragment),
    /// One per repetition.
    Many(Vec<Binding>),
}

type Bindings = HashMap<String, Binding>;

fn is_open(kind: Option<T>) -> bool {
    matches!(kind, Some(T::OpenParen | T::OpenBracket | T::OpenBrace))
}

/// The index of the delimiter closing the group opened at `open`.
fn group_end(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        match t.kind {
            T::OpenParen | T::OpenBracket | T::OpenBrace => depth += 1,
            T::CloseParen | T::CloseBracket | T::CloseBrace => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A token made for the expansion (the parentheses around an expression),
/// at `at`, with no text of its own.
fn made(kind: T, at: u32) -> Token {
    Token {
        kind,
        span: Span::new(at, at),
    }
}

impl Expander<'_> {
    fn text(&self, t: Token) -> &str {
        t.text(self.source)
    }

    fn error(&mut self, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(message, span));
    }

    /// `macro_rules! name { .. }` at `i`: its name, the group holding its
    /// rules, and where the definition ends.
    fn definition_at(&self, tokens: &[Token], i: usize) -> Option<(Token, usize, usize)> {
        let kind = |n: usize| tokens.get(i + n).map(|t| t.kind);
        if !(tokens[i].kind == T::Ident
            && self.text(tokens[i]) == "macro_rules"
            && kind(1) == Some(T::Not)
            && kind(2) == Some(T::Ident)
            && is_open(kind(3)))
        {
            return None;
        }
        let close = group_end(tokens, i + 3)?;
        let mut end = close + 1;
        if tokens[i + 3].kind != T::OpenBrace && tokens.get(end).map(|t| t.kind) == Some(T::Semi) {
            end += 1;
        }
        Some((tokens[i + 2], close, end))
    }

    /// Defines each macro in `tokens` (not those a transcription defines).
    fn collect(&mut self, tokens: &[Token]) {
        let mut i = 0;
        while i < tokens.len() {
            match self.definition_at(tokens, i) {
                Some((name, close, end)) => {
                    self.define(name, &tokens[i + 4..close], false);
                    i = end;
                }
                None => i += 1,
            }
        }
    }

    fn define(&mut self, name: Token, body: &[Token], report: bool) {
        match self.rules(body) {
            Ok(rules) => {
                let name = self.text(name).to_owned();
                self.macros.insert(name, Rc::new(Macro { rules }));
            }
            Err((message, span)) if report => self.error(message, span),
            Err(_) => {}
        }
    }

    /// `(matcher) => {transcriber}; ...`
    fn rules(&self, body: &[Token]) -> Result<Vec<Rule>, (String, Span)> {
        let mut rules = Vec::new();
        let mut i = 0;
        while i < body.len() {
            let start = body[i];
            let bad = |what: &str| (format!("expected {what} in a macro's rules"), start.span);
            if !is_open(Some(start.kind)) {
                return Err(bad("a rule's pattern, in `(..)`"));
            }
            let close = group_end(body, i).ok_or_else(|| bad("a closed pattern"))?;
            let matcher = self.matcher(&body[i + 1..close])?;
            i = close + 1;
            if body.get(i).map(|t| t.kind) != Some(T::FatArrow) {
                return Err(bad("`=>` after a rule's pattern"));
            }
            i += 1;
            if !is_open(body.get(i).map(|t| t.kind)) {
                return Err(bad("a rule's expansion, in `{..}`"));
            }
            let close = group_end(body, i).ok_or_else(|| bad("a closed expansion"))?;
            let transcriber = self.transcriber(&body[i + 1..close])?;
            rules.push(Rule {
                matcher,
                transcriber,
            });
            i = close + 1;
            if body.get(i).map(|t| t.kind) == Some(T::Semi) {
                i += 1;
            }
        }
        if rules.is_empty() {
            let at = body.first().map_or(Span::new(0, 0), |t| t.span);
            return Err(("a macro needs at least one rule".to_owned(), at));
        }
        Ok(rules)
    }

    fn matcher(&self, tokens: &[Token]) -> Result<Vec<Matcher>, (String, Span)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let t = tokens[i];
            if t.kind == T::Dollar && i + 1 < tokens.len() {
                let next = tokens[i + 1];
                if next.kind == T::OpenParen {
                    let close = group_end(tokens, i + 1)
                        .ok_or_else(|| ("an unclosed `$(`".to_owned(), t.span))?;
                    let inner = self.matcher(&tokens[i + 2..close])?;
                    let (sep, op, end) = self.repetition(tokens, close + 1, t.span)?;
                    out.push(Matcher::Repeat(inner, sep, op));
                    i = end;
                    continue;
                }
                let name = self.text(next);
                if tokens.get(i + 2).map(|t| t.kind) == Some(T::Colon)
                    && let Some(kind) = tokens.get(i + 3)
                {
                    let fragment = Fragment::named(self.text(*kind)).ok_or_else(|| {
                        (
                            format!("invalid fragment specifier `{}`", self.text(*kind)),
                            kind.span,
                        )
                    })?;
                    out.push(Matcher::Fragment(name.to_owned(), fragment));
                    i += 4;
                    continue;
                }
                return Err((
                    format!("missing fragment specifier for `${name}`"),
                    Span::new(t.span.start, next.span.end),
                ));
            }
            if is_open(Some(t.kind)) {
                let close = group_end(tokens, i)
                    .ok_or_else(|| ("an unclosed delimiter".to_owned(), t.span))?;
                out.push(Matcher::Group(t.kind, self.matcher(&tokens[i + 1..close])?));
                i = close + 1;
                continue;
            }
            out.push(Matcher::Token(t));
            i += 1;
        }
        Ok(out)
    }

    /// The separator and `*`, `+` or `?` after a `$( .. )` at `at`, and
    /// where they end.
    fn repetition(
        &self,
        tokens: &[Token],
        at: usize,
        dollar: Span,
    ) -> Result<(Option<Token>, Repeat, usize), (String, Span)> {
        let op = |t: Option<&Token>| match t.map(|t| t.kind) {
            Some(T::Star) => Some(Repeat::Any),
            Some(T::Plus) => Some(Repeat::Some),
            Some(T::Question) => Some(Repeat::Optional),
            _ => None,
        };
        if let Some(op) = op(tokens.get(at)) {
            return Ok((None, op, at + 1));
        }
        match (tokens.get(at), op(tokens.get(at + 1))) {
            (Some(sep), Some(op)) if !is_open(Some(sep.kind)) => Ok((Some(*sep), op, at + 2)),
            _ => Err((
                "expected `*`, `+` or `?` after a repetition".to_owned(),
                dollar,
            )),
        }
    }

    fn transcriber(&self, tokens: &[Token]) -> Result<Vec<Transcriber>, (String, Span)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let t = tokens[i];
            if t.kind == T::Dollar && i + 1 < tokens.len() {
                let next = tokens[i + 1];
                if next.kind == T::OpenParen {
                    let close = group_end(tokens, i + 1)
                        .ok_or_else(|| ("an unclosed `$(`".to_owned(), t.span))?;
                    let inner = self.transcriber(&tokens[i + 2..close])?;
                    let (sep, _, end) = self.repetition(tokens, close + 1, t.span)?;
                    out.push(Transcriber::Repeat(inner, sep));
                    i = end;
                    continue;
                }
                // `$crate`: this crate, the only one macros come from.
                if next.kind == T::Crate {
                    out.push(Transcriber::Token(next));
                    i += 2;
                    continue;
                }
                if next.kind == T::Ident || self.text(next).chars().all(char::is_alphanumeric) {
                    out.push(Transcriber::Var(
                        self.text(next).to_owned(),
                        Span::new(t.span.start, next.span.end),
                    ));
                    i += 2;
                    continue;
                }
            }
            out.push(Transcriber::Token(t));
            i += 1;
        }
        Ok(out)
    }

    /// `tokens` with the calls of the macros defined so far expanded,
    /// `depth` macros deep.
    fn stream(&mut self, tokens: &[Token], depth: usize) -> Vec<Token> {
        let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
        let mut i = 0;
        while i < tokens.len() {
            // A definition: kept for the parser, and in force from here
            // (a later one shadows it, as in Rust).
            if let Some((name, close, end)) = self.definition_at(tokens, i) {
                self.define(name, &tokens[i + 4..close], true);
                out.extend_from_slice(&tokens[i..end]);
                i = end;
                continue;
            }
            let t = tokens[i];
            let call = t.kind == T::Ident
                && tokens.get(i + 1).map(|t| t.kind) == Some(T::Not)
                && is_open(tokens.get(i + 2).map(|t| t.kind))
                && self.macros.contains_key(self.text(t));
            let close = if call { group_end(tokens, i + 2) } else { None };
            let Some(close) = close else {
                out.push(t);
                i += 1;
                continue;
            };
            // A path to it (`crate::name!`) goes with the call.
            let mut from = t.span.start;
            while out.len() >= 2
                && out[out.len() - 1].kind == T::PathSep
                && matches!(
                    out[out.len() - 2].kind,
                    T::Ident | T::Crate | T::SelfValue | T::Super
                )
            {
                from = out[out.len() - 2].span.start;
                out.truncate(out.len() - 2);
            }
            let start = t.span.start;
            let span = Span::new(start, tokens[close].span.end);
            let braced = tokens[i + 2].kind == T::OpenBrace;
            let next = tokens.get(close + 1).map(|t| t.kind);
            // As a statement or an item it may be several of them; as an
            // expression (or a pattern, or a type) it's one.
            let whole = at_statement_start(&out)
                && (braced || matches!(next, None | Some(T::Semi | T::CloseBrace)));
            let name = self.text(t).to_owned();
            let mut end = close + 1;
            let Some(expanded) = self.call(&name, &tokens[i + 3..close], span, depth) else {
                // (Left as it was: the parser takes it as a call of a macro
                // it doesn't know.)
                out.extend_from_slice(&tokens[i..=close]);
                i = end;
                continue;
            };
            let at = out.len();
            if whole {
                // Items need no `;` after them (and can't have one): it goes
                // with the call, as in Rust.
                if next == Some(T::Semi) && starts_item(&expanded) {
                    end += 1;
                }
                out.extend(expanded);
            } else {
                out.push(made(T::OpenParen, start));
                out.extend(expanded);
                out.push(made(T::CloseParen, start));
            }
            if depth == 0 {
                let replaced = Span::new(from, tokens[end - 1].span.end);
                let text = self.render(&out[at..]);
                self.replaced.push((replaced, text));
            }
            i = end;
        }
        out
    }

    /// Tokens as text: each token's, a space between them.
    fn render(&self, tokens: &[Token]) -> String {
        let mut text = String::new();
        for t in tokens {
            let piece = match t.kind {
                // (Made for the expansion: no text of their own.)
                T::OpenParen if t.span.is_empty() => "(",
                T::CloseParen if t.span.is_empty() => ")",
                _ => self.text(*t),
            };
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(piece);
            // A doc comment runs to the end of its line.
            if matches!(t.kind, T::OuterDocComment | T::InnerDocComment) {
                text.push('\n');
            }
        }
        text
    }

    /// The expansion of `name!(args)` at `span`, or `None` with an error.
    fn call(&mut self, name: &str, args: &[Token], span: Span, depth: usize) -> Option<Vec<Token>> {
        if depth >= RECURSION_LIMIT || self.expansions >= EXPANSION_LIMIT {
            if !self
                .diagnostics
                .iter()
                .any(|d| d.message.starts_with("recursion limit"))
            {
                self.error(
                    format!("recursion limit reached while expanding `{name}!`"),
                    span,
                );
            }
            return None;
        }
        self.expansions += 1;
        let m = self.macros[name].clone();
        for rule in &m.rules {
            let mut bindings = Bindings::new();
            if self.matches(&rule.matcher, args, &mut bindings) != Some(args.len()) {
                continue;
            }
            let mut out = Vec::new();
            if let Err((message, at)) = self.transcribe(&rule.transcriber, &bindings, &[], &mut out)
            {
                self.error(message, at);
                return None;
            }
            return Some(self.stream(&out, depth + 1));
        }
        self.diagnostics.push(
            Diagnostic::error(format!("no rules of `{name}!` match this call"), span)
                .with_note("each rule's pattern is tried in order, and none matches the arguments"),
        );
        None
    }

    /// Matches `pats` at the start of `input`: how much of it they take.
    fn matches(&self, pats: &[Matcher], input: &[Token], b: &mut Bindings) -> Option<usize> {
        let mut pos = 0;
        for pat in pats {
            match pat {
                Matcher::Token(t) => {
                    let found = input.get(pos)?;
                    if found.kind != t.kind || self.text(*found) != self.text(*t) {
                        return None;
                    }
                    pos += 1;
                }
                Matcher::Group(open, inner) => {
                    if input.get(pos).map(|t| t.kind) != Some(*open) {
                        return None;
                    }
                    let close = group_end(input, pos)?;
                    let inside = &input[pos + 1..close];
                    if self.matches(inner, inside, b)? != inside.len() {
                        return None;
                    }
                    pos = close + 1;
                }
                Matcher::Fragment(name, kind) => {
                    let len = self.fragment(*kind, &input[pos..])?;
                    b.insert(
                        name.clone(),
                        Binding::One(input[pos..pos + len].to_vec(), *kind),
                    );
                    pos += len;
                }
                Matcher::Repeat(inner, sep, op) => {
                    let mut each: Vec<Bindings> = Vec::new();
                    let mut at = pos;
                    loop {
                        if *op == Repeat::Optional && !each.is_empty() {
                            break;
                        }
                        let mut from = at;
                        if !each.is_empty()
                            && let Some(sep) = sep
                        {
                            match input.get(from) {
                                Some(t)
                                    if t.kind == sep.kind && self.text(*t) == self.text(*sep) =>
                                {
                                    from += 1
                                }
                                _ => break,
                            }
                        }
                        let mut one = Bindings::new();
                        match self.matches(inner, &input[from..], &mut one) {
                            // (An iteration that takes nothing would repeat
                            // forever.)
                            Some(len) if len > 0 || from > at => {
                                each.push(one);
                                at = from + len;
                            }
                            _ => break,
                        }
                    }
                    if *op == Repeat::Some && each.is_empty() {
                        return None;
                    }
                    let mut names = Vec::new();
                    fragment_names(inner, &mut names);
                    for name in names {
                        let all = each
                            .iter_mut()
                            .filter_map(|one| one.remove(&name))
                            .collect();
                        b.insert(name, Binding::Many(all));
                    }
                    pos = at;
                }
            }
        }
        Some(pos)
    }

    /// How many tokens at the start of `input` a `kind` fragment takes.
    fn fragment(&self, kind: Fragment, input: &[Token]) -> Option<usize> {
        let first = input.first()?;
        let tree = |at: usize| -> Option<usize> {
            if is_open(input.get(at).map(|t| t.kind)) {
                Some(group_end(input, at)? + 1)
            } else {
                Some(at + 1)
            }
        };
        match kind {
            Fragment::Tt => {
                if matches!(first.kind, T::CloseParen | T::CloseBracket | T::CloseBrace) {
                    return None;
                }
                tree(0)
            }
            Fragment::Ident => (first.kind == T::Ident || first.kind == T::SelfValue).then_some(1),
            Fragment::Lifetime => (first.kind == T::Lifetime).then_some(1),
            Fragment::Literal => {
                let literal = |t: &Token| {
                    matches!(
                        t.kind,
                        T::Int
                            | T::Float
                            | T::Str
                            | T::ByteStr
                            | T::Char
                            | T::Byte
                            | T::True
                            | T::False
                    )
                };
                if first.kind == T::Minus {
                    input
                        .get(1)
                        .filter(|t| matches!(t.kind, T::Int | T::Float))
                        .map(|_| 2)
                } else {
                    literal(first).then_some(1)
                }
            }
            Fragment::Block => (first.kind == T::OpenBrace).then(|| tree(0)).flatten(),
            Fragment::Vis => {
                if first.kind != T::Pub {
                    return Some(0);
                }
                match input.get(1).map(|t| t.kind) {
                    Some(T::OpenParen) => tree(1),
                    _ => Some(1),
                }
            }
            Fragment::Meta => {
                let path = self.parsed(input, |p| p.path(PathMode::Type).is_some())?;
                match input.get(path).map(|t| t.kind) {
                    Some(T::Eq) => {
                        let value = self.parsed(&input[path + 1..], |p| p.expr().is_some())?;
                        Some(path + 1 + value)
                    }
                    kind if is_open(kind) => tree(path),
                    _ => Some(path),
                }
            }
            Fragment::Expr => self.parsed(input, |p| p.expr().is_some()),
            Fragment::Ty => self.parsed(input, |p| p.ty().is_some()),
            Fragment::Pat => self.parsed(input, |p| p.pat().is_some()),
            Fragment::PatParam => self.parsed(input, |p| p.pat_no_alt().is_some()),
            Fragment::Path => self.parsed(input, |p| p.path(PathMode::Type).is_some()),
            Fragment::Stmt => self.parsed(input, |p| p.stmt().is_some()),
            Fragment::Item => self.parsed(input, |p| p.item().is_some()),
        }
    }

    /// How many tokens of `input` the parser takes with `parse`, if it
    /// parses without errors.
    fn parsed(&self, input: &[Token], parse: impl FnOnce(&mut Parser) -> bool) -> Option<usize> {
        let mut p = Parser::new(self.source, input.to_vec());
        let ok = parse(&mut p) && p.diagnostics.is_empty();
        (ok && p.pos > 0).then_some(p.pos)
    }

    /// Writes `trs` with `b`'s fragments, in the repetitions `at`.
    fn transcribe(
        &self,
        trs: &[Transcriber],
        b: &Bindings,
        at: &[usize],
        out: &mut Vec<Token>,
    ) -> Result<(), (String, Span)> {
        for tr in trs {
            match tr {
                Transcriber::Token(t) => out.push(*t),
                Transcriber::Var(name, span) => {
                    let Some(mut binding) = b.get(name) else {
                        // Not a fragment: `$` and the name, as written.
                        return Err((format!("unknown macro variable `{name}`"), *span));
                    };
                    for &n in at {
                        match binding {
                            Binding::Many(each) => match each.get(n) {
                                Some(one) => binding = one,
                                None => break,
                            },
                            Binding::One(..) => break,
                        }
                    }
                    match binding {
                        Binding::One(tokens, kind) => {
                            // An expression stays one (`$a * 2` with `1 + 1`
                            // is 4).
                            let group = *kind == Fragment::Expr && tokens.len() > 1;
                            let at = tokens.first().map_or(span.start, |t| t.span.start);
                            if group {
                                out.push(made(T::OpenParen, at));
                            }
                            out.extend_from_slice(tokens);
                            if group {
                                out.push(made(T::CloseParen, at));
                            }
                        }
                        Binding::Many(_) => {
                            return Err((
                                format!("variable `{name}` is still repeating at this depth"),
                                *span,
                            ));
                        }
                    }
                }
                Transcriber::Repeat(inner, sep) => {
                    let mut names = Vec::new();
                    var_names(inner, &mut names);
                    let mut count: Option<(usize, &str)> = None;
                    for name in &names {
                        let Some(Binding::Many(each)) = repeating(b.get(name.as_str()), at) else {
                            continue;
                        };
                        match count {
                            Some((n, other)) if n != each.len() => {
                                let span = first_var_span(inner).unwrap_or(Span::new(0, 0));
                                return Err((
                                    format!(
                                        "meta-variable `{other}` repeats {n} times, but `{name}` repeats {} times",
                                        each.len()
                                    ),
                                    span,
                                ));
                            }
                            _ => count = Some((each.len(), name)),
                        }
                    }
                    let Some((n, _)) = count else {
                        let span = first_var_span(inner).unwrap_or(Span::new(0, 0));
                        return Err((
                            "attempted to repeat an expression containing no syntax variables matched as repeating at this depth".to_owned(),
                            span,
                        ));
                    };
                    for k in 0..n {
                        if k > 0
                            && let Some(sep) = sep
                        {
                            out.push(*sep);
                        }
                        let mut deeper = at.to_vec();
                        deeper.push(k);
                        self.transcribe(inner, b, &deeper, out)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// The binding `binding` is at the repetitions `at`.
fn repeating<'b>(mut binding: Option<&'b Binding>, at: &[usize]) -> Option<&'b Binding> {
    for &n in at {
        match binding? {
            Binding::Many(each) => binding = each.get(n),
            one @ Binding::One(..) => return Some(one),
        }
    }
    binding
}

fn fragment_names(pats: &[Matcher], out: &mut Vec<String>) {
    for pat in pats {
        match pat {
            Matcher::Fragment(name, _) => out.push(name.clone()),
            Matcher::Group(_, inner) | Matcher::Repeat(inner, ..) => fragment_names(inner, out),
            Matcher::Token(_) => {}
        }
    }
}

fn var_names(trs: &[Transcriber], out: &mut Vec<String>) {
    for tr in trs {
        match tr {
            Transcriber::Var(name, _) => out.push(name.clone()),
            Transcriber::Repeat(inner, _) => var_names(inner, out),
            Transcriber::Token(_) => {}
        }
    }
}

fn first_var_span(trs: &[Transcriber]) -> Option<Span> {
    trs.iter().find_map(|tr| match tr {
        Transcriber::Var(_, span) => Some(*span),
        Transcriber::Repeat(inner, _) => first_var_span(inner),
        Transcriber::Token(t) => Some(t.span),
    })
}

/// Whether `tokens` start with an item (or its attributes).
fn starts_item(tokens: &[Token]) -> bool {
    matches!(
        tokens.first().map(|t| t.kind),
        Some(
            T::Struct
                | T::Enum
                | T::Fn
                | T::Impl
                | T::Trait
                | T::Mod
                | T::Use
                | T::Const
                | T::Static
                | T::Type
                | T::Pub
                | T::Pound
                | T::Unsafe
                | T::Extern
                | T::OuterDocComment
        )
    )
}

/// Whether what follows `out` starts a statement or an item: after `;`,
/// `{`, `}`, an attribute, or at the start.
fn at_statement_start(out: &[Token]) -> bool {
    match out.last().map(|t| t.kind) {
        None | Some(T::Semi | T::OpenBrace | T::CloseBrace) => true,
        // `#[..]` or `#![..]`.
        Some(T::CloseBracket) => {
            let mut depth = 0usize;
            for (i, t) in out.iter().enumerate().rev() {
                match t.kind {
                    T::CloseBracket | T::CloseParen | T::CloseBrace => depth += 1,
                    T::OpenBracket | T::OpenParen | T::OpenBrace => {
                        depth -= 1;
                        if depth == 0 {
                            let before = i.checked_sub(1).map(|j| out[j].kind);
                            let before2 = i.checked_sub(2).map(|j| out[j].kind);
                            return before == Some(T::Pound)
                                || (before == Some(T::Not) && before2 == Some(T::Pound));
                        }
                    }
                    _ => {}
                }
            }
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(src: &str) -> String {
        let x = expand_macros(src).expect("it calls a macro");
        assert!(x.diagnostics.is_empty(), "{:?}", x.diagnostics);
        x.text
    }

    /// A call used as an expression stays one, and so does an `$e:expr`.
    #[test]
    fn expressions_stay_whole() {
        let src = "macro_rules! add { ($a:expr, $b:expr) => { $a + $b }; }\nfn f() -> i32 { 2 * add!(1 + 1, 3) }\n";
        assert!(
            expanded(src).ends_with("fn f() -> i32 { 2 * ( ( 1 + 1 ) + 3 ) }\n"),
            "{}",
            expanded(src)
        );
    }

    /// Repetitions with separators, nested, and the `;` after items.
    #[test]
    fn repetitions_and_items() {
        let src = "macro_rules! structs { ($($n:ident { $($f:ident: $t:ty),* })*) => { $(struct $n { $($f: $t),* })* }; }\nstructs!(A { x: u8 } B { y: i32, z: bool });\n";
        assert!(
            expanded(src).ends_with("\nstruct A { x : u8 } struct B { y : i32 , z : bool }\n"),
            "{}",
            expanded(src)
        );
    }

    /// Recursion, the first rule that matches, and calls in arguments.
    #[test]
    fn recursion_and_rule_order() {
        let src = "macro_rules! count { () => { 0 }; ($h:tt $($t:tt)*) => { 1 + count!($($t)*) }; }\nconst N: u32 = count!(a b c);\n";
        assert!(
            expanded(src).ends_with("const N: u32 = ( 1 + ( 1 + ( 1 + ( 0 ) ) ) );\n"),
            "{}",
            expanded(src)
        );
    }

    /// Places in the expansion lead back to the call; places after it, to
    /// where they were.
    #[test]
    fn places_lead_back_to_the_source() {
        let src = "macro_rules! two { () => { 1 + 1 }; }\nfn f() -> i32 { two!() }\nfn g() {}\n";
        let x = expand_macros(src).unwrap();
        let call = src.find("two!()").unwrap() as u32;
        let (_, expansion) = x.calls[0];
        assert_eq!(&x.text[expansion.range()], "1 + 1");
        assert_eq!(x.calls[0].0, Span::new(call, call + 6));
        assert_eq!(x.to_source(expansion.start + 2), call);
        assert_eq!(
            x.span_to_source(Span::new(expansion.start, expansion.end)),
            x.calls[0].0
        );
        let g = x.text.find("fn g").unwrap() as u32;
        assert_eq!(x.to_source(g), src.find("fn g").unwrap() as u32);
    }

    /// Without calls of its own macros, a file isn't changed.
    #[test]
    fn files_without_calls_stay() {
        assert_eq!(expand_macros("fn main() { println!(\"hi\"); }"), None);
        assert_eq!(
            expand_macros("macro_rules! unused { () => {}; }\nfn main() {}"),
            None
        );
    }

    #[test]
    fn mistakes_are_errors() {
        let errors = |src: &str| -> Vec<String> {
            expand_macros(src)
                .unwrap()
                .diagnostics
                .into_iter()
                .map(|d| d.message)
                .collect()
        };
        assert_eq!(
            errors("macro_rules! one { ($a:expr) => { $a }; }\nfn f() { one!(1, 2); }"),
            ["no rules of `one!` match this call"]
        );
        assert_eq!(
            errors("macro_rules! forever { () => { forever!() }; }\nfn f() { forever!(); }"),
            ["recursion limit reached while expanding `forever!`"]
        );
        assert_eq!(
            errors("macro_rules! bad { ($a:thing) => {}; }\nfn f() {}"),
            ["invalid fragment specifier `thing`"]
        );
    }
}
