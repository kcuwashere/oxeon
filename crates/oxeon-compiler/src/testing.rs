//! Tests, as Rust has them: `#[cfg(test)]` items are compiled only for
//! tests (and `#[cfg(not(test))]` ones only otherwise), and `#[test]`
//! functions are what `oxeon test` runs, with `#[ignore]` and
//! `#[should_panic]`.

use oxeon_diagnostics::Diagnostic;
use oxeon_syntax::ast::{self, AttrArgs, Item, ItemKind};

/// A `#[test]` function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    /// Its path, as the module exports it: `tests::adds`.
    pub name: String,
    /// `#[ignore]`: skipped unless asked for, with its reason
    /// (`#[ignore = "slow"]`) if it gives one.
    pub ignore: Option<Option<String>>,
    /// `#[should_panic]`: passes only if it panics, with a message that
    /// contains `expected` if it's given.
    pub should_panic: Option<Option<String>>,
    /// Whether it returns a `Result` (an `Err` fails it).
    pub returns_result: bool,
}

/// The attribute `name` among `attrs`.
fn attr<'a>(attrs: &'a [ast::Attribute], name: &str) -> Option<&'a ast::Attribute> {
    attrs
        .iter()
        .find(|a| a.path.segments.len() == 1 && a.path.segments[0].ident.name == name)
}

/// The text of an attribute's `(..)` arguments, without its whitespace.
fn args_text(a: &ast::Attribute, text: &str) -> Option<String> {
    match &a.args {
        AttrArgs::Delimited(tree) => text
            .get(tree.span.start as usize..tree.span.end as usize)
            .map(|t| t.chars().filter(|c| !c.is_whitespace()).collect()),
        _ => None,
    }
}

/// Whether `attrs` keep their item when compiling with `test` (or not):
/// only `cfg(test)` and `cfg(not(test))` are decided here; any other
/// `cfg` keeps it, as before.
fn kept(attrs: &[ast::Attribute], text: &str, test: bool) -> bool {
    attrs
        .iter()
        .filter(|a| a.path.segments.len() == 1 && a.path.segments[0].ident.name == "cfg")
        .all(|a| match args_text(a, text).as_deref() {
            Some("(test)") => test,
            Some("(not(test))") => !test,
            _ => true,
        })
}

/// Removes the items `cfg(test)` leaves out (and, outside tests, the
/// `#[test]` functions), in inline modules too. The dependencies
/// (`__oxeon_crates`) are compiled as they are outside tests, as Cargo
/// compiles a crate's dependencies (its own library too, for its program's
/// tests).
pub fn strip(items: &mut Vec<Item>, text: &str, test: bool) {
    items.retain(|item| {
        kept(&item.attrs, text, test)
            && (test
                || !matches!(item.kind, ItemKind::Fn(_))
                || attr(&item.attrs, "test").is_none())
    });
    for item in items.iter_mut() {
        if let ItemKind::Mod(m) = &mut item.kind
            && let Some(inner) = &mut m.items
        {
            let test = test && m.name.name != crate::sources::CRATES_MODULE;
            strip(inner, text, test);
        }
    }
}

/// A string literal's text: `"a \"b\""` gives `a "b"`.
fn string(lit: &str) -> Option<String> {
    let body = lit.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                c => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// The string after `=` in an attribute: `#[ignore = "slow"]`, or
/// `expected = ".."` in `#[should_panic(expected = "..")]`.
fn value(a: &ast::Attribute, text: &str, key: Option<&str>) -> Option<String> {
    let raw = match (&a.args, key) {
        (AttrArgs::Eq(e), None) => text.get(e.span.start as usize..e.span.end as usize)?,
        (AttrArgs::Delimited(tree), Some(key)) => {
            let inner = text.get(tree.span.start as usize + 1..tree.span.end as usize - 1)?;
            let rest = inner.trim().strip_prefix(key)?.trim_start();
            rest.strip_prefix('=')?.trim()
        }
        _ => return None,
    };
    string(raw.trim())
}

/// The `#[test]` functions in `items` (whose paths start with `prefix`),
/// leaving out the dependencies' (`__oxeon_crates`); a test that can't be
/// one (with parameters or generics) is an error.
pub fn collect(
    items: &[Item],
    text: &str,
    prefix: &str,
    out: &mut Vec<Test>,
    errors: &mut Vec<Diagnostic>,
) {
    for item in items {
        match &item.kind {
            ItemKind::Fn(f) if attr(&item.attrs, "test").is_some() => {
                if !f.sig.params.is_empty() || f.sig.self_param.is_some() {
                    errors.push(
                        Diagnostic::error(
                            "functions used as tests can't have any arguments",
                            f.sig.name.span,
                        )
                        .with_help(
                            "a test is called with nothing: set up what it needs in its body",
                        ),
                    );
                    continue;
                }
                if !f.sig.generics.params.is_empty() {
                    errors.push(Diagnostic::error(
                        "functions used as tests can't be generic",
                        f.sig.name.span,
                    ));
                    continue;
                }
                let returns_result = f.sig.ret.as_ref().is_some_and(|t| {
                    matches!(&t.kind, ast::TyKind::Path(p)
                        if p.segments.last().is_some_and(|s| s.ident.name == "Result"))
                });
                if f.sig.ret.is_some() && !returns_result {
                    errors.push(
                        Diagnostic::error(
                            "a test returns `()` or a `Result`",
                            f.sig.ret.as_ref().map_or(f.sig.name.span, |t| t.span),
                        )
                        .with_help("return `Result<(), E>` to fail the test with an `Err`"),
                    );
                    continue;
                }
                let ignore = attr(&item.attrs, "ignore").map(|a| value(a, text, None));
                let should_panic =
                    attr(&item.attrs, "should_panic").map(|a| value(a, text, Some("expected")));
                out.push(Test {
                    name: format!("{prefix}{}", f.sig.name.name),
                    ignore,
                    should_panic,
                    returns_result,
                });
            }
            ItemKind::Mod(m) if m.name.name != crate::sources::CRATES_MODULE => {
                if let Some(inner) = &m.items {
                    collect(
                        inner,
                        text,
                        &format!("{prefix}{}::", m.name.name),
                        out,
                        errors,
                    );
                }
            }
            _ => {}
        }
    }
}
