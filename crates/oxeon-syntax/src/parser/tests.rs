use super::parse;
use crate::ast::*;

/// Parses `src`, asserting there are no diagnostics.
fn ok(src: &str) -> SourceFile {
    let parsed = parse(src);
    assert!(
        parsed.diagnostics.is_empty(),
        "unexpected diagnostics for {src:?}:\n{}",
        parsed
            .diagnostics
            .iter()
            .map(|d| d.render_plain("test.ox", src))
            .collect::<Vec<_>>()
            .join("\n")
    );
    parsed.file
}

/// Parses `src` as the body of a function and returns its single tail expression.
fn tail_expr(src: &str) -> Expr {
    let file = ok(&format!("fn f() {{ {src} }}"));
    let ItemKind::Fn(f) = &file.items[0].kind else {
        panic!("not a fn")
    };
    f.body
        .as_ref()
        .unwrap()
        .tail()
        .expect("tail expression")
        .clone()
}

fn messages(src: &str) -> Vec<String> {
    parse(src)
        .diagnostics
        .into_iter()
        .map(|d| d.message)
        .collect()
}

#[test]
fn empty_file() {
    assert!(ok("").items.is_empty());
}

#[test]
fn precedence() {
    let e = tail_expr("1 + 2 * 3 == 7 && !done");
    let ExprKind::Binary {
        op: BinaryOp::And,
        lhs,
        ..
    } = e.kind
    else {
        panic!("{e:?}")
    };
    let ExprKind::Binary {
        op: BinaryOp::Eq,
        lhs,
        ..
    } = lhs.kind
    else {
        panic!()
    };
    let ExprKind::Binary {
        op: BinaryOp::Add,
        rhs,
        ..
    } = lhs.kind
    else {
        panic!()
    };
    assert!(matches!(
        rhs.kind,
        ExprKind::Binary {
            op: BinaryOp::Mul,
            ..
        }
    ));
}

#[test]
fn cast_binds_tighter_than_arithmetic() {
    let e = tail_expr("2.0 + i as f32");
    let ExprKind::Binary {
        op: BinaryOp::Add,
        rhs,
        ..
    } = e.kind
    else {
        panic!()
    };
    assert!(matches!(rhs.kind, ExprKind::Cast { .. }));
}

#[test]
fn assignment_is_right_associative() {
    let e = tail_expr("a = b = c");
    let ExprKind::Assign { rhs, .. } = e.kind else {
        panic!()
    };
    assert!(matches!(rhs.kind, ExprKind::Assign { .. }));
}

#[test]
fn nested_generics_split_shr() {
    ok("fn f(x: Vec<Box<dyn FnMut()>>) {}");
    ok("fn f(q: Query<(&mut Transform, &Orbit), Without<Regen>>) {}");
    ok("fn f() { let v = a.collect::<Vec<Vec<u8>>>(); }");
}

#[test]
fn double_ampersand_splits() {
    let e = tail_expr("&&x");
    let ExprKind::Ref { expr, .. } = e.kind else {
        panic!()
    };
    assert!(matches!(expr.kind, ExprKind::Ref { .. }));
    ok("fn f() { v.filter(|&&n| n > 1); }");
}

#[test]
fn empty_closure_from_oror() {
    let e = tail_expr("|| count += 1");
    let ExprKind::Closure(c) = e.kind else {
        panic!()
    };
    assert!(c.params.is_empty());
    assert!(matches!(c.body.kind, ExprKind::AssignOp { .. }));
}

#[test]
fn struct_literal_not_allowed_in_conditions() {
    // `x {` here starts the `if` body, not a struct literal.
    let e = tail_expr("if x { 1 } else { 2 }");
    let ExprKind::If { cond, .. } = e.kind else {
        panic!()
    };
    assert!(matches!(cond.kind, ExprKind::Path(_)));
    ok("fn f() { for (a, b) in &mut q { a.0 += b; } }");
    ok("fn f() { let p = Point { x, y: 2, ..base }; }");
}

#[test]
fn open_range_before_block() {
    ok("fn f() { for i in 0.. { break; } }");
    ok("fn f() { let s = &input[pos..]; }");
}

#[test]
fn let_chains_and_let_else() {
    ok("fn f() { if let Some(x) = a && x > 1 { } }");
    ok("fn f() { let Some(v) = maybe else { return -1; }; }");
}

#[test]
fn labeled_loops() {
    ok("fn f() { let found = 'outer: loop { for i in 0.. { break 'outer i; } }; }");
}

#[test]
fn block_like_statements_need_no_semicolon() {
    ok("fn f() { if a { b(); } match x { _ => {} } loop {} while c {} unsafe {} c() }");
}

#[test]
fn match_arm_block_body_ends_arm() {
    // Without special handling `{} &x` would parse as a bitwise and.
    ok("fn f() { match v { 1 => {} &x => {} } }");
}

#[test]
fn tuple_index_float_split() {
    let e = tail_expr("x.0.1");
    let ExprKind::Field { expr, name } = e.kind else {
        panic!()
    };
    assert_eq!(name.name, "1");
    assert!(matches!(expr.kind, ExprKind::Field { ref name, .. } if name.name == "0"));
}

#[test]
fn patterns() {
    ok(
        "fn f() { match v { 0 => {}, 1..=9 => {}, x @ 10..=99 if x > 1 => {}, -1 | -2 => {}, _ => {} } }",
    );
    ok("fn f() { match s { [] => {}, [only] => {}, [first, .., last] => {} } }");
    ok(
        "fn f() { match c { Command::Move { dx: 0, .. } => {}, Some(ref msg) => {}, (a, Err(_)) => {} } }",
    );
}

#[test]
fn items() {
    let file = ok("
        pub(crate) struct S<'a, T: Clone + 'a, const N: usize> where T: Default { pub x: &'a [T; N] }
        struct Unit;
        struct Tuple(pub f32, u8);
        enum E { A, B(u8), C { x: i32 } = 3 }
        trait Tr: Sized { type Item; const N: usize; fn f(&self) -> Self::Item; fn g(&mut self) {} }
        impl<T> Tr for S<T> { type Item = T; const N: usize = 1; fn f(&self) -> T { todo!() } }
        impl !Send for Unit {}
        use a::b::{self, c as d, e::*};
        mod m;
        mod n { fn inner() {} }
        const X: u32 = 1;
        static mut Y: &str = \"y\";
        type Alias<T> = Vec<T>;
        macro_rules! m { () => {} }
        components! { A { x: f32 } }
        unsafe fn raw(p: *mut u8, q: *const u8) {}
        async fn a() -> Result<(), E> { b().await?; Ok(()) }
        const fn c() -> u64 { 0 }
    ");
    assert_eq!(file.items.len(), 18);
}

#[test]
fn self_params() {
    ok(
        "impl S { fn a(self) {} fn b(mut self) {} fn c(&self) {} fn d(&mut self) {} fn e(&'a self) {} fn f(self: Box<Self>) {} }",
    );
}

#[test]
fn types() {
    ok(
        "fn f(a: (), b: (u8,), c: [u8], d: fn(i32) -> i32, e: impl Iterator<Item = u32> + Send, f: &dyn Fn(i32) -> i32, g: <T as Trait>::Out, h: !) {}",
    );
}

#[test]
fn attributes() {
    let file = ok(
        "#![allow(dead_code)]\n#[derive(Component, Reflect)]\n#[reflect(Component)]\n#[doc = \"hi\"]\nstruct S;",
    );
    assert_eq!(file.attrs.len(), 1);
    assert_eq!(file.items[0].attrs.len(), 3);
}

#[test]
fn async_closures_and_blocks() {
    ok(
        "fn f() { let a = async move { 1 }; let b = async { 2 }; let c = move |x| x; let d = async move |x| x; }",
    );
}

#[test]
fn reports_missing_semicolon() {
    assert_eq!(
        messages("fn f() { let x = 1 let y = 2; }"),
        ["expected `;`, found `let`"]
    );
}

#[test]
fn recovers_and_reports_multiple_errors() {
    let src = "fn a() { let = 1; }\nfn b() {}\nstruct { }\nfn c() { 1 + ; }\nfn d() {}";
    let parsed = parse(src);
    assert_eq!(parsed.diagnostics.len(), 3, "{:?}", parsed.diagnostics);
    let names: Vec<_> = parsed
        .file
        .items
        .iter()
        .filter_map(|i| i.name())
        .map(|n| n.name.as_str())
        .collect();
    assert_eq!(names, ["a", "b", "c", "d"]);
}

#[test]
fn unclosed_delimiters_terminate() {
    for src in [
        "fn f() {",
        "fn f(",
        "struct S { x: ",
        "fn f() { foo!( }",
        "impl X {",
        "}",
        "mod m { fn",
    ] {
        let parsed = parse(src);
        assert!(!parsed.diagnostics.is_empty(), "{src:?} should have errors");
    }
}

#[test]
fn spans_cover_items() {
    let src = "  fn foo() {}  ";
    let file = ok(src);
    assert_eq!(&src[file.items[0].span.range()], "fn foo() {}");
}

#[test]
fn doc_comments_become_doc_attributes() {
    let file = ok(
        "//! The mod.\n\n/// Regenerates health.\n/// Every frame.\nfn regen() {}\n\nstruct S {\n    /// Per second.\n    rate: f32,\n}\n",
    );
    assert_eq!(file.attrs.len(), 1);
    assert!(file.attrs[0].inner);
    assert_eq!(file.attrs[0].doc_text(), Some(" The mod."));

    let docs: Vec<_> = file.items[0]
        .attrs
        .iter()
        .filter_map(|a| a.doc_text())
        .collect();
    assert_eq!(docs, [" Regenerates health.", " Every frame."]);
    assert_eq!(file.items[0].attrs[0].path.as_ident().unwrap().name, "doc");

    let ItemKind::Struct(s) = &file.items[1].kind else {
        panic!()
    };
    let VariantData::Named(fields) = &s.fields else {
        panic!()
    };
    assert_eq!(fields[0].attrs[0].doc_text(), Some(" Per second."));
}

#[test]
fn doc_comments_mix_with_attributes() {
    let file = ok("/// A component.\n#[derive(Component)]\n/// More docs.\nstruct S;");
    assert_eq!(file.items[0].attrs.len(), 3);
}

#[test]
fn four_slashes_is_a_plain_comment() {
    let file = ok("//// not docs\nfn f() {}");
    assert!(file.items[0].attrs.is_empty());
}

#[test]
fn misplaced_inner_doc_comment() {
    let parsed = parse("fn a() {}\n//! too late\nfn b() {}");
    assert_eq!(
        parsed
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>(),
        ["inner doc comments (`//!`) are only allowed at the start of a file, module or block"]
    );
    assert_eq!(
        parsed.file.items.len(),
        2,
        "parsing continues past the error"
    );
}

#[test]
fn inner_doc_comments_in_modules_and_blocks() {
    ok(
        "mod m {\n    //! Module docs.\n    fn f() {\n        //! Block docs.\n        let x = 1;\n    }\n}",
    );
}

#[test]
fn raw_string_literals() {
    let e = tail_expr(r###"r#"say "hi""#"###);
    let ExprKind::Lit(lit) = e.kind else { panic!() };
    assert_eq!(lit.kind, LitKind::Str);
    assert_eq!(lit.text, r###"r#"say "hi""#"###);
    ok(r####"const Q: &str = r##"a "# b"##; const B: &[u8] = br"\x";"####);
}

#[test]
fn no_follow_on_errors_after_unterminated_raw_string() {
    assert_eq!(
        messages("fn f() {\n    let s = r#\"never closed\n}\n"),
        ["unterminated raw string"]
    );
    assert_eq!(
        messages("fn f() {\n    /* never closed\n}\n"),
        ["unterminated block comment"]
    );
}

#[test]
fn statements_missing_a_semicolon_are_kept() {
    let parsed = parse("fn f() { let a = 1 let b = a\n    b + 1 }");
    assert_eq!(parsed.diagnostics.len(), 2, "{:?}", parsed.diagnostics);
    let ItemKind::Fn(f) = &parsed.file.items[0].kind else {
        panic!()
    };
    // All three statements survive, so their names stay visible.
    assert_eq!(f.body.as_ref().unwrap().stmts.len(), 3);
}

#[test]
fn vec_macro_arguments_are_expressions() {
    let args = |src: &str| match tail_expr(src).kind {
        ExprKind::MacroCall(m) => m.args,
        k => panic!("not a macro call: {k:?}"),
    };
    let Some(MacroArgs::List(es)) = args("vec![1, a + b, f(x),]") else {
        panic!("not a list")
    };
    assert_eq!(es.len(), 3);
    assert!(matches!(args("vec![]"), Some(MacroArgs::List(es)) if es.is_empty()));
    assert!(matches!(
        args("vec![0u8; n * 2]"),
        Some(MacroArgs::Repeat { .. })
    ));
    // `Vec<Vec<u8>>` splits `>>` while parsing the arguments; the tokens
    // the call keeps are still balanced.
    assert!(matches!(
        args("vec![Vec::<Vec<u8>>::new()]"),
        Some(MacroArgs::List(_))
    ));
    // Other macros keep only their tokens.
    assert_eq!(args("my_macro!(x)"), None);
    assert_eq!(
        messages("fn f() { vec![1 2]; }"),
        ["expected `]`, found integer literal"]
    );
}

#[test]
fn logging_macros_take_format_arguments() {
    use crate::format::Level;
    let args = |src: &str| match tail_expr(src).kind {
        ExprKind::MacroCall(m) => m.args,
        k => panic!("not a macro call: {k:?}"),
    };
    let Some(MacroArgs::Format(f)) = args(r#"info!("a {} b {x} {0:?} {n} {x}", y + 1, n = 2)"#)
    else {
        panic!("not a format")
    };
    let FormatArgs {
        level,
        pieces,
        args: es,
    } = *f;
    assert_eq!(level, Level::Info);
    // `y + 1`, `n = 2`, then the captured `x` (once).
    assert_eq!(es.len(), 3);
    assert!(matches!(&es[2].kind, ExprKind::Path(p) if p.as_ident().unwrap().name == "x"));
    let indexes: Vec<usize> = pieces
        .iter()
        .filter_map(|p| match p {
            FormatPiece::Arg { index, .. } => Some(*index),
            FormatPiece::Text(_) => None,
        })
        .collect();
    assert_eq!(indexes, [0, 2, 0, 1, 2]);
    assert!(matches!(
        args("println!()"),
        Some(MacroArgs::Format(f)) if f.level == Level::Print && f.pieces.is_empty()
    ));
    assert!(matches!(
        args("bevy::log::warn!(\"hi\")"),
        Some(MacroArgs::Format(f)) if f.level == Level::Warn
    ));
}

#[test]
fn bad_format_arguments_are_reported() {
    assert_eq!(
        messages(r#"fn f() { info!("{} {}", a); }"#),
        ["invalid reference to positional argument 1 (there is 1 argument)"]
    );
    assert_eq!(
        messages(r#"fn f() { info!("{}", a, b); }"#),
        ["argument never used"]
    );
    assert_eq!(
        messages(r#"fn f() { info!("", n = 1); }"#),
        ["named argument never used"]
    );
    assert_eq!(
        messages("fn f() { info!(x); }"),
        ["format argument must be a string literal"]
    );
    assert_eq!(
        messages(r#"fn f() { println!("{"); }"#),
        ["unclosed `{` in format string (write `{{` for a `{`)"]
    );
}

/// A missing `;` at the end of a line is reported right after the
/// expression, with a fix; an unclosed or mismatched delimiter points at
/// where it was opened.
#[test]
fn errors_at_the_mistake() {
    let src = "fn main() {\n    let a = 1\n    let b = 2;\n}\n";
    let p = parse(src);
    assert_eq!(p.diagnostics.len(), 1);
    let d = &p.diagnostics[0];
    assert_eq!(d.message, "expected `;`, found `let`");
    assert_eq!(d.span.start as usize, src.find("1\n").unwrap() + 1);
    assert_eq!(d.fixes[0].edits[0].text, ";");

    let src = "fn main() {\n    if true {\n        let a = 1;\n    println!(\"x\");\n}\n\nfn other() -> i32 { 3 }\n";
    let p = parse(src);
    assert_eq!(p.diagnostics.len(), 1);
    let d = &p.diagnostics[0];
    assert_eq!(d.message, "this file contains an unclosed delimiter");
    let labels: Vec<(usize, &str)> = d
        .labels
        .iter()
        .map(|l| (l.span.start as usize, l.message.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            (src.find("{\n").unwrap(), "unclosed delimiter"),
            (
                src.find("true {").unwrap() + 5,
                "this delimiter might not be properly closed..."
            ),
            (
                src.find("\n}\n").unwrap() + 1,
                "...as it matches this, but it has different indentation"
            ),
        ]
    );

    let src = "macro_rules! m { (a] => {} }\n";
    let p = parse(src);
    let d = p
        .diagnostics
        .iter()
        .find(|d| d.message.starts_with("mismatched closing delimiter"))
        .expect("the mismatch");
    assert_eq!(d.labels[0].span.start as usize, src.find("(a").unwrap());
}

/// `let A | B = ..` isn't Rust: a `let`'s or-pattern goes in parentheses
/// (rustc's message), with or without `else`.
#[test]
fn let_or_patterns_need_parentheses() {
    assert_eq!(
        messages("fn f(p: (u8, u8)) { let (x, 0) | (0, x) = p else { return }; }"),
        ["`let` bindings require top-level or-patterns in parentheses"]
    );
    assert_eq!(
        messages("fn f(o: Option<u8>) { let Some(1) | None = o; }"),
        ["`let` bindings require top-level or-patterns in parentheses"]
    );
    assert!(
        messages("fn f(p: (u8, u8)) { let ((x, 0) | (0, x)) = p else { return }; }").is_empty()
    );
    assert!(messages("fn f(o: Option<u8>) { if let Some(1) | None = o {} }").is_empty());
}
