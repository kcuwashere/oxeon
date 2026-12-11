//! Abstract syntax tree for the Rust subset Oxeon accepts.
//!
//! Every node carries a [`Span`]. Names are stored as owned strings for now;
//! interning can come later without changing the tree's shape.
//!
//! Macro invocations and attribute arguments are kept as unexpanded token
//! trees ([`TokenTree`]); expansion happens in a later stage.

use oxeon_diagnostics::Span;

// ---------------------------------------------------------------------------
// Basics
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Lifetime {
    /// Includes the leading `'`, e.g. `'a` or `'static`.
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mutability {
    Not,
    Mut,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Visibility {
    /// No `pub`.
    Inherited,
    Public(Span),
    /// `pub(crate)`, `pub(super)`, `pub(self)` or `pub(in path)`.
    Restricted {
        path: Path,
        span: Span,
    },
}

/// A delimited group of raw tokens: macro bodies and attribute arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenTree {
    pub delimiter: Delimiter,
    /// Span including the delimiters.
    pub span: Span,
    /// Index range into the token list the file was parsed from,
    /// excluding the delimiters.
    pub tokens: (u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    Paren,
    Bracket,
    Brace,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    /// `#![...]` rather than `#[...]`.
    pub inner: bool,
    pub path: Path,
    pub args: AttrArgs,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttrArgs {
    /// `#[inline]`
    Empty,
    /// `#[derive(Debug)]`
    Delimited(TokenTree),
    /// `#[doc = "..."]`
    Eq(Box<Expr>),
    /// A doc comment (`/// text` or `//! text`), stored with its path as
    /// `doc`. Holds the text after the `///` or `//!` marker, unchanged.
    Doc(String),
}

impl Attribute {
    /// The text of a doc comment attribute.
    pub fn doc_text(&self) -> Option<&str> {
        match &self.args {
            AttrArgs::Doc(text) => Some(text),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MacroCall {
    pub path: Path,
    pub body: TokenTree,
    pub span: Span,
    /// The arguments, for the built-in macros whose arguments are
    /// expressions (`vec![a, b]`, `vec![x; n]`, `info!("{}", x)`).
    pub args: Option<MacroArgs>,
}

/// The parsed arguments of a built-in macro.
#[derive(Debug, Clone, PartialEq)]
pub enum MacroArgs {
    /// `vec![a, b, c]`.
    List(Vec<Expr>),
    /// `vec![value; count]`.
    Repeat { value: Box<Expr>, count: Box<Expr> },
    /// `info!("x = {x}, y = {}", y)` and the other logging macros.
    Format(Box<FormatArgs>),
    /// `matches!(value, pattern)`, or `matches!(value, pattern if guard)`.
    Matches {
        value: Box<Expr>,
        pat: Box<Pat>,
        guard: Option<Box<Expr>>,
    },
    /// A built-in macro that is an expression of its own: Bevy's
    /// `children![a, b]` is `bevy::Children::spawn((a, b,))`.
    Expansion(Box<Expr>),
}

/// A logging macro's arguments: the format string's pieces, and the
/// arguments they take (`x` too, in `"{x}"`).
#[derive(Debug, Clone, PartialEq)]
pub struct FormatArgs {
    pub level: crate::format::Level,
    pub pieces: Vec<FormatPiece>,
    pub args: Vec<Expr>,
}

/// A piece of a logging macro's format string.
#[derive(Debug, Clone, PartialEq)]
pub enum FormatPiece {
    Text(String),
    /// Argument `index`, formatted with `spec`; `span` is the placeholder.
    Arg {
        index: usize,
        spec: crate::format::Spec,
        span: Span,
    },
}

// ---------------------------------------------------------------------------
// Paths and generics
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    /// Starts with `::`.
    pub global: bool,
    pub segments: Vec<PathSegment>,
    pub span: Span,
    /// `<T as Trait>::f`: the type `T`, the `Self` the trait's `f` is
    /// for (the segments are `Trait::f`).
    pub qself: Option<Box<Ty>>,
}

impl Path {
    /// The path's only segment name, if it has exactly one segment without
    /// generic arguments.
    pub fn as_ident(&self) -> Option<&Ident> {
        match self.segments.as_slice() {
            [seg] if !self.global && seg.args.is_none() => Some(&seg.ident),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathSegment {
    /// Also holds the keywords `self`, `Self`, `super` and `crate`.
    pub ident: Ident,
    pub args: Option<GenericArgs>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GenericArgs {
    /// `<T, 'a, Item = U>`
    AngleBracketed { args: Vec<GenericArg>, span: Span },
    /// `Fn(A, B) -> C`
    Parenthesized {
        inputs: Vec<Ty>,
        output: Option<Box<Ty>>,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum GenericArg {
    Lifetime(Lifetime),
    Type(Ty),
    /// A literal or block in argument position: `Ring<T, 8>`, `Ring<T, { N + 1 }>`.
    Const(Expr),
    /// `Item = u32`
    Binding {
        name: Ident,
        ty: Ty,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Generics {
    pub params: Vec<GenericParam>,
    pub where_clause: Vec<WherePredicate>,
    pub span: Span,
}

impl Generics {
    /// Whether any type parameter is `?Sized` (`struct Rc<T: ?Sized>`): a
    /// struct that may end in an unsized value.
    pub fn any_maybe_unsized(&self) -> bool {
        self.params.iter().any(|p| match p {
            GenericParam::Type { bounds, .. } => has_maybe(bounds),
            _ => false,
        }) || self.where_clause.iter().any(|w| match w {
            WherePredicate::Bound { bounds, .. } => has_maybe(bounds),
            _ => false,
        })
    }

    /// Whether the last type parameter is `?Sized`, by its bounds or a
    /// `where` clause: what lets `W<dyn Trait>` exist when `W`'s last field
    /// is that parameter.
    pub fn last_type_param_maybe_unsized(&self) -> bool {
        let Some((name, bounds)) = self.params.iter().rev().find_map(|p| match p {
            GenericParam::Type { name, bounds, .. } => Some((name, bounds)),
            _ => None,
        }) else {
            return false;
        };
        has_maybe(bounds)
            || self.where_clause.iter().any(|w| match w {
                WherePredicate::Bound { ty, bounds, .. } => {
                    matches!(&ty.kind, TyKind::Path(p)
                        if p.segments.len() == 1 && p.segments[0].ident.name == name.name)
                        && has_maybe(bounds)
                }
                _ => false,
            })
    }
}

/// Whether `bounds` has a `?Trait` (`?Sized`).
fn has_maybe(bounds: &[GenericBound]) -> bool {
    bounds
        .iter()
        .any(|b| matches!(b, GenericBound::Trait { maybe: true, .. }))
}

#[derive(Debug, Clone, PartialEq)]
pub enum GenericParam {
    Lifetime {
        lifetime: Lifetime,
        bounds: Vec<Lifetime>,
    },
    Type {
        name: Ident,
        bounds: Vec<GenericBound>,
        default: Option<Ty>,
    },
    Const {
        name: Ident,
        ty: Ty,
        default: Option<Expr>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum GenericBound {
    /// `Trait`, `?Sized`, `for<'a> Fn(&'a T)`
    Trait {
        path: Path,
        maybe: bool,
        for_lifetimes: Vec<Lifetime>,
        span: Span,
    },
    Lifetime(Lifetime),
}

#[derive(Debug, Clone, PartialEq)]
pub enum WherePredicate {
    /// `T: Bound + Other`
    Bound {
        ty: Ty,
        bounds: Vec<GenericBound>,
        span: Span,
    },
    /// `'a: 'b`
    Lifetime {
        lifetime: Lifetime,
        bounds: Vec<Lifetime>,
        span: Span,
    },
}

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourceFile {
    pub attrs: Vec<Attribute>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub attrs: Vec<Attribute>,
    pub vis: Visibility,
    pub kind: ItemKind,
    pub span: Span,
}

impl Item {
    /// The name the item declares, if any.
    pub fn name(&self) -> Option<&Ident> {
        match &self.kind {
            ItemKind::Fn(f) => Some(&f.sig.name),
            ItemKind::Struct(s) => Some(&s.name),
            ItemKind::Enum(e) => Some(&e.name),
            ItemKind::Trait(t) => Some(&t.name),
            ItemKind::Mod(m) => Some(&m.name),
            ItemKind::Const(c) => c.name.as_ref(),
            ItemKind::Static(s) => Some(&s.name),
            ItemKind::TypeAlias(t) => Some(&t.name),
            ItemKind::MacroRules { name, .. } => Some(name),
            ItemKind::Impl(_) | ItemKind::Use(_) | ItemKind::MacroCall(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    Fn(FnItem),
    Struct(StructItem),
    Enum(EnumItem),
    Trait(TraitItem),
    Impl(ImplItem),
    Use(UseTree),
    Mod(ModItem),
    Const(ConstItem),
    Static(StaticItem),
    TypeAlias(TypeAliasItem),
    /// `macro_rules! name { ... }`
    MacroRules {
        name: Ident,
        body: TokenTree,
    },
    /// A macro invoked in item position: `components! { ... }`.
    MacroCall(MacroCall),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnItem {
    pub sig: FnSig,
    /// `None` for declarations without a body (trait methods).
    pub body: Option<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnSig {
    pub is_const: bool,
    pub is_async: bool,
    pub is_unsafe: bool,
    pub name: Ident,
    pub generics: Generics,
    pub self_param: Option<SelfParam>,
    pub params: Vec<Param>,
    pub ret: Option<Ty>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelfParam {
    pub kind: SelfKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SelfKind {
    /// `self` or `mut self`
    Value(Mutability),
    /// `&self`, `&mut self`, `&'a self`
    Ref(Option<Lifetime>, Mutability),
    /// `self: Box<Self>`
    Explicit(Mutability, Ty),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub attrs: Vec<Attribute>,
    pub pat: Pat,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructItem {
    pub name: Ident,
    pub generics: Generics,
    pub fields: VariantData,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VariantData {
    /// `{ a: T, b: U }`
    Named(Vec<FieldDef>),
    /// `(T, U)`
    Tuple(Vec<FieldDef>),
    /// No fields.
    Unit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDef {
    pub attrs: Vec<Attribute>,
    pub vis: Visibility,
    /// `None` for tuple fields.
    pub name: Option<Ident>,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumItem {
    pub name: Ident,
    pub generics: Generics,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub attrs: Vec<Attribute>,
    pub name: Ident,
    pub fields: VariantData,
    pub discriminant: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitItem {
    pub is_unsafe: bool,
    pub name: Ident,
    pub generics: Generics,
    pub supertraits: Vec<GenericBound>,
    pub items: Vec<AssocItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImplItem {
    pub is_unsafe: bool,
    pub generics: Generics,
    /// `!Trait` impls.
    pub negative: bool,
    pub trait_ref: Option<Path>,
    pub self_ty: Ty,
    pub items: Vec<AssocItem>,
}

/// An item inside a `trait` or `impl` block.
#[derive(Debug, Clone, PartialEq)]
pub struct AssocItem {
    pub attrs: Vec<Attribute>,
    pub vis: Visibility,
    pub kind: AssocItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AssocItemKind {
    Fn(FnItem),
    /// `const NAME: T = value;` or, in traits, `const NAME: T;`.
    Const {
        name: Ident,
        ty: Ty,
        value: Option<Expr>,
    },
    /// `type Item;`, `type Item: Bound;` or `type Item = T;`.
    Type {
        name: Ident,
        generics: Generics,
        bounds: Vec<GenericBound>,
        ty: Option<Ty>,
    },
    MacroCall(MacroCall),
}

impl AssocItem {
    pub fn name(&self) -> Option<&Ident> {
        match &self.kind {
            AssocItemKind::Fn(f) => Some(&f.sig.name),
            AssocItemKind::Const { name, .. } | AssocItemKind::Type { name, .. } => Some(name),
            AssocItemKind::MacroCall(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UseTree {
    pub kind: UseTreeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UseTreeKind {
    /// `a::b` or `a::b as c`
    Simple { path: Path, rename: Option<Ident> },
    /// `a::*`
    Glob { prefix: Path },
    /// `a::{b, c::d}`; the prefix may be empty.
    Nested { prefix: Path, trees: Vec<UseTree> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModItem {
    pub name: Ident,
    /// `None` for `mod name;`, which loads `name.ox`.
    pub items: Option<Vec<Item>>,
    /// `#![..]` at the start of its body (a crate's root, spliced in from
    /// its file, keeps its `#![feature(..)]` here).
    pub inner_attrs: Vec<Attribute>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstItem {
    /// `None` for `const _: T = ...;`.
    pub name: Option<Ident>,
    pub ty: Ty,
    pub value: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StaticItem {
    pub mutability: Mutability,
    pub name: Ident,
    pub ty: Ty,
    pub value: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeAliasItem {
    pub name: Ident,
    pub generics: Generics,
    pub ty: Option<Ty>,
}

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Ty {
    pub kind: TyKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TyKind {
    Path(Path),
    /// `<T as Trait>::Name`
    QualifiedPath {
        self_ty: Box<Ty>,
        trait_ref: Option<Path>,
        rest: Vec<PathSegment>,
    },
    Ref {
        lifetime: Option<Lifetime>,
        mutability: Mutability,
        ty: Box<Ty>,
    },
    Ptr {
        mutability: Mutability,
        ty: Box<Ty>,
    },
    Tuple(Vec<Ty>),
    Array {
        elem: Box<Ty>,
        len: Box<Expr>,
    },
    Slice(Box<Ty>),
    /// `fn(A) -> B`
    FnPtr {
        is_unsafe: bool,
        inputs: Vec<Ty>,
        output: Option<Box<Ty>>,
    },
    ImplTrait(Vec<GenericBound>),
    DynTrait(Vec<GenericBound>),
    /// `!`
    Never,
    /// `_`
    Infer,
    MacroCall(MacroCall),
}

// ---------------------------------------------------------------------------
// Patterns
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Pat {
    pub kind: PatKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatKind {
    /// `_`
    Wild,
    /// `..` inside tuple and slice patterns.
    Rest,
    /// `x`, `mut x`, `ref x`, `x @ pat`.
    ///
    /// The parser cannot tell a binding from a unit variant or constant
    /// (`None`, `MAX`); name resolution decides.
    Ident {
        by_ref: bool,
        mutability: Mutability,
        name: Ident,
        sub: Option<Box<Pat>>,
    },
    /// A path to a unit struct, variant or constant: `Shape::Empty`.
    Path(Path),
    /// `Some(x)`, `Point(a, b)`
    TupleStruct {
        path: Path,
        elems: Vec<Pat>,
    },
    /// `Point { x, y: 0, .. }`
    Struct {
        path: Path,
        fields: Vec<FieldPat>,
        rest: bool,
    },
    Tuple(Vec<Pat>),
    Slice(Vec<Pat>),
    /// `&pat`, `&mut pat`
    Ref {
        mutability: Mutability,
        pat: Box<Pat>,
    },
    /// A literal, possibly negated: `1`, `-1`, `"s"`, `true`.
    Lit(Box<Expr>),
    /// `a..=b`, `a..b`, `a..`, `..=b`
    Range {
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        inclusive: bool,
    },
    /// `a | b`
    Or(Vec<Pat>),
    Paren(Box<Pat>),
    MacroCall(MacroCall),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldPat {
    pub name: Ident,
    /// `None` for shorthand `{ x }`.
    pub pat: Option<Pat>,
    pub span: Span,
}

// ---------------------------------------------------------------------------
// Statements and expressions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

impl Block {
    /// The final expression without a semicolon, which is the block's value.
    pub fn tail(&self) -> Option<&Expr> {
        match self.stmts.last() {
            Some(Stmt {
                kind: StmtKind::Expr { expr, semi: false },
                ..
            }) => Some(expr),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Let(Box<LetStmt>),
    Item(Box<Item>),
    Expr {
        expr: Expr,
        semi: bool,
    },
    /// A lone `;`.
    Empty,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LetStmt {
    pub pat: Pat,
    pub ty: Option<Ty>,
    pub init: Option<Expr>,
    /// `let PAT = EXPR else { ... };`
    pub else_block: Option<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub attrs: Vec<Attribute>,
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    /// `_` as an array type's length (`[T; _]`), which is inferred.
    pub fn is_inferred_len(&self) -> bool {
        matches!(&self.kind, ExprKind::Path(p) if p.qself.is_none() && p.segments.len() == 1 && p.segments[0].ident.name == "_")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Lit(Lit),
    Path(Path),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    /// `&expr`, `&mut expr`
    Ref {
        mutability: Mutability,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Assign {
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `a += b`; `op` is the arithmetic part (`Add`).
    AssignOp {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        ty: Ty,
    },
    Call {
        func: Box<Expr>,
        args: Vec<Expr>,
    },
    MethodCall {
        receiver: Box<Expr>,
        method: Ident,
        turbofish: Option<GenericArgs>,
        args: Vec<Expr>,
    },
    /// `expr.name` or `expr.0`
    Field {
        expr: Box<Expr>,
        name: Ident,
    },
    Index {
        expr: Box<Expr>,
        index: Box<Expr>,
    },
    /// `expr?`
    Try(Box<Expr>),
    /// `expr.await`
    Await(Box<Expr>),
    Range {
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        inclusive: bool,
    },
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    /// `[value; count]`
    ArrayRepeat {
        value: Box<Expr>,
        count: Box<Expr>,
    },
    /// `Path { field: value, ..base }`
    Struct {
        path: Path,
        fields: Vec<FieldInit>,
        base: Option<Box<Expr>>,
    },
    Paren(Box<Expr>),
    Block {
        label: Option<Lifetime>,
        block: Block,
    },
    Unsafe(Block),
    /// `const { ... }`
    Const(Block),
    /// `async { ... }` or `async move { ... }`
    Async {
        is_move: bool,
        block: Block,
    },
    If {
        cond: Box<Expr>,
        then: Block,
        else_: Option<Box<Expr>>,
    },
    /// `let PAT = EXPR` inside `if` and `while` conditions (let chains).
    Let {
        pat: Box<Pat>,
        expr: Box<Expr>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    While {
        label: Option<Lifetime>,
        cond: Box<Expr>,
        body: Block,
    },
    Loop {
        label: Option<Lifetime>,
        body: Block,
    },
    For {
        label: Option<Lifetime>,
        pat: Box<Pat>,
        iter: Box<Expr>,
        body: Block,
    },
    Break {
        label: Option<Lifetime>,
        value: Option<Box<Expr>>,
    },
    Continue {
        label: Option<Lifetime>,
    },
    Return(Option<Box<Expr>>),
    Closure(Closure),
    MacroCall(MacroCall),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lit {
    pub kind: LitKind,
    /// The literal exactly as written, including quotes and suffixes.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LitKind {
    Int,
    Float,
    Str,
    ByteStr,
    Char,
    Byte,
    Bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    /// `-`
    Neg,
    /// `!`
    Not,
    /// `*`
    Deref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    BitXor,
    BitAnd,
    BitOr,
    Shl,
    Shr,
    Eq,
    Lt,
    Le,
    Ne,
    Ge,
    Gt,
}

impl BinaryOp {
    /// How the operator is written: `+`, `&&`, `<=`, ...
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
            BinaryOp::BitXor => "^",
            BinaryOp::BitAnd => "&",
            BinaryOp::BitOr => "|",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
            BinaryOp::Eq => "==",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Ne => "!=",
            BinaryOp::Ge => ">=",
            BinaryOp::Gt => ">",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldInit {
    pub name: Ident,
    /// `None` for shorthand `Point { x }`.
    pub value: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub attrs: Vec<Attribute>,
    pub pat: Pat,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Closure {
    pub is_move: bool,
    pub is_async: bool,
    pub params: Vec<ClosureParam>,
    pub ret: Option<Ty>,
    pub body: Box<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosureParam {
    pub pat: Pat,
    pub ty: Option<Ty>,
    pub span: Span,
}
