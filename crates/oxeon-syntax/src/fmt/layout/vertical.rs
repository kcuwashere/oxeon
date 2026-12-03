//! A group's elements, and laying them out one per line.

use super::*;

impl Layout<'_> {
    pub(super) fn elements(&self, children: &[Node], kind: Kind) -> Elems {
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
    pub(super) fn push_elem(
        &self,
        children: &[Node],
        out: &mut Elems,
        mut e: Elem,
        next: &mut Vec<usize>,
    ) {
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

    pub(super) fn has_comments(&self, children: &[Node], elems: &Elems) -> bool {
        !elems.end.is_empty()
            || elems.items.iter().any(|e| {
                !e.leading.is_empty()
                    || e.trailing.is_some()
                    || children[e.body.clone()].iter().any(|n| self.is_comment(n))
            })
    }

    /// The items of a group, one per line at `indent`, without their
    /// brackets.
    pub(super) fn vertical(
        &self,
        children: &[Node],
        kind: Kind,
        elems: &Elems,
        indent: usize,
    ) -> String {
        self.vertical_with(children, kind, elems, indent, false)
    }

    /// [`Self::vertical`]; with `as_written`, the last item has a comma only
    /// if it had one.
    pub(super) fn vertical_with(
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
    pub(super) fn attr_len(&self, nodes: &[&Node]) -> Option<usize> {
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

    pub(super) fn has_where(&self, nodes: &[&Node]) -> bool {
        let top = self.top_level(nodes);
        nodes
            .iter()
            .zip(top)
            .any(|(n, top)| top && self.is_tok(n, T::Where))
    }

    /// One item of a group, with its separator.
    pub(super) fn element(&self, body: &[&Node], kind: Kind, indent: usize) -> String {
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

    pub(super) fn arm(&self, body: &[&Node], indent: usize) -> String {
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
}
