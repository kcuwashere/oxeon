//! Tokenizer built on [`logos`].
//!
//! Notes on design choices:
//! - Compound operators (`>>`, `::`, `->`, ...) are lexed as single tokens.
//!   The parser splits `>>`/`>=`/`>>=` when it closes generic argument lists,
//!   the same approach rustc's parser takes.
//! - Literal tokens keep their raw text; values (escapes, suffixes, overflow)
//!   are decoded later, where errors can carry better context.
//! - Comments never reach the parser. Doc comments will be turned into
//!   attributes once the parser exists.

use logos::Logos;
use oxeon_diagnostics::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LexError {
    #[default]
    UnexpectedChar,
    UnterminatedBlockComment,
}

#[derive(Logos, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[logos(error = LexError)]
#[logos(skip r"[ \t\r\n\f]+")]
pub enum TokenKind {
    // ---- Comments (filtered out by `lex`) ----
    #[regex(r"//[^\n]*", allow_greedy = true)]
    LineComment,
    #[token("/*", block_comment)]
    BlockComment,

    // ---- Keywords ----
    #[token("as")]
    As,
    #[token("async")]
    Async,
    #[token("await")]
    Await,
    #[token("break")]
    Break,
    #[token("const")]
    Const,
    #[token("continue")]
    Continue,
    #[token("crate")]
    Crate,
    #[token("dyn")]
    Dyn,
    #[token("else")]
    Else,
    #[token("enum")]
    Enum,
    #[token("extern")]
    Extern,
    #[token("false")]
    False,
    #[token("fn")]
    Fn,
    #[token("for")]
    For,
    #[token("if")]
    If,
    #[token("impl")]
    Impl,
    #[token("in")]
    In,
    #[token("let")]
    Let,
    #[token("loop")]
    Loop,
    #[token("match")]
    Match,
    #[token("mod")]
    Mod,
    #[token("move")]
    Move,
    #[token("mut")]
    Mut,
    #[token("pub")]
    Pub,
    #[token("ref")]
    Ref,
    #[token("return")]
    Return,
    #[token("self")]
    SelfValue,
    #[token("Self")]
    SelfType,
    #[token("static")]
    Static,
    #[token("struct")]
    Struct,
    #[token("super")]
    Super,
    #[token("trait")]
    Trait,
    #[token("true")]
    True,
    #[token("type")]
    Type,
    #[token("unsafe")]
    Unsafe,
    #[token("use")]
    Use,
    #[token("where")]
    Where,
    #[token("while")]
    While,

    // ---- Identifiers and literals ----
    #[regex(r"[A-Za-z_][A-Za-z0-9_]*", priority = 1)]
    Ident,
    #[token("_", priority = 3)]
    Underscore,
    #[regex(r"'[A-Za-z_][A-Za-z0-9_]*")]
    Lifetime,
    #[regex(r"[0-9][0-9_]*([iu](8|16|32|64|128|size))?")]
    #[regex(r"0x[0-9A-Fa-f_]+([iu](8|16|32|64|128|size))?")]
    #[regex(r"0o[0-7_]+([iu](8|16|32|64|128|size))?")]
    #[regex(r"0b[01_]+([iu](8|16|32|64|128|size))?")]
    Int,
    #[regex(r"[0-9][0-9_]*\.[0-9][0-9_]*([eE][+-]?[0-9_]+)?(f32|f64)?")]
    #[regex(r"[0-9][0-9_]*[eE][+-]?[0-9_]+(f32|f64)?")]
    #[regex(r"[0-9][0-9_]*(f32|f64)")]
    Float,
    #[regex(r#""([^"\\]|\\.)*""#)]
    Str,
    #[regex(r#"b"([^"\\]|\\.)*""#)]
    ByteStr,
    #[regex(r"'([^'\\\n]|\\.|\\u\{[0-9A-Fa-f]{1,6}\})'")]
    Char,
    #[regex(r"b'([^'\\\n]|\\.)'")]
    Byte,

    // ---- Delimiters ----
    #[token("(")]
    OpenParen,
    #[token(")")]
    CloseParen,
    #[token("[")]
    OpenBracket,
    #[token("]")]
    CloseBracket,
    #[token("{")]
    OpenBrace,
    #[token("}")]
    CloseBrace,

    // ---- Punctuation ----
    #[token(",")]
    Comma,
    #[token(";")]
    Semi,
    #[token(":")]
    Colon,
    #[token("::")]
    PathSep,
    #[token(".")]
    Dot,
    #[token("..")]
    DotDot,
    #[token("..=")]
    DotDotEq,
    #[token("...")]
    DotDotDot,
    #[token("->")]
    RArrow,
    #[token("=>")]
    FatArrow,
    #[token("#")]
    Pound,
    #[token("$")]
    Dollar,
    #[token("?")]
    Question,
    #[token("@")]
    At,

    // ---- Operators ----
    #[token("=")]
    Eq,
    #[token("==")]
    EqEq,
    #[token("!")]
    Not,
    #[token("!=")]
    Ne,
    #[token("<")]
    Lt,
    #[token("<=")]
    Le,
    #[token(">")]
    Gt,
    #[token(">=")]
    Ge,
    #[token("&&")]
    AndAnd,
    #[token("||")]
    OrOr,
    #[token("+")]
    Plus,
    #[token("-")]
    Minus,
    #[token("*")]
    Star,
    #[token("/")]
    Slash,
    #[token("%")]
    Percent,
    #[token("^")]
    Caret,
    #[token("&")]
    And,
    #[token("|")]
    Or,
    #[token("<<")]
    Shl,
    #[token(">>")]
    Shr,
    #[token("+=")]
    PlusEq,
    #[token("-=")]
    MinusEq,
    #[token("*=")]
    StarEq,
    #[token("/=")]
    SlashEq,
    #[token("%=")]
    PercentEq,
    #[token("^=")]
    CaretEq,
    #[token("&=")]
    AndEq,
    #[token("|=")]
    OrEq,
    #[token("<<=")]
    ShlEq,
    #[token(">>=")]
    ShrEq,
}

impl TokenKind {
    pub fn is_trivia(self) -> bool {
        matches!(self, TokenKind::LineComment | TokenKind::BlockComment)
    }

    /// Human-readable description for diagnostics: "`fn`", "identifier".
    pub fn describe(self) -> &'static str {
        match self {
            TokenKind::LineComment => "comment",
            TokenKind::BlockComment => "comment",
            TokenKind::As => "`as`",
            TokenKind::Async => "`async`",
            TokenKind::Await => "`await`",
            TokenKind::Break => "`break`",
            TokenKind::Const => "`const`",
            TokenKind::Continue => "`continue`",
            TokenKind::Crate => "`crate`",
            TokenKind::Dyn => "`dyn`",
            TokenKind::Else => "`else`",
            TokenKind::Enum => "`enum`",
            TokenKind::Extern => "`extern`",
            TokenKind::False => "`false`",
            TokenKind::Fn => "`fn`",
            TokenKind::For => "`for`",
            TokenKind::If => "`if`",
            TokenKind::Impl => "`impl`",
            TokenKind::In => "`in`",
            TokenKind::Let => "`let`",
            TokenKind::Loop => "`loop`",
            TokenKind::Match => "`match`",
            TokenKind::Mod => "`mod`",
            TokenKind::Move => "`move`",
            TokenKind::Mut => "`mut`",
            TokenKind::Pub => "`pub`",
            TokenKind::Ref => "`ref`",
            TokenKind::Return => "`return`",
            TokenKind::SelfValue => "`self`",
            TokenKind::SelfType => "`Self`",
            TokenKind::Static => "`static`",
            TokenKind::Struct => "`struct`",
            TokenKind::Super => "`super`",
            TokenKind::Trait => "`trait`",
            TokenKind::True => "`true`",
            TokenKind::Type => "`type`",
            TokenKind::Unsafe => "`unsafe`",
            TokenKind::Use => "`use`",
            TokenKind::Where => "`where`",
            TokenKind::While => "`while`",
            TokenKind::Ident => "identifier",
            TokenKind::Underscore => "`_`",
            TokenKind::Lifetime => "lifetime",
            TokenKind::Int => "integer literal",
            TokenKind::Float => "float literal",
            TokenKind::Str => "string literal",
            TokenKind::ByteStr => "byte string literal",
            TokenKind::Char => "character literal",
            TokenKind::Byte => "byte literal",
            TokenKind::OpenParen => "`(`",
            TokenKind::CloseParen => "`)`",
            TokenKind::OpenBracket => "`[`",
            TokenKind::CloseBracket => "`]`",
            TokenKind::OpenBrace => "`{`",
            TokenKind::CloseBrace => "`}`",
            TokenKind::Comma => "`,`",
            TokenKind::Semi => "`;`",
            TokenKind::Colon => "`:`",
            TokenKind::PathSep => "`::`",
            TokenKind::Dot => "`.`",
            TokenKind::DotDot => "`..`",
            TokenKind::DotDotEq => "`..=`",
            TokenKind::DotDotDot => "`...`",
            TokenKind::RArrow => "`->`",
            TokenKind::FatArrow => "`=>`",
            TokenKind::Pound => "`#`",
            TokenKind::Dollar => "`$`",
            TokenKind::Question => "`?`",
            TokenKind::At => "`@`",
            TokenKind::Eq => "`=`",
            TokenKind::EqEq => "`==`",
            TokenKind::Not => "`!`",
            TokenKind::Ne => "`!=`",
            TokenKind::Lt => "`<`",
            TokenKind::Le => "`<=`",
            TokenKind::Gt => "`>`",
            TokenKind::Ge => "`>=`",
            TokenKind::AndAnd => "`&&`",
            TokenKind::OrOr => "`||`",
            TokenKind::Plus => "`+`",
            TokenKind::Minus => "`-`",
            TokenKind::Star => "`*`",
            TokenKind::Slash => "`/`",
            TokenKind::Percent => "`%`",
            TokenKind::Caret => "`^`",
            TokenKind::And => "`&`",
            TokenKind::Or => "`|`",
            TokenKind::Shl => "`<<`",
            TokenKind::Shr => "`>>`",
            TokenKind::PlusEq => "`+=`",
            TokenKind::MinusEq => "`-=`",
            TokenKind::StarEq => "`*=`",
            TokenKind::SlashEq => "`/=`",
            TokenKind::PercentEq => "`%=`",
            TokenKind::CaretEq => "`^=`",
            TokenKind::AndEq => "`&=`",
            TokenKind::OrEq => "`|=`",
            TokenKind::ShlEq => "`<<=`",
            TokenKind::ShrEq => "`>>=`",
        }
    }
}

/// Consumes a (possibly nested) block comment after the opening `/*`.
fn block_comment(lex: &mut logos::Lexer<TokenKind>) -> Result<(), LexError> {
    let rest = lex.remainder().as_bytes();
    let mut depth = 1usize;
    let mut i = 0;
    while i < rest.len() {
        match (rest[i], rest.get(i + 1)) {
            (b'/', Some(b'*')) => {
                depth += 1;
                i += 2;
            }
            (b'*', Some(b'/')) => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    lex.bump(i);
                    return Ok(());
                }
            }
            _ => i += 1,
        }
    }
    lex.bump(rest.len());
    Err(LexError::UnterminatedBlockComment)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub fn text(self, source: &str) -> &str {
        &source[self.span.range()]
    }
}

/// Tokenizes `source`, dropping comments. Lexing continues past errors so
/// that every bad character in a file is reported at once.
pub fn lex(source: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut tokens = Vec::new();
    let mut diagnostics = Vec::new();
    let mut lexer = TokenKind::lexer(source);
    while let Some(result) = lexer.next() {
        let span = Span::from(lexer.span());
        match result {
            Ok(kind) if kind.is_trivia() => {}
            Ok(kind) => tokens.push(Token { kind, span }),
            Err(LexError::UnexpectedChar) => diagnostics.push(Diagnostic::error(
                format!("unexpected character {:?}", lexer.slice()),
                span,
            )),
            Err(LexError::UnterminatedBlockComment) => diagnostics.push(
                Diagnostic::error(
                    "unterminated block comment",
                    Span::new(span.start, span.start + 2),
                )
                .with_note("block comments nest; every `/*` needs a matching `*/`"),
            ),
        }
    }
    (tokens, diagnostics)
}

#[cfg(test)]
mod tests {
    use super::TokenKind::*;
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        let (tokens, diags) = lex(src);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        tokens.into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn bevy_system() {
        let src = "fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {}";
        assert_eq!(
            kinds(src),
            [
                Fn, Ident, OpenParen, Ident, Colon, Ident, Lt, Ident, Gt, Comma, Mut, Ident, Colon,
                Ident, Lt, OpenParen, And, Mut, Ident, Comma, And, Ident, CloseParen, Gt,
                CloseParen, OpenBrace, CloseBrace,
            ]
        );
    }

    #[test]
    fn keywords_vs_identifiers() {
        assert_eq!(
            kinds("fn fnord _ _x self Self"),
            [Fn, Ident, Underscore, Ident, SelfValue, SelfType]
        );
    }

    #[test]
    fn char_vs_lifetime() {
        assert_eq!(
            kinds("'a' 'a 'static '\\n' 'é'"),
            [Char, Lifetime, Lifetime, Char, Char]
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(
            kinds("1 1_000u32 0xFF 0b1010 1.5 2.0e-3f32 3f64 1e9"),
            [Int, Int, Int, Int, Float, Float, Float, Float]
        );
        // Ranges and tuple indices must not lex as floats.
        assert_eq!(kinds("0..10"), [Int, DotDot, Int]);
        assert_eq!(kinds("x.0"), [Ident, Dot, Int]);
    }

    #[test]
    fn strings() {
        assert_eq!(
            kinds(r#""hi \"there\"" b"bytes" b'x'"#),
            [Str, ByteStr, Byte]
        );
    }

    #[test]
    fn compound_operators() {
        assert_eq!(
            kinds(":: -> => ..= >>= <<= && || != =="),
            [
                PathSep, RArrow, FatArrow, DotDotEq, ShrEq, ShlEq, AndAnd, OrOr, Ne, EqEq
            ]
        );
    }

    #[test]
    fn comments_are_dropped_and_nest() {
        assert_eq!(
            kinds("a // line\n /* outer /* inner */ still */ b"),
            [Ident, Ident]
        );
    }

    #[test]
    fn errors_are_reported_and_lexing_continues() {
        let (tokens, diags) = lex("a ` b");
        assert_eq!(tokens.len(), 2);
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].span, Span::new(2, 3));
    }

    #[test]
    fn unterminated_block_comment() {
        let (tokens, diags) = lex("a /* never closed");
        assert_eq!(tokens.len(), 1);
        assert_eq!(diags[0].message, "unterminated block comment");
    }
}
