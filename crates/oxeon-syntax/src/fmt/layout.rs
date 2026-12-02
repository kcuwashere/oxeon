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
            macro_args: self.roles.macro_args.contains(&close_at),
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

    fn is_binary(&self, node: &Node) -> bool {
        matches!(node, Node::Tok(t) if self.toks[*t].binary && !self.toks[*t].kind.is_some_and(is_assign))
    }

    fn text(&self, t: usize) -> &str {
        &self.toks[t].text
    }

    // ---- Items ----

    fn elements(&self, children: &[Node], kind: Kind) -> Elems {
        let by_ends = kind.by_ends();
        let mut out = Elems::default();
        let mut leading = Vec::new();
        let mut start: Option<usize> = None;
        let mut blank = false;
        let mut depth = 0;
        let mut just_closed = false;
        let mut i = 0;
        while i < children.len() {
            let node = &children[i];
            // `/* x */ item` on one line: the comment belongs to the item.
            let inline = !by_ends
                && self.is_tok(node, T::BlockComment)
                && children
                    .get(i + 1)
                    .is_some_and(|n| !self.is_comment(n) && self.toks[self.first_tok(n)].nl == 0);
            if self.is_comment(node) && !inline {
                if start.is_none() {
                    let nl = self.toks[self.first_tok(node)].nl;
                    if nl == 0
                        && just_closed
                        && let Some(last) = out.items.last_mut()
                        && last.trailing.is_none()
                    {
                        last.trailing = Some(i);
                    } else {
                        if leading.is_empty() {
                            blank = nl >= 2;
                        }
                        leading.push(i);
                    }
                }
                just_closed = false;
                i += 1;
                continue;
            }
            just_closed = false;
            if start.is_none() {
                start = Some(i);
                if leading.is_empty() {
                    blank = self.toks[self.first_tok(node)].nl >= 2;
                }
            }
            if let Node::Tok(t) = node {
                depth = self.depth_step(*t, depth);
            }
            let closes = if by_ends {
                self.roles.ends.contains(&self.node_end(node))
            } else {
                depth == 0 && self.is_tok(node, T::Comma)
            };
            if closes {
                let s = start.take().expect("an item started");
                let mut end = if by_ends { i + 1 } else { i };
                let mut next = i + 1;
                if by_ends {
                    if kind == Kind::Arms && self.is_tok(&children[i], T::Comma) {
                        end -= 1;
                    } else if let Some(n) = children.get(next) {
                        if kind == Kind::Arms && self.is_tok(n, T::Comma) {
                            next += 1;
                        } else if kind != Kind::Arms
                            && self.is_tok(n, T::Semi)
                            && !self.roles.ends.contains(&self.node_end(n))
                        {
                            end = next + 1;
                            next += 1;
                        }
                    }
                }
                let elem = Elem {
                    leading: std::mem::take(&mut leading),
                    body: s..end,
                    trailing: None,
                    blank,
                    sep: !by_ends,
                };
                self.push_elem(children, &mut out, elem, &mut leading);
                just_closed = true;
                i = next;
                continue;
            }
            i += 1;
        }
        if let Some(s) = start {
            let elem = Elem {
                leading: std::mem::take(&mut leading),
                body: s..children.len(),
                trailing: None,
                blank,
                sep: false,
            };
            self.push_elem(children, &mut out, elem, &mut leading);
        }
        out.end = leading;
        out
    }

    /// Adds an item, moving comments at the end of its body out of it: the
    /// first, if on the same line, trails it; others lead the next item.
    fn push_elem(&self, children: &[Node], out: &mut Elems, mut e: Elem, next: &mut Vec<usize>) {
        let mut end = e.body.end;
        while end > e.body.start && self.is_comment(&children[end - 1]) {
            end -= 1;
        }
        let peeled: Vec<usize> = (end..e.body.end).collect();
        e.body.end = end;
        if e.body.is_empty() {
            next.extend(e.leading);
            next.extend(peeled);
            return;
        }
        let mut rest = peeled.into_iter().peekable();
        if let Some(&c) = rest.peek()
            && self.toks[self.first_tok(&children[c])].nl == 0
        {
            e.trailing = Some(c);
            rest.next();
        }
        next.extend(rest);
        out.items.push(e);
    }

    fn has_comments(&self, children: &[Node], elems: &Elems) -> bool {
        !elems.end.is_empty()
            || elems.items.iter().any(|e| {
                !e.leading.is_empty()
                    || e.trailing.is_some()
                    || children[e.body.clone()].iter().any(|n| self.is_comment(n))
            })
    }

    /// The items of a group, one per line at `indent`, without their
    /// brackets.
    fn vertical(&self, children: &[Node], kind: Kind, elems: &Elems, indent: usize) -> String {
        self.vertical_with(children, kind, elems, indent, false)
    }

    /// [`Self::vertical`]; with `as_written`, the last item has a comma only
    /// if it had one.
    fn vertical_with(
        &self,
        children: &[Node],
        kind: Kind,
        elems: &Elems,
        indent: usize,
        as_written: bool,
    ) -> String {
        let ind = pad(indent);
        let keeps = kind.keeps_blank_lines();
        // An item's body, without the attributes and comments before it.
        let body_of = |e: &Elem| -> Vec<&Node> {
            let all: Vec<&Node> = children[e.body.clone()].iter().collect();
            let mut k = 0;
            while k < all.len() {
                if let Some(n) = self.attr_len(&all[k..]) {
                    k += n;
                } else if self.is_comment(all[k]) {
                    k += 1;
                } else {
                    break;
                }
            }
            all[k..].to_vec()
        };
        // A struct variant ending the item: `V { a: u32 }`.
        fn variant<'n>(body: &[&'n Node]) -> Option<&'n Group> {
            match body.last() {
                Some(Node::Group(g)) if g.kind == Kind::Variant => Some(g),
                _ => None,
            }
        }
        // If one struct variant breaks, they all do.
        let break_variants = kind == Kind::Fields
            && elems.items.iter().any(|e| {
                let body = body_of(e);
                variant(&body).is_some() && self.element(&body, kind, indent).contains('\n')
            });
        let mut lines: Vec<String> = Vec::new();
        let comment = |lines: &mut Vec<String>, c: usize, first: bool| {
            let t = self.first_tok(&children[c]);
            if !first && keeps && self.toks[t].nl >= 2 {
                lines.push(String::new());
            }
            lines.push(format!("{ind}{}", self.text(t)));
        };
        for (k, e) in elems.items.iter().enumerate() {
            if k > 0 && e.blank && keeps {
                lines.push(String::new());
            }
            for (j, &c) in e.leading.iter().enumerate() {
                comment(&mut lines, c, j == 0);
            }
            let all: Vec<&Node> = children[e.body.clone()].iter().collect();
            let mut body = &all[..];
            // A blank line between an item's comments and the item stays.
            if !e.leading.is_empty() && keeps && self.toks[self.first_tok(body[0])].nl >= 2 {
                lines.push(String::new());
            }
            // Attributes and comments before the item, on lines of their own.
            loop {
                if let Some(n) = self.attr_len(body) {
                    let attr = &body[..n];
                    let mut text = self
                        .flat_nodes(attr)
                        .unwrap_or_else(|| self.seq(attr, Shape::line(indent, 0)));
                    body = &body[n..];
                    // A comment after it on its line stays there.
                    if let Some(c) = body
                        .first()
                        .filter(|c| self.is_comment(c) && self.toks[self.first_tok(c)].nl == 0)
                    {
                        text.push(' ');
                        text += self.text(self.first_tok(c));
                        body = &body[1..];
                    }
                    lines.push(format!("{ind}{text}"));
                } else if let Some(n) = body
                    .first()
                    .filter(|n| matches!(n, Node::Tok(t) if self.is_line_comment(*t)))
                {
                    lines.push(format!("{ind}{}", self.text(self.first_tok(n))));
                    body = &body[1..];
                } else {
                    break;
                }
            }
            if body.is_empty() {
                continue;
            }
            let mut line = match variant(body) {
                Some(g) if break_variants => {
                    let head = self.flat_nodes(&body[..body.len() - 1]).unwrap_or_default();
                    let col = indent + width(&head) + 1;
                    let list = self.list_vertical(
                        g,
                        &self.elements(&g.children, g.kind),
                        Shape {
                            indent,
                            col,
                            tail: 1,
                        },
                    );
                    format!("{head} {list},")
                }
                _ => self.element(body, kind, indent),
            };
            if as_written && k + 1 == elems.items.len() && !e.sep && line.ends_with(',') {
                line.pop();
            }
            if let Some(t) = e.trailing {
                line.push(' ');
                line.push_str(self.text(self.first_tok(&children[t])));
            }
            lines.push(format!("{ind}{line}"));
        }
        for (j, &c) in elems.end.iter().enumerate() {
            let first = j == 0 && lines.is_empty();
            comment(&mut lines, c, first);
        }
        lines.join("\n")
    }

    /// The length of the attribute that `nodes` starts with.
    fn attr_len(&self, nodes: &[&Node]) -> Option<usize> {
        if !self.is_tok(nodes.first()?, T::Pound) {
            return None;
        }
        let n = if nodes.get(1).is_some_and(|n| self.is_tok(n, T::Not)) {
            3
        } else {
            2
        };
        matches!(nodes.get(n - 1)?, Node::Group(g) if g.kind == Kind::Attr).then_some(n)
    }

    fn has_where(&self, nodes: &[&Node]) -> bool {
        let top = self.top_level(nodes);
        nodes
            .iter()
            .zip(top)
            .any(|(n, top)| top && self.is_tok(n, T::Where))
    }

    /// One item of a group, with its separator.
    fn element(&self, body: &[&Node], kind: Kind, indent: usize) -> String {
        let shape = Shape::line(indent, 0);
        match kind {
            Kind::Arms => self.arm(body, indent),
            Kind::Block | Kind::Items => match body.split_last() {
                Some((last, rest))
                    if self.is_tok(last, T::Semi) && !rest.is_empty() && !self.has_where(body) =>
                {
                    self.run(rest, Shape::line(indent, 1)) + ";"
                }
                _ => self.run(body, shape),
            },
            _ => {
                let text = self.run(body, Shape::line(indent, 1));
                let top = self.top_level(body);
                // No comma after `..base`, or inside `[x; n]`.
                let rest = kind == Kind::StructLit && self.is_tok(body[0], T::DotDot);
                let semi = body
                    .iter()
                    .zip(top)
                    .any(|(n, top)| top && self.is_tok(n, T::Semi));
                if rest || semi { text } else { text + "," }
            }
        }
    }

    fn arm(&self, body: &[&Node], indent: usize) -> String {
        let top = self.top_level(body);
        let Some(arrow) = (0..body.len()).find(|&k| top[k] && self.is_tok(body[k], T::FatArrow))
        else {
            return self.run(body, Shape::line(indent, 1)) + ",";
        };
        let head = self.run(&body[..arrow], Shape::line(indent, 3));
        let mut out = head + " =>";
        let rhs = &body[arrow + 1..];
        if let [Node::Group(g)] = rhs
            && g.kind == Kind::Block
        {
            // `=> { x }` is `=> x,` when that fits on the line.
            if self
                .roles
                .arm_blocks
                .contains(&self.toks[g.close].span.start)
            {
                let elems = self.elements(&g.children, g.kind);
                if let [e] = &elems.items[..]
                    && !self.has_comments(&g.children, &elems)
                {
                    let inner: Vec<&Node> = g.children[e.body.clone()].iter().collect();
                    let shape = Shape {
                        indent,
                        col: end_col(indent, &out) + 1,
                        tail: 1,
                    };
                    if let Some(flat) = self.flat_nodes(&inner)
                        && fits(&flat, shape)
                    {
                        let mut removed = self.removed.borrow_mut();
                        removed.insert(self.toks[g.open].span.start);
                        removed.insert(self.toks[g.close].span.start);
                        return format!("{out} {flat},");
                    }
                }
            }
            out.push(' ');
            out += &self.block(g, indent);
            return out;
        }
        if rhs.is_empty() {
            return out + ",";
        }
        let col = end_col(indent, &out);
        out += &self.choose_rhs(
            rhs,
            Shape {
                indent,
                col,
                tail: 1,
            },
        );
        out + ","
    }

    // ---- One line ----

    fn flat(&self, node: &Node) -> Option<String> {
        match node {
            Node::Tok(t) => {
                let p = &self.toks[*t];
                (!p.text.contains('\n') && !self.is_line_comment(*t)).then(|| p.text.clone())
            }
            Node::Group(g) => self.flat_cached(g),
            Node::Seq(nodes, limit) => {
                let nodes: Vec<&Node> = nodes.iter().collect();
                self.flat_nodes(&nodes).filter(|s| width(s) <= *limit)
            }
        }
    }

    fn flat_group(&self, g: &Group) -> Option<String> {
        let open = self.text(g.open);
        let close = self.text(g.close);
        let children: Vec<&Node> = g.children.iter().collect();
        match g.kind {
            Kind::Verbatim => {
                let s = self.verbatim(g);
                (!s.contains('\n')).then_some(s)
            }
            k if k.is_block() => {
                if g.children.is_empty() {
                    return Some(format!("{open}{close}"));
                }
                if !self
                    .roles
                    .simple_blocks
                    .contains(&self.toks[g.close].span.start)
                {
                    return None;
                }
                let elems = self.elements(&g.children, g.kind);
                if elems.items.len() != 1 || self.has_comments(&g.children, &elems) {
                    return None;
                }
                let body: Vec<&Node> = g.children[elems.items[0].body.clone()].iter().collect();
                Some(format!("{open} {} {close}", self.flat_nodes(&body)?))
            }
            Kind::Attr | Kind::Paren | Kind::Index => {
                Some(format!("{open}{}{close}", self.flat_nodes(&children)?))
            }
            _ => {
                let elems = self.elements(&g.children, g.kind);
                if self.has_comments(&g.children, &elems) {
                    return None;
                }
                let items = elems
                    .items
                    .iter()
                    .map(|e| {
                        let body: Vec<&Node> = g.children[e.body.clone()].iter().collect();
                        self.flat_nodes(&body)
                    })
                    .collect::<Option<Vec<_>>>()?;
                let mut inner = items.join(", ");
                if g.tuple && items.len() == 1 {
                    inner.push(',');
                }
                if width(&inner) > g.kind.limit() {
                    return None;
                }
                Some(
                    if matches!(g.kind, Kind::StructLit | Kind::Variant) && !inner.is_empty() {
                        format!("{open} {inner} {close}")
                    } else {
                        format!("{open}{inner}{close}")
                    },
                )
            }
        }
    }

    /// Nodes on one line, if they can be: no line comments, no blocks, each
    /// list within its limit, and method chains within theirs.
    fn flat_nodes(&self, nodes: &[&Node]) -> Option<String> {
        let top = self.top_level(nodes);
        let mut out = String::new();
        let mut chars = 0;
        let mut prev: Option<usize> = None;
        // The current chain piece: where it starts, how many links it has.
        let mut piece: Option<usize> = None;
        let mut links = 0;
        let too_long = |piece: Option<usize>, links: usize, chars: usize| {
            links >= 2 && chars - piece.unwrap_or(0) > CHAIN_WIDTH
        };
        for (k, node) in nodes.iter().enumerate() {
            let s = self.flat(node)?;
            let sep = top[k] && self.is_chain_sep(node);
            if sep {
                if too_long(piece, links, chars) {
                    return None;
                }
                piece = None;
                links = 0;
            }
            if let Some(p) = prev
                && space(&self.toks[p], &self.toks[self.first_tok(node)])
            {
                out.push(' ');
                chars += 1;
            }
            if !sep && piece.is_none() {
                piece = Some(chars);
            }
            chars += width(&s);
            out.push_str(&s);
            if top[k] && matches!(self.class(node), Some(Class::Dot | Class::Question)) {
                links += 1;
            }
            prev = Some(self.last_tok(node));
        }
        if too_long(piece, links, chars) {
            return None;
        }
        Some(out)
    }

    // ---- Broken ----

    /// Lays out an expression, statement or item header.
    fn run(&self, nodes: &[&Node], shape: Shape) -> String {
        let (Some(first), Some(last)) = (nodes.first(), nodes.last()) else {
            return String::new();
        };
        let key = (
            *first as *const Node as usize,
            *last as *const Node as usize,
            shape,
        );
        if let Some(s) = self.run_cache.borrow().get(&key) {
            return s.clone();
        }
        let s = self.run_uncached(nodes, shape);
        self.run_cache.borrow_mut().insert(key, s.clone());
        s
    }

    fn run_uncached(&self, nodes: &[&Node], shape: Shape) -> String {
        let top = self.top_level(nodes);
        let at =
            |pred: &dyn Fn(&Node) -> bool| (0..nodes.len()).find(|&k| top[k] && pred(nodes[k]));
        let blocks = nodes
            .iter()
            .zip(&top)
            .any(|(n, &top)| top && (self.block_group(n).is_some() || matches!(n, Node::Seq(..))));
        // `where` clauses always break.
        let where_at = at(&|n| self.is_tok(n, T::Where));
        if let Some(w) = where_at
            && !blocks
        {
            return self.where_clause(nodes, w, shape);
        }
        if let Some(s) = self.flat_nodes(nodes).filter(|_| where_at.is_none())
            && fits(&s, shape)
        {
            return s;
        }
        if nodes[1..]
            .iter()
            .any(|n| matches!(n, Node::Tok(t) if self.is_line_comment(*t)))
        {
            return self.seq(nodes, shape);
        }
        let control = matches!(
            self.tok_kind(nodes[0]),
            Some(T::If | T::While | T::For | T::Match | T::Loop | T::Else)
        );
        if !control
            && let Some(a) = at(&|n| self.tok_kind(n).is_some_and(is_assign))
            && a > 0
            && a + 1 < nodes.len()
        {
            return self.assign(nodes, a, shape);
        }
        if blocks {
            let mut expanded = Vec::new();
            for n in nodes {
                match n {
                    Node::Seq(inner, _) => expanded.extend(inner.iter()),
                    _ => expanded.push(*n),
                }
            }
            return self.segments(&expanded, shape);
        }
        let ops: Vec<usize> = (0..nodes.len())
            .filter(|&k| top[k] && k > 0 && self.is_binary(nodes[k]))
            .collect();
        if let Some(lowest) = ops
            .iter()
            .filter_map(|&k| self.tok_kind(nodes[k]).map(precedence))
            .min()
        {
            let ops: Vec<usize> = ops
                .into_iter()
                .filter(|&k| self.tok_kind(nodes[k]).map(precedence) == Some(lowest))
                .collect();
            return self.binary(nodes, &ops, shape);
        }
        if let Some(dot) = at(&|n| self.class(n) == Some(Class::Dot))
            && dot > 0
        {
            return self.chain_with_prefix(nodes, dot, &top, shape);
        }
        self.seq(nodes, shape)
    }

    /// Nodes one after another, groups breaking as they need to.
    fn seq(&self, nodes: &[&Node], shape: Shape) -> String {
        let mut out = String::new();
        let mut prev: Option<usize> = None;
        let cont = shape.indent + INDENT;
        let mut line_indent = shape.indent;
        let mut newline = false;
        for (k, node) in nodes.iter().enumerate() {
            let first = self.first_tok(node);
            if self.is_comment(node) {
                if prev.is_some() && (newline || self.toks[first].nl > 0) {
                    out.push('\n');
                    out += &pad(cont);
                    line_indent = cont;
                } else if prev.is_some() {
                    out.push(' ');
                }
                out += self.text(first);
                newline = self.is_line_comment(first);
                prev = Some(first);
                continue;
            }
            if newline {
                out.push('\n');
                out += &pad(cont);
                line_indent = cont;
                newline = false;
            } else if let Some(p) = prev
                && space(&self.toks[p], &self.toks[first])
            {
                out.push(' ');
            }
            let col = end_col(shape.col, &out);
            let tail = if k + 1 == nodes.len() {
                shape.tail
            } else {
                self.flat_nodes(&nodes[k + 1..]).map_or(0, |s| width(&s))
            };
            let shape = Shape {
                indent: line_indent,
                col,
                tail,
            };
            match node {
                Node::Tok(t) => out += self.text(*t),
                Node::Group(g) => out += &self.group(g, shape),
                Node::Seq(inner, _) => {
                    let inner: Vec<&Node> = inner.iter().collect();
                    out += &self.run(&inner, shape);
                }
            }
            prev = Some(self.last_tok(node));
        }
        out
    }

    /// An item header with its `where` clause, which always breaks:
    /// `where` on a line of its own, then one bound per line.
    fn where_clause(&self, nodes: &[&Node], w: usize, shape: Shape) -> String {
        let mut out = self.run(&nodes[..w], Shape { tail: 0, ..shape });
        let ind = pad(shape.indent);
        out += &format!("\n{ind}{}", self.text(self.first_tok(nodes[w])));
        let mut rest = &nodes[w + 1..];
        let semi = rest.last().is_some_and(|n| self.is_tok(n, T::Semi));
        if semi {
            rest = &rest[..rest.len() - 1];
        }
        let top = self.top_level(rest);
        let mut bounds: Vec<&[&Node]> = Vec::new();
        let mut start = 0;
        for k in 0..rest.len() {
            if top[k] && self.is_tok(rest[k], T::Comma) {
                bounds.push(&rest[start..k]);
                start = k + 1;
            }
        }
        if start < rest.len() {
            bounds.push(&rest[start..]);
        }
        let inner = shape.indent + INDENT;
        for (k, bound) in bounds.iter().enumerate() {
            let last = k + 1 == bounds.len();
            let text = self.run(bound, Shape::line(inner, 1));
            out += &format!("\n{}{text}", pad(inner));
            if !(semi && last) {
                out.push(',');
            }
        }
        if semi {
            out.push(';');
        }
        out
    }

    /// `lhs = rhs`, the right side on the next line when that's better.
    fn assign(&self, nodes: &[&Node], a: usize, shape: Shape) -> String {
        let mut out = self.run(&nodes[..a], Shape { tail: 0, ..shape });
        out.push(' ');
        out += self.text(self.first_tok(nodes[a]));
        let col = end_col(shape.col, &out);
        out + &self.choose_rhs(&nodes[a + 1..], Shape { col, ..shape })
    }

    /// What follows an `=` or `=>` ending at `shape.col`: on the same line,
    /// or the next (rustfmt's `choose_rhs`).
    fn choose_rhs(&self, rhs: &[&Node], shape: Shape) -> String {
        let same_shape = Shape {
            col: shape.col + 1,
            ..shape
        };
        let same = self.run(rhs, same_shape);
        let same_fits = fits(&same, same_shape);
        if same_fits && !same.contains('\n') {
            return format!(" {same}");
        }
        let next_shape = Shape::line(shape.indent + INDENT, shape.tail);
        let next = self.run(rhs, next_shape);
        if fits(&next, next_shape) && (!same_fits || prefer_next_line(&same, &next)) {
            format!("\n{}{next}", pad(next_shape.indent))
        } else {
            format!(" {same}")
        }
    }

    /// Headers and their blocks: `if a {..} else {..}`, `fn f() {..}`.
    fn segments(&self, nodes: &[&Node], shape: Shape) -> String {
        let top = self.top_level(nodes);
        let mut out = String::new();
        let mut prev: Option<usize> = None;
        let mut start = 0;
        let sep = |out: &mut String, prev: Option<usize>, next: usize| {
            if let Some(p) = prev
                && space(&self.toks[p], &self.toks[next])
            {
                out.push(' ');
            }
        };
        for b in 0..nodes.len() {
            let Some(g) = self.block_group(nodes[b]).filter(|_| top[b]) else {
                continue;
            };
            let header = &nodes[start..b];
            if !header.is_empty() {
                sep(&mut out, prev, self.first_tok(header[0]));
                let col = end_col(shape.col, &out);
                let mut h = self.run(
                    header,
                    Shape {
                        indent: shape.indent,
                        col,
                        tail: 2,
                    },
                );
                // A condition that fits the line without ` {` stays whole,
                // and the `{` goes below it.
                let control = matches!(
                    self.tok_kind(header[0]),
                    Some(T::If | T::While | T::For | T::Match | T::Else)
                );
                if control
                    && h.contains('\n')
                    && let Some(flat) = self.flat_nodes(header)
                    && col + width(&flat) <= MAX_WIDTH
                {
                    h = flat;
                    out += &h;
                    out += &format!("\n{}", pad(shape.indent));
                    out += &self.block(g, shape.indent);
                    prev = Some(g.close);
                    start = b + 1;
                    continue;
                }
                out += &h;
                // A header that breaks puts the `{` on a line of its own,
                // unless it ends with a closing bracket: `) -> u32 {`.
                let closes = last_line(&h).trim_start().starts_with([')', ']', '}']);
                // (Not after a condition whose last line is indented
                // further than the statement, as rustfmt does:
                // `&& matches!(..\n    )` puts the `{` below.)
                let last = last_line(&h);
                let offset = width(last) - width(last.trim_start()) > shape.indent;
                if self.has_where(header) || (h.contains('\n') && (!closes || (control && offset)))
                {
                    out += &format!("\n{}", pad(shape.indent));
                } else {
                    sep(
                        &mut out,
                        Some(self.last_tok(header[header.len() - 1])),
                        g.open,
                    );
                }
            } else {
                sep(&mut out, prev, g.open);
            }
            out += &self.block(g, shape.indent);
            prev = Some(g.close);
            start = b + 1;
        }
        if start < nodes.len() {
            let rest = &nodes[start..];
            sep(&mut out, prev, self.first_tok(rest[0]));
            let col = end_col(shape.col, &out);
            out += &self.run(rest, Shape { col, ..shape });
        }
        out
    }

    /// Operands of the same precedence: all on one line, or each after the
    /// first on its own line, starting with its operator.
    fn binary(&self, nodes: &[&Node], ops: &[usize], shape: Shape) -> String {
        let mut operands: Vec<&[&Node]> = Vec::new();
        let mut start = 0;
        for &k in ops {
            operands.push(&nodes[start..k]);
            start = k + 1;
        }
        operands.push(&nodes[start..]);
        let cont = shape.indent + INDENT;
        let op_text = |k: usize| self.text(self.first_tok(nodes[ops[k]]));
        let first = self.run(operands[0], Shape { tail: 0, ..shape });
        if ops.len() == 1 && !first.contains('\n') {
            // A pair: the right side may stay on the line, even broken, after a
            // short left side or when it opens a block.
            let col = end_col(shape.col, &first) + width(op_text(0)) + 2;
            let rhs = self.run(operands[1], Shape { col, ..shape });
            let allow =
                !rhs.contains('\n') || width(&first) <= INDENT || first_line(&rhs).ends_with('{');
            let same = format!("{first} {} {rhs}", op_text(0));
            if allow && fits(&same, shape) {
                return same;
            }
        }
        let mut out = first;
        for (k, operand) in operands[1..].iter().enumerate() {
            let op = op_text(k);
            let last = k + 2 == operands.len();
            let text = self.run(
                operand,
                Shape {
                    indent: cont,
                    col: cont + width(op) + 1,
                    tail: if last { shape.tail } else { 0 },
                },
            );
            out += &format!("\n{}{op} {text}", pad(cont));
        }
        out
    }

    /// A method chain, after what comes before it on the line (`return`,
    /// `x:`, `for p in`).
    fn chain_with_prefix(&self, nodes: &[&Node], dot: usize, top: &[bool], shape: Shape) -> String {
        let Some(sep) = (0..dot)
            .rev()
            .find(|&k| top[k] && self.is_chain_sep(nodes[k]))
        else {
            return self.chain(nodes, shape);
        };
        let (prefix, chain) = nodes.split_at(sep + 1);
        if chain.is_empty() || self.class(chain[0]) == Some(Class::Dot) {
            return self.seq(nodes, shape);
        }
        let Some(mut out) = self.flat_nodes(prefix) else {
            return self.seq(nodes, shape);
        };
        if space(
            &self.toks[self.last_tok(prefix[prefix.len() - 1])],
            &self.toks[self.first_tok(chain[0])],
        ) {
            out.push(' ');
        }
        let col = shape.col + width(&out);
        out + &self.chain(chain, Shape { col, ..shape })
    }

    /// rustfmt's chains: on one line within the chain width, else the last
    /// link may overflow (`.insert(P {`), else one link per line.
    fn chain(&self, nodes: &[&Node], shape: Shape) -> String {
        let top = self.top_level(nodes);
        let mut parts: Vec<Vec<&Node>> = vec![Vec::new()];
        let mut links = 0;
        for (k, n) in nodes.iter().enumerate() {
            match self.class(n) {
                Some(Class::Dot) if top[k] => {
                    links += 1;
                    parts.push(vec![*n]);
                }
                Some(Class::Question) if top[k] => {
                    links += 1;
                    parts.last_mut().expect("a part").push(*n);
                }
                _ => parts.last_mut().expect("a part").push(*n),
            }
        }
        let mut children = parts.split_off(1);
        let mut root = parts.pop().expect("a root");
        // A short root takes the links after it: `self.x`, `a.b()`.
        while children.len() > 1 && self.flat_nodes(&root).is_some_and(|r| width(&r) <= INDENT) {
            root.extend(children.remove(0));
        }
        if children.len() == 1 && self.flat_nodes(&root).is_some_and(|r| width(&r) <= INDENT) {
            return self.seq(nodes, shape);
        }
        let root_text = self.run(&root, Shape { tail: 0, ..shape });
        let (last, prefix) = children.split_last().expect("a link");
        let avail = MAX_WIDTH.saturating_sub(shape.col + shape.tail);
        let limit = if links == 1 {
            avail
        } else {
            avail.min(CHAIN_WIDTH)
        };
        let prefix_text: Option<Vec<String>> = prefix.iter().map(|c| self.flat_nodes(c)).collect();
        let child_shape = Shape::line(shape.indent + INDENT, shape.tail);
        if !root_text.contains('\n')
            && let Some(prefix_text) = prefix_text
        {
            let almost: usize =
                width(&root_text) + prefix_text.iter().map(|s| width(s)).sum::<usize>();
            if almost < limit {
                let budget = limit - almost;
                let last_text = self.seq(
                    last,
                    Shape {
                        indent: shape.indent,
                        col: shape.col + almost,
                        tail: shape.tail,
                    },
                );
                let joined = format!("{root_text}{}{last_text}", prefix_text.concat());
                if !last_text.contains('\n') {
                    if width(&last_text) <= budget {
                        return joined;
                    }
                } else if width(first_line(&last_text)) <= budget {
                    // Broken after the others, unless it fits unbroken on a
                    // line of its own.
                    let alone = self.seq(last, child_shape);
                    if alone.contains('\n')
                        && (lines(&last_text) >= 5 || lines(&alone) >= lines(&last_text))
                    {
                        return joined;
                    }
                }
            }
        }
        let mut out = root_text;
        for (k, child) in children.iter().enumerate() {
            let tail = if k + 1 == children.len() {
                shape.tail
            } else {
                0
            };
            let text = self.seq(
                child,
                Shape {
                    tail,
                    ..child_shape
                },
            );
            out += &format!("\n{}{text}", pad(child_shape.indent));
        }
        out
    }

    // ---- Groups ----

    fn group(&self, g: &Group, shape: Shape) -> String {
        match g.kind {
            k if k.is_block() => self.block(g, shape.indent),
            Kind::Verbatim => self.verbatim(g),
            Kind::Attr | Kind::Paren | Kind::Index => {
                if let Some(s) = self.flat_cached(g)
                    && fits(&s, shape)
                {
                    return s;
                }
                let children: Vec<&Node> = g.children.iter().collect();
                let open = self.text(g.open);
                let mut out = open.to_owned();
                out += &self.run(
                    &children,
                    Shape {
                        indent: shape.indent,
                        col: shape.col + width(open),
                        tail: shape.tail + 1,
                    },
                );
                if let Some(Node::Tok(t)) = g.children.last()
                    && self.is_line_comment(*t)
                {
                    out += &format!("\n{}", pad(shape.indent));
                }
                out + self.text(g.close)
            }
            _ => self.list(g, shape),
        }
    }

    fn verbatim(&self, g: &Group) -> String {
        let (open, close) = (&self.toks[g.open], &self.toks[g.close]);
        format!(
            "{}{}{}",
            open.text,
            &self.source[open.span.end as usize..close.span.start as usize],
            close.text
        )
    }

    fn block(&self, g: &Group, indent: usize) -> String {
        let elems = self.elements(&g.children, g.kind);
        let (open, close) = (self.text(g.open), self.text(g.close));
        if elems.items.is_empty() && elems.end.is_empty() {
            return format!("{open}{close}");
        }
        let mut out = open.to_owned();
        let inner = self.vertical(&g.children, g.kind, &elems, indent + INDENT);
        if !inner.is_empty() {
            out.push('\n');
            out += &inner;
        }
        out + &format!("\n{}{close}", pad(indent))
    }

    fn list(&self, g: &Group, shape: Shape) -> String {
        if let Some(s) = self.flat_cached(g)
            && fits(&s, shape)
        {
            return s;
        }
        let elems = self.elements(&g.children, g.kind);
        let (open, close) = (self.text(g.open), self.text(g.close));
        let body = |e: &Elem| -> Vec<&Node> { g.children[e.body.clone()].iter().collect() };
        if !self.has_comments(&g.children, &elems) && !elems.items.is_empty() {
            if matches!(g.kind, Kind::Args | Kind::Array)
                && let Some(s) = self.overflow(g, &elems, shape)
            {
                return s;
            }
            // A single argument stays on the line if it fits there.
            if elems.items.len() == 1 && matches!(g.kind, Kind::Args | Kind::Array) {
                let inner = shape.indent + INDENT;
                let item = self.run(&body(&elems.items[0]), Shape::line(inner, 1));
                let comma = if g.tuple { "," } else { "" };
                let s = format!("{open}{item}{comma}{close}");
                if !item.contains('\n') && fits(&s, shape) {
                    return s;
                }
            }
            // Short array items, and imports, fill lines.
            let items: Option<Vec<String>> = elems
                .items
                .iter()
                .map(|e| self.flat_nodes(&body(e)))
                .collect();
            if let (Some(items), Some(n)) = (&items, g.format_args)
                && let Some(s) = self.format_macro(g, &elems, items, n, shape)
            {
                return s;
            }
            if let Some(items) = items {
                let short = g.kind == Kind::Array
                    && items
                        .iter()
                        .all(|i| width(i) <= SHORT_ARRAY_ITEM && !i.contains(';'));
                if short || g.kind == Kind::Use {
                    return self.fill(open, close, &items, shape.indent);
                }
            }
        }
        self.list_vertical(g, &elems, shape)
    }

    /// A format-like macro's arguments as rustfmt lays them out when they
    /// don't fit on one line: those before the format string on one line,
    /// the format string on the next, then the rest together on one line,
    /// if each fits there.
    fn format_macro(
        &self,
        g: &Group,
        elems: &Elems,
        items: &[String],
        n: usize,
        shape: Shape,
    ) -> Option<String> {
        if items.len() <= n + 1 || items.iter().any(|i| i.contains('\n')) {
            return None;
        }
        let one_line = MAX_WIDTH.saturating_sub(shape.col + 1).min(MAX_WIDTH);
        let before = items[..n].join(", ");
        let after = items[n + 1..].join(", ");
        if width(&before) > one_line || width(&after) > one_line {
            return None;
        }
        let inner = shape.indent + INDENT;
        let comma = if elems.items.last().is_some_and(|e| e.sep) || !g.macro_args {
            ","
        } else {
            ""
        };
        // Those before the format string share a line too.
        let mut lines: Vec<String> = Vec::new();
        if n > 0 {
            lines.push(format!("{before},"));
        }
        lines.push(format!("{},", items[n]));
        lines.push(format!("{after}{comma}"));
        if lines.iter().any(|l| inner + width(l) > MAX_WIDTH) {
            return None;
        }
        let (open, close) = (self.text(g.open), self.text(g.close));
        let body: Vec<String> = lines.iter().map(|l| format!("{}{l}", pad(inner))).collect();
        Some(format!(
            "{open}\n{}\n{}{close}",
            body.join("\n"),
            pad(shape.indent)
        ))
    }

    /// A list's items one per line.
    fn list_vertical(&self, g: &Group, elems: &Elems, shape: Shape) -> String {
        let (open, close) = (self.text(g.open), self.text(g.close));
        let out = open.to_owned();
        if elems.items.is_empty() && elems.end.is_empty() {
            return out + close;
        }
        let inner = self.vertical_with(
            &g.children,
            g.kind,
            elems,
            shape.indent + INDENT,
            g.macro_args,
        );
        format!("{out}\n{inner}\n{}{close}", pad(shape.indent))
    }

    fn flat_cached(&self, g: &Group) -> Option<String> {
        let key = g as *const Group as usize;
        if let Some(s) = self.flat_cache.borrow().get(&key) {
            return s.clone();
        }
        let s = self.flat_group(g);
        self.flat_cache.borrow_mut().insert(key, s.clone());
        s
    }

    /// Items filling lines, each with its comma.
    fn fill(&self, open: &str, close: &str, items: &[String], indent: usize) -> String {
        let inner = indent + INDENT;
        let mut lines: Vec<String> = Vec::new();
        let mut line = String::new();
        for item in items {
            let piece = format!("{item},");
            if line.is_empty() {
                line = piece;
            } else if inner + width(&line) + 1 + width(&piece) <= MAX_WIDTH {
                line.push(' ');
                line += &piece;
            } else {
                lines.push(std::mem::take(&mut line));
                line = piece;
            }
        }
        lines.push(line);
        let body: Vec<String> = lines.iter().map(|l| format!("{}{l}", pad(inner))).collect();
        format!("{open}\n{}\n{}{close}", body.join("\n"), pad(indent))
    }

    /// The last item broken across lines after the others on the first:
    /// `spawn((`, `map(|x| {`, `insert(P {`.
    fn overflow(&self, g: &Group, elems: &Elems, shape: Shape) -> Option<String> {
        let n = elems.items.len();
        if g.tuple && n == 1 {
            return None;
        }
        let body = |e: &Elem| -> Vec<&Node> { g.children[e.body.clone()].iter().collect() };
        let last = body(&elems.items[n - 1]);
        if !self.can_overflow(&last, n) {
            return None;
        }
        let mut prefix = String::new();
        for e in &elems.items[..n - 1] {
            prefix += &self.flat_nodes(&body(e))?;
            prefix += ", ";
        }
        let (open, close) = (self.text(g.open), self.text(g.close));
        let col = shape.col + width(open) + width(&prefix);
        let text = self.run(
            &last,
            Shape {
                indent: shape.indent,
                col,
                tail: shape.tail + width(close),
            },
        );
        if !text.contains('\n') || width(&prefix) + width(first_line(&text)) > g.kind.limit() {
            return None;
        }
        if !last_line(&text).trim_start().starts_with([')', ']', '}']) {
            return None;
        }
        // Two lines: on its own line, unbroken, is better.
        if lines(&text) == 2 {
            let inner = shape.indent + INDENT;
            if !self.run(&last, Shape::line(inner, 1)).contains('\n') {
                return None;
            }
        }
        let s = format!("{open}{prefix}{text}{close}");
        fits(&s, shape).then_some(s)
    }

    /// Whether an argument can overflow: a closure, or the only argument
    /// when it ends in brackets (a call, tuple, struct, array or block).
    fn can_overflow(&self, item: &[&Node], n: usize) -> bool {
        let closure = |k: usize| {
            matches!(
                item.get(k).and_then(|n| self.class(n)),
                Some(Class::ClosureOpen | Class::EmptyClosure)
            )
        };
        if closure(0) || (item.first().is_some_and(|n| self.is_tok(n, T::Move)) && closure(1)) {
            return true;
        }
        if n != 1 {
            return false;
        }
        let top = self.top_level(item);
        if item
            .iter()
            .zip(&top)
            .any(|(n, &top)| top && (self.is_binary(n) || self.class(n) == Some(Class::Range)))
        {
            return false;
        }
        match item.last() {
            Some(Node::Group(g)) => !matches!(
                g.kind,
                Kind::Attr | Kind::Verbatim | Kind::Paren | Kind::Index
            ),
            Some(Node::Seq(..)) => true,
            _ => false,
        }
    }
}
