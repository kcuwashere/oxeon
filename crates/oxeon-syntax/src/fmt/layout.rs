//! Layout: where lines break and how they're indented.
//!
//! The tokens are grouped by their brackets into a tree, and each group is
//! laid out the way rustfmt would: on one line when it fits (and is within
//! rustfmt's width limits for that kind of list), else broken, one item per
//! line with a trailing comma. Blocks, item bodies and `match` arms always
//! break. Long expressions break at their lowest-precedence operators,
//! before each `.` of a method chain, or after `=`; a call's last argument
//! can overflow (`spawn((`, `map(|x| {`).
//!
//! Every layout prints every token, so the text keeps its meaning; only
//! commas move (trailing commas are added and removed the way rustfmt
//! does).

mod flat;
mod vertical;
mod wrap;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::{Class, Placed, Roles, space};
use crate::lexer::TokenKind as T;

const MAX_WIDTH: usize = 100;
const FN_CALL_WIDTH: usize = 60;
const STRUCT_LIT_WIDTH: usize = 18;
const STRUCT_VARIANT_WIDTH: usize = 35;
const ARRAY_WIDTH: usize = 60;
const CHAIN_WIDTH: usize = 60;
/// For `if .. else ..` values and `let .. else` statements on one line.
pub(super) const SINGLE_LINE_WIDTH: usize = 50;
/// Arrays of items this short fill lines instead of taking one each.
const SHORT_ARRAY_ITEM: usize = 10;
const INDENT: usize = 4;

/// What a bracketed group holds, which decides how it's laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Statements: always one per line.
    Block,
    /// Items, in a file, `impl`, `trait` or `mod`.
    Items,
    /// `match` arms.
    Arms,
    /// A struct's fields or an enum's variants.
    Fields,
    /// A struct literal or pattern: `P { x: 1 }`.
    StructLit,
    /// An enum variant's fields: `V { a: u32 }`.
    Variant,
    /// `use a::{b, c}`.
    Use,
    /// Call arguments, tuples, macro arguments.
    Args,
    /// A function's parameters.
    Params,
    Array,
    /// `(expr)`
    Paren,
    /// `a[i]`
    Index,
    /// `#[..]`: never broken.
    Attr,
    /// A macro body that isn't parsed: kept as written.
    Verbatim,
}

impl Kind {
    fn is_block(self) -> bool {
        matches!(self, Kind::Block | Kind::Items | Kind::Arms | Kind::Fields)
    }

    /// Elements are split where the syntax tree says they end, not at
    /// commas.
    fn by_ends(self) -> bool {
        matches!(self, Kind::Block | Kind::Items | Kind::Arms)
    }

    fn keeps_blank_lines(self) -> bool {
        matches!(self, Kind::Block | Kind::Items | Kind::Arms | Kind::Fields)
    }

    /// The widest the items may be, together, on one line.
    fn limit(self) -> usize {
        match self {
            Kind::Args => FN_CALL_WIDTH,
            Kind::Array => ARRAY_WIDTH,
            Kind::StructLit => STRUCT_LIT_WIDTH,
            Kind::Variant => STRUCT_VARIANT_WIDTH,
            _ => MAX_WIDTH,
        }
    }
}

enum Node {
    Tok(usize),
    Group(Group),
    /// Nodes that may share one line only within a width: an `if .. else
    /// ..` value, a `let .. else`.
    Seq(Vec<Node>, usize),
}

struct Group {
    open: usize,
    close: usize,
    kind: Kind,
    /// A tuple: with one item, its comma stays.
    tuple: bool,
    /// A macro's `(..)` arguments: a trailing comma only if written.
    macro_args: bool,
    /// A format-like macro's arguments: how many come before the format
    /// string.
    format_args: Option<usize>,
    children: Vec<Node>,
}

/// Where a piece of text goes: the indentation of its line (where its
/// blocks close), the column it starts at, and how much must follow it on
/// its last line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Shape {
    indent: usize,
    col: usize,
    tail: usize,
}

impl Shape {
    fn line(indent: usize, tail: usize) -> Self {
        Shape {
            indent,
            col: indent,
            tail,
        }
    }
}

/// A group's items: the comments around them, and their separators.
#[derive(Default)]
struct Elems {
    items: Vec<Elem>,
    /// Comments after the last item.
    end: Vec<usize>,
}

/// One item, as indexes into its group's children.
struct Elem {
    leading: Vec<usize>,
    body: Range<usize>,
    trailing: Option<usize>,
    /// A blank line before it.
    blank: bool,
    /// Followed by its separator in the source.
    sep: bool,
}

struct Layout<'a> {
    source: &'a str,
    toks: Vec<Placed>,
    roles: &'a Roles,
    /// Tokens that open a function's parameters.
    params: HashSet<usize>,
    flat_cache: RefCell<HashMap<usize, Option<String>>>,
    run_cache: RefCell<HashMap<(usize, usize, Shape), String>>,
    /// Where the tokens left out start: the braces of `=> { x }` arms
    /// printed as `=> x,`.
    removed: RefCell<HashSet<u32>>,
}

/// Lays out the file; `None` if its brackets don't balance.
/// Lays out the file; `None` if its brackets don't balance. Also returns
/// where the tokens it left out start.
pub(super) fn format(
    source: &str,
    mut toks: Vec<Placed>,
    roles: &Roles,
) -> Option<(String, HashSet<u32>)> {
    // A `}` hugs like its `{` (`use a::{b, c}`).
    let mut stack = Vec::new();
    for i in 0..toks.len() {
        match toks[i].class {
            Class::Open | Class::OpenBrace => stack.push(i),
            Class::Close | Class::CloseBrace => {
                let open = stack.pop()?;
                toks[i].tight = toks[open].tight;
            }
            _ => {}
        }
    }
    let mut layout = Layout {
        source,
        toks,
        roles,
        params: HashSet::new(),
        flat_cache: RefCell::default(),
        run_cache: RefCell::default(),
        removed: RefCell::default(),
    };
    layout.params = layout.find_params();
    let mut i = 0;
    let root = layout.build(&mut i)?;
    if i != layout.toks.len() {
        return None;
    }
    let elems = layout.elements(&root, Kind::Items);
    let body = layout.vertical(&root, Kind::Items, &elems, 0);
    let text = if body.is_empty() { body } else { body + "\n" };
    Some((text, layout.removed.take()))
}

fn width(s: &str) -> usize {
    s.chars().count()
}

fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or("")
}

fn last_line(s: &str) -> &str {
    s.rsplit('\n').next().unwrap_or("")
}

fn lines(s: &str) -> usize {
    s.matches('\n').count() + 1
}

/// The column after `s`, printed from `col`.
fn end_col(col: usize, s: &str) -> usize {
    if s.contains('\n') {
        width(last_line(s))
    } else {
        col + width(s)
    }
}

/// Whether `s`, printed at `shape`, stays within the width.
fn fits(s: &str, shape: Shape) -> bool {
    let mut parts = s.split('\n');
    let first = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    let Some((last, middle)) = rest.split_last() else {
        return shape.col + width(first) + shape.tail <= MAX_WIDTH;
    };
    shape.col + width(first) <= MAX_WIDTH
        && middle.iter().all(|l| width(l) <= MAX_WIDTH)
        && width(last) + shape.tail <= MAX_WIDTH
}

fn pad(indent: usize) -> String {
    " ".repeat(indent)
}

/// rustfmt's `prefer_next_line`: an expression after `=` goes on the next
/// line when it's shorter there.
fn prefer_next_line(same: &str, next: &str) -> bool {
    let ends = |s: &str, c: char| first_line(s).ends_with(c);
    !next.contains('\n')
        || lines(same) > lines(next) + 1
        || ['(', '{', '[']
            .iter()
            .any(|&c| ends(same, c) && !ends(next, c))
}

/// The binding strength of a binary operator.
fn precedence(kind: T) -> u8 {
    match kind {
        T::OrOr => 1,
        T::AndAnd => 2,
        T::EqEq | T::Ne | T::Lt | T::Gt | T::Le | T::Ge => 3,
        T::Or => 4,
        T::Caret => 5,
        T::And => 6,
        T::Shl | T::Shr => 7,
        T::Plus | T::Minus => 8,
        _ => 9,
    }
}

fn is_assign(kind: T) -> bool {
    matches!(
        kind,
        T::Eq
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
    )
}

impl Layout<'_> {
    // ---- The tree ----

    fn build(&self, i: &mut usize) -> Option<Vec<Node>> {
        let mut out = Vec::new();
        while let Some(t) = self.toks.get(*i) {
            match t.class {
                Class::Close | Class::CloseBrace => break,
                Class::Open | Class::OpenBrace => {
                    let open = *i;
                    *i += 1;
                    let children = self.build(i)?;
                    let close = *i;
                    if !matches!(
                        self.toks.get(close)?.class,
                        Class::Close | Class::CloseBrace
                    ) {
                        return None;
                    }
                    *i += 1;
                    out.push(Node::Group(self.group_of(open, close, children)));
                }
                _ => {
                    out.push(Node::Tok(*i));
                    *i += 1;
                }
            }
        }
        Some(self.wrap_inline(out))
    }

    fn group_of(&self, open: usize, close: usize, children: Vec<Node>) -> Group {
        let close_at = self.toks[close].span.start;
        let raw = children
            .iter()
            .any(|c| matches!(c, Node::Tok(t) if self.toks[*t].class == Class::Raw));
        let after_pound = open > 0
            && (self.toks[open - 1].kind == Some(T::Pound)
                || (self.toks[open - 1].kind == Some(T::Not)
                    && open > 1
                    && self.toks[open - 2].kind == Some(T::Pound)));
        let kind = if raw {
            Kind::Verbatim
        } else if self.toks[open].kind == Some(T::OpenBracket) && after_pound {
            Kind::Attr
        } else if let Some(&kind) = self.roles.groups.get(&close_at) {
            kind
        } else {
            match self.toks[open].kind {
                Some(T::OpenBracket) => Kind::Array,
                Some(T::OpenParen) if self.params.contains(&open) => Kind::Params,
                Some(T::OpenParen) => Kind::Args,
                _ => Kind::Block,
            }
        };
        Group {
            open,
            close,
            kind,
            tuple: self.roles.tuples.contains(&close_at),
            macro_args: self.roles.macro_args.contains(&close_at)
                || self.roles.in_macro_args(close_at),
            format_args: self.roles.format_macros.get(&close_at).copied(),
            children,
        }
    }

    /// Wraps the runs that may share a line only within a width.
    fn wrap_inline(&self, nodes: Vec<Node>) -> Vec<Node> {
        if self.roles.inline.is_empty() {
            return nodes;
        }
        let mut nodes: Vec<Option<Node>> = nodes.into_iter().map(Some).collect();
        let mut out = Vec::with_capacity(nodes.len());
        let mut k = 0;
        while k < nodes.len() {
            if let Some(Node::Tok(t)) = &nodes[k]
                && let Some(&(end, limit)) = self.roles.inline.get(&self.toks[*t].span.start)
                && let Some(j) = (k + 1..nodes.len())
                    .find(|&j| nodes[j].as_ref().is_some_and(|n| self.node_end(n) == end))
            {
                let run = nodes[k..=j].iter_mut().filter_map(Option::take).collect();
                out.push(Node::Seq(run, limit));
                k = j + 1;
                continue;
            }
            out.extend(nodes[k].take());
            k += 1;
        }
        out
    }

    fn find_params(&self) -> HashSet<usize> {
        let mut out = HashSet::new();
        for &name_end in &self.roles.fn_names {
            let mut k = self.toks.partition_point(|t| t.span.start < name_end);
            if self
                .toks
                .get(k)
                .is_some_and(|t| t.class == Class::GenericOpen)
            {
                let mut depth = 0;
                while k < self.toks.len() {
                    depth = self.depth_step(k, depth);
                    k += 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            if self
                .toks
                .get(k)
                .is_some_and(|t| t.kind == Some(T::OpenParen))
            {
                out.insert(k);
            }
        }
        out
    }

    // ---- Nodes ----

    fn first_tok(&self, node: &Node) -> usize {
        match node {
            Node::Tok(t) => *t,
            Node::Group(g) => g.open,
            Node::Seq(nodes, _) => self.first_tok(&nodes[0]),
        }
    }

    fn last_tok(&self, node: &Node) -> usize {
        match node {
            Node::Tok(t) => *t,
            Node::Group(g) => g.close,
            Node::Seq(nodes, _) => self.last_tok(nodes.last().expect("a run has nodes")),
        }
    }

    fn node_end(&self, node: &Node) -> u32 {
        self.toks[self.last_tok(node)].span.end
    }

    fn tok_kind(&self, node: &Node) -> Option<T> {
        match node {
            Node::Tok(t) => self.toks[*t].kind,
            _ => None,
        }
    }

    fn is_tok(&self, node: &Node, kind: T) -> bool {
        self.tok_kind(node) == Some(kind)
    }

    fn class(&self, node: &Node) -> Option<Class> {
        match node {
            Node::Tok(t) => Some(self.toks[*t].class),
            _ => None,
        }
    }

    fn is_comment(&self, node: &Node) -> bool {
        self.class(node) == Some(Class::Comment)
    }

    /// A comment that runs to the end of its line.
    fn is_line_comment(&self, t: usize) -> bool {
        matches!(
            self.toks[t].kind,
            Some(T::LineComment | T::OuterDocComment | T::InnerDocComment)
        )
    }

    fn block_group<'n>(&self, node: &'n Node) -> Option<&'n Group> {
        match node {
            Node::Group(g) if g.kind.is_block() => Some(g),
            _ => None,
        }
    }

    /// The depth of closure parameters and generic arguments after token
    /// `t`: commas and operators inside those don't split anything.
    fn depth_step(&self, t: usize, depth: i32) -> i32 {
        let p = &self.toks[t];
        let step = match (p.class, p.kind) {
            (Class::ClosureOpen, _) => 1,
            (Class::ClosureClose, _) => -1,
            (Class::GenericOpen, Some(T::Shl)) => 2,
            (Class::GenericOpen, _) => 1,
            (Class::GenericClose, Some(T::Shr)) => -2,
            (Class::GenericClose, _) => -1,
            _ => 0,
        };
        (depth + step).max(0)
    }

    /// For each node, whether it's outside closure parameters and generic
    /// arguments.
    fn top_level(&self, nodes: &[&Node]) -> Vec<bool> {
        let mut depth = 0;
        nodes
            .iter()
            .map(|n| match n {
                Node::Tok(t) => {
                    let after = self.depth_step(*t, depth);
                    let closes = matches!(
                        self.toks[*t].class,
                        Class::ClosureClose | Class::GenericClose
                    );
                    let top = if closes { after == 0 } else { depth == 0 };
                    depth = after;
                    top
                }
                _ => depth == 0,
            })
            .collect()
    }

    /// Where a method chain's piece ends, for its width.
    fn is_chain_sep(&self, node: &Node) -> bool {
        matches!(
            self.class(node),
            Some(
                Class::Spaced
                    | Class::Keyword
                    | Class::Range
                    | Class::ClosureClose
                    | Class::EmptyClosure
                    | Class::Comma
                    | Class::Semi
                    | Class::Colon
            )
        )
    }

    /// Whether `node` starts an `if` or a `match`.
    fn is_control(&self, node: Option<&Node>) -> bool {
        node.and_then(|n| self.toks[self.first_tok(n)].kind)
            .is_some_and(|k| matches!(k, T::If | T::Match))
    }

    fn is_or_bar(&self, node: &Node) -> bool {
        matches!(node, Node::Tok(t) if self.toks[*t].or_bar)
    }

    fn is_binary(&self, node: &Node) -> bool {
        matches!(node, Node::Tok(t) if self.toks[*t].binary && !self.toks[*t].kind.is_some_and(is_assign))
    }

    fn text(&self, t: usize) -> &str {
        &self.toks[t].text
    }

    // ---- Items ----
}
