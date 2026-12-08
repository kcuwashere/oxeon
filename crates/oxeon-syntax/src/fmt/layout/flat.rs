//! Groups and runs on one line, when they fit.

use super::*;

impl Layout<'_> {
    pub(super) fn flat(&self, node: &Node) -> Option<String> {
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

    pub(super) fn flat_group(&self, g: &Group) -> Option<String> {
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
    pub(super) fn flat_nodes(&self, nodes: &[&Node]) -> Option<String> {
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
            // A link is a `.`: rustfmt's chain width doesn't count a `?`
            // (`conn.prepare("..")?` is no chain).
            if top[k] && self.class(node) == Some(Class::Dot) {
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
}
