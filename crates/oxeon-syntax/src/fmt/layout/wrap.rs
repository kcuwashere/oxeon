//! Runs that don't fit on one line: sequences, assignments, paths,
//! binary operators, method chains, groups and lists.

use super::*;

impl Layout<'_> {
    /// Lays out an expression, statement or item header.
    pub(super) fn run(&self, nodes: &[&Node], shape: Shape) -> String {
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

    pub(super) fn run_uncached(&self, nodes: &[&Node], shape: Shape) -> String {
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
        // `a && if c { .. } else { .. }`: rustfmt breaks before the
        // operator, and the `if` or `match` goes on a line of its own.
        let control_operand = (0..nodes.len().saturating_sub(1)).any(|k| {
            top[k] && k > 0 && self.is_binary(nodes[k]) && self.is_control(Some(nodes[k + 1]))
        });
        if blocks && !control_operand {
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
    pub(super) fn seq(&self, nodes: &[&Node], shape: Shape) -> String {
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
    pub(super) fn where_clause(&self, nodes: &[&Node], w: usize, shape: Shape) -> String {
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
    pub(super) fn assign(&self, nodes: &[&Node], a: usize, shape: Shape) -> String {
        let mut out = self.run(&nodes[..a], Shape { tail: 0, ..shape });
        out.push(' ');
        out += self.text(self.first_tok(nodes[a]));
        let col = end_col(shape.col, &out);
        out + &self.choose_rhs(&nodes[a + 1..], Shape { col, ..shape })
    }

    /// What follows an `=` or `=>` ending at `shape.col`: on the same line,
    /// or the next (rustfmt's `choose_rhs`).
    pub(super) fn choose_rhs(&self, rhs: &[&Node], shape: Shape) -> String {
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
    pub(super) fn segments(&self, nodes: &[&Node], shape: Shape) -> String {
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
    pub(super) fn binary(&self, nodes: &[&Node], ops: &[usize], shape: Shape) -> String {
        let mut operands: Vec<&[&Node]> = Vec::new();
        let mut start = 0;
        for &k in ops {
            operands.push(&nodes[start..k]);
            start = k + 1;
        }
        operands.push(&nodes[start..]);
        // A pattern's alternatives, when they start the line (a `match`
        // arm's), each start a line of their own at its indent, as rustfmt
        // has them; and two don't share a line once either breaks.
        let alternatives = self.is_or_bar(nodes[ops[0]]);
        let cont = if alternatives && shape.col == shape.indent {
            shape.indent
        } else {
            shape.indent + INDENT
        };
        let op_text = |k: usize| self.text(self.first_tok(nodes[ops[k]]));
        let first = self.run(operands[0], Shape { tail: 0, ..shape });
        if ops.len() == 1 && !first.contains('\n') && !alternatives {
            // A pair: the right side may stay on the line, even broken, after a
            // short left side or when it opens a block.
            let col = end_col(shape.col, &first) + width(op_text(0)) + 2;
            let rhs = self.run(operands[1], Shape { col, ..shape });
            let control = self.is_control(operands[1].first().copied());
            let allow = !rhs.contains('\n')
                || (width(&first) <= INDENT && !control)
                || (first_line(&rhs).ends_with('{') && !control);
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
    pub(super) fn chain_with_prefix(
        &self,
        nodes: &[&Node],
        dot: usize,
        top: &[bool],
        shape: Shape,
    ) -> String {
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
    pub(super) fn chain(&self, nodes: &[&Node], shape: Shape) -> String {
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
        // A short root takes the links after it: `self.x`, `a.b()`. Short
        // as rustfmt counts it: within an indent of where its line's
        // indentation is (so after `x = `, no root is).
        let short = INDENT.saturating_sub(shape.col.saturating_sub(shape.indent));
        while children.len() > 1 && self.flat_nodes(&root).is_some_and(|r| width(&r) <= short) {
            root.extend(children.remove(0));
        }
        if children.len() == 1 && self.flat_nodes(&root).is_some_and(|r| width(&r) <= short) {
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
        // A root broken over lines whose last line is only its closing
        // brackets, at the chain's indent (`})`, `)`): the links go on at
        // that indent, as rustfmt has them.
        let closed = root_text.rsplit_once('\n').is_some_and(|(_, last)| {
            last.len() > shape.indent
                && last[..shape.indent].bytes().all(|b| b == b' ')
                && last[shape.indent..]
                    .chars()
                    .all(|c| matches!(c, ')' | '}' | ']' | '?'))
        });
        let child_shape = if closed {
            Shape::line(shape.indent, shape.tail)
        } else {
            child_shape
        };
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

    pub(super) fn group(&self, g: &Group, shape: Shape) -> String {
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

    pub(super) fn verbatim(&self, g: &Group) -> String {
        let (open, close) = (&self.toks[g.open], &self.toks[g.close]);
        format!(
            "{}{}{}",
            open.text,
            &self.source[open.span.end as usize..close.span.start as usize],
            close.text
        )
    }

    pub(super) fn block(&self, g: &Group, indent: usize) -> String {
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

    pub(super) fn list(&self, g: &Group, shape: Shape) -> String {
        if let Some(s) = self.flat_cached(g)
            && fits(&s, shape)
        {
            return s;
        }
        self.list_broken(g, shape)
    }

    /// [`Self::list`] when it doesn't stay on one line.
    pub(super) fn list_broken(&self, g: &Group, shape: Shape) -> String {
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
    pub(super) fn format_macro(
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
        // (The format string can't break: a longer one keeps its line, as
        // rustfmt's does.)
        let string = lines.len() - 2;
        if lines
            .iter()
            .enumerate()
            .any(|(k, l)| k != string && inner + width(l) > MAX_WIDTH)
        {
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
    pub(super) fn list_vertical(&self, g: &Group, elems: &Elems, shape: Shape) -> String {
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

    pub(super) fn flat_cached(&self, g: &Group) -> Option<String> {
        let key = g as *const Group as usize;
        if let Some(s) = self.flat_cache.borrow().get(&key) {
            return s.clone();
        }
        let s = self.flat_group(g);
        self.flat_cache.borrow_mut().insert(key, s.clone());
        s
    }

    /// Items filling lines, each with its comma.
    pub(super) fn fill(&self, open: &str, close: &str, items: &[String], indent: usize) -> String {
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
    pub(super) fn overflow(&self, g: &Group, elems: &Elems, shape: Shape) -> Option<String> {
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
        let last_shape = Shape {
            indent: shape.indent,
            col,
            tail: shape.tail + width(close),
        };
        let mut text = self.run(&last, last_shape);
        // `Err(format!(..))` too wide for one call's width, though it would
        // fit the line: as rustfmt, the last argument's own arguments break
        // (`Err(format!(` then each on a line). A tuple stays whole.
        if !text.contains('\n')
            && n == 1
            && width(&text) > g.kind.limit()
            && let Some((Node::Group(inner), before)) = last.split_last()
            && inner.kind == Kind::Args
            && !inner.tuple
            && !before.is_empty()
            && !inner.children.is_empty()
            && let Some(head) = self.flat_nodes(before)
        {
            text = head.clone()
                + &self.list_broken(
                    inner,
                    Shape {
                        col: col + width(&head),
                        ..last_shape
                    },
                );
        }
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
    /// when it's an `if` or a `match`, or ends in brackets (a call, tuple,
    /// struct, array or block).
    pub(super) fn can_overflow(&self, item: &[&Node], n: usize) -> bool {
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
        // `push(if x == 0 {`: an `if` (`else if` chains too) or a `match`,
        // whose conditions' operators are its own.
        // (Ending with its block: not `if .. { .. }.to_string()`.)
        if self.is_control(item.first().copied())
            && matches!(
                item.last(),
                Some(Node::Seq(..))
                    | Some(Node::Group(Group {
                        kind: Kind::Block | Kind::Arms,
                        ..
                    }))
            )
        {
            return true;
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
