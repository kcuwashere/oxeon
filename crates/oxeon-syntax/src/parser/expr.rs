//! Expressions, statements and blocks.
//!
//! Precedence, loosest first: assignment, range, `||`, `&&`, comparison,
//! `|`, `^`, `&`, shifts, `+ -`, `* / %`, `as`, unary, postfix.

use super::path::PathMode;
use super::{Parser, T};
use crate::ast::*;
use crate::lexer::TokenKind;
use oxeon_diagnostics::{Diagnostic, Span};

/// Context restrictions on expression parsing.
#[derive(Clone, Copy, Default)]
pub(crate) struct Restrictions {
    /// In `if`, `while`, `match` and `for` heads, `Path {` starts the body,
    /// not a struct literal.
    no_struct: bool,
}

const NO_STRUCT: Restrictions = Restrictions { no_struct: true };

/// Binding power of `&&`; let-chain scrutinees bind tighter than this.
const PREC_AND: u8 = 2;

fn binary_op(kind: TokenKind) -> Option<(BinaryOp, u8)> {
    use BinaryOp::*;
    Some(match kind {
        T::OrOr => (Or, 1),
        T::AndAnd => (And, PREC_AND),
        T::EqEq => (Eq, 3),
        T::Ne => (Ne, 3),
        T::Lt => (Lt, 3),
        T::Le => (Le, 3),
        T::Gt => (Gt, 3),
        T::Ge => (Ge, 3),
        T::Or => (BitOr, 4),
        T::Caret => (BitXor, 5),
        T::And => (BitAnd, 6),
        T::Shl => (Shl, 7),
        T::Shr => (Shr, 7),
        T::Plus => (Add, 8),
        T::Minus => (Sub, 8),
        T::Star => (Mul, 9),
        T::Slash => (Div, 9),
        T::Percent => (Rem, 9),
        _ => return None,
    })
}

const PREC_CAST: u8 = 10;

fn assign_op(kind: TokenKind) -> Option<BinaryOp> {
    use BinaryOp::*;
    Some(match kind {
        T::PlusEq => Add,
        T::MinusEq => Sub,
        T::StarEq => Mul,
        T::SlashEq => Div,
        T::PercentEq => Rem,
        T::CaretEq => BitXor,
        T::AndEq => BitAnd,
        T::OrEq => BitOr,
        T::ShlEq => Shl,
        T::ShrEq => Shr,
        _ => return None,
    })
}

/// `Trait::method` (or `<T as Trait>::method`) for a method of a trait the
/// compiler knows by name rather than by a definition (`Clone`,
/// `ToString`, `PartialEq`, ...), or `Type::method` for such a method of a
/// type (`P::clone` with `#[derive(Clone)]`, `String::clone`,
/// `u64::cmp`): the method call it stands for. Types' names start with a
/// capital or are primitives'; a module's function (`util::clone(x)`) is
/// left alone.
struct KnownMethod {
    method: Ident,
    /// `Into::<u64>::into`: the trait's argument, the target.
    turbofish: Option<GenericArgs>,
    /// `u64::cmp(&5, &x)`: the primitive type an unsuffixed number
    /// receiver has.
    primitive: Option<String>,
}

const NUMBER_TYPES: &[&str] = &[
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32",
    "f64",
];

/// Whether a path's segment names a type: a capital (`P`, `Self`,
/// `String`) or a primitive's name.
fn names_a_type(seg: &PathSegment) -> bool {
    let n = seg.ident.name.as_str();
    n.starts_with(|c: char| c.is_ascii_uppercase())
        || NUMBER_TYPES.contains(&n)
        || matches!(n, "str" | "bool" | "char")
}

/// The number type a segment names (`u64` in `u64::cmp`), if it does.
fn number_type(seg: &PathSegment) -> Option<String> {
    let n = seg.ident.name.as_str();
    NUMBER_TYPES.contains(&n).then(|| n.to_owned())
}

fn compiler_trait_method(path: &Path) -> Option<KnownMethod> {
    let [.., tr, method] = path.segments.as_slice() else {
        return None;
    };
    if method.args.is_some() {
        return None;
    }
    let known = matches!(
        (tr.ident.name.as_str(), method.ident.name.as_str()),
        ("Clone", "clone")
            | ("ToString", "to_string")
            | ("ToOwned", "to_owned")
            | ("PartialOrd", "partial_cmp")
            | ("Ord", "cmp" | "max" | "min" | "clamp")
            | ("Into", "into")
            | ("TryInto", "try_into")
    );
    if known {
        // `Into::<u64>::into(x)`: the trait's argument is what `x` becomes.
        // (The others' arguments, `PartialOrd::<Rhs>`, can't be said by a
        // method call.)
        let turbofish = match (&tr.args, method.ident.name.as_str()) {
            (None, _) => None,
            (Some(args @ GenericArgs::AngleBracketed { .. }), "into" | "try_into") => {
                Some(args.clone())
            }
            (Some(_), _) => return None,
        };
        return Some(KnownMethod {
            method: method.ident.clone(),
            turbofish,
            primitive: None,
        });
    }
    // `P::clone(&p)`, `String::to_owned`, `u64::cmp(&a, &b)`: through a
    // type. (`f32::max` and `Vec3::max` are the types' own methods, found
    // by path already.)
    let through_type = path.qself.is_none()
        && names_a_type(tr)
        && matches!(
            method.ident.name.as_str(),
            "clone" | "to_string" | "to_owned" | "into" | "try_into" | "cmp" | "partial_cmp"
        );
    through_type.then(|| KnownMethod {
        method: method.ident.clone(),
        turbofish: None,
        primitive: number_type(tr),
    })
}

/// `PartialEq::eq`, `PartialOrd::lt` and the like by path, or through a
/// type (`P::eq`, `u8::lt`): the operator they are, and the number type
/// the path names, if it does.
fn comparison_by_path(path: &Path) -> Option<(BinaryOp, Option<String>)> {
    let [.., tr, method] = path.segments.as_slice() else {
        return None;
    };
    if method.args.is_some() {
        return None;
    }
    let op = match method.ident.name.as_str() {
        "eq" => BinaryOp::Eq,
        "ne" => BinaryOp::Ne,
        "lt" => BinaryOp::Lt,
        "le" => BinaryOp::Le,
        "gt" => BinaryOp::Gt,
        "ge" => BinaryOp::Ge,
        _ => return None,
    };
    // (`PartialEq::<Rhs>::eq` isn't an operator's: left as a call.)
    let by_trait = match tr.ident.name.as_str() {
        "PartialEq" => Some(matches!(op, BinaryOp::Eq | BinaryOp::Ne)),
        "PartialOrd" => Some(!matches!(op, BinaryOp::Eq | BinaryOp::Ne)),
        _ => None,
    };
    if let Some(known) = by_trait {
        return (known && tr.args.is_none()).then_some((op, None));
    }
    (path.qself.is_none() && names_a_type(tr)).then(|| (op, number_type(tr)))
}

/// `&5` in `u64::cmp(&5, &x)`: the number gets the type the path names,
/// as Rust's `Self` gives it, rather than the default `i32` an unsuffixed
/// receiver would get.
fn suffix_number(e: &mut Expr, ty: &str) {
    match &mut e.kind {
        ExprKind::Ref { expr: inner, .. }
        | ExprKind::Paren(inner)
        | ExprKind::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => suffix_number(inner, ty),
        ExprKind::Lit(lit) => {
            // (An integer for a float type, `f64::max(1, ..)`, isn't Rust.)
            let fits = match lit.kind {
                LitKind::Int => !ty.starts_with('f'),
                LitKind::Float => ty.starts_with('f'),
                _ => false,
            };
            if fits && !NUMBER_TYPES.iter().any(|n| lit.text.ends_with(n)) {
                lit.text.push_str(ty);
            }
        }
        _ => {}
    }
}

/// `ToString::to_string`, `Clone::clone`, `Into::into`, `ToOwned::to_owned`
/// or `String::from` (any `T::from`) used as a value, not called: the
/// closure that calls it, `|value| value.to_string()` or
/// `|value| String::from(value)`. What these call is decided by the
/// argument's type (an impl of the compiler's own traits, `#[derive(Clone)]`,
/// the `From` impl for it), so the call has to be written out.
///
/// The parts get spans inside the path's, each different, because later
/// stages key their tables by span.
fn eta_expand(path: &Path) -> Option<Closure> {
    let [first, .., last] = path.segments.as_slice() else {
        return None;
    };
    let method_form = matches!(
        last.ident.name.as_str(),
        "to_string" | "clone" | "into" | "to_owned"
    );
    if !method_form && last.ident.name != "from" {
        return None;
    }
    let (s, e) = (path.span.start, path.span.end);
    let name = "value";
    let ident = |at: u32| Ident {
        name: name.to_owned(),
        span: Span::new(at, at + 1),
    };
    let param = ClosureParam {
        pat: Pat {
            kind: PatKind::Ident {
                by_ref: false,
                mutability: Mutability::Not,
                name: ident(s),
                sub: None,
            },
            span: Span::new(s, s + 1),
        },
        ty: None,
        span: Span::new(s, s + 1),
    };
    let use_of = |at: u32| {
        expr(
            ExprKind::Path(Path {
                global: false,
                segments: vec![PathSegment {
                    ident: ident(at),
                    args: None,
                }],
                span: Span::new(at, at + 1),
                qself: None,
            }),
            Span::new(at, at + 1),
        )
    };
    let body = if method_form {
        ExprKind::MethodCall {
            receiver: Box::new(use_of(last.ident.span.start)),
            method: last.ident.clone(),
            turbofish: None,
            args: Vec::new(),
        }
    } else {
        // Inside the first segment, or just after it: no name there.
        let at = first.ident.span.start + 1;
        ExprKind::Call {
            func: Box::new(expr(ExprKind::Path(path.clone()), Span::new(at, e))),
            args: vec![use_of(at)],
        }
    };
    Some(Closure {
        is_move: false,
        is_async: false,
        params: vec![param],
        ret: None,
        body: Box::new(expr(body, Span::new(s, e - 1))),
    })
}

fn expr(kind: ExprKind, span: Span) -> Expr {
    Expr {
        attrs: Vec::new(),
        kind,
        span,
    }
}

/// Whether an expression ends with a block, so as a statement it needs no `;`.
fn is_block_like(kind: &ExprKind) -> bool {
    matches!(
        kind,
        ExprKind::Block { .. }
            | ExprKind::Unsafe(_)
            | ExprKind::Const(_)
            | ExprKind::Async { .. }
            | ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::While { .. }
            | ExprKind::Loop { .. }
            | ExprKind::For { .. }
    ) || matches!(kind, ExprKind::MacroCall(m) if m.body.delimiter == Delimiter::Brace)
}

impl Parser<'_> {
    pub(crate) fn expr(&mut self) -> Option<Expr> {
        self.expr_with(Restrictions::default())
    }

    fn expr_with(&mut self, r: Restrictions) -> Option<Expr> {
        let start = self.start();
        let lhs = self.range_expr(r)?;
        self.assign_rest(start, lhs, r)
    }

    fn assign_rest(&mut self, start: u32, lhs: Expr, r: Restrictions) -> Option<Expr> {
        if self.at(T::Eq) {
            self.bump();
            let rhs = self.expr_with(r)?;
            return Some(expr(
                ExprKind::Assign {
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                self.span_from(start),
            ));
        }
        if let Some(op) = self.peek().and_then(assign_op) {
            self.bump();
            let rhs = self.expr_with(r)?;
            return Some(expr(
                ExprKind::AssignOp {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                self.span_from(start),
            ));
        }
        Some(lhs)
    }

    fn range_expr(&mut self, r: Restrictions) -> Option<Expr> {
        let start = self.start();
        if matches!(self.peek(), Some(T::DotDot | T::DotDotEq)) {
            return self.range_rest(start, None, r);
        }
        let lhs = self.binary_expr(0, r)?;
        if matches!(self.peek(), Some(T::DotDot | T::DotDotEq)) {
            return self.range_rest(start, Some(lhs), r);
        }
        Some(lhs)
    }

    fn range_rest(&mut self, start: u32, lhs: Option<Expr>, r: Restrictions) -> Option<Expr> {
        let inclusive = self.bump().kind == T::DotDotEq;
        let end = if self.can_begin_expr(r) {
            Some(Box::new(self.binary_expr(0, r)?))
        } else {
            None
        };
        if inclusive && end.is_none() {
            self.error_expected("range end after `..=`");
            return None;
        }
        Some(expr(
            ExprKind::Range {
                start: lhs.map(Box::new),
                end,
                inclusive,
            },
            self.span_from(start),
        ))
    }

    fn binary_expr(&mut self, min_prec: u8, r: Restrictions) -> Option<Expr> {
        let start = self.start();
        let lhs = self.unary_expr(r)?;
        self.binary_rest(start, lhs, min_prec, r)
    }

    fn binary_rest(
        &mut self,
        start: u32,
        mut lhs: Expr,
        min_prec: u8,
        r: Restrictions,
    ) -> Option<Expr> {
        loop {
            if self.at(T::As) {
                if PREC_CAST < min_prec {
                    break;
                }
                self.bump();
                let ty = self.ty_no_bounds()?;
                lhs = expr(
                    ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    self.span_from(start),
                );
                continue;
            }
            let Some((op, prec)) = self.peek().and_then(binary_op) else {
                break;
            };
            if prec < min_prec {
                break;
            }
            self.bump();
            let rhs = self.binary_expr(prec + 1, r)?;
            lhs = expr(
                ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                self.span_from(start),
            );
        }
        Some(lhs)
    }

    fn unary_expr(&mut self, r: Restrictions) -> Option<Expr> {
        let start = self.start();
        let op = match self.peek() {
            Some(T::Minus) => Some(UnaryOp::Neg),
            Some(T::Not) => Some(UnaryOp::Not),
            Some(T::Star) => Some(UnaryOp::Deref),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let operand = self.unary_expr(r)?;
            return Some(expr(
                ExprKind::Unary {
                    op,
                    expr: Box::new(operand),
                },
                self.span_from(start),
            ));
        }
        if self.at(T::And) || self.at(T::AndAnd) {
            self.eat_split(T::And);
            let mutability = self.mutability();
            let operand = self.unary_expr(r)?;
            return Some(expr(
                ExprKind::Ref {
                    mutability,
                    expr: Box::new(operand),
                },
                self.span_from(start),
            ));
        }
        let primary = self.primary_expr(r)?;
        self.postfix_rest(start, primary)
    }

    fn postfix_rest(&mut self, start: u32, mut e: Expr) -> Option<Expr> {
        loop {
            match self.peek() {
                Some(T::Question) => {
                    self.bump();
                    e = expr(ExprKind::Try(Box::new(e)), self.span_from(start));
                }
                Some(T::OpenParen) => {
                    let mut args = self.call_args()?;
                    // `AssertUnwindSafe(f)` (`std::panic`'s) is `f`: Oxeon
                    // doesn't check `UnwindSafe`, and the wrapper only
                    // tells Rust's checker so.
                    if let ExprKind::Path(path) = &e.kind
                        && path
                            .segments
                            .last()
                            .is_some_and(|s| s.ident.name == "AssertUnwindSafe")
                        && args.len() == 1
                    {
                        e = args.remove(0);
                        continue;
                    }
                    // `Clone::clone(&v)`, `ToString::to_string(&x)`: the
                    // method on its first argument, as `v.clone()`. These
                    // traits are the compiler's, known by name, with no
                    // definitions to call by path. So is `P::clone(&p)`
                    // through a type that derives them.
                    // `PartialEq::eq(&a, &b)` (or `P::eq`): `a == b` (and
                    // `ne`, `lt`, `le`, `gt`, `ge`).
                    if let ExprKind::Path(path) = &e.kind
                        && let Some((op, number)) = comparison_by_path(path)
                        && args.len() == 2
                    {
                        if let Some(ty) = &number {
                            args.iter_mut().for_each(|a| suffix_number(a, ty));
                        }
                        let span = self.span_from(start);
                        // (`&a` is `a`: the reference's own value.)
                        let deref = |a: Expr| {
                            if let ExprKind::Ref { expr: inner, .. } = a.kind {
                                return *inner;
                            }
                            let at = a.span;
                            expr(
                                ExprKind::Unary {
                                    op: UnaryOp::Deref,
                                    expr: Box::new(a),
                                },
                                at,
                            )
                        };
                        let rhs = deref(args.pop().expect("two"));
                        let lhs = deref(args.pop().expect("two"));
                        e = expr(
                            ExprKind::Binary {
                                op,
                                lhs: Box::new(lhs),
                                rhs: Box::new(rhs),
                            },
                            span,
                        );
                        continue;
                    }
                    if let ExprKind::Path(path) = &e.kind
                        && let Some(known) = compiler_trait_method(path)
                        && !args.is_empty()
                    {
                        let mut receiver = args.remove(0);
                        if let Some(ty) = &known.primitive {
                            suffix_number(&mut receiver, ty);
                        }
                        e = expr(
                            ExprKind::MethodCall {
                                receiver: Box::new(receiver),
                                method: known.method,
                                turbofish: known.turbofish,
                                args,
                            },
                            self.span_from(start),
                        );
                        continue;
                    }
                    e = expr(
                        ExprKind::Call {
                            func: Box::new(e),
                            args,
                        },
                        self.span_from(start),
                    );
                }
                Some(T::OpenBracket) => {
                    self.bump();
                    let index = self.expr()?;
                    self.expect(T::CloseBracket)?;
                    e = expr(
                        ExprKind::Index {
                            expr: Box::new(e),
                            index: Box::new(index),
                        },
                        self.span_from(start),
                    );
                }
                Some(T::Dot) => {
                    self.bump();
                    e = self.dot_rest(start, e)?;
                }
                _ => return Some(e),
            }
        }
    }

    /// What follows a `.`: `.await`, `.field`, `.0`, `.method::<T>(args)`.
    fn dot_rest(&mut self, start: u32, receiver: Expr) -> Option<Expr> {
        match self.peek() {
            Some(T::Await) => {
                self.bump();
                Some(expr(
                    ExprKind::Await(Box::new(receiver)),
                    self.span_from(start),
                ))
            }
            Some(T::Int) => {
                let name = self.bump_as_ident();
                Some(expr(
                    ExprKind::Field {
                        expr: Box::new(receiver),
                        name,
                    },
                    self.span_from(start),
                ))
            }
            Some(T::Float) => {
                // `x.0.1` lexes as `x`, `.`, `0.1`: split into two field accesses.
                let token = self.bump();
                let text = &self.source[token.span.range()];
                let Some((a, b)) = text.split_once('.').filter(|(a, b)| {
                    a.bytes().all(|c| c.is_ascii_digit())
                        && b.bytes().all(|c| c.is_ascii_digit())
                        && !b.is_empty()
                }) else {
                    self.error("expected field name or tuple index", token.span);
                    return None;
                };
                let s = token.span.start;
                let first = Ident {
                    name: a.to_owned(),
                    span: Span::new(s, s + a.len() as u32),
                };
                let second_start = s + a.len() as u32 + 1;
                let second = Ident {
                    name: b.to_owned(),
                    span: Span::new(second_start, token.span.end),
                };
                let inner = expr(
                    ExprKind::Field {
                        expr: Box::new(receiver),
                        name: first,
                    },
                    Span::new(start, s + a.len() as u32),
                );
                Some(expr(
                    ExprKind::Field {
                        expr: Box::new(inner),
                        name: second,
                    },
                    self.span_from(start),
                ))
            }
            Some(T::Ident) => {
                let name = self.ident()?;
                let turbofish = if self.at(T::PathSep) && self.nth_at(1, T::Lt) {
                    self.bump();
                    Some(self.angle_args()?)
                } else {
                    None
                };
                if self.at(T::OpenParen) {
                    let args = self.call_args()?;
                    Some(expr(
                        ExprKind::MethodCall {
                            receiver: Box::new(receiver),
                            method: name,
                            turbofish,
                            args,
                        },
                        self.span_from(start),
                    ))
                } else {
                    if turbofish.is_some() {
                        self.error_expected("`(`");
                        return None;
                    }
                    Some(expr(
                        ExprKind::Field {
                            expr: Box::new(receiver),
                            name,
                        },
                        self.span_from(start),
                    ))
                }
            }
            _ => {
                self.error_expected("field name or method");
                None
            }
        }
    }

    fn call_args(&mut self) -> Option<Vec<Expr>> {
        self.comma_list(T::OpenParen, T::CloseParen, |p| p.expr())
    }

    pub(crate) fn can_begin_expr(&self, r: Restrictions) -> bool {
        match self.peek() {
            Some(T::OpenBrace) => !r.no_struct,
            Some(kind) => matches!(
                kind,
                T::Int
                    | T::Float
                    | T::Str
                    | T::ByteStr
                    | T::Char
                    | T::Byte
                    | T::True
                    | T::False
                    | T::Ident
                    | T::SelfValue
                    | T::SelfType
                    | T::Super
                    | T::Crate
                    | T::PathSep
                    | T::OpenParen
                    | T::OpenBracket
                    | T::Minus
                    | T::Not
                    | T::Star
                    | T::And
                    | T::AndAnd
                    | T::Or
                    | T::OrOr
                    | T::DotDot
                    | T::DotDotEq
                    | T::Lifetime
                    | T::If
                    | T::Match
                    | T::Loop
                    | T::While
                    | T::For
                    | T::Unsafe
                    | T::Async
                    | T::Move
                    | T::Return
                    | T::Break
                    | T::Continue
                    | T::Let
                    | T::Const
                    | T::Pound
            ),
            None => false,
        }
    }

    /// A literal, optionally negated: used by patterns and const arguments.
    pub(crate) fn lit_expr(&mut self) -> Option<Expr> {
        let start = self.start();
        if self.eat(T::Minus) {
            let operand = self.lit_expr()?;
            return Some(expr(
                ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(operand),
                },
                self.span_from(start),
            ));
        }
        let kind = match self.peek() {
            Some(T::Int) => LitKind::Int,
            Some(T::Float) => LitKind::Float,
            Some(T::Str) => LitKind::Str,
            Some(T::ByteStr) => LitKind::ByteStr,
            Some(T::Char) => LitKind::Char,
            Some(T::Byte) => LitKind::Byte,
            Some(T::True | T::False) => LitKind::Bool,
            _ => {
                self.error_expected("literal");
                return None;
            }
        };
        let text = self.current_text().to_owned();
        self.bump();
        Some(expr(
            ExprKind::Lit(Lit { kind, text }),
            self.span_from(start),
        ))
    }

    fn primary_expr(&mut self, r: Restrictions) -> Option<Expr> {
        let start = self.start();
        let attrs = self.outer_attrs()?;
        let mut e = self.primary_expr_inner(start, r)?;
        e.attrs = attrs;
        Some(e)
    }

    fn primary_expr_inner(&mut self, start: u32, r: Restrictions) -> Option<Expr> {
        let kind = match self.peek() {
            Some(
                T::Int | T::Float | T::Str | T::ByteStr | T::Char | T::Byte | T::True | T::False,
            ) => {
                return self.lit_expr();
            }
            Some(T::OpenParen) => {
                self.bump();
                let mut elems = Vec::new();
                let mut trailing_comma = false;
                while !self.at(T::CloseParen) && !self.at_eof() {
                    elems.push(self.expr()?);
                    trailing_comma = self.eat(T::Comma);
                    if !trailing_comma {
                        break;
                    }
                }
                self.expect(T::CloseParen)?;
                if elems.len() == 1 && !trailing_comma {
                    ExprKind::Paren(Box::new(elems.pop().expect("one element")))
                } else {
                    ExprKind::Tuple(elems)
                }
            }
            Some(T::OpenBracket) => {
                self.bump();
                if self.eat(T::CloseBracket) {
                    ExprKind::Array(Vec::new())
                } else {
                    let first = self.expr()?;
                    if self.eat(T::Semi) {
                        let count = self.expr()?;
                        self.expect(T::CloseBracket)?;
                        ExprKind::ArrayRepeat {
                            value: Box::new(first),
                            count: Box::new(count),
                        }
                    } else {
                        let mut elems = vec![first];
                        while self.eat(T::Comma) {
                            if self.at(T::CloseBracket) {
                                break;
                            }
                            elems.push(self.expr()?);
                        }
                        self.expect(T::CloseBracket)?;
                        ExprKind::Array(elems)
                    }
                }
            }
            Some(T::OpenBrace) => ExprKind::Block {
                label: None,
                block: self.block()?,
            },
            Some(T::Unsafe) => {
                self.bump();
                ExprKind::Unsafe(self.block()?)
            }
            Some(T::Const) if self.nth_at(1, T::OpenBrace) => {
                self.bump();
                ExprKind::Const(self.block()?)
            }
            Some(T::Async)
                if matches!(self.nth(1), Some(T::Move | T::OpenBrace))
                    && !self.closure_after_async() =>
            {
                self.bump();
                let is_move = self.eat(T::Move);
                ExprKind::Async {
                    is_move,
                    block: self.block()?,
                }
            }
            Some(T::Async | T::Move | T::Or | T::OrOr) => ExprKind::Closure(self.closure()?),
            Some(T::Lifetime) => {
                let label = self.lifetime()?;
                self.expect(T::Colon)?;
                match self.peek() {
                    Some(T::Loop) => self.loop_expr(Some(label))?,
                    Some(T::While) => self.while_expr(Some(label))?,
                    Some(T::For) => self.for_expr(Some(label))?,
                    Some(T::OpenBrace) => ExprKind::Block {
                        label: Some(label),
                        block: self.block()?,
                    },
                    _ => {
                        self.error_expected("`loop`, `while`, `for` or block after label");
                        return None;
                    }
                }
            }
            Some(T::If) => self.if_expr()?,
            Some(T::Match) => self.match_expr()?,
            Some(T::Loop) => self.loop_expr(None)?,
            Some(T::While) => self.while_expr(None)?,
            Some(T::For) => self.for_expr(None)?,
            Some(T::Let) => {
                self.bump();
                let pat = self.pat()?;
                self.expect(T::Eq)?;
                let scrutinee = self.let_scrutinee(r)?;
                ExprKind::Let {
                    pat: Box::new(pat),
                    expr: Box::new(scrutinee),
                }
            }
            Some(T::Return) => {
                self.bump();
                let value = if self.can_begin_expr(r) {
                    Some(Box::new(self.expr_with(r)?))
                } else {
                    None
                };
                ExprKind::Return(value)
            }
            Some(T::Break) => {
                self.bump();
                let label = self.opt_lifetime();
                let value = if self.can_begin_expr(r) {
                    Some(Box::new(self.expr_with(r)?))
                } else {
                    None
                };
                ExprKind::Break { label, value }
            }
            Some(T::Continue) => {
                self.bump();
                ExprKind::Continue {
                    label: self.opt_lifetime(),
                }
            }
            // `<Sq as Shape>::sides()`, `<&u8 as Show>::show(..)`: the
            // trait's `sides`, with the type as its `Self`. `<Vec<u8>>::new()`:
            // the type's own path, with what follows it.
            Some(T::Lt) => {
                let Some(TyKind::QualifiedPath {
                    self_ty,
                    trait_ref,
                    rest,
                }) = self.qualified_path_ty()
                else {
                    return None;
                };
                let path = match (trait_ref, &self_ty.kind) {
                    (Some(tr), _) => {
                        let mut segments = tr.segments;
                        segments.extend(rest);
                        Path {
                            global: tr.global,
                            segments,
                            span: self.span_from(start),
                            qself: Some(self_ty),
                        }
                    }
                    (None, TyKind::Path(p)) => {
                        let mut segments = p.segments.clone();
                        segments.extend(rest);
                        Path {
                            global: p.global,
                            segments,
                            span: self.span_from(start),
                            qself: None,
                        }
                    }
                    (None, _) => {
                        self.error(
                            "a qualified path on a type that isn't a name needs its trait: `<&T as Trait>::f`",
                            self.span_from(start),
                        );
                        return None;
                    }
                };
                // `map(<u32 as Clone>::clone)`: as `Clone::clone` is.
                match eta_expand(&path) {
                    Some(closure) if !self.at(T::OpenParen) => ExprKind::Closure(closure),
                    _ => ExprKind::Path(path),
                }
            }
            _ if self.at_path_start() => {
                let path = self.path(PathMode::Expr)?;
                if self.at(T::Not)
                    && matches!(
                        self.nth(1),
                        Some(T::OpenParen | T::OpenBracket | T::OpenBrace)
                    )
                {
                    self.bump();
                    let args = self.macro_args(&path);
                    let body = self.token_tree()?;
                    ExprKind::MacroCall(MacroCall {
                        path,
                        body,
                        span: self.span_from(start),
                        args,
                    })
                } else if self.at(T::OpenBrace) && !r.no_struct {
                    self.struct_expr(path)?
                } else if !self.at(T::OpenParen)
                    && let Some(closure) = eta_expand(&path)
                {
                    ExprKind::Closure(closure)
                } else {
                    ExprKind::Path(path)
                }
            }
            _ => {
                self.error_expected("expression");
                return None;
            }
        };
        Some(expr(kind, self.span_from(start)))
    }

    /// The arguments of a built-in macro whose arguments are expressions
    /// (`vec!`), parsed from the opening delimiter. The parser then goes
    /// back there, so the call keeps its tokens too.
    fn macro_args(&mut self, path: &Path) -> Option<MacroArgs> {
        let name = path.segments.last().map(|s| s.ident.name.as_str());
        if let Some(level) = name.and_then(crate::format::Level::of_macro) {
            let (pos, prev_end) = (self.pos, self.prev_end);
            let mut args = self.format_args(level);
            self.pos = pos;
            self.prev_end = prev_end;
            // `writeln!` ends the line.
            if name == Some("writeln")
                && let Some(MacroArgs::Format(f)) = &mut args
            {
                f.pieces.push(FormatPiece::Text("\n".to_owned()));
            }
            return args;
        }
        if path.as_ident().is_some_and(|i| i.name == "matches") {
            return self.matches_args();
        }
        if let Some(name) = path.as_ident().filter(|i| i.name == "children") {
            return self.children_args(name.span);
        }
        if path.as_ident().is_none_or(|i| i.name != "vec") {
            return None;
        }
        let (pos, prev_end) = (self.pos, self.prev_end);
        let close = match self.peek() {
            Some(T::OpenParen) => T::CloseParen,
            Some(T::OpenBracket) => T::CloseBracket,
            _ => return None,
        };
        let args = (|| {
            self.bump();
            if self.eat(close) {
                return Some(MacroArgs::List(Vec::new()));
            }
            let first = self.expr()?;
            if self.eat(T::Semi) {
                let count = self.expr()?;
                self.expect(close)?;
                return Some(MacroArgs::Repeat {
                    value: Box::new(first),
                    count: Box::new(count),
                });
            }
            let mut items = vec![first];
            while self.eat(T::Comma) {
                if self.at(close) {
                    break;
                }
                items.push(self.expr()?);
            }
            self.expect(close)?;
            Some(MacroArgs::List(items))
        })();
        self.pos = pos;
        self.prev_end = prev_end;
        args
    }

    /// Bevy's `children![a, b]`, from the opening delimiter, as what it
    /// does: `bevy::Children::spawn((a, b,))`, each bundle in the tuple
    /// spawned as a child (Bevy wraps each in its `Spawn`, which
    /// `Children::spawn` takes too). The parts made for it have places of
    /// their own, as types and names are kept by place: the call is
    /// `children!`, its path `children` (`bevy` its first character,
    /// `Children` the second, `spawn` the rest), and the tuple the
    /// delimiters. The parser then goes back to the delimiter, as in
    /// [`Self::macro_args`].
    fn children_args(&mut self, name: Span) -> Option<MacroArgs> {
        let (pos, prev_end) = (self.pos, self.prev_end);
        let close = match self.peek() {
            Some(T::OpenParen) => T::CloseParen,
            Some(T::OpenBracket) => T::CloseBracket,
            Some(T::OpenBrace) => T::CloseBrace,
            _ => return None,
        };
        let bang_end = self.start();
        let open = self.start();
        let args = (|| {
            self.bump();
            let mut children = Vec::new();
            while !self.at(close) {
                children.push(self.expr()?);
                if self.at(close) {
                    break;
                }
                self.expect(T::Comma)?;
            }
            self.expect(close)?;
            let tuple = expr(ExprKind::Tuple(children), self.span_from(open));
            let s = name.start;
            let segment = |text: &str, span: Span| PathSegment {
                ident: Ident {
                    name: text.to_owned(),
                    span,
                },
                args: None,
            };
            let path = Path {
                global: false,
                segments: vec![
                    segment("bevy", Span::new(s, s + 1)),
                    segment("Children", Span::new(s + 1, s + 2)),
                    segment("spawn", Span::new(s + 2, name.end)),
                ],
                span: name,
                qself: None,
            };
            let func = expr(ExprKind::Path(path), name);
            Some(MacroArgs::Expansion(Box::new(expr(
                ExprKind::Call {
                    func: Box::new(func),
                    args: vec![tuple],
                },
                Span::new(name.start, bang_end),
            ))))
        })();
        self.pos = pos;
        self.prev_end = prev_end;
        args
    }

    /// `matches!`'s arguments, from the opening delimiter: a value, a
    /// pattern, and perhaps `if` and a guard. The parser then goes back
    /// there, as in [`Self::macro_args`].
    fn matches_args(&mut self) -> Option<MacroArgs> {
        let (pos, prev_end) = (self.pos, self.prev_end);
        let close = match self.peek() {
            Some(T::OpenParen) => T::CloseParen,
            Some(T::OpenBracket) => T::CloseBracket,
            Some(T::OpenBrace) => T::CloseBrace,
            _ => return None,
        };
        let args = (|| {
            self.bump();
            let value = self.expr()?;
            self.expect(T::Comma)?;
            let pat = self.pat()?;
            let guard = if self.eat(T::If) {
                Some(Box::new(self.expr()?))
            } else {
                None
            };
            self.eat(T::Comma);
            self.expect(close)?;
            Some(MacroArgs::Matches {
                value: Box::new(value),
                pat: Box::new(pat),
                guard,
            })
        })();
        self.pos = pos;
        self.prev_end = prev_end;
        args
    }

    /// The arguments of a logging macro, from the opening delimiter:
    /// `("x = {x}, y = {}", y, z = 1)`.
    fn format_args(&mut self, level: crate::format::Level) -> Option<MacroArgs> {
        use crate::format::{self, ArgRef, RawPiece};
        let close = match self.peek() {
            Some(T::OpenParen) => T::CloseParen,
            Some(T::OpenBracket) => T::CloseBracket,
            Some(T::OpenBrace) => T::CloseBrace,
            _ => return None,
        };
        self.bump();
        // `write!(f, ..)`: where to, first; `assert!(cond, ..)` and
        // `assert_eq!(a, b, ..)`: what's asserted. They go last, after the
        // message's arguments.
        let leading = match level {
            format::Level::Write | format::Level::Assert => 1,
            format::Level::AssertEq | format::Level::AssertNe => 2,
            _ => 0,
        };
        let mut dest = Vec::new();
        for _ in 0..leading {
            dest.push(self.expr()?);
            if self.eat(T::Comma) {
                continue;
            }
            if self.at(close) && level != format::Level::Write {
                break;
            }
            let span = self.current_span();
            self.error("expected `,`", span);
            return None;
        }
        if dest.len() < leading {
            let span = self.current_span();
            self.error(
                format!(
                    "`{}!` needs {leading} arguments before its message",
                    level.name()
                ),
                span,
            );
            return None;
        }
        if self.eat(close) {
            if level == format::Level::Write {
                let span = self.current_span();
                self.error("`write!` needs a format string after where it writes", span);
                return None;
            }
            // `assert!(cond)`: `assertion failed: cond`, as Rust says it.
            let pieces = match (level, dest.first()) {
                (format::Level::Assert, Some(cond)) => vec![FormatPiece::Text(format!(
                    "assertion failed: {}",
                    &self.source[cond.span.start as usize..cond.span.end as usize]
                ))],
                _ => Vec::new(),
            };
            return Some(MacroArgs::Format(Box::new(FormatArgs {
                level,
                pieces,
                args: dest,
            })));
        }
        if !self.at(T::Str) {
            let span = self.current_span();
            self.error("format argument must be a string literal", span);
            return None;
        }
        let literal = self.current_span();
        let raw = format::parse(self.current_text(), literal.start);
        self.bump();
        // The arguments after the string: positional ones, then `name = ..`.
        let mut args: Vec<Expr> = Vec::new();
        let mut names: Vec<(String, Span)> = Vec::new();
        while self.eat(T::Comma) {
            if self.at(close) {
                break;
            }
            if self.at(T::Ident) && self.nth_at(1, T::Eq) {
                let name = self.ident()?;
                self.bump();
                names.push((name.name, name.span));
                args.push(self.expr()?);
            } else {
                if !names.is_empty() {
                    let span = self.current_span();
                    self.error("positional arguments can't follow named arguments", span);
                    return None;
                }
                args.push(self.expr()?);
            }
        }
        self.expect(close)?;
        let raw = match raw {
            Ok(raw) => raw,
            Err(e) => {
                self.diagnostics.push(Diagnostic::error(e.message, e.span));
                return None;
            }
        };
        let positional = args.len() - names.len();
        let explicit = args.len();
        let mut used = vec![false; explicit];
        let mut next = 0;
        let mut pieces = Vec::new();
        let mut errors = Vec::new();
        // A placeholder's argument, as an index into `args`: a name not
        // given as an argument is a variable, captured after them.
        let resolve = |arg: ArgRef,
                       next: &mut usize,
                       args: &mut Vec<Expr>,
                       used: &mut Vec<bool>,
                       errors: &mut Vec<(usize, Span)>,
                       span: Span|
         -> usize {
            let index = match arg {
                ArgRef::Next => {
                    *next += 1;
                    *next - 1
                }
                ArgRef::Index(i) => i,
                ArgRef::Name(name, name_span) => {
                    if let Some(i) = names.iter().position(|(n, _)| *n == name) {
                        positional + i
                    } else {
                        let found = args[explicit..].iter().position(|a| {
                            matches!(&a.kind, ExprKind::Path(p)
                                    if p.as_ident().is_some_and(|i| i.name == name))
                        });
                        let index = found.map_or(args.len(), |i| explicit + i);
                        if found.is_none() {
                            let ident = Ident {
                                name,
                                span: name_span,
                            };
                            let path = Path {
                                global: false,
                                segments: vec![PathSegment { ident, args: None }],
                                span: name_span,
                                qself: None,
                            };
                            args.push(expr(ExprKind::Path(path), name_span));
                        }
                        return index;
                    }
                }
            };
            match used.get_mut(index) {
                Some(u) => *u = true,
                None => errors.push((index, span)),
            }
            index
        };
        for piece in raw {
            let (arg, mut spec, span, width, precision) = match piece {
                RawPiece::Text(t) => {
                    pieces.push(FormatPiece::Text(t));
                    continue;
                }
                RawPiece::Arg {
                    arg,
                    spec,
                    span,
                    width,
                    precision,
                } => (arg, spec, span, width, precision),
            };
            // The width's and precision's arguments come first (`{:.*}`
            // takes the precision before the value, as in Rust).
            if let Some(w) = width {
                spec.width_arg = Some(resolve(
                    w,
                    &mut next,
                    &mut args,
                    &mut used,
                    &mut errors,
                    span,
                ));
            }
            if let Some(p) = precision {
                spec.precision_arg = Some(resolve(
                    p,
                    &mut next,
                    &mut args,
                    &mut used,
                    &mut errors,
                    span,
                ));
            }
            let index = resolve(arg, &mut next, &mut args, &mut used, &mut errors, span);
            pieces.push(FormatPiece::Arg { index, spec, span });
        }
        let count = |n: usize| match n {
            0 => "no arguments were given".to_owned(),
            1 => "there is 1 argument".to_owned(),
            n => format!("there are {n} arguments"),
        };
        let ok = errors.is_empty();
        for (index, span) in errors {
            self.diagnostics.push(Diagnostic::error(
                format!(
                    "invalid reference to positional argument {index} ({})",
                    count(explicit)
                ),
                span,
            ));
        }
        let mut ok = ok;
        for (i, used) in used.iter().enumerate() {
            if !used {
                ok = false;
                let message = if i < positional {
                    "argument never used"
                } else {
                    "named argument never used"
                };
                let span = if i < positional {
                    args[i].span
                } else {
                    names[i - positional].1.to(args[i].span)
                };
                self.diagnostics.push(
                    Diagnostic::error(message, span)
                        .with_help("add a placeholder for it to the format string, like `{}`"),
                );
            }
        }
        // The destination of `write!` goes last, after the arguments the
        // pieces refer to.
        args.extend(dest);
        ok.then(|| {
            MacroArgs::Format(Box::new(FormatArgs {
                level,
                pieces,
                args,
            }))
        })
    }

    /// `async move |x| ..` and `async |x| ..` are closures, not async blocks.
    fn closure_after_async(&self) -> bool {
        let n = if self.nth_at(1, T::Move) { 2 } else { 1 };
        matches!(self.nth(n), Some(T::Or | T::OrOr))
    }

    /// The expression after `let PAT =` in a condition: binds tighter than `&&`.
    fn let_scrutinee(&mut self, r: Restrictions) -> Option<Expr> {
        self.binary_expr(PREC_AND + 1, r)
    }

    fn struct_expr(&mut self, path: Path) -> Option<ExprKind> {
        self.expect(T::OpenBrace)?;
        let mut fields = Vec::new();
        let mut base = None;
        while !self.at(T::CloseBrace) && !self.at_eof() {
            if self.eat(T::DotDot) {
                base = Some(Box::new(self.expr()?));
                break;
            }
            let start = self.start();
            let name = if self.at(T::Int) {
                self.bump_as_ident()
            } else {
                self.ident()?
            };
            let value = if self.eat(T::Colon) {
                Some(self.expr()?)
            } else {
                None
            };
            fields.push(FieldInit {
                name,
                value,
                span: self.span_from(start),
            });
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::CloseBrace)?;
        Some(ExprKind::Struct { path, fields, base })
    }

    fn closure(&mut self) -> Option<Closure> {
        let is_async = self.eat(T::Async);
        let is_move = self.eat(T::Move);
        let mut params = Vec::new();
        if !self.eat(T::OrOr) {
            self.expect(T::Or)?;
            while !self.at(T::Or) && !self.at_eof() {
                let start = self.start();
                self.outer_attrs()?;
                let pat = self.pat_no_alt()?;
                let ty = if self.eat(T::Colon) {
                    Some(self.ty_no_bounds()?)
                } else {
                    None
                };
                params.push(ClosureParam {
                    pat,
                    ty,
                    span: self.span_from(start),
                });
                if !self.eat(T::Comma) {
                    break;
                }
            }
            self.expect(T::Or)?;
        }
        let (ret, body) = if self.eat(T::RArrow) {
            let ret = self.ty_no_bounds()?;
            let start = self.start();
            let block = self.block()?;
            (
                Some(ret),
                expr(
                    ExprKind::Block { label: None, block },
                    self.span_from(start),
                ),
            )
        } else {
            (None, self.expr()?)
        };
        Some(Closure {
            is_move,
            is_async,
            params,
            ret,
            body: Box::new(body),
        })
    }

    fn if_expr(&mut self) -> Option<ExprKind> {
        self.expect(T::If)?;
        let cond = self.expr_with(NO_STRUCT)?;
        let then = self.block()?;
        let else_ = if self.eat(T::Else) {
            let start = self.start();
            if self.at(T::If) {
                let kind = self.if_expr()?;
                Some(Box::new(expr(kind, self.span_from(start))))
            } else {
                let block = self.block()?;
                Some(Box::new(expr(
                    ExprKind::Block { label: None, block },
                    self.span_from(start),
                )))
            }
        } else {
            None
        };
        Some(ExprKind::If {
            cond: Box::new(cond),
            then,
            else_,
        })
    }

    fn match_expr(&mut self) -> Option<ExprKind> {
        self.expect(T::Match)?;
        let scrutinee = self.expr_with(NO_STRUCT)?;
        self.expect(T::OpenBrace)?;
        self.inner_attrs()?;
        let mut arms = Vec::new();
        while !self.at(T::CloseBrace) && !self.at_eof() {
            let start = self.start();
            let attrs = self.outer_attrs()?;
            let pat = self.pat()?;
            let guard = if self.eat(T::If) {
                Some(self.expr()?)
            } else {
                None
            };
            self.expect(T::FatArrow)?;
            let body = if self.at_block_like_start() {
                let body_start = self.start();
                let e = self.block_like_expr()?;
                // Only method calls and `?` continue a block body: `{ .. }.len()`.
                if matches!(self.peek(), Some(T::Dot | T::Question)) {
                    let e = self.postfix_rest(body_start, e)?;
                    self.binary_rest(body_start, e, 0, Restrictions::default())?
                } else {
                    e
                }
            } else {
                self.expr()?
            };
            let needs_comma = !is_block_like(&body.kind);
            arms.push(MatchArm {
                attrs,
                pat,
                guard,
                body,
                span: self.span_from(start),
            });
            if !self.eat(T::Comma) && needs_comma && !self.at(T::CloseBrace) {
                self.error_expected("`,` or `}` after match arm");
                return None;
            }
        }
        self.expect(T::CloseBrace)?;
        Some(ExprKind::Match {
            scrutinee: Box::new(scrutinee),
            arms,
        })
    }

    fn loop_expr(&mut self, label: Option<Lifetime>) -> Option<ExprKind> {
        self.expect(T::Loop)?;
        Some(ExprKind::Loop {
            label,
            body: self.block()?,
        })
    }

    fn while_expr(&mut self, label: Option<Lifetime>) -> Option<ExprKind> {
        self.expect(T::While)?;
        let cond = self.expr_with(NO_STRUCT)?;
        let body = self.block()?;
        Some(ExprKind::While {
            label,
            cond: Box::new(cond),
            body,
        })
    }

    fn for_expr(&mut self, label: Option<Lifetime>) -> Option<ExprKind> {
        self.expect(T::For)?;
        let pat = self.pat()?;
        self.expect(T::In)?;
        let iter = self.expr_with(NO_STRUCT)?;
        let body = self.block()?;
        Some(ExprKind::For {
            label,
            pat: Box::new(pat),
            iter: Box::new(iter),
            body,
        })
    }

    // ---- Blocks and statements ----------------------------------------------

    pub(crate) fn block(&mut self) -> Option<Block> {
        let start = self.start();
        self.expect(T::OpenBrace)?;
        self.inner_attrs()?;
        let mut stmts = Vec::new();
        while !self.at(T::CloseBrace) && !self.at_eof() {
            let before = self.pos;
            match self.stmt() {
                Some(stmt) => stmts.push(stmt),
                None => {
                    self.recover_stmt();
                    if self.pos == before && !self.at(T::CloseBrace) {
                        self.bump();
                    }
                }
            }
        }
        self.expect(T::CloseBrace)?;
        Some(Block {
            stmts,
            span: self.span_from(start),
        })
    }

    /// Whether the current tokens start an expression that ends in a block.
    fn at_block_like_start(&self) -> bool {
        match self.peek() {
            Some(T::OpenBrace | T::If | T::Match | T::Loop | T::While | T::For) => true,
            Some(T::Unsafe | T::Const) => self.nth_at(1, T::OpenBrace),
            Some(T::Async) => {
                self.nth_at(1, T::OpenBrace)
                    || (self.nth_at(1, T::Move) && self.nth_at(2, T::OpenBrace))
            }
            Some(T::Lifetime) => self.nth_at(1, T::Colon),
            _ => self.at_brace_macro(),
        }
    }

    /// `path::to::name! { ... }`
    fn at_brace_macro(&self) -> bool {
        let mut n = 0;
        if self.nth_at(0, T::PathSep) {
            n += 1;
        }
        loop {
            if !matches!(
                self.nth(n),
                Some(T::Ident | T::SelfValue | T::Super | T::Crate)
            ) {
                return false;
            }
            n += 1;
            match self.nth(n) {
                Some(T::PathSep) => n += 1,
                Some(T::Not) => return self.nth_at(n + 1, T::OpenBrace),
                _ => return false,
            }
        }
    }

    fn block_like_expr(&mut self) -> Option<Expr> {
        self.primary_expr(Restrictions::default())
    }

    fn at_item_start(&self) -> bool {
        match self.peek() {
            Some(
                T::Fn
                | T::Struct
                | T::Enum
                | T::Trait
                | T::Impl
                | T::Use
                | T::Mod
                | T::Static
                | T::Pub
                | T::Extern,
            ) => true,
            Some(T::Type) => true,
            Some(T::Const) => matches!(
                self.nth(1),
                Some(T::Ident | T::Underscore | T::Fn | T::Unsafe | T::Async)
            ),
            Some(T::Unsafe) => matches!(self.nth(1), Some(T::Fn | T::Impl | T::Trait)),
            Some(T::Async) => matches!(self.nth(1), Some(T::Fn | T::Unsafe)),
            Some(T::Ident) => self.current_text() == "macro_rules" && self.nth_at(1, T::Not),
            _ => false,
        }
    }

    pub(crate) fn stmt(&mut self) -> Option<Stmt> {
        let start = self.start();
        if self.eat(T::Semi) {
            return Some(Stmt {
                kind: StmtKind::Empty,
                span: self.span_from(start),
            });
        }

        // Attributes belong to whatever follows; items take them directly.
        let attrs = self.outer_attrs()?;

        if self.at_item_start() {
            let item = self.item_after_attrs(start, attrs)?;
            return Some(Stmt {
                kind: StmtKind::Item(Box::new(item)),
                span: self.span_from(start),
            });
        }

        if self.eat(T::Let) {
            let pat = self.pat()?;
            // `let A | B = ..` isn't Rust: it needs `let (A | B) = ..`.
            if matches!(pat.kind, PatKind::Or(_)) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "`let` bindings require top-level or-patterns in parentheses",
                        pat.span,
                    )
                    .with_help("wrap the pattern in parentheses"),
                );
            }
            let ty = if self.eat(T::Colon) {
                Some(self.ty()?)
            } else {
                None
            };
            let init = if self.eat(T::Eq) {
                Some(self.expr()?)
            } else {
                None
            };
            let else_block = if init.is_some() && self.eat(T::Else) {
                Some(self.block()?)
            } else {
                None
            };
            // A missing `;` is reported, but the statement is kept: dropping
            // it would hide its names from the resolver and the editor.
            if !self.eat(T::Semi) {
                self.missing_semi();
            }
            return Some(Stmt {
                kind: StmtKind::Let(Box::new(LetStmt {
                    pat,
                    ty,
                    init,
                    else_block,
                })),
                span: self.span_from(start),
            });
        }

        let mut e = if self.at_block_like_start() {
            let e = self.block_like_expr()?;
            if matches!(self.peek(), Some(T::Dot | T::Question)) {
                // `match x { .. }.unwrap();` continues as an ordinary expression.
                let e = self.postfix_rest(start, e)?;
                let e = self.binary_rest(start, e, 0, Restrictions::default())?;
                self.assign_rest(start, e, Restrictions::default())?
            } else {
                e
            }
        } else {
            self.expr()?
        };
        e.attrs.splice(0..0, attrs);

        let semi = self.eat(T::Semi);
        if !semi && !self.at(T::CloseBrace) && !self.at_eof() && !is_block_like(&e.kind) {
            // Report, but keep the statement (see `let` above).
            self.error_expected("`;` or `}`");
        }
        Some(Stmt {
            kind: StmtKind::Expr { expr: e, semi },
            span: self.span_from(start),
        })
    }
}
