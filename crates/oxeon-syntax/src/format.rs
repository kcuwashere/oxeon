//! Format strings, as in `info!("x = {x:.2}")`: parsing them (for the
//! compiler) and filling them in (for the host, which prints what mods log).
//!
//! The compiler turns each logging macro into a [`Site`]: its level and its
//! pieces, where each [`Piece::Arg`] takes the next number, `bool` or `char`
//! the mod sends. Structs are taken apart into their fields at compile time,
//! so the host only ever formats scalars.

use oxeon_diagnostics::Span;

/// Which macro logged a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    /// `println!` and `print!`, to standard output. The message ends with
    /// `\n` for `println!`.
    Print,
    /// `eprintln!` and `eprint!`, to standard error.
    EPrint,
    /// `panic!`, `unreachable!`, `todo!` and `unimplemented!`: the message
    /// the program stops with.
    Panic,
    /// A system's `Err`: the error's `Display` text, which the host reports.
    /// Sent like a panic's message (through the `panic` import), but the
    /// call then returns normally. No macro has this level.
    Failure,
    /// `format!`: the text, as a `String` for the program.
    Format,
    /// `write!(f, ..)` and `writeln!(f, ..)`: the text, written to `f` (a
    /// `Formatter`). The destination is the macro's last argument. It's
    /// compiled as a `format!`, so no host sees this level.
    Write,
    /// `assert!(cond)` and `assert!(cond, "..", ..)`: the condition is the
    /// macro's last argument, and the pieces are the message (without
    /// one, `assertion failed: cond`). Compiled to a `panic!`.
    Assert,
    /// `assert_eq!(a, b)` and `assert_ne!(a, b)`, with an optional message:
    /// `a` and `b` are the last two arguments. Compiled to a `panic!`.
    AssertEq,
    AssertNe,
}

impl Level {
    /// The level of a logging macro, by name.
    pub fn of_macro(name: &str) -> Option<Level> {
        Some(match name {
            "trace" => Level::Trace,
            "debug" => Level::Debug,
            "info" => Level::Info,
            "warn" => Level::Warn,
            "error" => Level::Error,
            "println" | "print" => Level::Print,
            "eprintln" | "eprint" => Level::EPrint,
            "panic" | "unreachable" | "todo" | "unimplemented" => Level::Panic,
            "format" => Level::Format,
            "write" | "writeln" => Level::Write,
            "assert" | "debug_assert" => Level::Assert,
            "assert_eq" | "debug_assert_eq" => Level::AssertEq,
            "assert_ne" | "debug_assert_ne" => Level::AssertNe,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
            Level::Print => "print",
            Level::EPrint => "eprint",
            Level::Panic => "panic",
            Level::Failure => "failure",
            Level::Format => "format",
            Level::Write => "write",
            Level::Assert => "assert",
            Level::AssertEq => "assert_eq",
            Level::AssertNe => "assert_ne",
        }
    }
}

/// A logging call, as the host sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    pub level: Level,
    pub pieces: Vec<Piece>,
    /// Where a panic is, in the compiled text, until the compiler writes it
    /// into the message (`panicked at src/main.ox:3:5: ..`).
    pub span: Option<Span>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text(String),
    /// The next argument, formatted like this.
    Arg(Spec),
    /// One of these, by the next argument (an enum's variant, for `{:?}`):
    /// the arguments that follow are that one's only.
    Choice(Vec<Vec<Piece>>),
    /// `item` as many times as the next argument says (a list's elements,
    /// for `{:?}`), each with its own arguments: `before` and `after` each
    /// one, `between` two, and `end` after the last, if there are any.
    Each {
        item: Vec<Piece>,
        before: String,
        after: String,
        between: String,
        end: String,
    },
}

/// What follows the `:` in `{x:>8.2}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub fill: char,
    pub align: Option<Align>,
    /// `+`: always show the sign.
    pub plus: bool,
    /// `#`: `0x` prefixes, or pretty `Debug`.
    pub alternate: bool,
    /// `0`: pad numbers with zeros after the sign.
    pub zero: bool,
    pub width: Option<usize>,
    pub precision: Option<usize>,
    /// `{:1$}`, `{:w$}`: the width is this argument's value (a `usize`),
    /// passed just before the value.
    pub width_arg: Option<usize>,
    /// `{:.1$}`, `{:.*}`: the precision is this argument's value, passed
    /// just before the value (after the width's).
    pub precision_arg: Option<usize>,
    pub kind: Kind,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            fill: ' ',
            align: None,
            plus: false,
            alternate: false,
            zero: false,
            width: None,
            precision: None,
            width_arg: None,
            precision_arg: None,
            kind: Kind::Display,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// The trait an argument is formatted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `{}`
    Display,
    /// `{:?}`
    Debug,
    /// `{:x}`
    LowerHex,
    /// `{:X}`
    UpperHex,
    /// `{:b}`
    Binary,
    /// `{:o}`
    Octal,
    /// `{:e}`
    LowerExp,
    /// `{:E}`
    UpperExp,
}

impl Kind {
    /// The trait's name, for error messages.
    pub fn trait_name(self) -> &'static str {
        match self {
            Kind::Display => "Display",
            Kind::Debug => "Debug",
            Kind::LowerHex => "LowerHex",
            Kind::UpperHex => "UpperHex",
            Kind::Binary => "Binary",
            Kind::Octal => "Octal",
            Kind::LowerExp => "LowerExp",
            Kind::UpperExp => "UpperExp",
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Which argument a placeholder takes.
#[derive(Debug, Clone, PartialEq)]
pub enum ArgRef {
    /// `{}`: the one after the previous `{}`.
    Next,
    /// `{0}`
    Index(usize),
    /// `{name}`: a named argument, or a variable in scope.
    Name(String, Span),
}

/// A format string as written: text, and placeholders that say which
/// argument they take.
#[derive(Debug, Clone, PartialEq)]
pub enum RawPiece {
    Text(String),
    Arg {
        arg: ArgRef,
        spec: Spec,
        span: Span,
        /// The argument a width or precision comes from (`{:1$}`,
        /// `{:.*}`, which takes the next one), to resolve to an index.
        width: Option<ArgRef>,
        precision: Option<ArgRef>,
    },
}

/// A problem in a format string, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct FormatError {
    pub message: String,
    pub span: Span,
}

/// Parses the string literal `literal` (as written, quotes and all, so
/// `"a {b}"` or `r#"a {b}"#`), which starts at `start` in the file.
pub fn parse(literal: &str, start: u32) -> Result<Vec<RawPiece>, FormatError> {
    let chars = decode(literal, start)?;
    Parser { chars, i: 0 }.pieces()
}

/// The characters a string literal stands for, each with where it was
/// written.
fn decode(literal: &str, start: u32) -> Result<Vec<(char, u32)>, FormatError> {
    let whole = Span::new(start, start + literal.len() as u32);
    let bad = |message: &str, span: Span| FormatError {
        message: message.to_owned(),
        span,
    };
    if let Some(raw) = literal.strip_prefix('r') {
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        let open = 1 + hashes + 1;
        let close = hashes + 1;
        if literal.len() < open + close {
            return Err(bad("expected a string literal", whole));
        }
        let body = &literal[open..literal.len() - close];
        return Ok(body
            .char_indices()
            .map(|(i, c)| (c, start + (open + i) as u32))
            .collect());
    }
    let Some(body) = literal.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Err(bad("expected a string literal", whole));
    };
    let at = |i: usize| start + 1 + i as u32;
    let mut out = Vec::new();
    let mut it = body.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c != '\\' {
            out.push((c, at(i)));
            continue;
        }
        let Some((_, e)) = it.next() else {
            return Err(bad(
                "a string can't end with `\\`",
                Span::new(at(i), at(i + 1)),
            ));
        };
        let decoded = match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            '\\' => '\\',
            '\'' => '\'',
            '"' => '"',
            'x' => {
                let hex: String = (0..2).filter_map(|_| it.next().map(|(_, c)| c)).collect();
                u8::from_str_radix(&hex, 16)
                    .ok()
                    .filter(|b| *b < 0x80)
                    .map(char::from)
                    .ok_or_else(|| bad("a bad `\\x` escape", Span::new(at(i), at(i + 4))))?
            }
            'u' => {
                let mut hex = String::new();
                let mut closed = false;
                if it.next_if(|(_, c)| *c == '{').is_some() {
                    for (_, c) in it.by_ref() {
                        if c == '}' {
                            closed = true;
                            break;
                        }
                        hex.push(c);
                    }
                }
                closed
                    .then(|| u32::from_str_radix(&hex.replace('_', ""), 16).ok())
                    .flatten()
                    .and_then(char::from_u32)
                    .ok_or_else(|| bad("a bad `\\u{..}` escape", Span::new(at(i), at(i + 2))))?
            }
            '\n' => {
                // A line continuation: skip the newline and what indents
                // the next line.
                while it.next_if(|(_, c)| c.is_whitespace()).is_some() {}
                continue;
            }
            _ => return Err(bad("an unknown escape", Span::new(at(i), at(i + 2)))),
        };
        out.push((decoded, at(i)));
    }
    Ok(out)
}

struct Parser {
    chars: Vec<(char, u32)>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.i).map(|(c, _)| *c)
    }

    fn peek2(&self) -> Option<char> {
        self.chars.get(self.i + 1).map(|(c, _)| *c)
    }

    /// Where the character at `i` was written (or the end of the string).
    fn pos(&self, i: usize) -> u32 {
        match self.chars.get(i) {
            Some((_, p)) => *p,
            None => self
                .chars
                .last()
                .map_or(0, |(c, p)| p + c.len_utf8() as u32),
        }
    }

    fn span(&self, from: usize) -> Span {
        Span::new(self.pos(from), self.pos(self.i).max(self.pos(from) + 1))
    }

    fn eat(&mut self, c: char) -> bool {
        let matched = self.peek() == Some(c);
        if matched {
            self.i += 1;
        }
        matched
    }

    fn error<T>(&self, message: impl Into<String>, span: Span) -> Result<T, FormatError> {
        Err(FormatError {
            message: message.into(),
            span,
        })
    }

    fn pieces(mut self) -> Result<Vec<RawPiece>, FormatError> {
        let mut pieces = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.peek() {
            let start = self.i;
            self.i += 1;
            match c {
                '{' if self.eat('{') => text.push('{'),
                '}' if self.eat('}') => text.push('}'),
                '{' => {
                    if !text.is_empty() {
                        pieces.push(RawPiece::Text(std::mem::take(&mut text)));
                    }
                    pieces.push(self.placeholder(start)?);
                }
                '}' => {
                    return self.error(
                        "unmatched `}` in format string (write `}}` for a `}`)",
                        self.span(start),
                    );
                }
                c => text.push(c),
            }
        }
        if !text.is_empty() {
            pieces.push(RawPiece::Text(text));
        }
        Ok(pieces)
    }

    /// After a `{`.
    fn placeholder(&mut self, open: usize) -> Result<RawPiece, FormatError> {
        self.skip_spaces();
        let arg = self.arg_ref()?;
        self.skip_spaces();
        let (spec, width, precision) = if self.eat(':') {
            self.spec()?
        } else {
            (Spec::default(), None, None)
        };
        self.skip_spaces();
        if !self.eat('}') {
            return match self.peek() {
                None => self.error(
                    "unclosed `{` in format string (write `{{` for a `{`)",
                    self.span(open),
                ),
                Some(c) => {
                    let at = self.i;
                    self.i += 1;
                    self.error(
                        format!("expected `}}` in format string, found `{c}`"),
                        self.span(at),
                    )
                }
            };
        }
        Ok(RawPiece::Arg {
            arg,
            spec,
            span: self.span(open),
            width,
            precision,
        })
    }

    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
    }

    fn arg_ref(&mut self) -> Result<ArgRef, FormatError> {
        let start = self.i;
        if let Some(n) = self.number() {
            return Ok(ArgRef::Index(n));
        }
        if self.peek().is_some_and(|c| c == '_' || c.is_alphabetic()) {
            let mut name = String::new();
            while let Some(c) = self.peek().filter(|c| *c == '_' || c.is_alphanumeric()) {
                name.push(c);
                self.i += 1;
            }
            if name == "_" {
                return self.error("invalid argument name `_`", self.span(start));
            }
            return Ok(ArgRef::Name(name, self.span(start)));
        }
        Ok(ArgRef::Next)
    }

    /// `name$` (a width or precision named by an argument): the name, with
    /// the `$` taken; nothing taken otherwise.
    fn name_before_dollar(&mut self) -> Option<String> {
        let start = self.i;
        if !self.peek().is_some_and(|c| c == '_' || c.is_alphabetic()) {
            return None;
        }
        let mut name = String::new();
        while let Some(c) = self.peek().filter(|c| *c == '_' || c.is_alphanumeric()) {
            name.push(c);
            self.i += 1;
        }
        if self.eat('$') {
            Some(name)
        } else {
            self.i = start;
            None
        }
    }

    fn number(&mut self) -> Option<usize> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == start {
            return None;
        }
        let digits: String = self.chars[start..self.i].iter().map(|(c, _)| c).collect();
        digits.parse().ok()
    }

    /// A spec, and the arguments its width and precision come from.
    #[allow(clippy::type_complexity)]
    fn spec(&mut self) -> Result<(Spec, Option<ArgRef>, Option<ArgRef>), FormatError> {
        let mut spec = Spec::default();
        let mut width_ref = None;
        let mut precision_ref = None;
        let align = |c| match c {
            Some('<') => Some(Align::Left),
            Some('^') => Some(Align::Center),
            Some('>') => Some(Align::Right),
            _ => None,
        };
        if let (Some(fill), Some(a)) = (self.peek(), align(self.peek2())) {
            spec.fill = fill;
            spec.align = Some(a);
            self.i += 2;
        } else if let Some(a) = align(self.peek()) {
            spec.align = Some(a);
            self.i += 1;
        }
        if self.eat('+') {
            spec.plus = true;
        } else if self.peek() == Some('-') {
            return self.error("the `-` flag isn't supported", self.span(self.i));
        }
        spec.alternate = self.eat('#');
        if self.peek() == Some('0') && self.peek2() != Some('$') {
            spec.zero = true;
            self.i += 1;
        }
        let start = self.i;
        if let Some(n) = self.number() {
            if self.eat('$') {
                width_ref = Some(ArgRef::Index(n));
            } else {
                spec.width = Some(n);
            }
        } else if let Some(name) = self.name_before_dollar() {
            width_ref = Some(ArgRef::Name(name, self.span(start)));
        }
        if self.eat('.') {
            let start = self.i;
            match self.number() {
                Some(n) if self.eat('$') => precision_ref = Some(ArgRef::Index(n)),
                Some(n) => spec.precision = Some(n),
                None if self.eat('*') => precision_ref = Some(ArgRef::Next),
                None => match self.name_before_dollar() {
                    Some(name) => precision_ref = Some(ArgRef::Name(name, self.span(start))),
                    None => return self.error("expected a precision after `.`", self.span(start)),
                },
            }
        }
        let start = self.i;
        spec.kind = match self.peek() {
            Some('?') => Kind::Debug,
            Some('x') if self.peek2() == Some('?') => {
                return self.error("`{:x?}` isn't supported", self.span(start));
            }
            Some('X') if self.peek2() == Some('?') => {
                return self.error("`{:X?}` isn't supported", self.span(start));
            }
            Some('x') => Kind::LowerHex,
            Some('X') => Kind::UpperHex,
            Some('b') => Kind::Binary,
            Some('o') => Kind::Octal,
            Some('e') => Kind::LowerExp,
            Some('E') => Kind::UpperExp,
            Some('}') | None => return Ok((spec, width_ref, precision_ref)),
            Some(c) if c.is_whitespace() => return Ok((spec, width_ref, precision_ref)),
            Some(c) => {
                self.i += 1;
                return self.error(format!("unknown format trait `{c}`"), self.span(start));
            }
        };
        self.i += 1;
        Ok((spec, width_ref, precision_ref))
    }
}

// ---------------------------------------------------------------------------
// Filling in
// ---------------------------------------------------------------------------

/// The type of a value a mod logs, as it's sent to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArgKind {
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
    F32,
    F64,
    Bool,
    Char,
    /// A Bevy `Entity`, by its bits: printed as Bevy does, `{index}v{generation}`.
    Entity,
    /// Text (`&str`, `String`). The mod sends its address and length
    /// (`address | length << 32`); the runtime replaces that with its length
    /// and the text itself, in `TextBytes` arguments of 8 bytes each.
    Str,
    /// 8 bytes of text after a `Str` (little-endian; the last may be short).
    TextBytes,
}

impl ArgKind {
    const ALL: [ArgKind; 17] = [
        ArgKind::I8,
        ArgKind::I16,
        ArgKind::I32,
        ArgKind::I64,
        ArgKind::Isize,
        ArgKind::U8,
        ArgKind::U16,
        ArgKind::U32,
        ArgKind::U64,
        ArgKind::Usize,
        ArgKind::F32,
        ArgKind::F64,
        ArgKind::Bool,
        ArgKind::Char,
        ArgKind::Entity,
        ArgKind::Str,
        ArgKind::TextBytes,
    ];

    /// The number the mod sends for this kind.
    pub fn code(self) -> u32 {
        Self::ALL.iter().position(|k| *k == self).unwrap_or(0) as u32
    }

    pub fn from_code(code: u32) -> Option<ArgKind> {
        Self::ALL.get(code as usize).copied()
    }

    fn is_number(self) -> bool {
        !matches!(self, ArgKind::Bool | ArgKind::Char | ArgKind::Entity)
    }

    fn is_float(self) -> bool {
        matches!(self, ArgKind::F32 | ArgKind::F64)
    }

    /// Whether values of this kind can be formatted with `kind`.
    pub fn supports(self, kind: Kind) -> bool {
        if self == ArgKind::TextBytes {
            return false;
        }
        match kind {
            Kind::Display | Kind::Debug => true,
            Kind::LowerHex | Kind::UpperHex | Kind::Binary | Kind::Octal => {
                self.is_number() && !self.is_float()
            }
            Kind::LowerExp | Kind::UpperExp => self.is_number(),
        }
    }
}

/// Fills in `pieces` with `args`: each a kind code and the value's bits
/// (an integer, sign- or zero-extended to 64 bits; a float's bits; a
/// `bool` or `char` as a number). Arguments that are missing or malformed
/// show as `?`.
pub fn render(pieces: &[Piece], args: &[(u32, u64)]) -> String {
    let mut out = String::new();
    render_into(pieces, &mut args.iter(), &mut out);
    if out.len() > MAX_RENDERED_BYTES {
        let mut end = MAX_RENDERED_BYTES;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.push('…');
    }
    out
}

/// The most text one message renders to: the counts in it come from the
/// module (a list's length), so the host never makes more than this,
/// however large they claim to be.
pub const MAX_RENDERED_BYTES: usize = 1 << 20;

fn render_into<'a>(
    pieces: &[Piece],
    args: &mut impl Iterator<Item = &'a (u32, u64)>,
    out: &mut String,
) {
    for piece in pieces {
        if out.len() > MAX_RENDERED_BYTES {
            return;
        }
        match piece {
            Piece::Text(t) => out.push_str(t),
            Piece::Arg(spec) if spec.width_arg.is_some() || spec.precision_arg.is_some() => {
                // The width and precision come first, from arguments.
                let mut spec = *spec;
                if spec.width_arg.is_some() {
                    spec.width = args.next().map(|&(_, bits)| bits as usize);
                    spec.width_arg = None;
                }
                if spec.precision_arg.is_some() {
                    spec.precision = args.next().map(|&(_, bits)| bits as usize);
                    spec.precision_arg = None;
                }
                render_into(&[Piece::Arg(spec)], args, out);
            }
            Piece::Arg(spec) => match args.next() {
                Some(&(code, bits)) if code == ArgKind::Str.code() => {
                    // The text's bytes follow, 8 to an argument.
                    let len = bits as usize;
                    let mut bytes = Vec::with_capacity(len);
                    while bytes.len() < len {
                        match args.next() {
                            Some(&(c, chunk)) if c == ArgKind::TextBytes.code() => {
                                let take = (len - bytes.len()).min(8);
                                bytes.extend_from_slice(&chunk.to_le_bytes()[..take]);
                            }
                            _ => break,
                        }
                    }
                    out.push_str(&format_text(&String::from_utf8_lossy(&bytes), spec));
                }
                Some(&(code, bits)) => out.push_str(&format_value(code, bits, spec)),
                None => out.push('?'),
            },
            Piece::Choice(choices) => {
                match args
                    .next()
                    .and_then(|&(_, bits)| choices.get(bits as usize))
                {
                    Some(chosen) => render_into(chosen, args, out),
                    None => out.push('?'),
                }
            }
            Piece::Each {
                item,
                before,
                after,
                between,
                end,
            } => {
                let count = args.next().map_or(0, |&(_, bits)| bits);
                for i in 0..count {
                    if out.len() > MAX_RENDERED_BYTES {
                        return;
                    }
                    if i > 0 {
                        out.push_str(between);
                    }
                    out.push_str(before);
                    render_into(item, args, out);
                    out.push_str(after);
                }
                if count > 0 {
                    out.push_str(end);
                }
            }
        }
    }
}

/// One value, formatted and padded according to `spec`.
pub fn format_value(code: u32, bits: u64, spec: &Spec) -> String {
    let Some(kind) = ArgKind::from_code(code) else {
        return "?".to_owned();
    };
    if !kind.supports(spec.kind) {
        return "?".to_owned();
    }
    let body = match kind {
        ArgKind::I8 => int(bits as i8, spec),
        ArgKind::I16 => int(bits as i16, spec),
        ArgKind::I32 => int(bits as i32, spec),
        ArgKind::I64 | ArgKind::Isize => int(bits as i64, spec),
        ArgKind::U8 => int(bits as u8, spec),
        ArgKind::U16 => int(bits as u16, spec),
        ArgKind::U32 => int(bits as u32, spec),
        ArgKind::U64 | ArgKind::Usize => int(bits, spec),
        ArgKind::F32 => float(f32::from_bits(bits as u32), spec),
        ArgKind::F64 => float(f64::from_bits(bits), spec),
        ArgKind::Bool => truncate((bits != 0).to_string(), spec),
        ArgKind::Entity => truncate(entity(bits), spec),
        // Text is put together by `render` from its arguments.
        ArgKind::Str | ArgKind::TextBytes => return "?".to_owned(),
        ArgKind::Char => match char::from_u32(bits as u32) {
            // (Rust's `Debug` for `char` ignores the width.)
            Some(c) if spec.kind == Kind::Debug => return format!("{c:?}"),
            Some(c) => truncate(c.to_string(), spec),
            None => "?".to_owned(),
        },
    };
    pad(body, spec, kind.is_number())
}

/// Bevy's `Entity` as its `Display` and `Debug` show it. Its bits are the
/// index (stored inverted, as a `NonMaxU32`) and the generation above it.
fn entity(bits: u64) -> String {
    let (index, generation) = (bits as u32 ^ u32::MAX, (bits >> 32) as u32);
    if index == u32::MAX - 1 && generation == 0 {
        "PLACEHOLDER".to_owned()
    } else {
        format!("{index}v{generation}")
    }
}

/// Text, as `{}` (cut short by a precision, padded) or `{:?}` (quoted,
/// escaped) shows it.
fn format_text(text: &str, spec: &Spec) -> String {
    // (Rust's `Debug` for `str` ignores the width and precision.)
    match spec.kind {
        Kind::Debug => format!("{text:?}"),
        _ => pad(truncate(text.to_owned(), spec), spec, false),
    }
}

/// The most text one argument carries; more is cut off.
pub const MAX_TEXT_BYTES: usize = 8192;

/// The arguments for the text `bytes`: its length, then its bytes, 8 to an
/// argument (see [`ArgKind::Str`]). Text past [`MAX_TEXT_BYTES`] is cut off.
pub fn text_args(bytes: &[u8]) -> Vec<(u32, u64)> {
    let bytes = &bytes[..bytes.len().min(MAX_TEXT_BYTES)];
    let mut out = vec![(ArgKind::Str.code(), bytes.len() as u64)];
    for chunk in bytes.chunks(8) {
        let mut word = [0u8; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        out.push((ArgKind::TextBytes.code(), u64::from_le_bytes(word)));
    }
    out
}

/// Message pieces as bytes, for the runtime (`format!` in a module's
/// `oxeon.format` section) and standalone programs.
pub fn encode_pieces(out: &mut Vec<u8>, pieces: &[Piece]) {
    fn u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn opt(out: &mut Vec<u8>, v: Option<usize>) {
        out.extend_from_slice(&v.map_or(0u64, |v| v as u64 + 1).to_le_bytes());
    }
    u32(out, pieces.len() as u32);
    for piece in pieces {
        match piece {
            Piece::Text(text) => {
                out.push(0);
                u32(out, text.len() as u32);
                out.extend_from_slice(text.as_bytes());
            }
            Piece::Arg(spec) => {
                out.push(1);
                u32(out, spec.fill as u32);
                out.push(match spec.align {
                    None => 0,
                    Some(Align::Left) => 1,
                    Some(Align::Center) => 2,
                    Some(Align::Right) => 3,
                });
                out.push(
                    spec.plus as u8
                        | (spec.alternate as u8) << 1
                        | (spec.zero as u8) << 2
                        | (spec.width_arg.is_some() as u8) << 3
                        | (spec.precision_arg.is_some() as u8) << 4,
                );
                opt(out, spec.width);
                opt(out, spec.precision);
                out.push(KINDS.iter().position(|k| *k == spec.kind).unwrap_or(0) as u8);
            }
            Piece::Choice(choices) => {
                out.push(2);
                u32(out, choices.len() as u32);
                for choice in choices {
                    encode_pieces(out, choice);
                }
            }
            Piece::Each {
                item,
                before,
                after,
                between,
                end,
            } => {
                out.push(3);
                encode_pieces(out, item);
                for text in [before, after, between, end] {
                    u32(out, text.len() as u32);
                    out.extend_from_slice(text.as_bytes());
                }
            }
        }
    }
}

/// Reads what [`encode_pieces`] wrote, from the start of `bytes`; the rest
/// is left in `bytes`.
pub fn decode_pieces(bytes: &mut &[u8]) -> Option<Vec<Piece>> {
    decode_at(bytes, 0)
}

fn decode_at(bytes: &mut &[u8], depth: usize) -> Option<Vec<Piece>> {
    fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        if bytes.len() < n {
            return None;
        }
        let (head, rest) = bytes.split_at(n);
        *bytes = rest;
        Some(head)
    }
    fn u8(bytes: &mut &[u8]) -> Option<u8> {
        take(bytes, 1).map(|b| b[0])
    }
    fn u32(bytes: &mut &[u8]) -> Option<u32> {
        take(bytes, 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
    }
    fn opt(bytes: &mut &[u8]) -> Option<Option<usize>> {
        let v = u64::from_le_bytes(take(bytes, 8)?.try_into().expect("8 bytes"));
        Some(v.checked_sub(1).map(|v| v as usize))
    }
    if depth > 64 {
        return None;
    }
    let mut pieces = Vec::new();
    for _ in 0..u32(bytes)? {
        pieces.push(match u8(bytes)? {
            0 => {
                let len = u32(bytes)? as usize;
                Piece::Text(String::from_utf8(take(bytes, len)?.to_vec()).ok()?)
            }
            1 => {
                let fill = char::from_u32(u32(bytes)?)?;
                let align = match u8(bytes)? {
                    0 => None,
                    1 => Some(Align::Left),
                    2 => Some(Align::Center),
                    3 => Some(Align::Right),
                    _ => return None,
                };
                let flags = u8(bytes)?;
                Piece::Arg(Spec {
                    fill,
                    align,
                    plus: flags & 1 != 0,
                    alternate: flags & 2 != 0,
                    zero: flags & 4 != 0,
                    width: opt(bytes)?,
                    precision: opt(bytes)?,
                    // (Which argument doesn't matter once it's passed.)
                    width_arg: (flags & 8 != 0).then_some(0),
                    precision_arg: (flags & 16 != 0).then_some(0),
                    kind: *KINDS.get(u8(bytes)? as usize)?,
                })
            }
            2 => {
                let mut choices = Vec::new();
                for _ in 0..u32(bytes)? {
                    choices.push(decode_at(bytes, depth + 1)?);
                }
                Piece::Choice(choices)
            }
            3 => {
                let item = decode_at(bytes, depth + 1)?;
                let mut text = || -> Option<String> {
                    let len = u32(bytes)? as usize;
                    String::from_utf8(take(bytes, len)?.to_vec()).ok()
                };
                let (before, after, between, end) = (text()?, text()?, text()?, text()?);
                Piece::Each {
                    item,
                    before,
                    after,
                    between,
                    end,
                }
            }
            _ => return None,
        });
    }
    Some(pieces)
}

const KINDS: [Kind; 8] = [
    Kind::Display,
    Kind::Debug,
    Kind::LowerHex,
    Kind::UpperHex,
    Kind::Binary,
    Kind::Octal,
    Kind::LowerExp,
    Kind::UpperExp,
];

/// For `Display`, a precision cuts text short.
fn truncate(s: String, spec: &Spec) -> String {
    match spec.precision {
        Some(p) if matches!(spec.kind, Kind::Display | Kind::Debug) => s.chars().take(p).collect(),
        _ => s,
    }
}

trait Int:
    std::fmt::Display
    + std::fmt::LowerHex
    + std::fmt::UpperHex
    + std::fmt::Binary
    + std::fmt::Octal
    + std::fmt::LowerExp
    + std::fmt::UpperExp
    + Copy
{
    fn negative(self) -> bool;
}

macro_rules! ints {
    ($($t:ty),*) => {$(
        impl Int for $t {
            #[allow(unused_comparisons)]
            fn negative(self) -> bool {
                self < 0
            }
        }
    )*};
}
ints!(i8, i16, i32, i64, u8, u16, u32, u64);

fn int<T: Int>(v: T, spec: &Spec) -> String {
    let a = spec.alternate;
    let s = match spec.kind {
        Kind::Display | Kind::Debug => v.to_string(),
        Kind::LowerHex if a => format!("{v:#x}"),
        Kind::LowerHex => format!("{v:x}"),
        Kind::UpperHex if a => format!("{v:#X}"),
        Kind::UpperHex => format!("{v:X}"),
        Kind::Binary if a => format!("{v:#b}"),
        Kind::Binary => format!("{v:b}"),
        Kind::Octal if a => format!("{v:#o}"),
        Kind::Octal => format!("{v:o}"),
        Kind::LowerExp => match spec.precision {
            Some(p) => format!("{v:.p$e}"),
            None => format!("{v:e}"),
        },
        Kind::UpperExp => match spec.precision {
            Some(p) => format!("{v:.p$E}"),
            None => format!("{v:E}"),
        },
    };
    let decimal = matches!(
        spec.kind,
        Kind::Display | Kind::Debug | Kind::LowerExp | Kind::UpperExp
    );
    if spec.plus && decimal && !v.negative() {
        format!("+{s}")
    } else {
        s
    }
}

trait Float:
    std::fmt::Display + std::fmt::Debug + std::fmt::LowerExp + std::fmt::UpperExp + Copy
{
    fn positive(self) -> bool;
}

impl Float for f32 {
    fn positive(self) -> bool {
        self.is_sign_positive() && !self.is_nan()
    }
}

impl Float for f64 {
    fn positive(self) -> bool {
        self.is_sign_positive() && !self.is_nan()
    }
}

fn float<T: Float>(v: T, spec: &Spec) -> String {
    let s = match (spec.kind, spec.precision) {
        (Kind::Debug, None) => format!("{v:?}"),
        (Kind::Display | Kind::Debug, Some(p)) => format!("{v:.p$}"),
        (Kind::LowerExp, Some(p)) => format!("{v:.p$e}"),
        (Kind::LowerExp, None) => format!("{v:e}"),
        (Kind::UpperExp, Some(p)) => format!("{v:.p$E}"),
        (Kind::UpperExp, None) => format!("{v:E}"),
        _ => format!("{v}"),
    };
    if spec.plus && v.positive() {
        format!("+{s}")
    } else {
        s
    }
}

/// Pads to the width: with zeros after the sign and any `0x` (`0`), or
/// with the fill character. Numbers go right by default, text left.
fn pad(body: String, spec: &Spec, number: bool) -> String {
    let Some(width) = spec.width else {
        return body;
    };
    let len = body.chars().count();
    if len >= width {
        return body;
    }
    let missing = width - len;
    if spec.zero && number {
        let sign = body.starts_with(['+', '-']) as usize;
        let prefix = sign
            + if body[sign..].starts_with("0x")
                || body[sign..].starts_with("0X")
                || body[sign..].starts_with("0b")
                || body[sign..].starts_with("0o")
            {
                2
            } else {
                0
            };
        let (head, tail) = body.split_at(prefix);
        return format!("{head}{}{tail}", "0".repeat(missing));
    }
    let align = spec
        .align
        .unwrap_or(if number { Align::Right } else { Align::Left });
    pad_with(body, spec.fill, align, missing)
}

fn pad_with(body: String, fill: char, align: Align, missing: usize) -> String {
    let (before, after) = match align {
        Align::Left => (0, missing),
        Align::Right => (missing, 0),
        Align::Center => (missing / 2, missing - missing / 2),
    };
    let fill = |n| std::iter::repeat_n(fill, n).collect::<String>();
    format!("{}{body}{}", fill(before), fill(after))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(s: &str) -> Vec<RawPiece> {
        parse(s, 0).unwrap()
    }

    fn err(s: &str) -> String {
        parse(s, 0).unwrap_err().message
    }

    /// Formats one value with the spec in `{..}`, and checks it against
    /// Rust's own formatting.
    fn one(placeholder: &str, kind: ArgKind, bits: u64) -> String {
        let [RawPiece::Arg { spec, .. }] = pieces(&format!("\"{placeholder}\""))[..] else {
            panic!("not one placeholder: {placeholder}");
        };
        format_value(kind.code(), bits, &spec)
    }

    #[test]
    fn parses_text_and_placeholders() {
        let p = pieces(r#""a {} b {x:>5.2?} {{c}} {0}""#);
        assert_eq!(p[0], RawPiece::Text("a ".into()));
        assert!(matches!(
            p[1],
            RawPiece::Arg {
                arg: ArgRef::Next,
                ..
            }
        ));
        let RawPiece::Arg {
            arg: ArgRef::Name(name, span),
            spec,
            ..
        } = &p[3]
        else {
            panic!("{p:?}");
        };
        assert_eq!(name, "x");
        assert_eq!(*span, Span::new(9, 10));
        assert_eq!(spec.align, Some(Align::Right));
        assert_eq!((spec.width, spec.precision), (Some(5), Some(2)));
        assert_eq!(spec.kind, Kind::Debug);
        assert_eq!(p[4], RawPiece::Text(" {c} ".into()));
        assert!(matches!(
            p[5],
            RawPiece::Arg {
                arg: ArgRef::Index(0),
                ..
            }
        ));
    }

    #[test]
    fn spans_count_escapes_and_raw_strings() {
        let [
            _,
            RawPiece::Arg {
                arg: ArgRef::Name(_, span),
                ..
            },
        ] = &pieces(r#""\n\t{ab}""#)[..]
        else {
            panic!()
        };
        assert_eq!(*span, Span::new(6, 8));
        let [
            RawPiece::Arg {
                arg: ArgRef::Name(_, span),
                ..
            },
        ] = &pieces(r##"r#"{ab}"#"##)[..]
        else {
            panic!()
        };
        assert_eq!(*span, Span::new(4, 6));
        assert_eq!(
            pieces(
                r#""a\u{1F600}\x41\
                b""#
            ),
            [RawPiece::Text("a😀Ab".into())]
        );
    }

    #[test]
    fn reports_bad_format_strings() {
        assert!(err(r#""{""#).starts_with("unclosed `{`"));
        assert!(err(r#""}""#).starts_with("unmatched `}`"));
        assert_eq!(err(r#""{:y}""#), "unknown format trait `y`");
        assert!(err(r#""{a b}""#).starts_with("expected `}`"));
    }

    #[test]
    fn formats_like_rust() {
        use ArgKind as K;
        assert_eq!(one("{}", K::I32, -5i32 as u32 as u64), "-5");
        assert_eq!(one("{:+}", K::U8, 7), "+7");
        assert_eq!(
            one("{:05}", K::I32, -42i32 as u32 as u64),
            format!("{:05}", -42)
        );
        assert_eq!(one("{:>6}", K::U32, 42), format!("{:>6}", 42));
        assert_eq!(one("{:*^7}", K::U32, 42), format!("{:*^7}", 42));
        assert_eq!(one("{:#010x}", K::U32, 255), format!("{:#010x}", 255));
        assert_eq!(one("{:X}", K::I8, -1i8 as u8 as u64), format!("{:X}", -1i8));
        assert_eq!(one("{:b}", K::U8, 5), "101");
        assert_eq!(one("{}", K::F32, 1.5f32.to_bits() as u64), "1.5");
        assert_eq!(one("{:?}", K::F32, 1.0f32.to_bits() as u64), "1.0");
        assert_eq!(one("{}", K::F32, 1.0f32.to_bits() as u64), "1");
        assert_eq!(one("{:.2}", K::F64, 1.23456f64.to_bits()), "1.23");
        assert_eq!(
            one("{:8.3}", K::F64, (-2.5f64).to_bits()),
            format!("{:8.3}", -2.5)
        );
        assert_eq!(
            one("{:08.2}", K::F64, (-2.5f64).to_bits()),
            format!("{:08.2}", -2.5)
        );
        assert_eq!(
            one("{:e}", K::F64, 1234.5f64.to_bits()),
            format!("{:e}", 1234.5)
        );
        assert_eq!(
            one("{:05}", K::F64, f64::INFINITY.to_bits()),
            format!("{:05}", f64::INFINITY)
        );
        assert_eq!(one("{}", K::Bool, 1), "true");
        assert_eq!(one("{:>6}", K::Bool, 0), " false");
        assert_eq!(one("{:?}", K::Char, '\n' as u64), "'\\n'");
        assert_eq!(one("{:3}", K::Char, 'a' as u64), "a  ");
        assert_eq!(one("{:x}", K::F32, 0), "?");
    }

    #[test]
    fn renders_pieces_in_order() {
        let pieces = [
            Piece::Text("x = ".into()),
            Piece::Arg(Spec::default()),
            Piece::Text(", ok = ".into()),
            Piece::Arg(Spec::default()),
        ];
        assert_eq!(
            render(
                &pieces,
                &[(ArgKind::I32.code(), 3), (ArgKind::Bool.code(), 1)]
            ),
            "x = 3, ok = true"
        );
        assert_eq!(render(&pieces, &[]), "x = ?, ok = ?");
    }

    /// A list the module says is endless renders no more than
    /// `MAX_RENDERED_BYTES`: the count is the module's to make up.
    #[test]
    fn rendering_is_bounded() {
        let pieces = vec![Piece::Each {
            item: vec![Piece::Text("()".to_owned())],
            before: String::new(),
            after: String::new(),
            between: ", ".to_owned(),
            end: String::new(),
        }];
        let out = render(&pieces, &[(0, u64::MAX)]);
        assert!(out.len() <= MAX_RENDERED_BYTES + 4, "{}", out.len());
        assert!(out.ends_with('…'));
    }
}
