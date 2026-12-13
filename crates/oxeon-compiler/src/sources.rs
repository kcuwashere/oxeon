//! Programs made of several files and crates.
//!
//! The compiler works on one source text. A program whose root file says
//! `mod name;` is turned into one by splicing each module's file in place
//! (`mod name { ..its file.. }`), as `rustc` reads it. A package's
//! dependencies become modules after the program's own code, marked so that
//! each is a crate of its own: `crate::` in a dependency means its root, and
//! every module of a crate sees the crates it depends on by name, as Rust's
//! extern prelude does.
//!
//! A [`SourceMap`] maps positions in that text back to files, so that
//! diagnostics point into the file they're about.
//!
//! `include_str!("path")` and `include_bytes!("path")` are expanded here,
//! where the files are: each becomes a literal of the file's contents
//! (a raw string, or a byte string), the path being relative to the file
//! that names it, as in Rust.
//!
//! ```ignore
//! let program = load(&[Crate::new("game", "src/main.ox")], &Disk);
//! match compile_program(&program, "") {
//!     Ok(compiled) => { /* .. */ }
//!     Err(errors) => for e in errors {
//!         let (file, local) = program.map.locate(&e);
//!         eprintln!("{}", local.render_plain(&file.path.display().to_string(), &file.text));
//!     }
//! }
//! ```

use std::path::{Path, PathBuf};

use oxeon_diagnostics::{Diagnostic, Span};
use oxeon_syntax::ast::{Item, ItemKind};

/// The name of the module holding a program's dependencies. Its attribute
/// lists the crates the program depends on.
pub const CRATES_MODULE: &str = "__oxeon_crates";
/// The attribute on [`CRATES_MODULE`]: `#[oxeon_extern(alias = "module")]`.
pub const EXTERN_ATTR: &str = "oxeon_extern";
/// The attribute on a dependency's root module, listing its own
/// dependencies the same way: `#[oxeon_crate(alias = "module")]`.
pub const CRATE_ATTR: &str = "oxeon_crate";
/// The attribute on a dependency's root module whose types mods share:
/// `#[oxeon_shared = "common@0.1"]`, the name the host knows them under
/// ([`Crate::shared`]).
pub const SHARED_ATTR: &str = "oxeon_shared";

/// Reads source files: from disk, or with an editor's unsaved changes.
pub trait Files {
    fn read(&self, path: &Path) -> Option<String>;
    /// A file's bytes, for `include_bytes!`.
    fn read_bytes(&self, path: &Path) -> Option<Vec<u8>> {
        self.read(path).map(String::into_bytes)
    }
    /// Where `path` really is, links followed, if it exists: what keeps
    /// `include_str!` inside its package's folder. `None` where there are
    /// no links (files kept in memory): paths are compared as written.
    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        let _ = path;
        None
    }
}

/// Files as they are on disk.
pub struct Disk;

impl Files for Disk {
    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
    fn read_bytes(&self, path: &Path) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }
    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }
}

/// A crate to compile: its name, its root file (`src/main.ox`,
/// `src/lib.ox`, or a lone file), and the crates it depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crate {
    /// Its name in Rust's form (`my_lib`): what other crates call it.
    pub name: String,
    pub root: PathBuf,
    /// Its package's folder: `include_str!` and `include_bytes!` read only
    /// files inside it (a dependency can't read the user's files).
    pub dir: PathBuf,
    /// Its dependencies: the name it uses for each, and its index in the
    /// list given to [`load`].
    pub deps: Vec<(String, usize)>,
    /// Its root's text, when it isn't a file (`root` then only names it):
    /// a crate made by the tools, as `ext` is for a package's extensions.
    pub text: Option<String>,
    /// Files for its root's `mod name;`s, instead of `name.ox` next to it:
    /// `ext`'s module for each extension is that extension's file.
    pub modules: Vec<(String, PathBuf)>,
    /// What the host knows its types by, when they're shared between the
    /// mods that depend on it (`common@0.1`: `oxeon_package::PackageInfo::shared_name`); `None` for
    /// a crate whose types are the module's own (the root, a lone file).
    pub shared: Option<String>,
}

impl Crate {
    /// A crate whose package's folder is its root file's (`src`'s parent,
    /// for `src/main.ox` and `src/lib.ox`).
    pub fn new(name: impl Into<String>, root: impl Into<PathBuf>) -> Crate {
        let root = root.into();
        let dir = package_dir(&root);
        Crate {
            name: name.into(),
            root,
            dir,
            deps: Vec::new(),
            text: None,
            modules: Vec::new(),
            shared: None,
        }
    }
}

/// The folder of the package whose root file is `root`: its folder, or
/// that folder's parent when it's `src`.
fn package_dir(root: &Path) -> PathBuf {
    let parent = root.parent().unwrap_or(Path::new(""));
    match parent.file_name() {
        Some(n) if n == "src" => parent.parent().unwrap_or(Path::new("")).to_owned(),
        _ => parent.to_owned(),
    }
}

/// A program's source, ready to compile.
#[derive(Debug, Clone)]
pub struct Program {
    /// Every file, spliced into one text.
    pub text: String,
    pub map: SourceMap,
    /// Problems loading it: a module's file that's missing or unreadable.
    /// Their spans are in [`Program::text`], like the compiler's.
    pub errors: Vec<Diagnostic>,
}

/// A file of a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    pub text: String,
}

/// Where each part of a [`Program`]'s text comes from.
#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    pub files: Vec<File>,
    /// Pieces of the text copied from files, in order: where each starts in
    /// the program's text, how long it is, its file, and where it starts
    /// there. Text between them was added by the loader (`{` and `}`
    /// around a module, the dependencies' wrappers).
    segments: Vec<Segment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Segment {
    start: u32,
    len: u32,
    file: usize,
    file_start: u32,
}

impl SourceMap {
    /// The file and position in it of `offset` in the program's text. An
    /// offset in text the loader added belongs to the piece before it.
    pub fn position(&self, offset: u32) -> Option<(usize, u32)> {
        let i = self.segments.partition_point(|s| s.start <= offset);
        let s = self.segments.get(i.checked_sub(1)?)?;
        Some((s.file, s.file_start + (offset - s.start).min(s.len)))
    }

    /// Whether `offset` in the program's text is in text the loader added
    /// (no file's): attributes only the loader may write
    /// ([`SHARED_ATTR`]) are refused anywhere else.
    pub fn added(&self, offset: u32) -> bool {
        let i = self.segments.partition_point(|s| s.start <= offset);
        !i.checked_sub(1)
            .and_then(|i| self.segments.get(i))
            .is_some_and(|s| offset < s.start + s.len)
    }

    /// The span in the program's text of `span` in file `file`, if that
    /// part of the file is in the program.
    pub fn program_span(&self, file: usize, span: Span) -> Option<Span> {
        let s = self.segments.iter().find(|s| {
            s.file == file && s.file_start <= span.start && span.end <= s.file_start + s.len
        })?;
        Some(Span::new(
            s.start + (span.start - s.file_start),
            s.start + (span.end - s.file_start),
        ))
    }

    /// `diagnostic`, with its spans in the file it's about. Labels and
    /// fixes that point into other files become notes, or are dropped.
    /// Diagnostics past the program's text (in a prelude) get the first
    /// file and an empty span.
    pub fn locate(&self, diagnostic: &Diagnostic) -> (&File, Diagnostic) {
        let mut d = diagnostic.clone();
        let Some((file, start)) = self.position(d.span.start) else {
            d.span = Span::new(0, 0);
            d.labels.clear();
            d.fixes.clear();
            return (&self.files[0], d);
        };
        let local = |span: Span| -> Option<Span> {
            let (f, s) = self.position(span.start)?;
            let (g, e) = self.position(span.end.max(span.start))?;
            (f == file && g == file).then_some(Span::new(s, e.max(s)))
        };
        d.span = local(d.span).unwrap_or(Span::new(start, start));
        let mut notes = Vec::new();
        d.labels.retain_mut(|label| match local(label.span) {
            Some(span) => {
                label.span = span;
                true
            }
            None => {
                if let Some((f, at)) = self.position(label.span.start) {
                    let file = &self.files[f];
                    let (line, col) = line_col(&file.text, at);
                    notes.push(format!(
                        "{}:{line}:{col}: {}",
                        file.path.display(),
                        label.message
                    ));
                }
                false
            }
        });
        d.notes.extend(notes);
        d.fixes.retain_mut(|fix| {
            fix.edits.iter_mut().all(|edit| match local(edit.span) {
                Some(span) => {
                    edit.span = span;
                    true
                }
                None => false,
            })
        });
        (&self.files[file], d)
    }

    /// Where file `file` is in the program's text, if it's in one piece
    /// (always, with [`Layout::Contiguous`]): its start and length.
    pub fn window(&self, file: usize) -> Option<(u32, u32)> {
        let mut pieces = self.segments.iter().filter(|s| s.file == file);
        let first = *pieces.next()?;
        (pieces.next().is_none() && first.file_start == 0).then_some((first.start, first.len))
    }

    fn add_file(&mut self, path: &Path, text: &str) -> usize {
        self.files.push(File {
            path: path.to_owned(),
            text: text.to_owned(),
        });
        self.files.len() - 1
    }
}

/// 1-based line and column of `offset` in `text`.
fn line_col(text: &str, offset: u32) -> (usize, usize) {
    let before = &text[..(offset as usize).min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

/// One file, with the modules it declares with `mod name;`. Unlike a
/// package's (see [`load`]), its names aren't all known: a mod uses its
/// game's, so a name it doesn't define isn't an error.
pub fn load_file(path: &Path, files: &dyn Files) -> Program {
    load_file_with(path, files, Layout::Spliced)
}

/// How a program's files are laid out in its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Each `mod name;` is replaced by its file, as `rustc` reads it.
    Spliced,
    /// Each file's text stays in one piece, so a position in it is the
    /// file's start plus the position (for editors). A `mod name;` is
    /// blanked out (with spaces, keeping every position) and declared again,
    /// with its file, after the text of the file it's in. Only `mod name;`
    /// at a file's top level is loaded; inside an inline module, it stays as
    /// it is (its names are unknown, not errors).
    Contiguous,
}

/// [`load_file`] with a layout.
pub fn load_file_with(path: &Path, files: &dyn Files, layout: Layout) -> Program {
    let mut b = Builder::new(files);
    b.layout = layout;
    let name = path
        .file_stem()
        .map_or("main".to_owned(), |s| s.to_string_lossy().replace('-', "_"));
    b.crate_root(&Crate::new(name, path));
    b.finish()
}

/// The `editor` library's source (`oxeon-types`' `library/editor/editor.ox`),
/// without the editor app's own names ([`add_editor_library`]).
pub const EDITOR_LIBRARY: &str = oxeon_types::prelude::EDITOR_LIBRARY;

/// Adds the `editor` library ([`EDITOR_LIBRARY`]) to `crates` as a crate
/// named `editor`, and makes it a dependency of `crates[0]` (unless it has
/// one by that name): what an editor plugin, a package with `[editor]`, is
/// built and checked with. `app_names` adds its re-exports of the editor
/// app's own names (`editor::Theme`, its events), which only the app's
/// bindings define: the app sets it, `oxeon check` and the language server
/// don't.
pub fn add_editor_library(crates: &mut Vec<Crate>, app_names: bool) {
    let mut text = EDITOR_LIBRARY.to_owned();
    if app_names {
        text.push('\n');
        text.push_str(oxeon_types::prelude::EDITOR_APP_NAMES);
    }
    crates.push(Crate {
        name: "editor".to_owned(),
        root: PathBuf::from("<editor>/lib.ox"),
        dir: PathBuf::from("<editor>"),
        deps: Vec::new(),
        text: Some(text),
        modules: Vec::new(),
        shared: None,
    });
    let library = crates.len() - 1;
    if library > 0 && !crates[0].deps.iter().any(|(name, _)| name == "editor") {
        crates[0].deps.push(("editor".to_owned(), library));
    }
}

/// `crates[0]` (a package's program or library) and its dependencies, each
/// with the modules it declares with `mod name;`. Every crate it can use is
/// in the list, so a name none of them defines is an error. A root file
/// that can't be read is an error at the start of the program.
pub fn load(crates: &[Crate], files: &dyn Files) -> Program {
    load_with(crates, files, Layout::Spliced)
}

/// [`load`] with a layout.
pub fn load_with(crates: &[Crate], files: &dyn Files, layout: Layout) -> Program {
    let mut b = Builder::new(files);
    b.layout = layout;
    let Some((root, deps)) = crates.split_first() else {
        return b.finish();
    };
    b.crate_root(root);
    // The dependencies, as crates of their own. The module is there even
    // without any: it tells the compiler that every crate is known.
    let externs = attr_list(&root.deps, crates);
    b.text.push_str(&format!(
        "\n#[{EXTERN_ATTR}({externs})]\nmod {CRATES_MODULE} {{\n"
    ));
    for (i, c) in deps.iter().enumerate() {
        let own = attr_list(&c.deps, crates);
        if let Some(shared) = &c.shared {
            b.text.push_str(&format!("#[{SHARED_ATTR} = {shared:?}]\n"));
        }
        b.text.push_str(&format!(
            "#[{CRATE_ATTR}({own})]\nmod {} {{\n",
            crate_module(i + 1, &c.name)
        ));
        b.crate_root(c);
        b.text.push_str("\n}\n");
    }
    b.text.push_str("}\n");
    b.finish()
}

/// The module a dependency's code is in.
pub fn crate_module(index: usize, name: &str) -> String {
    format!("__oxeon_crate_{index}_{name}")
}

fn attr_list(deps: &[(String, usize)], crates: &[Crate]) -> String {
    deps.iter()
        .map(|(alias, i)| format!("{alias} = \"{}\"", crate_module(*i, &crates[*i].name)))
        .collect::<Vec<_>>()
        .join(", ")
}

struct Builder<'f> {
    layout: Layout,
    text: String,
    map: SourceMap,
    errors: Vec<Diagnostic>,
    files: &'f dyn Files,
    /// The package folder of the crate being read ([`Crate::dir`]).
    crate_dir: PathBuf,
    /// Its root's modules' files ([`Crate::modules`]).
    crate_modules: Vec<(String, PathBuf)>,
}

impl<'f> Builder<'f> {
    fn new(files: &'f dyn Files) -> Builder<'f> {
        Builder {
            layout: Layout::Spliced,
            text: String::new(),
            map: SourceMap::default(),
            errors: Vec::new(),
            files,
            crate_dir: PathBuf::new(),
            crate_modules: Vec::new(),
        }
    }

    fn finish(self) -> Program {
        Program {
            text: self.text,
            map: self.map,
            errors: self.errors,
        }
    }

    fn crate_root(&mut self, c: &Crate) {
        self.crate_dir = c.dir.clone();
        self.crate_modules = c.modules.clone();
        match c.text.clone().or_else(|| self.files.read(&c.root)) {
            Some(text) => {
                let dir = c.root.parent().unwrap_or(Path::new("")).to_owned();
                self.file(&c.root, &text, &dir, &mut Vec::new());
            }
            None => {
                let at = self.text.len() as u32;
                self.errors.push(Diagnostic::error(
                    format!("could not read `{}`", c.root.display()),
                    Span::new(at, at),
                ));
                if self.map.files.is_empty() {
                    self.map.add_file(&c.root, "");
                }
            }
        }
    }

    /// Appends `text` (the file at `path`), with each `mod name;` in it
    /// replaced by the module's file. Child modules' files are looked for
    /// in `dir`.
    fn file(&mut self, path: &Path, text: &str, dir: &Path, stack: &mut Vec<PathBuf>) {
        if self.layout == Layout::Contiguous {
            return self.contiguous_file(path, text, dir, stack);
        }
        let file = self.map.add_file(path, text);
        stack.push(path.to_owned());
        let parsed = oxeon_syntax::parse(text);
        let mut outlines = Vec::new();
        out_of_line(&parsed.file.items, dir, &mut outlines);
        outlines.sort_by_key(|o| o.semi);
        let mut finder = FindIncludes {
            text,
            found: Vec::new(),
        };
        oxeon_syntax::visit::Visitor::visit_file(&mut finder, &parsed.file);
        let mut includes = finder.found;
        includes.sort_by_key(|i| i.start);
        let here = path.parent().unwrap_or(Path::new("")).to_owned();
        let includes = (includes, here);
        let mut copied = 0usize;
        let root = stack.len() == 1;
        for o in outlines {
            self.copy_with(file, text, copied, o.semi, &includes);
            copied = o.semi + 1;
            let (candidates, found) = self.module_file(&o, root && o.dir == dir);
            let at = self.text.len() as u32;
            // `mod name;`, in the program's text.
            let item = Span::new(at - (o.semi - o.start) as u32, at + 1);
            match found {
                Some((child, ..)) if stack.contains(&child) => {
                    self.copy(file, text, o.semi, o.semi + 1);
                    self.errors.push(Diagnostic::error(
                        format!(
                            "`{}` includes itself through `mod {};`",
                            child.display(),
                            o.name
                        ),
                        item,
                    ));
                }
                Some((child, child_text, child_dir)) => {
                    self.text.push_str(" {\n");
                    self.file(&child, &child_text, &child_dir, stack);
                    self.text.push_str("\n}");
                }
                None => {
                    self.copy(file, text, o.semi, o.semi + 1);
                    let shown = |p: &Path| format!("`{}`", p.display());
                    let mut d =
                        Diagnostic::error(format!("file not found for module `{}`", o.name), item);
                    d.help.push(match candidates.as_slice() {
                        [a, b] => format!("create {} or {}", shown(a), shown(b)),
                        _ => format!("create {}", shown(&candidates[0])),
                    });
                    self.errors.push(d);
                }
            }
        }
        self.copy_with(file, text, copied, text.len(), &includes);
        stack.pop();
    }

    /// [`Builder::copy`], with each of `includes` in that part of the text
    /// (`include_str!("path")`, found in `text` and relative to the
    /// directory given) replaced by the file's contents.
    fn copy_with(
        &mut self,
        file: usize,
        text: &str,
        from: usize,
        to: usize,
        includes: &(Vec<Include>, PathBuf),
    ) {
        let (list, dir) = includes;
        let mut at = from;
        for inc in list.iter().filter(|i| from <= i.start && i.end <= to) {
            self.copy(file, text, at, inc.start);
            // The macro's place in the program (the literal takes it, padded
            // to at least its length, so that it maps back onto the macro).
            let len = inc.end - inc.start;
            let start = self.text.len() as u32;
            let span = Span::new(start, start + len as u32);
            let path = normalized(&dir.join(&inc.path));
            let mut literal = if !self.in_package(&path) {
                let macro_name = if inc.bytes {
                    "include_bytes"
                } else {
                    "include_str"
                };
                self.errors.push(
                    Diagnostic::error(
                        format!(
                            "`{macro_name}!` reads only files in its package's folder, and `{}` isn't in it",
                            shown(&path).display()
                        ),
                        span,
                    )
                    .with_help("copy the file into the package (a dependency can't read the files of the program using it)"),
                );
                if inc.bytes { "b\"\"" } else { "\"\"" }.to_owned()
            } else if inc.bytes {
                match self.files.read_bytes(&path) {
                    Some(bytes) => byte_string(&bytes),
                    None => {
                        self.errors.push(couldnt_read(&path, span));
                        "b\"\"".to_owned()
                    }
                }
            } else {
                match self.files.read(&path) {
                    Some(text) => raw_string(&text),
                    None => {
                        // (Unreadable, or not UTF-8.)
                        let d = match self.files.read_bytes(&path) {
                            Some(_) => Diagnostic::error(
                                format!("`{}` wasn't a utf-8 file", shown(&path).display()),
                                span,
                            )
                            .with_help("read it with `include_bytes!`"),
                            None => couldnt_read(&path, span),
                        };
                        self.errors.push(d);
                        "\"\"".to_owned()
                    }
                }
            };
            while literal.len() < len {
                literal.push(' ');
            }
            self.map.segments.push(Segment {
                start,
                len: len as u32,
                file,
                file_start: inc.start as u32,
            });
            self.text.push_str(&literal);
            at = inc.end;
        }
        self.copy(file, text, at, to);
    }

    /// [`Builder::file`] for [`Layout::Contiguous`].
    fn contiguous_file(&mut self, path: &Path, text: &str, dir: &Path, stack: &mut Vec<PathBuf>) {
        let file = self.map.add_file(path, text);
        stack.push(path.to_owned());
        let parsed = oxeon_syntax::parse(text);
        let mut outlines = Vec::new();
        for item in &parsed.file.items {
            if let ItemKind::Mod(m) = &item.kind
                && m.items.is_none()
            {
                outlines.push(OutOfLine {
                    name: m.name.name.clone(),
                    start: item.span.start as usize,
                    semi: item.span.end as usize - 1,
                    dir: dir.to_owned(),
                });
            }
        }
        let base = self.text.len() as u32;
        // The children, and the text with their `mod name;` blanked.
        let mut blanked = text.to_owned();
        let mut children = Vec::new();
        let root = stack.len() == 1;
        for o in outlines {
            let (candidates, found) = self.module_file(&o, root);
            let item = Span::new(base + o.start as u32, base + o.semi as u32 + 1);
            match found {
                Some((child, ..)) if stack.contains(&child) => {
                    self.errors.push(Diagnostic::error(
                        format!(
                            "`{}` includes itself through `mod {};`",
                            child.display(),
                            o.name
                        ),
                        item,
                    ));
                }
                Some((child, child_text, child_dir)) => {
                    let blank: String = text[o.start..=o.semi]
                        .chars()
                        .map(|c| if c == '\n' { '\n' } else { ' ' })
                        .collect();
                    blanked.replace_range(o.start..=o.semi, &blank);
                    // `pub mod name`, with its attributes and docs.
                    let header = text[o.start..o.semi].to_owned();
                    children.push((header, child, child_text, child_dir));
                }
                None => {
                    let shown = |p: &Path| format!("`{}`", p.display());
                    let mut d =
                        Diagnostic::error(format!("file not found for module `{}`", o.name), item);
                    d.help.push(match candidates.as_slice() {
                        [a, b] => format!("create {} or {}", shown(a), shown(b)),
                        _ => format!("create {}", shown(&candidates[0])),
                    });
                    self.errors.push(d);
                }
            }
        }
        self.copy(file, &blanked, 0, blanked.len());
        for (header, child, child_text, child_dir) in children {
            self.text.push('\n');
            self.text.push_str(&header);
            self.text.push_str(" {\n");
            self.contiguous_file(&child, &child_text, &child_dir, stack);
            self.text.push_str("\n}");
        }
        stack.pop();
    }

    /// The file of `mod name;` (`o`): the crate's own for one of its root's
    /// (`root`, [`Crate::modules`]), or else `name.ox` or `name/mod.ox`.
    /// Gives the files looked for, and the one found with its text and the
    /// folder its children are in (`mod.ox`, like `main.ox` and `lib.ox`,
    /// keeps them next to it; `name.ox` keeps them in `name/`).
    #[allow(clippy::type_complexity)]
    fn module_file(
        &self,
        o: &OutOfLine,
        root: bool,
    ) -> (Vec<PathBuf>, Option<(PathBuf, String, PathBuf)>) {
        let given = self
            .crate_modules
            .iter()
            .find(|(name, _)| root && *name == o.name);
        let candidates = match given {
            Some((_, file)) => vec![file.clone()],
            None => vec![
                o.dir.join(format!("{}.ox", o.name)),
                o.dir.join(&o.name).join("mod.ox"),
            ],
        };
        let found = candidates.iter().find_map(|p| {
            let text = self.files.read(p)?;
            let parent = p.parent().unwrap_or(&o.dir).to_owned();
            let child_dir = if p.file_name().is_some_and(|n| n == "mod.ox") {
                parent
            } else {
                parent.join(&o.name)
            };
            Some((p.clone(), text, child_dir))
        });
        (candidates, found)
    }

    /// Copies `text[from..to]` of `file` into the program, mapped.
    fn copy(&mut self, file: usize, text: &str, from: usize, to: usize) {
        if to <= from {
            return;
        }
        self.map.segments.push(Segment {
            start: self.text.len() as u32,
            len: (to - from) as u32,
            file,
            file_start: from as u32,
        });
        self.text.push_str(&text[from..to]);
    }
}

/// An `include_str!("path")` or `include_bytes!("path")` in a file: where
/// it is, and its path as written.
struct Include {
    start: usize,
    end: usize,
    bytes: bool,
    path: String,
}

/// Finds the [`Include`]s in a file's text.
struct FindIncludes<'t> {
    text: &'t str,
    found: Vec<Include>,
}

impl oxeon_syntax::visit::Visitor for FindIncludes<'_> {
    fn visit_macro_call(&mut self, m: &oxeon_syntax::ast::MacroCall) {
        let name = m.path.segments.last().map(|s| s.ident.name.as_str());
        if let Some(name @ ("include_str" | "include_bytes")) = name
            && let Some(inner) = self
                .text
                .get(m.body.span.start as usize + 1..(m.body.span.end as usize).saturating_sub(1))
            && let Some(path) = string_literal(inner.trim())
        {
            self.found.push(Include {
                start: m.span.start as usize,
                end: m.span.end as usize,
                bytes: name == "include_bytes",
                path,
            });
        }
        oxeon_syntax::visit::walk_macro_call(self, m);
    }
}

/// The text of a plain string literal (`"data/words.txt"`), with its
/// escapes (`\\`, `\"`).
fn string_literal(s: &str) -> Option<String> {
    let inner = s.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                c @ ('\\' | '"' | '\'') => out.push(c),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                _ => return None,
            },
            '"' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// `text` as a raw string literal: `r#"..."#`, with enough `#`s.
fn raw_string(text: &str) -> String {
    let mut hashes = 1;
    while text.contains(&format!("\"{}", "#".repeat(hashes))) {
        hashes += 1;
    }
    let h = "#".repeat(hashes);
    format!("r{h}\"{text}\"{h}")
}

/// `bytes` as a byte string literal: `b"..."`.
fn byte_string(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() + 3);
    out.push_str("b\"");
    for &b in bytes {
        match b {
            b'"' | b'\\' => out.push_str(&format!("\\x{b:02x}")),
            0x20..=0x7e => out.push(b as char),
            _ => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out.push('"');
    out
}

impl Builder<'_> {
    /// Whether `path` is inside the crate's package folder: where the files
    /// really are (links followed) when they exist on disk, otherwise as
    /// the paths are written, without `..` going out.
    fn in_package(&self, path: &Path) -> bool {
        let dir = normalized(&self.crate_dir);
        let here = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &dir
        };
        match (self.files.real_path(path), self.files.real_path(here)) {
            (Some(real), Some(real_dir)) => real.starts_with(real_dir),
            _ => {
                path.starts_with(&dir)
                    && !path
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
            }
        }
    }
}

fn couldnt_read(path: &Path, span: Span) -> Diagnostic {
    Diagnostic::error(format!("couldn't read `{}`", shown(path).display()), span)
}

/// `path` with its `.` and `..` worked out (`src/sub/../data/a.txt` is
/// `src/data/a.txt`), so that files kept in memory are found by it too.
fn normalized(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir
                if matches!(out.components().next_back(), Some(Component::Normal(_))) =>
            {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// `path` as rustc shows it: from the working directory, when it's in it.
fn shown(path: &Path) -> &Path {
    match std::env::current_dir() {
        Ok(cwd) => path.strip_prefix(&cwd).unwrap_or(path),
        Err(_) => path,
    }
}

/// A `mod name;` in a file.
struct OutOfLine {
    name: String,
    /// Where the item starts (its attributes), and its `;`.
    start: usize,
    semi: usize,
    /// Where its file is looked for.
    dir: PathBuf,
}

fn out_of_line(items: &[Item], dir: &Path, out: &mut Vec<OutOfLine>) {
    for item in items {
        if let ItemKind::Mod(m) = &item.kind {
            match &m.items {
                None => out.push(OutOfLine {
                    name: m.name.name.clone(),
                    start: item.span.start as usize,
                    semi: item.span.end as usize - 1,
                    dir: dir.to_owned(),
                }),
                Some(items) => out_of_line(items, &dir.join(&m.name.name), out),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Mem(HashMap<PathBuf, String>);

    impl Files for Mem {
        fn read(&self, path: &Path) -> Option<String> {
            self.0.get(path).cloned()
        }
    }

    fn mem(files: &[(&str, &str)]) -> Mem {
        Mem(files
            .iter()
            .map(|(p, t)| (PathBuf::from(p), t.to_string()))
            .collect())
    }

    #[test]
    fn modules_are_spliced_in() {
        let fs = mem(&[
            ("src/main.ox", "mod a;\nmod b;\nfn main() {}\n"),
            ("src/a.ox", "mod c;\npub fn a() {}\n"),
            ("src/a/c.ox", "pub fn c() {}\n"),
            ("src/b/mod.ox", "mod d;\n"),
            ("src/b/d.ox", "pub fn d() {}\n"),
        ]);
        let p = load_file(Path::new("src/main.ox"), &fs);
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert_eq!(
            p.text,
            "mod a {\nmod c {\npub fn c() {}\n\n}\npub fn a() {}\n\n}\nmod b {\nmod d {\npub fn d() {}\n\n}\n\n}\nfn main() {}\n"
        );
        // `pub fn c` maps back to its file.
        let at = p.text.find("pub fn c").unwrap() as u32;
        let (file, pos) = p.map.position(at).unwrap();
        assert_eq!(p.map.files[file].path, Path::new("src/a/c.ox"));
        assert_eq!(pos, 0);
        // `fn main` too.
        let at = p.text.find("fn main").unwrap() as u32;
        let (file, pos) = p.map.position(at).unwrap();
        assert_eq!(p.map.files[file].path, Path::new("src/main.ox"));
        assert_eq!(pos, 14);
    }

    #[test]
    fn contiguous_files_stay_in_one_piece() {
        let fs = mem(&[
            ("src/main.ox", "pub mod a;\nfn main() {}\n"),
            ("src/a.ox", "mod c;\npub fn a() {}\n"),
            ("src/a/c.ox", "pub fn c() {}\n"),
        ]);
        let p = load_file_with(Path::new("src/main.ox"), &fs, Layout::Contiguous);
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert_eq!(
            p.text,
            "          \nfn main() {}\n\npub mod a {\n      \npub fn a() {}\n\nmod c {\npub fn c() {}\n\n}\n}"
        );
        for (i, f) in p.map.files.iter().enumerate() {
            let (start, len) = p.map.window(i).unwrap();
            assert_eq!(len as usize, f.text.len());
            let at = p.text[start as usize..].find("fn").unwrap() as u32 + start;
            let (file, pos) = p.map.position(at).unwrap();
            assert_eq!(file, i);
            assert_eq!(pos, at - start);
        }
    }

    #[test]
    fn inline_modules_look_in_their_folder() {
        let fs = mem(&[
            ("src/lib.ox", "pub mod outer {\n    pub mod inner;\n}\n"),
            ("src/outer/inner.ox", "pub fn f() {}\n"),
        ]);
        let p = load_file(Path::new("src/lib.ox"), &fs);
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert!(p.text.contains("pub mod inner {\npub fn f() {}\n\n}"));
    }

    #[test]
    fn a_missing_module_is_an_error_at_its_declaration() {
        let fs = mem(&[("src/main.ox", "fn main() {}\nmod gone;\n")]);
        let p = load_file(Path::new("src/main.ox"), &fs);
        assert_eq!(p.errors.len(), 1);
        let (file, d) = p.map.locate(&p.errors[0]);
        assert_eq!(d.message, "file not found for module `gone`");
        assert_eq!(
            &file.text[d.span.start as usize..d.span.end as usize],
            "mod gone;"
        );
        // With the platform's separators.
        let src = Path::new("src");
        assert_eq!(
            d.help,
            [format!(
                "create `{}` or `{}`",
                src.join("gone.ox").display(),
                src.join("gone").join("mod.ox").display()
            )]
        );
    }

    #[test]
    fn dependencies_become_crate_modules() {
        let fs = mem(&[
            ("app/src/main.ox", "fn main() {}\n"),
            ("util/src/lib.ox", "pub fn f() {}\n"),
        ]);
        let mut app = Crate::new("app", "app/src/main.ox");
        app.deps.push(("util".to_owned(), 1));
        let util = Crate::new("util", "util/src/lib.ox");
        let p = load(&[app, util], &fs);
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert_eq!(
            p.text,
            "fn main() {}\n\n#[oxeon_extern(util = \"__oxeon_crate_1_util\")]\nmod __oxeon_crates {\n#[oxeon_crate()]\nmod __oxeon_crate_1_util {\npub fn f() {}\n\n}\n}\n"
        );
        let at = p.text.find("pub fn f").unwrap() as u32;
        let (file, _) = p.map.position(at).unwrap();
        assert_eq!(p.map.files[file].path, Path::new("util/src/lib.ox"));
    }

    /// A crate made by the tools (`ext`): its root is text, and its root's
    /// modules are files of their own, wherever they are, in both layouts.
    #[test]
    fn a_made_crate_names_its_modules_files() {
        let fs = mem(&[
            ("app/src/main.ox", "fn main() {}\n"),
            ("crates/a/oxeon/a.ox", "mod inner;\npub fn a() {}\n"),
            ("crates/a/oxeon/a/inner.ox", "pub fn i() {}\n"),
            ("crates/b/oxeon/b.ox", "pub fn b() {}\n"),
        ]);
        let mut app = Crate::new("app", "app/src/main.ox");
        app.deps.push(("ext".to_owned(), 1));
        let ext = Crate {
            text: Some("pub mod a;\npub mod b;\nmod c {\nmod a;\n}\n".to_owned()),
            modules: vec![
                ("a".to_owned(), PathBuf::from("crates/a/oxeon/a.ox")),
                ("b".to_owned(), PathBuf::from("crates/b/oxeon/b.ox")),
            ],
            ..Crate::new("ext", "target/ext/lib.ox")
        };
        for layout in [Layout::Spliced, Layout::Contiguous] {
            let p = load_with(&[app.clone(), ext.clone()], &fs, layout);
            // `c::a` is the ordinary `c/a.ox`, which isn't there (the
            // language server's layout reads only a file's own modules).
            if layout == Layout::Spliced {
                assert_eq!(p.errors.len(), 1, "{:?}", p.errors);
                assert!(
                    p.errors[0].help[0]
                        .replace('\\', "/")
                        .contains("target/ext/c/a.ox")
                );
            }
            for (item, path) in [
                ("pub fn a", "crates/a/oxeon/a.ox"),
                ("pub fn i", "crates/a/oxeon/a/inner.ox"),
                ("pub fn b", "crates/b/oxeon/b.ox"),
            ] {
                let at = p.text.find(item).unwrap() as u32;
                let (file, _) = p.map.position(at).unwrap();
                assert_eq!(p.map.files[file].path, Path::new(path), "{layout:?}");
            }
        }
    }

    #[test]
    fn located_diagnostics_point_into_their_file() {
        let fs = mem(&[
            ("src/main.ox", "mod a;\nfn main() {}\n"),
            ("src/a.ox", "pub fn a() -> u32 { true }\n"),
        ]);
        let p = load_file(Path::new("src/main.ox"), &fs);
        let at = p.text.find("true").unwrap() as u32;
        let d = Diagnostic::error("mismatched types", Span::new(at, at + 4));
        let (file, local) = p.map.locate(&d);
        assert_eq!(file.path, Path::new("src/a.ox"));
        assert_eq!(
            &file.text[local.span.start as usize..local.span.end as usize],
            "true"
        );
    }
}
