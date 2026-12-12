//! The game's scene file (`docs/editor/API.md`, "Keeping edits"): Bevy's
//! `.scn.ron`, read and written by the editor itself.
//!
//! The editor knows the file's frame, not its values: resources and each
//! entity's components are kept as their RON text, which the game
//! translates (`oxeon.to_ron`, `oxeon.from_ron`). The frame is Bevy 0.20's
//! (`bevy_world_serialization::serde`):
//!
//! ```text
//! (
//!   resources: { "<type path>": <value>, },
//!   entities: { <number>: (components: { "<type path>": <value>, }), },
//! )
//! ```
//!
//! Written back, it is as Bevy writes one: two-space indents, resources and
//! components sorted by type path. Entities are sorted by stable id.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use oxeon_editor_protocol::STABLE_ID_TYPE_PATH;

/// The largest scene file the editor reads.
pub const MAX_SCENE: u64 = 64 << 20;

/// Whether `path` names a scene file, by the extensions Bevy's scene
/// loader takes (`.scn.ron`, `.scn`), after a name of its own.
pub fn is_scene_name(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    [".scn.ron", ".scn"]
        .iter()
        .any(|ext| name.strip_suffix(ext).is_some_and(|stem| !stem.is_empty()))
}

/// A scene file: its resources and entities, values as RON text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scene {
    /// By type path.
    pub resources: BTreeMap<String, String>,
    /// By their number in the file (Bevy's `Entity` bits, which the loader
    /// maps to new entities).
    pub entities: BTreeMap<u64, BTreeMap<String, String>>,
}

impl Scene {
    /// Reads a regular file of at most [`MAX_SCENE`] bytes: checked before
    /// it's opened, as opening a FIFO waits for a writer, and reading a
    /// device may never end.
    pub fn read(path: &Path) -> Result<Scene, String> {
        use std::io::Read;
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let regular = |metadata: &std::fs::Metadata| {
            if !metadata.is_file() {
                return Err(at(&"not a regular file"));
            }
            if metadata.len() > MAX_SCENE {
                return Err(at(&format_args!("larger than {MAX_SCENE} bytes")));
            }
            Ok(())
        };
        regular(&std::fs::metadata(path).map_err(|e| at(&e))?)?;
        let file = std::fs::File::open(path).map_err(|e| at(&e))?;
        // Again on what was opened: the path may name another file now.
        regular(&file.metadata().map_err(|e| at(&e))?)?;
        let mut bytes = Vec::new();
        file.take(MAX_SCENE + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| at(&e))?;
        if bytes.len() as u64 > MAX_SCENE {
            return Err(at(&format_args!("larger than {MAX_SCENE} bytes")));
        }
        let text = String::from_utf8(bytes).map_err(|_| at(&"not UTF-8"))?;
        Scene::parse(&text).map_err(|e| at(&e))
    }

    /// Writes the file whole: to a new file beside it (a name of its own,
    /// so two writes never touch each other's), renamed over it, so a
    /// failed write leaves the old one. A file that is a symbolic link is
    /// replaced by a regular file: the link goes, what it pointed to stays.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = path
            .file_name()
            .ok_or_else(|| format!("{}: not a file name", path.display()))?;
        let mut temporary = name.to_owned();
        temporary.push(format!(
            ".oxeon-editor-{}-{}.tmp",
            std::process::id(),
            WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let temporary = path.with_file_name(temporary);
        // The file's own permissions, which a private scene keeps (the new
        // file's are the umask's); a file not there yet gets the umask's.
        let permissions = std::fs::metadata(path).ok().map(|m| m.permissions());
        let mut options = std::fs::OpenOptions::new();
        // `create_new` never opens through a link or over another write's
        // file.
        options.write(true).create_new(true);
        // On Unix the new file has the old one's mode from its start (the
        // umask may only take bits away), so a private scene is never
        // readable by others, not even until the rename; without setuid,
        // setgid or sticky bits.
        #[cfg(unix)]
        let permissions = permissions.map(|p| {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mode = p.mode() & 0o777;
            options.mode(mode);
            std::fs::Permissions::from_mode(mode)
        });
        options
            .open(&temporary)
            .and_then(|mut file| {
                use std::io::Write;
                // Exactly the old mode (the umask may have taken bits), set
                // before writing; elsewhere, the read-only flag.
                if let Some(permissions) = permissions {
                    file.set_permissions(permissions)?;
                }
                file.write_all(self.to_ron().as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&temporary);
                format!("{}: {e}", path.display())
            })
    }

    /// The entity whose `StableId` is `id`, by its number; an error if two
    /// have it.
    pub fn entity_with_id(&self, id: &str) -> Result<Option<u64>, String> {
        let mut found = self
            .entities
            .iter()
            .filter(|(_, components)| stable_id(components).as_deref() == Some(id))
            .map(|(&n, _)| n);
        match (found.next(), found.next()) {
            (Some(a), Some(b)) => Err(format!(
                "the scene file has two entities with stable id `{id}`: {a} and {b}"
            )),
            (first, _) => Ok(first),
        }
    }

    /// The file's text, as Bevy writes it: entities by their number in the
    /// file, resources and components by type path.
    pub fn to_ron(&self) -> String {
        let mut out = String::from("(\n  resources: ");
        map(&mut out, &self.resources, 2);
        out.push_str(",\n  entities: ");
        if self.entities.is_empty() {
            out.push_str("{}");
        } else {
            out.push_str("{\n");
            for n in self.entities.keys() {
                let _ = write!(out, "    {n}: (\n      components: ");
                map(&mut out, &self.entities[n], 6);
                out.push_str(",\n    ),\n");
            }
            out.push_str("  }");
        }
        out.push_str(",\n)\n");
        out
    }

    pub fn parse(text: &str) -> Result<Scene, String> {
        let mut p = Parser { text, at: 0 };
        let scene = p.scene().map_err(|e| {
            let line = text[..p.at.min(text.len())].matches('\n').count() + 1;
            format!("line {line}: {e}")
        })?;
        Ok(scene)
    }
}

/// A component's or resource's map, its entries at `indent` + 2.
fn map(out: &mut String, entries: &BTreeMap<String, String>, indent: usize) {
    if entries.is_empty() {
        out.push_str("{}");
        return;
    }
    let inner = " ".repeat(indent + 2);
    out.push_str("{\n");
    for (path, value) in entries {
        // A value's own lines are indented as if it stood alone: they move
        // with its key.
        let value = value.replace('\n', &format!("\n{inner}"));
        let _ = writeln!(out, "{inner}{}: {value},", ron_string(path));
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
}

/// The id in an entity's `StableId`, written `("id")`.
fn stable_id(components: &BTreeMap<String, String>) -> Option<String> {
    let text = components.get(STABLE_ID_TYPE_PATH)?;
    let mut p = Parser { text, at: 0 };
    p.skip()?;
    let parens = p.eat('(');
    let id = p.string().ok()?;
    if parens && !p.eat(')') {
        return None;
    }
    p.skip()?;
    (p.at == text.len()).then_some(id)
}

/// A string as RON writes it.
pub fn ron_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

struct Parser<'t> {
    text: &'t str,
    at: usize,
}

impl<'t> Parser<'t> {
    fn rest(&self) -> &'t str {
        &self.text[self.at..]
    }

    /// Skips white space and comments (`//` lines, `/* */` nested); `None`
    /// at an unclosed comment.
    fn skip(&mut self) -> Option<()> {
        loop {
            let rest = self.rest();
            let trimmed = rest.trim_start();
            self.at += rest.len() - trimmed.len();
            if trimmed.starts_with("//") {
                self.at += trimmed.find('\n').unwrap_or(trimmed.len());
            } else if trimmed.starts_with("/*") {
                let mut depth = 0;
                let bytes = trimmed.as_bytes();
                let mut i = 0;
                loop {
                    match bytes.get(i..i + 2)? {
                        b"/*" => (depth, i) = (depth + 1, i + 2),
                        b"*/" => (depth, i) = (depth - 1, i + 2),
                        _ => i += 1,
                    }
                    if depth == 0 {
                        break;
                    }
                }
                self.at += i;
            } else {
                return Some(());
            }
        }
    }

    fn eat(&mut self, c: char) -> bool {
        if self.skip().is_some() && self.rest().starts_with(c) {
            self.at += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char, what: &str) -> Result<(), String> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(format!("expected `{c}` {what}"))
        }
    }

    fn ident(&mut self) -> Option<&'t str> {
        self.skip()?;
        let rest = self.rest();
        let len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if len == 0 || rest.as_bytes()[0].is_ascii_digit() {
            return None;
        }
        self.at += len;
        Some(&self.text[self.at - len..self.at])
    }

    /// `{` entries `}`, each `key: value`, the closing `}` eaten.
    fn entries<K>(
        &mut self,
        mut key: impl FnMut(&mut Self) -> Result<K, String>,
        mut value: impl FnMut(&mut Self, K) -> Result<(), String>,
    ) -> Result<(), String> {
        self.expect('{', "to start a map")?;
        while !self.eat('}') {
            let k = key(self)?;
            self.expect(':', "after a map's key")?;
            value(self, k)?;
            if !self.eat(',') {
                self.expect('}', "or `,` after a map's entry")?;
                break;
            }
        }
        Ok(())
    }

    fn scene(&mut self) -> Result<Scene, String> {
        let mut scene = Scene::default();
        self.ident();
        self.expect('(', "to start the scene")?;
        let (mut resources, mut entities) = (false, false);
        while !self.eat(')') {
            match self.ident() {
                Some("resources") if !resources => {
                    resources = true;
                    self.expect(':', "after `resources`")?;
                    scene.resources = self.values()?;
                }
                Some("entities") if !entities => {
                    entities = true;
                    self.expect(':', "after `entities`")?;
                    self.entries(Parser::number, |p, n| {
                        let components = p.entity()?;
                        if scene.entities.insert(n, components).is_some() {
                            return Err(format!("entity {n} is in the file twice"));
                        }
                        Ok(())
                    })?;
                }
                Some(other) => return Err(format!("unexpected `{other}` in the scene")),
                None => return Err("expected `resources` or `entities`".to_owned()),
            }
            if !self.eat(',') {
                self.expect(')', "to end the scene")?;
                break;
            }
        }
        self.skip()
            .ok_or_else(|| "an unclosed comment".to_owned())?;
        if !self.rest().is_empty() {
            return Err("text after the scene".to_owned());
        }
        Ok(scene)
    }

    /// `(components: { ... })`.
    fn entity(&mut self) -> Result<BTreeMap<String, String>, String> {
        self.ident();
        self.expect('(', "to start an entity")?;
        let mut components = BTreeMap::new();
        let mut seen = false;
        while !self.eat(')') {
            match self.ident() {
                Some("components") if !seen => {
                    seen = true;
                    self.expect(':', "after `components`")?;
                    components = self.values()?;
                }
                _ => return Err("expected an entity's `components`".to_owned()),
            }
            if !self.eat(',') {
                self.expect(')', "to end an entity")?;
                break;
            }
        }
        Ok(components)
    }

    /// A map of type paths to values, kept as text.
    fn values(&mut self) -> Result<BTreeMap<String, String>, String> {
        let mut values = BTreeMap::new();
        self.entries(Parser::string, |p, path| {
            let value = p.value()?;
            if values.insert(path.clone(), value).is_some() {
                return Err(format!("`{path}` is in one map twice"));
            }
            Ok(())
        })?;
        Ok(values)
    }

    fn number(&mut self) -> Result<u64, String> {
        self.skip().ok_or("an unclosed comment")?;
        let rest = self.rest();
        let len = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let n = rest[..len]
            .parse()
            .map_err(|_| "expected an entity's number".to_owned())?;
        self.at += len;
        Ok(n)
    }

    /// A `"..."` string.
    fn string(&mut self) -> Result<String, String> {
        self.skip().ok_or("an unclosed comment")?;
        if !self.rest().starts_with('"') {
            return Err("expected a string".to_owned());
        }
        self.at += 1;
        let mut out = String::new();
        let mut chars = self.rest().char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.at += i + 1;
                    return Ok(out);
                }
                '\\' => match chars.next().map(|(_, c)| c) {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('0') => out.push('\0'),
                    Some('u') => {
                        let hex: String = chars
                            .by_ref()
                            .map(|(_, c)| c)
                            .skip_while(|&c| c == '{')
                            .take_while(|&c| c != '}')
                            .collect();
                        let c = u32::from_str_radix(&hex, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .ok_or("a bad `\\u` escape")?;
                        out.push(c);
                    }
                    _ => return Err("an escape the editor doesn't know".to_owned()),
                },
                c => out.push(c),
            }
        }
        Err("an unclosed string".to_owned())
    }

    /// The index of the `quote` closing the literal that opens at `open`,
    /// an escape's character skipped whole (it may be more than one byte).
    /// At the end of the text: `unclosed`, at the literal's line.
    fn quoted(&mut self, open: usize, quote: u8, unclosed: &str) -> Result<usize, String> {
        let mut i = open + 1;
        loop {
            match self.text.as_bytes().get(i) {
                None => {
                    self.at = open;
                    return Err(unclosed.to_owned());
                }
                Some(&b) if b == quote => return Ok(i),
                Some(b'\\') => {
                    i += 1;
                    match self.text[i..].chars().next() {
                        Some(c) => i += c.len_utf8(),
                        None => {
                            self.at = open;
                            return Err(unclosed.to_owned());
                        }
                    }
                }
                Some(_) => i += 1,
            }
        }
    }

    /// A value, as its text: up to the `,` or the closing bracket after it,
    /// brackets, strings and comments in it skipped whole.
    fn value(&mut self) -> Result<String, String> {
        self.skip().ok_or("an unclosed comment")?;
        let start = self.at;
        let bytes = self.text.as_bytes();
        let mut depth = 0usize;
        let mut i = self.at;
        // Past the value's last byte that isn't space or a comment.
        let mut end = start;
        while i < bytes.len() {
            match bytes[i] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' if depth == 0 => break,
                b')' | b']' | b'}' => depth -= 1,
                b',' if depth == 0 => break,
                b'"' => {
                    // A plain or byte string; its escapes skipped.
                    i = self.quoted(i, b'"', "an unclosed string")?;
                }
                b'r' if matches!(bytes.get(i + 1), Some(b'"' | b'#'))
                    && (i == 0 || !is_ident(bytes[i - 1])) =>
                {
                    // A raw string: `r##"..."##`.
                    let hashes = bytes[i + 1..].iter().take_while(|&&b| b == b'#').count();
                    let close = format!("\"{}", "#".repeat(hashes));
                    let open = i + 1 + hashes + 1;
                    let end = self.text.get(open..).and_then(|t| t.find(&close));
                    i = open + end.ok_or("an unclosed raw string")? + close.len() - 1;
                }
                b'\'' => {
                    // A char: `'a'`, `'\''`.
                    i = self.quoted(i, b'\'', "an unclosed char")?;
                }
                b'/' if matches!(bytes.get(i + 1), Some(b'/' | b'*')) => {
                    self.at = i;
                    self.skip().ok_or("an unclosed comment")?;
                    i = self.at;
                    continue;
                }
                _ => {}
            }
            i += 1;
            if !bytes[i - 1].is_ascii_whitespace() {
                end = i;
            }
        }
        if depth != 0 || i > bytes.len() {
            return Err("a value runs to the end of the file".to_owned());
        }
        self.at = i.min(bytes.len());
        let value = &self.text[start..end.min(bytes.len())];
        if value.is_empty() {
            return Err("expected a value".to_owned());
        }
        // Its lines as if it stood alone: without its key's indent, which
        // writing puts back.
        let line = self.text[..start].rfind('\n').map_or(0, |i| i + 1);
        let indent = self.text[line..start].len() - self.text[line..start].trim_start().len();
        let prefix = format!("\n{}", " ".repeat(indent));
        Ok(value.replace(&prefix, "\n"))
    }
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bevy 0.20's own output (`bevy_world_serialization`'s serializer test:
    /// its builder keeps entities in a `BTreeMap` by `Entity`, so they come
    /// out by number, and `WorldMapSerializer` sorts components by type
    /// path), with stable ids.
    const BEVY: &str = r#"(
  resources: {
    "my::Resource": (
      foo: 123,
    ),
  },
  entities: {
    4294967291: (
      components: {
        "my::Bar": (345),
        "my::Foo": (123),
        "oxeon_editor_companion::StableId": ("b"),
      },
    ),
    4294967292: (
      components: {
        "my::Foo": (123),
        "oxeon_editor_companion::StableId": ("a"),
      },
    ),
    4294967293: (
      components: {
        "my::Mesh": (Uuid("00000000-0000-0000-0000-000000000001")),
      },
    ),
  },
)"#;

    #[test]
    fn reads_and_writes_bevys_format() {
        let scene = Scene::parse(BEVY).unwrap();
        assert_eq!(scene.resources["my::Resource"], "(\n  foo: 123,\n)");
        assert_eq!(scene.entities.len(), 3);
        assert_eq!(scene.entity_with_id("a").unwrap(), Some(4294967292));
        assert_eq!(scene.entity_with_id("c").unwrap(), None);
        // Bevy sorts entities by their number and components by type path;
        // written back, the same bytes (but the final newline).
        let written = scene.to_ron();
        assert_eq!(written.trim_end(), BEVY);
        // Written again, the same bytes.
        assert_eq!(Scene::parse(&written).unwrap().to_ron(), written);
    }

    #[test]
    fn values_are_kept_whole() {
        let text = r##"(resources: {}, entities: {
            0: (components: {
                "a::B": (s: "a, ) \" ]", r: r#"x"), "#, c: ',', l: [1, 2], /* , ) */ m: {"k": (1)},),
                "c::D": (1) // a comment
                ,
                "oxeon_editor_companion::StableId": ("x"),
            }),
        })"##;
        let scene = Scene::parse(text).unwrap();
        assert_eq!(
            scene.entities[&0]["a::B"],
            r##"(s: "a, ) \" ]", r: r#"x"), "#, c: ',', l: [1, 2], /* , ) */ m: {"k": (1)},)"##
        );
        assert_eq!(scene.entities[&0]["c::D"], "(1)");
        assert_eq!(scene.entity_with_id("x").unwrap(), Some(0));
    }

    #[test]
    fn a_value_moves_with_its_indent() {
        let mut scene = Scene::default();
        let mut components = BTreeMap::new();
        components.insert("a::P".to_owned(), "(\n  x: 1.0,\n)".to_owned());
        scene.entities.insert(0, components);
        assert_eq!(
            scene.to_ron(),
            "(\n  resources: {},\n  entities: {\n    0: (\n      components: {\n        \"a::P\": (\n          x: 1.0,\n        ),\n      },\n    ),\n  },\n)\n"
        );
    }

    #[test]
    fn bad_files_say_where() {
        let error = Scene::parse("(\n  resources: {},\n  entities: { x }\n)").unwrap_err();
        assert!(error.starts_with("line 3:"), "{error}");
        assert!(Scene::parse("(entities: {0: (components: {\"a\": (1}),})").is_err());
        assert!(Scene::parse("(resources: {}) trailing").is_err());
    }

    #[test]
    fn two_entities_with_one_id() {
        let text = r#"(resources: {}, entities: {
            0: (components: {"oxeon_editor_companion::StableId": ("x")}),
            1: (components: {"oxeon_editor_companion::StableId": ("x")}),
        })"#;
        let scene = Scene::parse(text).unwrap();
        assert!(scene.entity_with_id("x").is_err());
    }

    #[test]
    fn an_unclosed_literal_is_an_error() {
        for text in [
            "(resources: {\"a\": (\"abc",
            "(resources: {\"a\": ('x",
            "(resources: {\"a\": (\"abc\\",
            "(resources: {\"a\": ('\\",
        ] {
            let error = Scene::parse(text).unwrap_err();
            assert!(error.starts_with("line 1:"), "{text}: {error}");
        }
        let error = Scene::parse("(\n resources: {\"a\": (\"abc").unwrap_err();
        assert!(error.contains("an unclosed string"), "{error}");
        assert!(error.starts_with("line 2:"), "{error}");
    }

    #[test]
    fn an_escape_before_a_wide_char() {
        let text = "(resources: {\"a\": (\"x\\é\", 'ü', '\\ü')}, entities: {})";
        let scene = Scene::parse(text).unwrap();
        assert_eq!(scene.resources["a"], "(\"x\\é\", 'ü', '\\ü')");
        assert!(Scene::parse("(resources: {\"a\": (\"x\\é").is_err());
    }

    #[test]
    fn writes_never_share_a_temporary_file() {
        let dir = std::env::temp_dir().join(format!("oxeon-scene-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.scn.ron");
        let scene = Scene::parse(BEVY).unwrap();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..25 {
                        scene.write(&path).unwrap();
                    }
                });
            }
        });
        assert_eq!(Scene::read(&path).unwrap(), scene);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("oxeon-scene-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_a_regular_file_is_read() {
        let dir = scratch("kinds");
        let error = Scene::read(&dir).unwrap_err();
        assert!(error.contains("not a regular file"), "{error}");
        // A device would never end, and a FIFO would block the editor's
        // frame: both are refused before they're opened.
        #[cfg(unix)]
        {
            let error = Scene::read(Path::new("/dev/zero")).unwrap_err();
            assert!(error.contains("not a regular file"), "{error}");
            let fifo = dir.join("fifo.scn.ron");
            let made = std::process::Command::new("mkfifo").arg(&fifo).status();
            if made.is_ok_and(|s| s.success()) {
                let error = Scene::read(&fifo).unwrap_err();
                assert!(error.contains("not a regular file"), "{error}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_past_the_cap_is_refused() {
        let dir = scratch("cap");
        let path = dir.join("big.scn.ron");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_SCENE + 1).unwrap();
        let error = Scene::read(&path).unwrap_err();
        assert!(error.contains("larger than"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scene_file_names() {
        for good in ["level.scn.ron", "a/b/level.scn", "C:\\games\\x.scn.ron"] {
            assert!(is_scene_name(good), "{good}");
        }
        for bad in [
            "level.ron",
            "/etc/passwd",
            "/dev/zero",
            "scn.ron",
            ".scn",
            "level.scn.ron/",
            "",
        ] {
            assert!(!is_scene_name(bad), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_write_keeps_the_files_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        let path = dir.join("private.scn.ron");
        let scene = Scene::parse(BEVY).unwrap();
        scene.write(&path).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        for (old, new) in [
            (0o600, 0o600),
            (0o640, 0o640),
            (0o4755, 0o755),
            (0o2644, 0o644),
        ] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(old)).unwrap();
            scene.write(&path).unwrap();
            assert_eq!(mode(&path), new, "{old:o}");
        }
        // A read-only file is written again, and stays read-only.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        scene.write(&path).unwrap();
        assert_eq!(mode(&path), 0o400);
        assert_eq!(Scene::read(&path).unwrap(), scene);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
