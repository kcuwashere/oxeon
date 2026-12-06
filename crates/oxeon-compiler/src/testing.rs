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
/// every `cfg(..)` on it holds (see [`cfg_holds`]).
fn kept(attrs: &[ast::Attribute], text: &str, test: bool) -> bool {
    attrs
        .iter()
        .filter(|a| a.path.segments.len() == 1 && a.path.segments[0].ident.name == "cfg")
        .all(|a| match args_text(a, text) {
            Some(args) => cfg_holds(&args, test),
            None => true,
        })
}

/// Whether a `cfg` predicate holds: `(test)`, `(oxeon)`, `(not(..))`,
/// `(all(..))`, `(any(..))`, `(target_os = "wasi")`, as its attribute's
/// arguments without whitespace. Oxeon answers as rustc does for a program
/// built for `wasm32-wasip1`, which is what it builds, and `oxeon` holds;
/// a name it doesn't know (a Cargo `feature`, `unix`) doesn't, as in
/// rustc. A predicate it can't read keeps the item.
pub fn cfg_holds(args: &str, test: bool) -> bool {
    let Some(inner) = args.strip_prefix('(').and_then(|a| a.strip_suffix(')')) else {
        return true;
    };
    match predicate(inner, test) {
        Some((holds, "")) => holds,
        _ => true,
    }
}

/// The predicate at the start of `s`: whether it holds, and the rest.
fn predicate(s: &str, test: bool) -> Option<(bool, &str)> {
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    let (name, rest) = s.split_at(end);
    if name.is_empty() {
        return None;
    }
    if let Some(mut rest) = rest.strip_prefix('(') {
        let mut values = Vec::new();
        while !rest.starts_with(')') {
            let (holds, r) = predicate(rest, test)?;
            values.push(holds);
            rest = r.strip_prefix(',').unwrap_or(r);
        }
        let rest = rest.strip_prefix(')')?;
        let holds = match name {
            "not" if values.len() == 1 => !values[0],
            "all" => values.iter().all(|&v| v),
            "any" => values.iter().any(|&v| v),
            _ => return None,
        };
        return Some((holds, rest));
    }
    if let Some(rest) = rest.strip_prefix('=') {
        let body = rest.strip_prefix('"')?;
        let close = body.find('"')?;
        let (value, rest) = (&body[..close], &body[close + 1..]);
        let holds = match name {
            "target_os" => value == "wasi",
            "target_family" => value == "wasm",
            "target_arch" => value == "wasm32",
            "target_pointer_width" => value == "32",
            "target_endian" => value == "little",
            "target_has_atomic" => matches!(value, "8" | "16" | "32" | "64" | "ptr"),
            "panic" => value == "unwind",
            _ => false,
        };
        return Some((holds, rest));
    }
    let holds = match name {
        "test" => test,
        "oxeon" => true,
        // `debug_assert!` always checks.
        "debug_assertions" => true,
        _ => false,
    };
    Some((holds, rest))
}

/// Removes the items `cfg` leaves out (and, outside tests, the `#[test]`
/// functions), in inline modules, impls and traits too. The dependencies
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
        match &mut item.kind {
            ItemKind::Mod(m) => {
                if let Some(inner) = &mut m.items {
                    let test = test && m.name.name != crate::sources::CRATES_MODULE;
                    strip(inner, text, test);
                }
            }
            ItemKind::Impl(i) => i.items.retain(|a| kept(&a.attrs, text, test)),
            ItemKind::Trait(t) => t.items.retain(|a| kept(&a.attrs, text, test)),
            _ => {}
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
