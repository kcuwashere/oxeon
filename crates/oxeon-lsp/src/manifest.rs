//! `Oxeon.toml`: problems as you type, completion of tables, keys,
//! capabilities and features, and docs on hover.

use std::path::Path;

use lsp_types::{
    CompletionItem, CompletionItemKind, Documentation, Hover, HoverContents, InsertTextFormat,
    MarkupContent, MarkupKind, Position,
};
use oxeon_diagnostics::{Diagnostic, Span};
use oxeon_package::schema::{self, CAPABILITIES, DEPENDENCY_KEYS, TABLES};
use oxeon_package::{DependencySource, MANIFEST, Manifest, OLD_MANIFEST, manifest_in};
use oxeon_types::features::FEATURES;

use crate::line_index::LineIndex;

/// Whether a document is an `Oxeon.toml`.
pub fn is_manifest(path: &str) -> bool {
    path.rsplit(['/', '\\'])
        .next()
        .is_some_and(|n| n == MANIFEST || n == OLD_MANIFEST)
}

/// A line of the file: where it starts, its text, and the table it's in.
struct Line<'a> {
    start: u32,
    text: &'a str,
    /// `package`, `dependencies`, ..., and for `[dependencies.name]`, the
    /// dependency.
    table: Option<&'a str>,
    sub: Option<&'a str>,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut table = None;
    let mut sub = None;
    let mut start = 0u32;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some(header) = trimmed.strip_prefix('[').and_then(|h| h.split(']').next())
            && !trimmed.starts_with("[[")
        {
            let mut parts = header.trim().splitn(2, '.');
            table = parts.next().map(str::trim);
            sub = parts.next().map(str::trim);
        }
        out.push(Line {
            start,
            text: line.trim_end_matches(['\n', '\r']),
            table,
            sub,
        });
        start += line.len() as u32;
    }
    out
}

/// The span of `key`'s value in `table`.
fn value_span(text: &str, table: &str, key: &str) -> Option<Span> {
    lines(text).into_iter().find_map(|l| {
        if l.table != Some(table) {
            return None;
        }
        let (k, v) = l.text.split_once('=')?;
        if k.trim() != key {
            return None;
        }
        let offset = l.text.len() - v.len() + (v.len() - v.trim_start().len());
        let start = l.start + offset as u32;
        Some(Span::new(start, start + v.trim().len() as u32))
    })
}

/// The span of `key` (a dependency's name, say) in `table`.
fn key_span(text: &str, table: &str, key: &str) -> Option<Span> {
    lines(text).into_iter().find_map(|l| {
        if l.table == Some(table) && l.sub.is_none() {
            let (k, _) = l.text.split_once('=')?;
            if k.trim() == key {
                let start = l.start + (k.len() - k.trim_start().len()) as u32;
                return Some(Span::new(start, start + key.len() as u32));
            }
        }
        // `[dependencies.name]`
        if l.table == Some(table) && l.sub == Some(key) && l.text.trim_start().starts_with('[') {
            let at = l.text.find(key)? as u32;
            return Some(Span::new(l.start + at, l.start + at + key.len() as u32));
        }
        None
    })
}

/// The span of `"word"` inside `within`.
fn string_in(text: &str, within: Span, word: &str) -> Option<Span> {
    let quoted = format!("\"{word}\"");
    let at = text.get(within.range())?.find(&quoted)? as u32;
    Some(Span::new(
        within.start + at + 1,
        within.start + at + 1 + word.len() as u32,
    ))
}

/// Problems in an `Oxeon.toml` (at `path`, if it's a file on disk).
pub fn diagnostics(text: &str, path: Option<&Path>) -> Vec<Diagnostic> {
    let manifest: Manifest = match toml::from_str(text) {
        Ok(m) => m,
        Err(e) => {
            let span = e
                .span()
                .map_or(Span::new(0, 0), |r| Span::new(r.start as u32, r.end as u32));
            return vec![Diagnostic::error(e.message().to_owned(), span)];
        }
    };
    let mut out = Vec::new();
    let whole = Span::new(0, 0);
    if path.is_some_and(|p| p.file_name().is_some_and(|n| n == OLD_MANIFEST)) {
        out.push(
            Diagnostic::warning(
                format!("rename this file to `{MANIFEST}`, the settings file's name now (the old name still works)"),
                whole,
            )
            .with_code("old_manifest_name"),
        );
    }
    if let Some(package) = &manifest.package {
        if let Err(message) = oxeon_package::check_name(&package.name) {
            let span = value_span(text, "package", "name").unwrap_or(whole);
            out.push(Diagnostic::error(message, span));
        }
        let list = value_span(text, "package", "experimental").unwrap_or(whole);
        for name in &package.experimental {
            if !FEATURES.iter().any(|f| f.name == name) {
                let mut d = Diagnostic::error(
                    format!("unknown feature `{name}`"),
                    string_in(text, list, name).unwrap_or(list),
                )
                .with_code("E0635");
                d.help.push(if FEATURES.is_empty() {
                    "there are no experimental features to enable".to_owned()
                } else {
                    let names: Vec<&str> = FEATURES.iter().map(|f| f.name).collect();
                    format!("the experimental features are: {}", names.join(", "))
                });
                out.push(d);
            }
        }
    } else if manifest.workspace.is_none() && !manifest.dependencies.is_empty() {
        out.push(Diagnostic::warning(
            "`[dependencies]` is for packages: add a `[package]` table",
            header_span(text, "dependencies").unwrap_or(whole),
        ));
    }
    let dir = path.and_then(Path::parent);
    for (name, dep) in &manifest.dependencies {
        let span = key_span(text, "dependencies", name).unwrap_or(whole);
        let path = match dep.source(name) {
            Ok(DependencySource::Path(path)) => path,
            // The language server never fetches: it says when `oxeon`
            // hasn't yet.
            Ok(DependencySource::Git(source)) => {
                if !oxeon_package::git::is_fetched(name, &source.url) {
                    out.push(Diagnostic::warning(
                        format!(
                            "`{}` isn't fetched yet: run `oxeon check` to fetch it",
                            source.url
                        ),
                        span,
                    ));
                }
                continue;
            }
            Err(message) => {
                out.push(Diagnostic::error(message, span));
                continue;
            }
        };
        if let Some(dir) = dir {
            let folder = dir.join(&path);
            if !matches!(manifest_in(&folder), Ok(Some(_))) {
                out.push(Diagnostic::error(
                    format!("there's no `{MANIFEST}` in `{path}`"),
                    span,
                ));
            } else if !folder.join("src").join("lib.ox").is_file() {
                out.push(Diagnostic::error(
                    format!("`{path}` has no library (`src/lib.ox`) to depend on"),
                    span,
                ));
            }
        }
    }
    if let Some(run) = &manifest.run {
        if manifest.package.is_none() {
            out.push(Diagnostic::error(
                "`[run]` is for a package's program: it needs a `[package]`",
                header_span(text, "run").unwrap_or(whole),
            ));
        }
        for (key, message) in run.problems() {
            let span = value_span(text, "run", key).unwrap_or(whole);
            out.push(Diagnostic::error(message, span));
        }
    }
    if let Some(game) = &manifest.game {
        if let Some(message) = oxeon_package::game_problem(&manifest) {
            out.push(Diagnostic::error(
                message,
                header_span(text, "game").unwrap_or(whole),
            ));
        }
        for (key, message) in game.problems() {
            let span = value_span(text, "game", key).unwrap_or(whole);
            out.push(Diagnostic::error(message, span));
        }
    }
    let sandbox = &manifest.sandbox;
    for (key, names) in [("allow", &sandbox.allow), ("deny", &sandbox.deny)] {
        let list = value_span(text, "sandbox", key).unwrap_or(whole);
        for name in names.iter().flatten() {
            if !CAPABILITIES.iter().any(|c| c.0 == name) {
                let known: Vec<&str> = CAPABILITIES.iter().map(|c| c.0).collect();
                out.push(Diagnostic::error(
                    format!("unknown capability `{name}` (known: {})", known.join(", ")),
                    string_in(text, list, name).unwrap_or(list),
                ));
            }
        }
    }
    match &sandbox.max_memory {
        Some(toml::Value::String(size)) => {
            if let Err(message) = schema::parse_size(size) {
                let span = value_span(text, "sandbox", "max_memory").unwrap_or(whole);
                out.push(Diagnostic::error(message, span));
            }
        }
        Some(toml::Value::Integer(n)) if *n < 0 => {
            let span = value_span(text, "sandbox", "max_memory").unwrap_or(whole);
            out.push(Diagnostic::error("`max_memory` can't be negative", span));
        }
        Some(toml::Value::Integer(_)) | None => {}
        Some(_) => {
            let span = value_span(text, "sandbox", "max_memory").unwrap_or(whole);
            out.push(Diagnostic::error(
                "`max_memory` is a size like \"16MiB\", or a number of bytes",
                span,
            ));
        }
    }
    if let (Some(ws), Some(dir)) = (&manifest.workspace, dir) {
        let list = value_span(text, "workspace", "members").unwrap_or(whole);
        for member in &ws.members {
            if member.ends_with('*') {
                continue;
            }
            if !matches!(manifest_in(&dir.join(member)), Ok(Some(_))) {
                out.push(Diagnostic::warning(
                    format!("there's no `{MANIFEST}` in `{member}`"),
                    string_in(text, list, member).unwrap_or(list),
                ));
            }
        }
    }
    out
}

fn header_span(text: &str, table: &str) -> Option<Span> {
    lines(text).into_iter().find_map(|l| {
        let t = l.text.trim();
        (t == format!("[{table}]")).then(|| Span::new(l.start, l.start + l.text.len() as u32))
    })
}

fn markdown(text: String) -> Documentation {
    Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value: text,
    })
}

/// Completions at `position`.
pub fn completions(text: &str, position: Position) -> Vec<CompletionItem> {
    let index = LineIndex::new(text);
    let offset = index.offset(position);
    let all = lines(text);
    let Some(line) = all.iter().rev().find(|l| l.start <= offset) else {
        return Vec::new();
    };
    let before = &line.text[..((offset - line.start) as usize).min(line.text.len())];
    // A table header.
    if before.trim_start().starts_with('[') && !before.contains(']') {
        return TABLES
            .iter()
            .map(|t| CompletionItem {
                label: t.name.to_owned(),
                kind: Some(CompletionItemKind::MODULE),
                documentation: Some(markdown(t.doc.to_owned())),
                ..Default::default()
            })
            .collect();
    }
    // A value: capabilities and features.
    if let Some((key, _)) = before.split_once('=') {
        let key = key.trim();
        // Inside a dependency's `{ .. }`.
        if matches!(line.table, Some("dependencies" | "extensions")) && before.contains('{') {
            return keys(DEPENDENCY_KEYS, &[]);
        }
        let (values, kind): (Vec<(&str, &str)>, _) = match (line.table, key) {
            (Some("sandbox"), "allow" | "deny") => {
                (CAPABILITIES.to_vec(), CompletionItemKind::ENUM_MEMBER)
            }
            (Some("package"), "kind") => (
                vec![
                    (
                        "program",
                        "A program (the default): it may reach the operating system through its `[sandbox]`'s grants.",
                    ),
                    (
                        "mod",
                        "Code a game loads: it reaches the game through its systems, never the operating system.",
                    ),
                ],
                CompletionItemKind::ENUM_MEMBER,
            ),
            (Some("package"), "experimental") => (
                FEATURES.iter().map(|f| (f.name, f.summary)).collect(),
                CompletionItemKind::ENUM_MEMBER,
            ),
            _ => return Vec::new(),
        };
        let in_string = before.matches('"').count() % 2 == 1;
        return values
            .into_iter()
            .map(|(name, doc)| CompletionItem {
                label: name.to_owned(),
                kind: Some(kind),
                documentation: Some(markdown(doc.to_owned())),
                insert_text: Some(if in_string {
                    name.to_owned()
                } else {
                    format!("\"{name}\"")
                }),
                ..Default::default()
            })
            .collect();
    }
    // A key of the table the line is in.
    let Some(table) = line.table else {
        return Vec::new();
    };
    if table == "dependencies" {
        if line.sub.is_some() {
            return keys(DEPENDENCY_KEYS, &present(&all, table, line.sub));
        }
        return vec![CompletionItem {
            label: "name = { path = \"..\" }".to_owned(),
            kind: Some(CompletionItemKind::SNIPPET),
            documentation: Some(markdown(
                "A package this one uses, from its folder.".to_owned(),
            )),
            insert_text: Some("${1:name} = { path = \"../${1:name}\" }".to_owned()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..Default::default()
        }];
    }
    match schema::table(table) {
        Some(t) => keys(t.keys, &present(&all, table, None)),
        None => Vec::new(),
    }
}

/// The keys already in `table`.
fn present<'a>(lines: &[Line<'a>], table: &str, sub: Option<&str>) -> Vec<&'a str> {
    lines
        .iter()
        .filter(|l| l.table == Some(table) && l.sub == sub)
        .filter_map(|l| Some(l.text.split_once('=')?.0.trim()))
        .collect()
}

fn keys(keys: &[schema::Key], present: &[&str]) -> Vec<CompletionItem> {
    keys.iter()
        .filter(|k| !present.contains(&k.name))
        .map(|k| CompletionItem {
            label: k.name.to_owned(),
            kind: Some(CompletionItemKind::PROPERTY),
            documentation: Some(markdown(k.doc.to_owned())),
            insert_text: Some(format!("{} = {}", k.name, k.snippet)),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..Default::default()
        })
        .collect()
}

/// Docs for the table, key or capability at `position`.
pub fn hover(text: &str, position: Position) -> Option<Hover> {
    let index = LineIndex::new(text);
    let offset = index.offset(position);
    let line = lines(text).into_iter().rev().find(|l| l.start <= offset)?;
    let at = ((offset - line.start) as usize).min(line.text.len());
    let word_char = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let start = line.text[..at]
        .rfind(|c: char| !word_char(c))
        .map_or(0, |i| i + 1);
    let end = line.text[at..]
        .find(|c: char| !word_char(c))
        .map_or(line.text.len(), |i| at + i);
    let word = &line.text[start..end];
    if word.is_empty() {
        return None;
    }
    let trimmed = line.text.trim_start();
    let doc = if trimmed.starts_with('[') {
        let t = schema::table(word)?;
        format!("**[{}]**\n\n{}", t.name, t.doc)
    } else if line.text[..start].contains('=') {
        // A value: a capability or a feature.
        if let Some((name, doc)) = CAPABILITIES.iter().find(|c| c.0 == word) {
            format!("**{name}** (capability)\n\n{doc}")
        } else {
            let f = FEATURES.iter().find(|f| f.name == word)?;
            format!("**{}** (experimental feature)\n\n{}", f.name, f.summary)
        }
    } else {
        let table = line.table?;
        let key = if matches!(table, "dependencies" | "extensions") && line.sub.is_some() {
            DEPENDENCY_KEYS.iter().find(|k| k.name == word)
        } else {
            schema::table(table)?.keys.iter().find(|k| k.name == word)
        };
        match key {
            Some(k) => format!("**{}**\n\n{}", k.name, k.doc),
            None if table == "dependencies" => {
                format!(
                    "**{word}**\n\nA dependency: code uses it as `{}::`.",
                    word.replace('-', "_")
                )
            }
            None if table == "extensions" => {
                format!(
                    "**{word}**\n\nA host extension: code uses it as `ext::{word}`, and the sandbox grants it with `allow = [\"ext:{word}\"]`."
                )
            }
            None => return None,
        }
    };
    let span = Span::new(line.start + start as u32, line.start + end as u32);
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: doc,
        }),
        range: Some(index.range(span)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(text: &str, path: Option<&Path>) -> Vec<String> {
        diagnostics(text, path)
            .iter()
            .map(|d| format!("{} [{}]", d.message, &text[d.span.range()]))
            .collect()
    }

    #[test]
    fn problems_point_at_their_value() {
        let text = "[package]\nname = \"2d\"\nexperimental = [\"warp\"]\n\n[sandbox]\nallow = [\"log\", \"files\"]\nmax_memory = \"16 parsecs\"\n\n[dependencies]\nphysics = \"1.0\"\n";
        assert_eq!(
            messages(text, None),
            [
                "`2d` isn't a valid package name: use letters, digits, `-` and `_`, starting with a letter [\"2d\"]",
                "unknown feature `warp` [warp]",
                "dependencies from a registry aren't supported yet: give its `path` or `git`, like `physics = { git = \"https://..\" }` [physics]",
                "unknown capability `files` (known: log, random, commands, messages, resources, assets) [files]",
                "`16 parsecs` has an unknown unit (use KiB, MiB or GiB) [\"16 parsecs\"]",
            ]
        );
    }

    #[test]
    fn toml_errors_have_their_position() {
        let text = "[package]\nname = \"x\"\nbogus = 1\n";
        let d = diagnostics(text, None);
        assert_eq!(d.len(), 1);
        assert!(
            d[0].message.contains("unknown field `bogus`"),
            "{}",
            d[0].message
        );
        assert_eq!(&text[d[0].span.range()], "bogus");
    }

    #[test]
    fn dependencies_are_checked_on_disk() {
        let dir = std::env::temp_dir().join(format!("oxeon-lsp-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        std::fs::create_dir_all(dir.join("tool/src")).unwrap();
        std::fs::write(dir.join("tool/Oxeon.toml"), "[package]\nname = \"tool\"\n").unwrap();
        std::fs::write(dir.join("tool/src/main.ox"), "fn main() {}\n").unwrap();
        let text = "[package]\nname = \"app\"\n\n[dependencies]\ngone = { path = \"../gone\" }\ntool = { path = \"../tool\" }\n";
        assert_eq!(
            messages(text, Some(&dir.join("app/Oxeon.toml"))),
            [
                "there's no `Oxeon.toml` in `../gone` [gone]",
                "`../tool` has no library (`src/lib.ox`) to depend on [tool]",
            ]
        );
    }

    /// A git dependency that `oxeon` hasn't fetched is a warning (the
    /// language server never fetches), and one that can't be fetched as
    /// written is an error.
    #[test]
    fn run_tables() {
        assert_eq!(
            messages(
                "[package]\nname = \"p\"\n[run]\nfunction = \"frame\"\nfps = 30\n",
                None
            ),
            Vec::<String>::new()
        );
        let text = "[package]\nname = \"p\"\n[run]\nfps = 0\nframes = 0\n";
        assert_eq!(
            messages(text, None),
            [
                "`[run] fps` is a rate from more than 0 to 1000 frames a second, not 0 [0]",
                "`[run] frames` is at least 1 [0]"
            ]
        );
        assert_eq!(
            messages("[run]\nfps = 1\n", None),
            ["`[run]` is for a package's program: it needs a `[package]` [[run]]"]
        );
    }

    #[test]
    fn game_tables() {
        assert_eq!(
            messages(
                "[package]\nname = \"p\"\n[game]\ntitle = \"Dodge\"\nwidth = 480\nheight = 640\nassets = \"art\"\n",
                None
            ),
            Vec::<String>::new()
        );
        let text = "[package]\nname = \"p\"\n[game]\nwidth = 0\nassets = \"../art\"\n";
        assert_eq!(
            messages(text, None),
            [
                "`[game] width` is the window's size in pixels, from 1 to 16384, not 0 [0]",
                "`[game] assets` is a folder in the package, like \"assets\": `../art` isn't one [\"../art\"]"
            ]
        );
        let text = "[package]\nname = \"p\"\nkind = \"mod\"\n[game]\n";
        let found = messages(text, None);
        assert!(
            found.len() == 1
                && found[0].contains("is a game, not a mod")
                && found[0].ends_with("[[game]]"),
            "{found:?}"
        );
        assert_eq!(
            messages("[game]\n", None),
            ["`[game]` is for a package's program: it needs a `[package]` [[game]]"]
        );
    }

    #[test]
    fn git_dependencies() {
        let text = "[package]\nname = \"app\"\n\n[dependencies]\nsemver = { git = \"https://example.invalid/semver\", tag = \"v1\" }\nboth = { git = \"https://example.invalid/b\", branch = \"a\", rev = \"b\" }\n";
        assert_eq!(
            messages(text, None),
            [
                "give one of `branch`, `tag` and `rev` [both]",
                "`https://example.invalid/semver` isn't fetched yet: run `oxeon check` to fetch it [semver]",
            ]
        );
    }

    fn labels(text: &str, line: u32, character: u32) -> Vec<String> {
        completions(text, Position { line, character })
            .into_iter()
            .map(|c| c.label)
            .collect()
    }

    #[test]
    fn completes_tables_keys_and_values() {
        assert_eq!(
            labels("[", 0, 1),
            [
                "package",
                "dependencies",
                "extensions",
                "workspace",
                "sandbox",
                "run",
                "editor",
                "game",
                "profile"
            ]
        );
        // Keys not yet there.
        let text = "[package]\nname = \"x\"\n\n";
        assert_eq!(
            labels(text, 2, 0),
            [
                "version",
                "description",
                "authors",
                "license",
                "kind",
                "experimental"
            ]
        );
        let text = "[sandbox]\nallow = [\"";
        assert_eq!(
            labels(text, 1, 10),
            [
                "log",
                "random",
                "commands",
                "messages",
                "resources",
                "assets"
            ]
        );
        let text = "[dependencies]\nphysics = { ";
        assert_eq!(
            labels(text, 1, 12),
            ["path", "version", "git", "branch", "tag", "rev"]
        );
    }

    #[test]
    fn hover_shows_docs() {
        let text = "[sandbox]\nfuel = 5\nallow = [\"log\"]\n";
        let shown = |line, character| match hover(text, Position { line, character }) {
            Some(Hover {
                contents: HoverContents::Markup(m),
                ..
            }) => m.value,
            other => panic!("{other:?}"),
        };
        assert!(shown(0, 3).starts_with("**[sandbox]**"));
        assert!(shown(1, 1).starts_with("**fuel**\n\nRoughly"));
        assert!(shown(2, 11).starts_with("**log** (capability)"));
    }

    #[test]
    fn manifests_are_recognized() {
        assert!(is_manifest("/a/b/Oxeon.toml"));
        assert!(is_manifest("C:\\a\\Oxeon.toml"));
        assert!(!is_manifest("/a/Cargo.toml"));
    }
}
