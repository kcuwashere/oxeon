//! The Oxeon compiler driver: runs the pipeline from source text to a
//! WebAssembly module and collects diagnostics from every stage.
//!
//! ```text
//! source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
//! ```
//!
//! Every stage exists; type checking, MIR and code generation cover a first
//! slice of the language so far.

pub use oxeon_diagnostics::{Diagnostic, Severity, Span};

pub mod layout;
pub mod metadata;
pub mod sandbox;
pub mod sources;
pub mod statics;
pub mod testing;

use oxeon_syntax::ast;
pub use oxeon_syntax::{Token, TokenKind};
pub use sandbox::{Reach, Target};

/// File extension for Oxeon source files.
pub const SOURCE_EXTENSION: &str = "ox";

pub use oxeon_codegen::{
    ENTITY_OBSERVER, FieldLayout, FunctionInfo, HeapNode, HeapShape, Layout, MethodUse, OBSERVER,
    OWN_PREFIX, QueryComponent, Slots, SystemInfo, SystemParam, VariantLayout, capture_drop_name,
    is_shared_type, shown_type_names,
};

pub struct Compiled {
    pub wasm: Vec<u8>,
    /// Warnings, and notes about functions that aren't compiled yet.
    pub warnings: Vec<Diagnostic>,
    /// The functions the module exports.
    pub functions: Vec<FunctionInfo>,
    /// The Bevy systems among them, and how to call them.
    pub systems: Vec<SystemInfo>,
    /// Memory layouts of the structs the module uses.
    pub layouts: Vec<Layout>,
    /// The component types the module's commands refer to, by index.
    pub command_components: Vec<String>,
    /// The game's methods the module calls, by the index it passes the
    /// host.
    pub methods: Vec<MethodUse>,
    /// The functions the module's systems observe entities with
    /// (`commands.entity(e).observe(..)`), by export name, by the index
    /// it passes the host.
    pub observed: Vec<String>,
    /// What each logging call fills in, by the index it passes the host
    /// (see [`format::render`]).
    pub log_sites: Vec<format::Site>,
    /// The structs the mod declares that the host can hold (numbers,
    /// `bool`, `char` and structs of those): their derives, docs and
    /// layouts, for reflection, inspectors and saving.
    pub types: Vec<TypeInfo>,
    /// The `#[test]` functions, when compiled for tests ([`Options::test`]).
    pub tests: Vec<testing::Test>,
    /// The names its dependencies' types are shared under (`common@0.1`,
    /// [`sources::Crate::shared`]): every shared type it names is one of
    /// theirs ([`undeclared_shared`]).
    pub shared_crates: Vec<String>,
}

/// The first type `compiled` names as a dependency's shared type
/// (`common@0.1::Score`) whose dependency (`common@0.1`) isn't one of its
/// [`Compiled::shared_crates`], with that dependency: a module may share
/// only the types of the packages it was built with.
pub fn undeclared_shared(compiled: &Compiled) -> Option<(String, String)> {
    shared_uses(compiled)
        .find(|(_, krate)| !compiled.shared_crates.iter().any(|c| c == krate))
        .map(|(name, krate)| (name.to_owned(), krate.to_owned()))
}

/// The dependencies whose shared types `compiled` names (`common@0.1#..`),
/// sorted: the shared names a game must allow for it
/// ([`unallowed_shared`]).
pub fn used_shared(compiled: &Compiled) -> Vec<String> {
    let mut used: Vec<String> = shared_uses(compiled).map(|(_, k)| k.to_owned()).collect();
    used.sort();
    used.dedup();
    used
}

/// The first dependency whose shared types `compiled` names that isn't one
/// of `allowed`: the shared names a module compiled ahead of time may use
/// come from whoever hands it over (`oxeon` for a game's module, the game
/// for its mods), never from the module, which could list any.
pub fn unallowed_shared<'c>(compiled: &'c Compiled, allowed: &[String]) -> Option<&'c str> {
    shared_uses(compiled)
        .map(|(_, krate)| krate)
        .find(|krate| !allowed.iter().any(|a| a == krate))
}

/// Each type `compiled` names that's a dependency's shared type, with the
/// dependency's shared name (`common@0.1#..::Score`, `common@0.1#..`).
fn shared_uses(compiled: &Compiled) -> impl Iterator<Item = (&str, &str)> {
    let mut names: Vec<&str> = Vec::new();
    names.extend(compiled.layouts.iter().map(|l| l.name.as_str()));
    for t in &compiled.types {
        names.push(&t.path);
        names.push(&t.layout.name);
    }
    names.extend(compiled.command_components.iter().map(String::as_str));
    for s in &compiled.systems {
        for p in &s.params {
            match p {
                SystemParam::Res { ty, .. }
                | SystemParam::Messages { ty, .. }
                | SystemParam::MessageWriter { ty }
                | SystemParam::On { ty, .. } => names.push(ty),
                SystemParam::Query {
                    components,
                    with,
                    without,
                    changed,
                    added,
                    ..
                } => {
                    names.extend(components.iter().map(|c| c.ty.as_str()));
                    for list in [with, without, changed, added] {
                        names.extend(list.iter().map(String::as_str));
                    }
                }
                SystemParam::Commands
                | SystemParam::Captures { .. }
                | SystemParam::Local { .. } => {}
            }
        }
    }
    names
        .into_iter()
        .filter(|name| is_shared_type(name))
        .map(|name| (name, name.split("::").next().unwrap_or(name)))
}

/// The names the dependencies in `items` are shared under (the loader's
/// `#[oxeon_shared]`), sorted.
fn shared_crates(items: &[ast::Item]) -> Vec<String> {
    fn walk(items: &[ast::Item], out: &mut Vec<String>) {
        for item in items {
            if let ast::ItemKind::Mod(m) = &item.kind {
                if let Some(shared) = shared_crate(&item.attrs)
                    && !out.contains(&shared)
                {
                    out.push(shared);
                }
                walk(m.items.as_deref().unwrap_or(&[]), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(items, &mut out);
    out.sort();
    out
}

/// A struct a mod declares, as the host sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeInfo {
    /// Its name, with the inline modules it's in: `Health`, `enemy::Speed`.
    pub path: String,
    /// What it derives: `Component`, `Resource`, `Message`, `Debug`, ...
    pub derives: Vec<String>,
    /// Its doc comment.
    pub doc: Option<String>,
    /// Each field's doc comment, in the layout's order.
    pub field_docs: Vec<Option<String>>,
    /// Each field's earlier names, from `#[oxeon(was = "old")]`, in the
    /// layout's order: data saved (or held) under those names moves to it.
    pub field_aliases: Vec<Vec<String>>,
    pub layout: Layout,
}

impl TypeInfo {
    /// Whether it derives `name` (`"Component"`, `"Resource"`, ...).
    pub fn derives(&self, name: &str) -> bool {
        self.derives.iter().any(|d| d == name)
    }
}

/// `#[oxeon_shared = "common@0.1"]`'s name, on a dependency's module.
fn shared_crate(attrs: &[ast::Attribute]) -> Option<String> {
    oxeon_codegen::shared_attr(attrs)
}

/// `#[oxeon_shared]` written anywhere but where [`sources`] puts it (on a
/// dependency's module, in text no file has): refused, as a module
/// claiming a dependency's shared name would read and write the values of
/// the mods sharing it. `from_loader` says whether an offset in the text
/// is the loader's.
fn forged_shared(file: &ast::SourceFile, from_loader: &dyn Fn(u32) -> bool) -> Vec<Diagnostic> {
    use oxeon_syntax::visit::{Visitor, walk_assoc_item, walk_item};
    struct Find<'a> {
        from_loader: &'a dyn Fn(u32) -> bool,
        out: Vec<Diagnostic>,
    }
    impl Find<'_> {
        fn check(&mut self, attrs: &[ast::Attribute], on_mod: bool) {
            for a in attrs {
                let named = a
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident.name == sources::SHARED_ATTR);
                if named && !(on_mod && !a.inner && (self.from_loader)(a.span.start)) {
                    self.out.push(Diagnostic::error(
                        format!(
                            "`#[{}]` can't be written in source: mods share a dependency's types when they depend on its package (in `Oxeon.toml`)",
                            sources::SHARED_ATTR
                        ),
                        a.span,
                    ));
                }
            }
        }
    }
    impl Visitor for Find<'_> {
        fn visit_item(&mut self, item: &ast::Item) {
            let is_mod = matches!(item.kind, ast::ItemKind::Mod(_));
            self.check(&item.attrs, is_mod);
            if let ast::ItemKind::Mod(m) = &item.kind {
                self.check(&m.inner_attrs, false);
            }
            walk_item(self, item);
        }
        fn visit_assoc_item(&mut self, item: &ast::AssocItem) {
            self.check(&item.attrs, false);
            walk_assoc_item(self, item);
        }
    }
    let mut find = Find {
        from_loader,
        out: Vec::new(),
    };
    find.check(&file.attrs, false);
    find.visit_file(file);
    find.out
}

/// The structs declared in `items` (before `own_len`), with their layouts.
fn declared_types(
    items: &[oxeon_syntax::ast::Item],
    source: &str,
    own_len: usize,
    prefix: &str,
    layouts: &[Layout],
    out: &mut Vec<TypeInfo>,
) {
    use oxeon_syntax::ast::{ItemKind, VariantData};
    let doc = |attrs: &[oxeon_syntax::ast::Attribute]| {
        let lines: Vec<&str> = attrs
            .iter()
            .filter_map(|a| a.doc_text())
            .map(|t| t.strip_prefix(' ').unwrap_or(t))
            .collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    };
    for item in items {
        if item.span.start as usize >= own_len {
            continue;
        }
        match &item.kind {
            ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    // A dependency whose types mods share: by its name
                    // (`common@0.1::Score`), as the host knows them.
                    let prefix = match shared_crate(&item.attrs) {
                        Some(shared) => format!("{shared}::"),
                        None => format!("{prefix}{}::", m.name.name),
                    };
                    declared_types(items, source, own_len, &prefix, layouts, out);
                }
            }
            ItemKind::Struct(s) => {
                // (Laid out under its path from `crate::`, as the host
                // knows the module's own types.)
                let path = format!("{prefix}{}", s.name.name);
                let host_name = if is_shared_type(&path) {
                    path
                } else {
                    format!("{}{path}", oxeon_codegen::OWN_PREFIX)
                };
                let Some(layout) = layouts.iter().find(|l| l.name == host_name) else {
                    continue;
                };
                let derives = item
                    .attrs
                    .iter()
                    .filter(|a| {
                        a.path
                            .segments
                            .last()
                            .is_some_and(|s| s.ident.name == "derive")
                    })
                    .flat_map(|a| {
                        let text = &source[a.span.range()];
                        let inner = text.find('(').map_or("", |i| &text[i + 1..]);
                        inner
                            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .filter(|w| !w.is_empty())
                            .map(|w| w.to_owned())
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let fields = match &s.fields {
                    VariantData::Named(f) | VariantData::Tuple(f) => f.as_slice(),
                    VariantData::Unit => &[],
                };
                // `#[oxeon(was = "old")]`, as many as given.
                let was = |attrs: &[oxeon_syntax::ast::Attribute]| -> Vec<String> {
                    attrs
                        .iter()
                        .filter(|a| {
                            a.path
                                .segments
                                .last()
                                .is_some_and(|s| s.ident.name == "oxeon")
                        })
                        .flat_map(|a| {
                            let text = &source[a.span.range()];
                            text.split("was")
                                .skip(1)
                                .filter_map(|rest| {
                                    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
                                    let rest = rest.strip_prefix('"')?;
                                    Some(rest[..rest.find('"')?].to_owned())
                                })
                                .collect::<Vec<_>>()
                        })
                        .collect()
                };
                out.push(TypeInfo {
                    path: format!("{prefix}{}", s.name.name),
                    derives,
                    doc: doc(&item.attrs),
                    field_docs: fields.iter().map(|f| doc(&f.attrs)).collect(),
                    field_aliases: fields.iter().map(|f| was(&f.attrs)).collect(),
                    layout: layout.clone(),
                });
            }
            _ => {}
        }
    }
}

/// Compiles one source file to a WebAssembly module.
///
/// Lexes, parses, resolves names, type-checks and generates code. Functions
/// that code generation doesn't support yet are left out, with a note.
pub use oxeon_syntax::format;
pub use oxeon_types::prelude::{TRANSFORM_METHODS, bevy_builtins, bevy_prelude, core_prelude};

/// What a game's root module (a package with `[game]`) is compiled with
/// besides the language's prelude: Bevy's types, as a mod is, and Bevy's
/// built-ins (`Transform`, `Sprite`, `Camera2d`, `Text2d`,
/// `ButtonInput<KeyCode>`, ...) as `expose_bevy_to_mods` gives them.
pub fn game_prelude() -> String {
    format!("{}{}", bevy_prelude(), bevy_builtins::DECLARATIONS)
}

/// The host prelude an editor plugin (a package with `[editor]`) is built
/// and checked with: Bevy's types and the editor app's bindings (Bevy UI's
/// built-ins, `Theme` and the editor's events), as the app gives them
/// (`library/editor/bindings.gen.ox`, kept current by `editor/app`'s tests).
pub fn editor_prelude() -> String {
    format!(
        "{}{}",
        bevy_prelude(),
        oxeon_types::prelude::EDITOR_BINDINGS
    )
}

/// A game's entry: its root module's `plugin(app: &mut App)`, as Bevy's
/// `App::add_plugins` takes a function. The error when it has none, or
/// one that takes something else, as rustc's when a program has no
/// `main`. `items` are the program's (its root module's first, within
/// `own_len`).
pub fn game_entry(items: &[ast::Item], own_len: usize) -> Option<Diagnostic> {
    const HELP: &str = "a game's root module adds its systems as a mod's does: `pub fn plugin(app: &mut App) { app.add_systems(Update, ..); }`";
    let plugin = items.iter().find_map(|i| match &i.kind {
        ast::ItemKind::Fn(f)
            if (i.span.start as usize) < own_len && f.sig.name.name == "plugin" =>
        {
            Some(f)
        }
        _ => None,
    });
    let Some(plugin) = plugin else {
        return Some(
            Diagnostic::error(
                "`plugin` function not found in the game's root module",
                oxeon_diagnostics::Span::new(0, 0),
            )
            .with_help(HELP),
        );
    };
    let takes_app = |ty: &ast::Ty| {
        matches!(&ty.kind, ast::TyKind::Ref { mutability: ast::Mutability::Mut, ty, .. }
            if matches!(&ty.kind, ast::TyKind::Path(p)
                if p.segments.last().is_some_and(|s| s.ident.name == "App")))
    };
    let sig = &plugin.sig;
    let fits = sig.self_param.is_none()
        && sig.generics.params.is_empty()
        && sig.ret.is_none()
        && matches!(sig.params.as_slice(), [p] if takes_app(&p.ty));
    (!fits).then(|| {
        Diagnostic::error(
            "the game's `plugin` function takes the app, `&mut App`, and returns nothing",
            sig.span,
        )
        .with_help(HELP)
    })
}

pub fn compile(source: &str) -> Result<Compiled, Vec<Diagnostic>> {
    compile_with_prelude(source, "")
}

/// Compiles `source` together with `prelude`: declarations the host
/// provides, such as the game's components (see the `oxeon` crate). The
/// mod sees them as if it had declared them itself.
///
/// Diagnostics point into `source`; problems inside the prelude are
/// reported as errors at the start of the file, and its warnings and notes
/// are dropped.
pub fn compile_with_prelude(source: &str, prelude: &str) -> Result<Compiled, Vec<Diagnostic>> {
    compile_with_options(source, prelude, &Options::default())
}

/// How to compile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Experimental features to enable, besides those the code enables
    /// with `#![feature(..)]` (see [`oxeon_types::features`]).
    pub experimental: Vec<String>,
    /// The file's name, for where panics are (`panicked at
    /// mods/regen.ox:3:5: ..`). Without it, a panic says only the line and
    /// column. Programs of several files know their files' names.
    pub file: Option<String>,
    /// In a program of several files, the folder their paths are shown
    /// relative to in panics' locations: a package's or workspace's, as
    /// Cargo shows them (`src/main.ox`).
    pub root: Option<std::path::PathBuf>,
    /// Memory that's reused when freed, kept from call to call, for a
    /// program that runs for long (`fuel = "unlimited"`, frame loops), in
    /// place of the per-call arena (see [`oxeon_codegen::CodegenOptions`]).
    pub free_list: bool,
    /// A module whose memory threads share (see
    /// [`oxeon_codegen::CodegenOptions::threads`]).
    pub threads: bool,
    /// Compiles for `oxeon test`: with the `#[cfg(test)]` items, and the
    /// `#[test]` functions listed in [`Compiled::tests`]. Otherwise both
    /// are left out, as Rust leaves them out.
    pub test: bool,
    /// A program's memory limit (its `max_memory`), which the module
    /// declares as its maximum (see
    /// [`oxeon_codegen::CodegenOptions::max_memory_bytes`]); without it,
    /// 64 MiB.
    pub max_memory_bytes: Option<usize>,
    /// A program, or a mod, which can't reach the operating system
    /// ([`sandbox`]).
    pub target: Target,
    /// What of the operating system a mod may name all the same: an
    /// editor plugin's machine grants (`fs`, `net`, `process`). Nothing
    /// for every other mod, and the rest of the OS stays refused.
    pub reach: Reach,
    /// Integer arithmetic wraps when it overflows, as in Rust's release
    /// builds (`[profile] overflow-checks = false`). By default it panics
    /// (`attempt to add with overflow`), as in debug builds, which `cargo
    /// run`, `cargo test` and `cargo build` make.
    pub overflow_wraps: bool,
}

/// [`compile_with_prelude`], with options.
pub fn compile_with_options(
    source: &str,
    prelude: &str,
    options: &Options,
) -> Result<Compiled, Vec<Diagnostic>> {
    // Panics say where they are by line and column: the host knows the
    // file.
    let locate = |offset: u32| {
        let (line, col) = oxeon_diagnostics::line_col(source, offset);
        match &options.file {
            Some(file) => format!("{file}:{line}:{col}"),
            None => format!("{line}:{col}"),
        }
    };
    // (No loader: nothing in it is the loader's.)
    compile_own(source, prelude, options, &locate, &|_| false)
}

pub use oxeon_types::features::{FEATURES, Feature};

/// Compiles a program of several files or crates (see [`sources`]), with
/// `prelude` as in [`compile_with_prelude`]. Diagnostics' spans are in
/// [`sources::Program::text`]: [`sources::SourceMap::locate`] gives the
/// file each is about.
pub fn compile_program(
    program: &sources::Program,
    prelude: &str,
) -> Result<Compiled, Vec<Diagnostic>> {
    compile_program_with(program, prelude, &Options::default())
}

/// What `oxeon check` reports for a program: [`compile_program_with`]'s
/// result, and the errors in its `#[cfg(test)]` code and tests (what
/// compiling it for `oxeon test` finds that the program alone doesn't).
pub fn check_program_with(
    program: &sources::Program,
    prelude: &str,
    options: &Options,
) -> Result<Compiled, Vec<Diagnostic>> {
    let result = compile_program_with(program, prelude, options);
    let tested = compile_program_with(
        program,
        prelude,
        &Options {
            test: true,
            ..options.clone()
        },
    );
    let found = match &result {
        Ok(compiled) => &compiled.warnings,
        Err(errors) => errors,
    };
    let more: Vec<Diagnostic> = match tested {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .filter(|e| {
                e.severity == Severity::Error
                    && !found
                        .iter()
                        .any(|f| f.message == e.message && f.span == e.span)
            })
            .collect(),
    };
    match (result, more.is_empty()) {
        (result, true) => result,
        (Ok(compiled), false) => {
            let mut all = compiled.warnings;
            all.extend(more);
            Err(all)
        }
        (Err(mut errors), false) => {
            errors.extend(more);
            Err(errors)
        }
    }
}

/// [`compile_program`], with options.
pub fn compile_program_with(
    program: &sources::Program,
    prelude: &str,
    options: &Options,
) -> Result<Compiled, Vec<Diagnostic>> {
    if !program.errors.is_empty() {
        return Err(program.errors.clone());
    }
    let locate = |offset: u32| match program.map.position(offset) {
        Some((file, at)) => {
            let file = &program.map.files[file];
            let (line, col) = oxeon_diagnostics::line_col(&file.text, at);
            let path = match &options.root {
                Some(root) => file.path.strip_prefix(root).unwrap_or(&file.path),
                None => &file.path,
            };
            format!("{}:{line}:{col}", path.display())
        }
        None => "an unknown place".to_owned(),
    };
    compile_own(&program.text, prelude, options, &locate, &|offset| {
        program.map.added(offset)
    })
}

/// `from_loader` says whether an offset in `source` is text the loader
/// ([`sources`]) added, not a file's.
fn compile_own(
    source: &str,
    prelude: &str,
    options: &Options,
    locate: &dyn Fn(u32) -> String,
    from_loader: &dyn Fn(u32) -> bool,
) -> Result<Compiled, Vec<Diagnostic>> {
    // The program's own macros (`macro_rules!`), expanded first: what's
    // compiled is the expansion, and what's said about it (and where its
    // panics are) is placed in the source, at the call for what's in one.
    if let Some(expansion) = oxeon_syntax::expand_macros(source) {
        if !expansion.diagnostics.is_empty() {
            return Err(expansion.diagnostics);
        }
        let locate = |offset: u32| locate(expansion.to_source(offset));
        // (What a macro expands to is the macro call's: a file's.)
        let from_loader = |offset: u32| from_loader(expansion.to_source(offset));
        let place = |diagnostics: Vec<Diagnostic>| {
            diagnostics
                .into_iter()
                .map(|d| expansion.place(d))
                .collect()
        };
        return match compile_own(&expansion.text, prelude, options, &locate, &from_loader) {
            Ok(mut compiled) => {
                compiled.warnings = place(compiled.warnings);
                Ok(compiled)
            }
            Err(errors) => Err(place(errors)),
        };
    }
    let end = source.len() as u32;
    let remap = |diagnostics: Vec<Diagnostic>| -> Vec<Diagnostic> {
        diagnostics
            .into_iter()
            .filter_map(|mut d| {
                if d.span.start < end {
                    return Some(d);
                }
                if d.severity != Severity::Error {
                    // For working on the prelude: what it leaves out, and why.
                    #[cfg(not(target_arch = "wasm32"))]
                    if std::env::var_os("OXEON_PRELUDE_NOTES").is_some() {
                        eprintln!("prelude: {}", d.message);
                    }
                    return None;
                }
                d.message = format!("in the host bindings: {}", d.message);
                d.span = Span::new(0, 0);
                d.labels.clear();
                Some(d)
            })
            .collect()
    };
    match compile_parts(source, prelude, options, from_loader) {
        Ok((mut compiled, lines)) => {
            compiled.warnings = remap(compiled.warnings);
            locate_panics(&mut compiled.log_sites, end, locate);
            add_panic_prefixes(&mut compiled);
            add_line_tables(&mut compiled.wasm, &lines, end, locate);
            Ok(compiled)
        }
        Err(errors) => Err(remap(errors)),
    }
}

/// Writes where each panic is into its message: `panicked at
/// src/main.ox:3:5: boom`. Panics in the prelude (`unwrap` on `None`) have
/// no place of their own: `panicked: called ..`.
fn locate_panics(sites: &mut [format::Site], end: u32, locate: &dyn Fn(u32) -> String) {
    for site in sites.iter_mut().filter(|s| s.level == format::Level::Panic) {
        let prefix = match site.span.take() {
            Some(span) if span.start < end => format!("panicked at {}: ", locate(span.start)),
            _ => "panicked: ".to_owned(),
        };
        match site.pieces.first_mut() {
            Some(format::Piece::Text(t)) => t.insert_str(0, &prefix),
            _ => site.pieces.insert(0, format::Piece::Text(prefix)),
        }
    }
}

/// The custom section `oxeon.panics`: for each log site, the text a
/// panic's message starts with as it's shown (`panicked at src/main.ox:3:5:
/// `, empty for a site that isn't a panic), one after another, each its
/// length (`u32` LE) then its bytes. The host gives a panic hook the
/// message as it would show it (the module's own sites, `oxeon.format`,
/// are without it: a caught panic's payload is only the message).
fn add_panic_prefixes(compiled: &mut Compiled) {
    let mut data = Vec::new();
    for site in &compiled.log_sites {
        let prefix = match (site.level, site.pieces.first()) {
            (format::Level::Panic, Some(format::Piece::Text(t))) => {
                let end = t
                    .strip_prefix("panicked at ")
                    .and_then(|rest| rest.find(": ").map(|i| "panicked at ".len() + i + 2))
                    .or_else(|| t.starts_with("panicked: ").then_some("panicked: ".len()))
                    .unwrap_or(0);
                &t[..end]
            }
            _ => "",
        };
        data.extend_from_slice(&(prefix.len() as u32).to_le_bytes());
        data.extend_from_slice(prefix.as_bytes());
    }
    let name = b"oxeon.panics";
    let mut body = Vec::new();
    leb128(&mut body, name.len() as u64);
    body.extend_from_slice(name);
    body.extend_from_slice(&data);
    compiled.wasm.push(0);
    leb128(&mut compiled.wasm, body.len() as u64);
    compiled.wasm.extend_from_slice(&body);
}

/// The custom section `oxeon.lines`, for backtraces: where in the program
/// each function's code comes from. In LEB128 numbers: how many places,
/// then each (`src/main.ox:3:5`) as its length and bytes; then how many
/// functions, and each as its index in the module, how many entries and
/// the entries: where its code from there on starts, from the last entry's
/// start (from the start of its body for the first), and its place's
/// index plus one (0 for code in the library, which has no place).
fn add_line_tables(
    wasm: &mut Vec<u8>,
    tables: &[(u32, Vec<(u32, Span)>)],
    end: u32,
    locate: &dyn Fn(u32) -> String,
) {
    let mut places: Vec<String> = Vec::new();
    let mut place_of: oxeon_types::fast::HashMap<u32, u64> = Default::default();
    let mut functions = Vec::new();
    let mut count = 0;
    for (index, table) in tables {
        // (A function from the library has nothing to show.)
        if table.iter().all(|(_, span)| span.start >= end) {
            continue;
        }
        count += 1;
        leb128(&mut functions, u64::from(*index));
        leb128(&mut functions, table.len() as u64);
        let mut last = 0;
        for &(offset, span) in table {
            let place = if span.start < end {
                *place_of.entry(span.start).or_insert_with(|| {
                    places.push(locate(span.start));
                    places.len() as u64
                })
            } else {
                0
            };
            leb128(&mut functions, u64::from(offset - last));
            leb128(&mut functions, place);
            last = offset;
        }
    }
    let mut data = Vec::new();
    leb128(&mut data, places.len() as u64);
    for place in &places {
        leb128(&mut data, place.len() as u64);
        data.extend_from_slice(place.as_bytes());
    }
    leb128(&mut data, count);
    data.extend_from_slice(&functions);
    let name = b"oxeon.lines";
    let mut body = Vec::new();
    leb128(&mut body, name.len() as u64);
    body.extend_from_slice(name);
    body.extend_from_slice(&data);
    wasm.push(0);
    leb128(wasm, body.len() as u64);
    wasm.extend_from_slice(&body);
}

/// `n` as an unsigned LEB128 number, as WebAssembly writes sizes.
fn leb128(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// The MIR of every function in `source`, as text (`oxeon mir`). Functions
/// that can't be lowered yet get a comment saying why.
pub fn mir(source: &str) -> Result<String, Vec<Diagnostic>> {
    let user_len = source.len();
    let text = format!("{source}\n{}", core_prelude());
    let source = text.as_str();
    let parsed = oxeon_syntax::parse(source);
    if !parsed.diagnostics.is_empty() {
        return Err(parsed
            .diagnostics
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect());
    }
    let resolution = oxeon_types::resolve(&parsed.file, source);
    let types = oxeon_types::check(&parsed.file, &resolution);
    let errors: Vec<Diagnostic> = resolution
        .diagnostics
        .iter()
        .chain(&types.diagnostics)
        .filter(|d| d.severity == Severity::Error)
        .cloned()
        .collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut cx = oxeon_mir::Context::new(&parsed.file, &resolution, &types);
    // With overflow checks, as programs are compiled by default.
    cx.overflow_checks = true;
    cx.own_len = user_len as u32;
    let mut fns = Vec::new();
    collect_fns(&parsed.file.items, "", &mut fns);
    let mut out = String::new();
    for (name, f) in fns {
        // Only the file's own functions, not the prelude's.
        if f.body.is_none() || f.sig.name.span.start as usize >= user_len {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        match oxeon_mir::build_fn(&cx, f) {
            Ok(body) => out.push_str(&body.pretty(&name, &resolution)),
            Err(reason) => out.push_str(&format!(
                "// `{name}` isn't lowered to MIR yet: it {reason}\n"
            )),
        }
    }
    Ok(out)
}

/// `impl u32 { .. }` is only for the prelude, as in Rust (E0390).
fn primitive_impls(items: &[ast::Item], own_len: usize, out: &mut Vec<Diagnostic>) {
    for item in items {
        match &item.kind {
            ast::ItemKind::Impl(i)
                if i.trait_ref.is_none() && (item.span.start as usize) < own_len =>
            {
                if let ast::TyKind::Path(p) = &i.self_ty.kind
                    && p.as_ident()
                        .is_some_and(|n| oxeon_types::is_primitive(&n.name))
                {
                    out.push(
                        Diagnostic::error(
                            "cannot define inherent `impl` for primitive types",
                            i.self_ty.span,
                        )
                        .with_note(
                            "define a trait with the methods and implement it for the type instead",
                        )
                        .with_code("E0390"),
                    );
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    primitive_impls(items, own_len, out);
                }
            }
            _ => {}
        }
    }
}

/// Functions and methods with their paths (`Type::method`, `module::f`).
fn collect_fns<'a>(items: &'a [ast::Item], prefix: &str, out: &mut Vec<(String, &'a ast::FnItem)>) {
    for item in items {
        match &item.kind {
            ast::ItemKind::Fn(f) => out.push((format!("{prefix}{}", f.sig.name.name), f)),
            ast::ItemKind::Impl(i) => {
                let ast::TyKind::Path(path) = &i.self_ty.kind else {
                    continue;
                };
                let Some(ty) = path.segments.last() else {
                    continue;
                };
                for assoc in &i.items {
                    if let ast::AssocItemKind::Fn(f) = &assoc.kind {
                        out.push((format!("{prefix}{}::{}", ty.ident.name, f.sig.name.name), f));
                    }
                }
            }
            ast::ItemKind::Mod(m) => {
                if let Some(items) = &m.items {
                    collect_fns(items, &format!("{prefix}{}::", m.name.name), out);
                }
            }
            _ => {}
        }
    }
}

/// Compiles `source`, whose first `own_len` bytes are the mod's own code.
/// The preludes (the core one, then the host's), parsed as if they came
/// at `base` in the program's text.
struct PreludeParse {
    base: usize,
    host: String,
    /// Lent out (`None`) while a compile uses them.
    items: Option<Vec<ast::Item>>,
    diagnostics: Vec<Diagnostic>,
}

/// How many placements of the preludes are kept parsed: a game's host
/// prelude doesn't change, and `base` only takes a few values.
const PRELUDE_PARSES: usize = 8;

/// The parsed preludes, most recently used last.
static PRELUDES: std::sync::Mutex<Vec<PreludeParse>> = std::sync::Mutex::new(Vec::new());

/// Where the preludes start in a program's text: past the program, at a
/// power of two, so that programs of similar sizes share one parse.
fn prelude_base(source_len: usize) -> usize {
    (source_len + 1).next_power_of_two().max(4096)
}

/// The preludes' items parsed at `base`, and their diagnostics: from the
/// cache when they're there (parsing them is most of a small program's
/// compile), to be given back with [`return_preludes`].
fn take_preludes(base: usize, host: &str) -> (Vec<ast::Item>, Vec<Diagnostic>) {
    {
        let mut cache = PRELUDES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = cache
            .iter()
            .position(|p| p.base == base && p.host == host && p.items.is_some())
        {
            let mut entry = cache.remove(i);
            let items = entry.items.take().unwrap_or_default();
            let diagnostics = entry.diagnostics.clone();
            cache.push(entry);
            return (items, diagnostics);
        }
    }
    // Spaces up to `base` put the spans where they are after the program.
    let text = format!("{}{}{host}", " ".repeat(base), core_prelude());
    let parsed = oxeon_syntax::parse(&text);
    (parsed.file.items, parsed.diagnostics)
}

/// Gives the preludes' items back to the cache after a compile.
fn return_preludes(base: usize, host: &str, items: Vec<ast::Item>, diagnostics: Vec<Diagnostic>) {
    let mut cache = PRELUDES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cache
        .iter_mut()
        .find(|p| p.base == base && p.host == host && p.items.is_none())
    {
        entry.items = Some(items);
        return;
    }
    if cache.iter().any(|p| p.base == base && p.host == host) {
        // Another compile parsed them too, and gave them back first.
        return;
    }
    if cache.len() >= PRELUDE_PARSES {
        // The least recently used one that isn't lent out.
        if let Some(i) = cache.iter().position(|p| p.items.is_some()) {
            cache.remove(i);
        } else {
            return;
        }
    }
    cache.push(PreludeParse {
        base,
        host: host.to_owned(),
        items: Some(items),
        diagnostics,
    });
}

/// Parses `source` and puts the preludes after it, then compiles that.
/// Each compiled function's line table, by its index in the module (see
/// [`oxeon_codegen::Output::lines`]).
type LineTables = Vec<(u32, Vec<(u32, Span)>)>;

fn compile_parts(
    source: &str,
    prelude: &str,
    options: &Options,
    from_loader: &dyn Fn(u32) -> bool,
) -> Result<(Compiled, LineTables), Vec<Diagnostic>> {
    let base = prelude_base(source.len());
    let (prelude_items, prelude_diagnostics) = take_preludes(base, prelude);
    let mut parsed = oxeon_syntax::parse(source);
    // `#[cfg(test)]` items only in tests, and the tests themselves.
    testing::strip(&mut parsed.file.items, source, options.test);
    let mut tests = Vec::new();
    let mut test_errors = Vec::new();
    if options.test {
        testing::collect(&parsed.file.items, source, "", &mut tests, &mut test_errors);
    }
    let own_items = parsed.file.items.len();
    let mut diagnostics = parsed.diagnostics;
    diagnostics.extend(forged_shared(&parsed.file, from_loader));
    diagnostics.extend(prelude_diagnostics.iter().cloned());
    // The program's items, then the preludes'.
    let mut items = prelude_items;
    items.splice(0..0, parsed.file.items);
    let file = ast::SourceFile {
        attrs: parsed.file.attrs,
        items,
    };
    // Resolve names only once the file parses; errors in a half-parsed file
    // would mostly be follow-on noise.
    let result = if diagnostics.is_empty() {
        let mut text = String::with_capacity(base + core_prelude().len() + prelude.len());
        text.push_str(source);
        text.push('\n');
        text.extend(std::iter::repeat_n(' ', base - source.len() - 1));
        text.push_str(core_prelude());
        text.push_str(prelude);
        let library = library_at(
            base,
            file.items.get(own_items..=own_items).unwrap_or(&[]),
            &text,
        );
        compile_file(
            &file,
            &text,
            source.len(),
            options,
            &tests,
            library.as_deref(),
        )
        .map(|(mut compiled, lines)| {
            compiled.tests = tests;
            (compiled, lines)
        })
    } else {
        Err(diagnostics
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect())
    };
    // A test that can't be one (`fn t(x: i32)`) is an error, but the rest
    // of the program is still checked: it's left out of the tests.
    let result = match (result, test_errors.is_empty()) {
        (result, true) => result,
        (Ok(_), false) => Err(test_errors),
        (Err(mut errors), false) => {
            errors.splice(0..0, test_errors);
            Err(errors)
        }
    };
    let mut items = file.items;
    items.drain(..own_items);
    return_preludes(base, prelude, items, prelude_diagnostics);
    result
}

/// The library at `base` (its module is `item`, in `text`), resolved and
/// with its signatures collected: from the cache when it's there, since
/// that's most of a small program's compile once parsing is cached.
fn library_at(base: usize, item: &[ast::Item], text: &str) -> Option<std::sync::Arc<Library>> {
    let is_library = item.first().is_some_and(|i| {
        i.attrs.iter().any(|a| {
            a.path
                .segments
                .last()
                .is_some_and(|s| s.ident.name == "oxeon_library")
        })
    });
    if !is_library {
        return None;
    }
    {
        let mut cache = LIBRARIES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = cache.iter().position(|(b, _)| *b == base) {
            let entry = cache.remove(i);
            let library = entry.1.clone();
            cache.push(entry);
            return Some(library);
        }
    }
    let names = oxeon_types::resolve_library(item, text);
    let signatures = oxeon_types::check_library(item, names.resolution());
    let parts = oxeon_mir::library_parts(item, names.resolution());
    let library = std::sync::Arc::new(Library {
        names,
        signatures,
        parts,
    });
    let mut cache = LIBRARIES.lock().unwrap_or_else(|e| e.into_inner());
    if !cache.iter().any(|(b, _)| *b == base) {
        if cache.len() >= PRELUDE_PARSES {
            cache.remove(0);
        }
        cache.push((base, library.clone()));
    }
    Some(library)
}

/// The library, resolved and with its signatures and MIR parts collected,
/// once for each place it's put.
struct Library {
    names: oxeon_types::LibraryResolution,
    /// Its signatures, and its function bodies as programs use them.
    signatures: oxeon_types::CheckedLibrary,
    /// Its structs' and enums' fields, and its closures, for MIR.
    parts: oxeon_mir::LibraryParts,
}

/// The library at each `base`, most recently used last.
type LibraryCache = Vec<(usize, std::sync::Arc<Library>)>;
static LIBRARIES: std::sync::Mutex<LibraryCache> = std::sync::Mutex::new(Vec::new());

fn compile_file(
    file: &ast::SourceFile,
    source: &str,
    own_len: usize,
    options: &Options,
    tests: &[testing::Test],
    library: Option<&Library>,
) -> Result<(Compiled, LineTables), Vec<Diagnostic>> {
    let resolution = match library {
        Some(library) => oxeon_types::resolve_on(&library.names, &file.items, source),
        None => oxeon_types::resolve(file, source),
    };
    let types = match library {
        Some(library) => {
            oxeon_types::check_on(&library.signatures, file, &resolution, Some(own_len as u32))
        }
        None => oxeon_types::check_with(file, &resolution, Some(own_len as u32)),
    };
    let mut diagnostics = resolution.diagnostics.clone();
    primitive_impls(&file.items, own_len, &mut diagnostics);
    diagnostics.extend(types.diagnostics.iter().cloned());
    diagnostics.extend(oxeon_types::features::check(
        file,
        source,
        &resolution,
        &types,
        own_len as u32,
        &options.experimental,
    ));
    // A mod reaches the game, not the operating system.
    if options.target == Target::Mod {
        diagnostics.extend(sandbox::os_uses_reaching(
            &resolution,
            &types,
            own_len,
            options.reach,
        ));
    }
    // A function added as an observer and to a schedule would lose one.
    if matches!(options.target, Target::Mod | Target::Game) {
        // Wherever `plugin` adds it: in the mod, a dependency, or a library
        // function it calls with the `App`. A plugin added twice too.
        diagnostics.extend(oxeon_codegen::plan_errors(&file.items, &resolution, &types));
    }
    // Each call of a mod or a game's module starts from fresh memory:
    // state in statics would reset.
    if matches!(options.target, Target::Mod | Target::Game) {
        diagnostics.extend(statics::refused(file, &resolution, &types, own_len));
    }
    // A game's root module is its `plugin`.
    if options.target == Target::Game {
        diagnostics.extend(game_entry(&file.items, own_len));
    }
    let (mut errors, mut warnings): (Vec<_>, Vec<_>) = diagnostics
        .into_iter()
        .partition(|d| d.severity == Severity::Error);
    // Ownership and borrowing, as in Rust: for every function that
    // type-checked, whatever the others have.
    let mut cx = match library {
        Some(library) => {
            oxeon_mir::Context::with_library(file, &resolution, &types, &library.parts)
        }
        None => oxeon_mir::Context::new(file, &resolution, &types),
    };
    cx.overflow_checks = !options.overflow_wraps;
    cx.own_len = own_len as u32;
    let failed: Vec<oxeon_diagnostics::Span> = errors.iter().map(|d| d.span).collect();
    errors.extend(oxeon_mir::borrowck_file_except(&cx, file, own_len, &failed));
    if !errors.is_empty() {
        errors.sort_by_key(|d| d.span.start);
        return Err(errors);
    }
    let output = oxeon_codegen::generate_with_options(
        &cx,
        file,
        &resolution,
        &types,
        own_len,
        oxeon_codegen::CodegenOptions {
            free_list: options.free_list,
            threads: options.threads,
            tests: tests.iter().map(|t| t.name.clone()).collect(),
            max_memory_bytes: options.max_memory_bytes,
        },
    );
    // (What the names refused above should have kept out.)
    if options.target == Target::Mod
        && let Some(refused) = sandbox::refuse_os_imports_reaching(&output.wasm, options.reach)
    {
        return Err(vec![refused]);
    }
    let mut declared = Vec::new();
    declared_types(
        &file.items,
        source,
        own_len,
        "",
        &output.layouts,
        &mut declared,
    );
    warnings.extend(output.notes);
    warnings.sort_by_key(|d| d.span.start);
    let compiled = Compiled {
        wasm: output.wasm,
        warnings,
        functions: output.functions,
        systems: output.systems,
        layouts: output.layouts,
        command_components: output.command_components,
        methods: output.methods,
        observed: output.observed,
        log_sites: output.log_sites,
        types: declared,
        tests: Vec::new(),
        shared_crates: shared_crates(&file.items[..]),
    };
    Ok((compiled, output.lines))
}

#[cfg(test)]
mod tests {
    // On wasm32, the tests run in a JavaScript engine through the
    // runtime's web backend: `wasm-bindgen-test`.
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    /// Compiles from a cached parse of the preludes give the same module
    /// as the first, whatever the program's size, host prelude or thread.
    #[test]
    fn the_parsed_preludes_are_reused() {
        let host = "pub struct Score { pub v: i32 }\n";
        let small = "pub fn f() -> i32 { let v = vec![1, 2]; v.iter().sum() }".to_owned();
        // Past 4096 bytes, the preludes go at another place.
        let big = format!("{small}\n{}", "// padding\n".repeat(600));
        let uses_host = "pub fn g(s: Score) -> i32 { s.v }".to_owned();
        let cases = [
            (small.clone(), ""),
            (big, ""),
            (small, host),
            (uses_host.clone(), host),
        ];
        let compile = |(src, prelude): &(String, &str)| {
            super::compile_with_prelude(src, prelude)
                .unwrap_or_else(|e| panic!("{e:#?}"))
                .wasm
        };
        let first: Vec<Vec<u8>> = cases.iter().map(compile).collect();
        for _ in 0..2 {
            for (case, wasm) in cases.iter().zip(&first) {
                assert!(compile(case) == *wasm);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for (case, wasm) in cases.iter().zip(&first) {
                        assert!(compile(case) == *wasm);
                    }
                });
            }
        });
    }

    #[test]
    fn lex_errors_fail_compilation() {
        assert!(super::compile("fn main() {}").is_ok());
        assert!(super::compile("fn main() { ` }").is_err());
        assert!(super::compile("fn main() { let }").is_err());
        // Name resolution errors fail compilation too.
        assert!(super::compile("enum E { A }\nfn main() { E::B; }").is_err());
        // So do type errors.
        assert!(super::compile("fn main() { let x: bool = 1; }").is_err());
    }

    #[test]
    fn option_and_result_come_with_the_language() {
        let compiled = super::compile(
            "fn half(x: i32) -> Option<i32> { if x % 2 == 0 { Some(x / 2) } else { None } }\n\
             fn quarter(x: i32) -> i32 { match half(x) { Some(h) => h / 2, None => 0 } }\n\
             fn get(x: i32) -> i32 { let r: Result<i32, bool> = Ok(x); match r { Ok(v) => v, Err(_) => 0 } }",
        );
        let compiled = compiled.expect("compiles");
        let names: Vec<&str> = compiled.functions.iter().map(|f| f.name.as_str()).collect();
        // `half` returns an enum, so it isn't callable by the host; the others are.
        assert_eq!(names, ["quarter", "get"]);
        // A method that doesn't exist is an error, as in Rust, not a
        // function that quietly doesn't compile.
        let errors = super::compile(
            "fn half(x: i32) -> Option<i32> { Some(x) }\n\
             fn quarter(x: i32) -> i32 { match half(x).and_then_half() { _ => 0 } }",
        )
        .err()
        .expect("an error");
        assert_eq!(
            errors[0].message,
            "no method named `and_then_half` found for `Option<i32>`"
        );
        let errors = super::compile("pub fn c() -> u32 { 5u32.count_onez() }")
            .err()
            .expect("an error");
        assert_eq!(
            errors[0].message,
            "no method named `count_onez` found for `u32`"
        );
        assert_eq!(
            errors[0].help,
            ["there is a method with a similar name: `count_ones`"]
        );
        assert!(
            compiled.warnings.iter().all(|w| w.span.start < 400),
            "no diagnostics point into the prelude: {:?}",
            compiled.warnings
        );
    }

    /// Runs `function` from `source` with `args` in the sandbox.
    fn run(
        source: &str,
        function: &str,
        args: &[oxeon_runtime::Value],
    ) -> Result<Vec<oxeon_runtime::Value>, String> {
        let compiled = super::compile(source)
            .map_err(|e| format!("{:?}", e.iter().map(|d| &d.message).collect::<Vec<_>>()))?;
        let runtime = oxeon_runtime::Runtime::new(Default::default()).unwrap();
        let module = runtime.load(&compiled.wasm).unwrap();
        let mut instance = runtime.instantiate(&module).unwrap();
        instance.call(function, args).map_err(|e| e.to_string())
    }

    /// In the browser, a program gets the operating system a page can
    /// give (the runtime's shim): its output, arguments and variables, the
    /// clocks, and in-memory directories, as `oxeon run` gives them. The
    /// network isn't there, and a mod gets none of it.
    #[cfg(target_arch = "wasm32")]
    #[test]
    fn programs_reach_the_browsers_operating_system() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let source = r#"use std::fs;
use std::io::Write;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
pub fn main() {
    let mut out = std::io::stdout();
    let args: Vec<String> = std::env::args().skip(1).collect();
    writeln!(out, "args {:?} home {:?}", args, std::env::var("HOME")).unwrap();
    fs::create_dir_all("data/a/b").unwrap();
    fs::write("data/a/b/n.txt", "hello").unwrap();
    fs::write("data/z.txt", "zz").unwrap();
    let text = fs::read_to_string("data/a/b/n.txt").unwrap();
    fs::rename("data/a", "data/c").unwrap();
    let mut names: Vec<String> = fs::read_dir("data")
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let len = fs::metadata("data/c/b/n.txt").unwrap().len();
    writeln!(out, "{} {:?} {} {}", text, names, len, fs::metadata("data/a").is_ok()).unwrap();
    writeln!(out, "{:?}", fs::read_to_string("data/nope.txt").map_err(|e| e.kind())).unwrap();
    writeln!(out, "{:?}", fs::write("ro/x", "y").is_err()).unwrap();
    writeln!(out, "{:?}", fs::write("elsewhere/x", "y").map_err(|e| e.kind())).unwrap();
    let t = Instant::now();
    std::thread::sleep(Duration::from_millis(20));
    let waited = t.elapsed() >= Duration::from_millis(20);
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    writeln!(out, "{} {}", waited, since > 1_700_000_000).unwrap();
    std::io::stderr().write_all(b"to stderr\n").unwrap();
}
"#;
        let compiled = super::compile(source).unwrap_or_else(|e| panic!("{e:#?}"));
        let dir = |guest: &str, write| oxeon_runtime::DirGrant {
            host: Default::default(),
            guest: guest.into(),
            write,
        };
        let grants = oxeon_runtime::OsGrants {
            args: vec!["p".into(), "x".into()],
            env: vec![("HOME".into(), "/home/test".into())],
            clock: true,
            dirs: vec![dir("data", true), dir("ro", false)],
            ..Default::default()
        };
        let runtime = oxeon_runtime::Runtime::new(Default::default()).unwrap();
        let module = runtime.load_program(&compiled.wasm, &grants).unwrap();
        let mut instance = runtime.instantiate_program(&module, &grants).unwrap();
        let out = Rc::new(RefCell::new(Vec::new()));
        let sink = out.clone();
        instance.set_output_sink(Some(Box::new(move |fd, bytes| {
            sink.borrow_mut()
                .push((fd, String::from_utf8_lossy(bytes).into_owned()));
        })));
        instance.call("main", &[]).unwrap();
        let text = |fd| {
            out.borrow()
                .iter()
                .filter(|(f, _)| *f == fd)
                .map(|(_, t)| t.as_str())
                .collect::<String>()
        };
        assert_eq!(
            text(1),
            "args [\"x\"] home Ok(\"/home/test\")\n\
             hello [\"c\", \"z.txt\"] 5 false\n\
             Err(NotFound)\n\
             true\n\
             Err(PermissionDenied)\n\
             true true\n"
        );
        assert_eq!(text(2), "to stderr\n");

        // A mod can't reach the operating system, and the browser has no
        // sockets to give a program.
        let refused = |r: Result<oxeon_runtime::LoadedModule, oxeon_runtime::RuntimeError>| {
            r.err().expect("refused").to_string()
        };
        assert!(
            refused(runtime.load(&compiled.wasm)).contains("the mod uses the operating system")
        );
        let net = super::compile(
            "pub fn main() { let _ = std::net::TcpStream::connect(\"example.com:80\"); }",
        )
        .unwrap();
        let grants = oxeon_runtime::OsGrants {
            connect: vec!["example.com:80".into()],
            ..Default::default()
        };
        let message = refused(runtime.load_program(&net.wasm, &grants));
        assert!(
            message.contains("`std::net`") && message.contains("`oxeon run`"),
            "{message}"
        );
    }

    /// `std::panic::catch_unwind` catches a panic in the program itself:
    /// the call goes on, with what the closure did before panicking kept.
    /// Running out of fuel isn't a panic, and isn't caught.
    /// `std::panic::set_hook`: the hook is given each panic (its message
    /// and location), caught or not, and the host doesn't show it then;
    /// `take_hook` takes it back, and the host shows panics again. As
    /// rustc's build prints (natively, and in the browser's engine).
    #[test]
    fn panic_hooks_show_panics() {
        let source = r#"use std::panic;
fn risky(n: i32) -> i32 {
    if n > 2 {
        panic!("too big: {}", n);
    }
    n * 10
}
pub fn main() {
    panic::set_hook(Box::new(|info| {
        let loc = info.location().unwrap();
        println!("hook: {:?} at line {}", info.payload_as_str(), loc.line());
    }));
    let r = panic::catch_unwind(|| risky(5));
    println!("caught {:?}", r.is_err());
    let r = panic::catch_unwind(|| risky(1));
    println!("ok {:?}", r.ok());
    let old = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        println!("wrapped {}", info.payload().downcast_ref::<String>().map(|s| s.len()).unwrap_or(0));
        old(info);
    }));
    let _ = panic::catch_unwind(|| risky(7));
    let _ = panic::take_hook();
    let _ = panic::take_hook();
    println!("done");
    risky(9);
}
"#;
        let compiled = super::compile(source).unwrap_or_else(|e| panic!("{e:#?}"));
        let runtime = oxeon_runtime::Runtime::new(Default::default()).unwrap();
        let module = runtime.load(&compiled.wasm).unwrap();
        let mut instance = runtime.instantiate(&module).unwrap();
        // `risky(9)` at the end isn't caught, and no hook is set then.
        assert!(instance.call("main", &[]).is_err());
        let calls = instance.take_host_calls();
        let printed: String = calls
            .iter()
            .filter_map(|c| match c {
                oxeon_runtime::HostCall::Log { site, args } => Some(super::format::render(
                    &compiled.log_sites[*site as usize].pieces,
                    args,
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            printed,
            "hook: Some(\"too big: 5\") at line 4\ncaught true\nok Some(10)\nwrapped 10\n\
             hook: Some(\"too big: 7\") at line 4\ndone\n"
        );
        assert!(!oxeon_runtime::HostCall::panic_hooked(&calls));
        let (site, args) = oxeon_runtime::HostCall::panic_in(&calls).expect("the last panic");
        assert_eq!(
            super::format::render(&compiled.log_sites[site as usize].pieces, args),
            "panicked at 4:9: too big: 9"
        );
        // With a hook, an uncaught panic is the hook's to show.
        let hooked = "pub fn main() { std::panic::set_hook(Box::new(|info| { println!(\"{}\", info); })); panic!(\"boom\"); }";
        let compiled = super::compile(hooked).unwrap();
        let module = runtime.load(&compiled.wasm).unwrap();
        let mut instance = runtime.instantiate(&module).unwrap();
        assert!(instance.call("main", &[]).is_err());
        let calls = instance.take_host_calls();
        assert!(oxeon_runtime::HostCall::panic_hooked(&calls));
        let shown = calls.iter().find_map(|c| match c {
            oxeon_runtime::HostCall::Log { site, args } => Some(super::format::render(
                &compiled.log_sites[*site as usize].pieces,
                args,
            )),
            _ => None,
        });
        assert_eq!(shown.as_deref(), Some("panicked at 1:83:\nboom\n"));
    }

    #[test]
    fn panics_are_caught_in_the_program() {
        use oxeon_runtime::Value::I32;
        let src = "use std::panic::{self, AssertUnwindSafe};\n\
                   fn risky(n: i32) -> i32 { if n > 2 { panic!(\"too big: {}\", n); } n * 10 }\n\
                   fn caught(n: i32) -> i32 { match panic::catch_unwind(|| risky(n)) { Ok(v) => v, Err(_) => -1 } }\n\
                   fn divides(d: i32) -> i32 { panic::catch_unwind(|| 10 / d).unwrap_or(-2) }\n\
                   fn nested(n: i32) -> i32 { panic::catch_unwind(|| caught(n) + risky(n)).unwrap_or(-3) }\n\
                   fn kept(n: i32) -> i32 {\n\
                       let mut count = 0;\n\
                       let r = panic::catch_unwind(AssertUnwindSafe(|| { count += 5; risky(n) }));\n\
                       count + if r.is_err() { 100 } else { 0 }\n\
                   }\n\
                   fn pair(n: i32) -> i32 {\n\
                       let v = vec![1, 2, 3];\n\
                       match panic::catch_unwind(|| (v[n as usize], v.len())) { Ok((a, b)) => a + b as i32, Err(_) => -4 }\n\
                   }\n\
                   fn resumed(n: i32) -> i32 { match panic::catch_unwind(|| risky(n)) { Ok(v) => v, Err(p) => panic::resume_unwind(p) } }\n\
                   fn forever(n: i32) -> i32 { panic::catch_unwind(|| { let mut i = n; loop { i += 1; } }).unwrap_or(0) }";
        assert_eq!(run(src, "caught", &[I32(1)]).unwrap(), [I32(10)]);
        assert_eq!(run(src, "caught", &[I32(5)]).unwrap(), [I32(-1)]);
        assert_eq!(run(src, "divides", &[I32(0)]).unwrap(), [I32(-2)]);
        assert_eq!(run(src, "divides", &[I32(5)]).unwrap(), [I32(2)]);
        assert_eq!(run(src, "nested", &[I32(5)]).unwrap(), [I32(-3)]);
        assert_eq!(run(src, "nested", &[I32(1)]).unwrap(), [I32(20)]);
        assert_eq!(run(src, "kept", &[I32(5)]).unwrap(), [I32(105)]);
        assert_eq!(run(src, "kept", &[I32(1)]).unwrap(), [I32(5)]);
        assert_eq!(run(src, "pair", &[I32(1)]).unwrap(), [I32(5)]);
        assert_eq!(run(src, "pair", &[I32(9)]).unwrap(), [I32(-4)]);
        assert_eq!(run(src, "resumed", &[I32(1)]).unwrap(), [I32(10)]);
        assert!(run(src, "resumed", &[I32(5)]).is_err());
        let forever = run(src, "forever", &[I32(0)]).unwrap_err();
        assert!(forever.contains("fuel"), "{forever}");
        // `exit` ends the program; `catch_unwind` doesn't catch it.
        let exits =
            "fn main() -> i32 { std::panic::catch_unwind(|| std::process::exit(3)).unwrap_or(1) }";
        assert_eq!(
            run(exits, "main", &[]).unwrap_err(),
            "the program exited with status 3"
        );
    }

    #[test]
    fn option_and_result_methods() {
        use oxeon_runtime::Value::I32;
        let src = "fn half(x: i32) -> Option<i32> { if x % 2 == 0 { Some(x / 2) } else { None } }\n\
                   fn parse(x: i32) -> Result<i32, u8> { half(x).ok_or(3) }\n\
                   fn halves(x: i32) -> i32 { half(x).unwrap_or(-1) + if half(x).is_some() { 1000 } else { 0 } }\n\
                   fn code(x: i32) -> i32 { match parse(x).err() { Some(e) => e as i32, None => parse(x).unwrap() } }\n\
                   fn checked(x: i32) -> i32 { if parse(x).is_ok() && !half(x).is_none() { parse(x).ok().unwrap() } else { -9 } }\n\
                   fn must(x: i32) -> i32 { half(x).unwrap() }";
        assert_eq!(run(src, "halves", &[I32(8)]).unwrap(), [I32(1004)]);
        assert_eq!(run(src, "halves", &[I32(7)]).unwrap(), [I32(-1)]);
        assert_eq!(run(src, "code", &[I32(8)]).unwrap(), [I32(4)]);
        assert_eq!(run(src, "code", &[I32(7)]).unwrap(), [I32(3)]);
        assert_eq!(run(src, "checked", &[I32(10)]).unwrap(), [I32(5)]);
        assert_eq!(run(src, "checked", &[I32(9)]).unwrap(), [I32(-9)]);
        assert_eq!(run(src, "must", &[I32(6)]).unwrap(), [I32(3)]);
        // `unwrap` on `None` stops the mod instead of returning garbage.
        assert!(run(src, "must", &[I32(5)]).is_err());
    }

    #[test]
    fn closures() {
        use oxeon_runtime::Value::I32;
        let src = "fn half(x: i32) -> Option<i32> { if x % 2 == 0 { Some(x / 2) } else { None } }\n\
                   fn apply<T, U, F: FnOnce(T) -> U>(v: T, f: F) -> U { f(v) }\n\
                   fn twice<F: Fn(i32) -> i32>(f: F, x: i32) -> i32 { f(f(x)) }\n\
                   fn scaled(x: i32, k: i32) -> i32 { half(x).map(|h| h * k).unwrap_or(-1) }\n\
                   fn chained(x: i32) -> i32 { half(x).and_then(|h| half(h)).map_or(0, |q| q + 100) }\n\
                   fn lazily(x: i32, d: i32) -> i32 { half(x).unwrap_or_else(|| d * 10) }\n\
                   fn checks(x: i32, min: i32) -> i32 { if half(x).is_some_and(|h| h >= min) { 1 } else { 0 } }\n\
                   fn direct(a: i32, b: i32) -> i32 { let add = |x: i32, y: i32| x + y + b; add(a, 1) }\n\
                   fn nested(x: i32, k: i32) -> i32 { twice(|v| apply(v, |w| w * k), x) }\n\
                   fn results(x: i32) -> i32 {\n\
                       let r: Result<i32, i32> = if x > 0 { Ok(x) } else { Err(x) };\n\
                       r.map(|v| v * 2).map_err(|e| e - 1).and_then(|v| Ok(v + 1)).unwrap_or_else(|e| e * 100)\n\
                   }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args).unwrap();
        assert_eq!(call("scaled", &[I32(8), I32(3)]), [I32(12)]);
        assert_eq!(call("scaled", &[I32(7), I32(3)]), [I32(-1)]);
        assert_eq!(call("chained", &[I32(8)]), [I32(102)]);
        assert_eq!(call("chained", &[I32(6)]), [I32(0)]);
        assert_eq!(call("lazily", &[I32(7), I32(4)]), [I32(40)]);
        assert_eq!(call("lazily", &[I32(6), I32(4)]), [I32(3)]);
        assert_eq!(call("checks", &[I32(10), I32(5)]), [I32(1)]);
        assert_eq!(call("checks", &[I32(8), I32(5)]), [I32(0)]);
        assert_eq!(call("direct", &[I32(2), I32(10)]), [I32(13)]);
        assert_eq!(call("nested", &[I32(3), I32(2)]), [I32(12)]);
        assert_eq!(call("results", &[I32(5)]), [I32(11)]);
        assert_eq!(call("results", &[I32(-2)]), [I32(-300)]);
    }

    #[test]
    fn closures_capture_by_reference() {
        use oxeon_runtime::Value::I32;
        let src = "fn count(n: i32) -> i32 {\n\
                       let mut total = 0;\n\
                       let mut add = |x: i32| total += x;\n\
                       add(n);\n\
                       add(1);\n\
                       total\n\
                   }\n\
                   fn seen(n: i32) -> i32 { let base = n * 2; let f = |x: i32| x + base; f(1) + base }\n\
                   fn moved(n: i32) -> i32 { let mut k = n; let f = move |x: i32| x + k; k = 100; f(1) + k }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args).unwrap();
        // The closure changes the variable itself, not a copy.
        assert_eq!(call("count", &[I32(5)]), [I32(6)]);
        assert_eq!(call("seen", &[I32(3)]), [I32(7 + 6)]);
        // `move` copies: changing `k` afterwards doesn't affect the closure.
        assert_eq!(call("moved", &[I32(3)]), [I32(4 + 100)]);
    }

    #[test]
    fn traits() {
        use oxeon_runtime::Value::I32;
        let src = "trait Shape {\n\
                       fn area(&self) -> i32;\n\
                       fn twice(&self) -> i32 { self.area() * 2 }\n\
                       fn named(&self) -> i32 { 0 }\n\
                   }\n\
                   trait Scale { fn scale(self, k: i32) -> Self; }\n\
                   struct Square { s: i32 }\n\
                   struct Rect { w: i32, h: i32 }\n\
                   impl Shape for Square {\n\
                       fn area(&self) -> i32 { self.s * self.s }\n\
                       fn named(&self) -> i32 { 1 }\n\
                   }\n\
                   impl Shape for Rect { fn area(&self) -> i32 { self.w * self.h } }\n\
                   impl Scale for Square { fn scale(self, k: i32) -> Square { Square { s: self.s * k } } }\n\
                   fn total<T: Shape>(a: &T, b: &T) -> i32 { a.area() + b.twice() }\n\
                   fn sum_both<A: Shape, B: Shape>(a: A, b: B) -> i32 {\n\
                       a.area() + b.area() + a.named() * 1000 + b.named() * 100\n\
                   }\n\
                   fn grow<T: Scale + Shape>(x: T) -> i32 { x.scale(3).area() }\n\
                   fn squares(n: i32) -> i32 { let s = Square { s: n }; total(&s, &s) }\n\
                   fn rects(w: i32, h: i32) -> i32 { let r = Rect { w, h }; r.twice() + r.named() }\n\
                   fn mixed(n: i32) -> i32 { sum_both(Square { s: n }, Rect { w: n, h: 2 }) }\n\
                   fn grown(n: i32) -> i32 { grow(Square { s: n }) }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args).unwrap();
        // 9 + 2 * 9
        assert_eq!(call("squares", &[I32(3)]), [I32(27)]);
        // The default `twice` and `named` for `Rect`.
        assert_eq!(call("rects", &[I32(2), I32(5)]), [I32(20)]);
        // `Square` overrides `named`; `Rect` uses the default.
        assert_eq!(call("mixed", &[I32(4)]), [I32(16 + 8 + 1000)]);
        // `scale` returns `Self`.
        assert_eq!(call("grown", &[I32(2)]), [I32(36)]);
    }

    #[test]
    fn missing_impls_are_errors() {
        let errors = super::compile(
            "trait Shape { fn area(&self) -> i32; }\n\
             struct Blob;\n\
             fn area_of<T: Shape>(x: &T) -> i32 { x.area() }\n\
             fn f() -> i32 { area_of(&Blob) }",
        )
        .err()
        .expect("an error");
        assert_eq!(
            errors[0].message,
            "the trait `Shape` isn't implemented for `Blob`"
        );
    }

    #[test]
    fn dyn_traits() {
        use oxeon_runtime::Value::I32;
        let src = "trait Shape {\n\
                       fn area(&self) -> i32;\n\
                       fn twice(&self) -> i32 { self.area() * 2 }\n\
                       fn scaled(&self, k: i32) -> i32 { self.area() * k }\n\
                   }\n\
                   struct Square { s: i32 }\n\
                   struct Rect { w: i32, h: i32 }\n\
                   impl Shape for Square { fn area(&self) -> i32 { self.s * self.s } }\n\
                   impl Shape for Rect {\n\
                       fn area(&self) -> i32 { self.w * self.h }\n\
                       fn twice(&self) -> i32 { 7 }\n\
                   }\n\
                   fn describe(s: &dyn Shape, k: i32) -> i32 { s.area() + s.twice() * 10 + s.scaled(k) * 1000 }\n\
                   fn total(a: &dyn Shape, b: &dyn Shape) -> i32 { a.area() + b.area() }\n\
                   fn squares(n: i32) -> i32 { let sq = Square { s: n }; describe(&sq, 2) }\n\
                   fn rects(n: i32) -> i32 { let r = Rect { w: n, h: 3 }; let s: &dyn Shape = &r; describe(s, 3) }\n\
                   fn both(n: i32) -> i32 { let a = Square { s: n }; let b = Rect { w: 1, h: n }; total(&a, &b) }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args).unwrap();
        // area 9, the default `twice` 18, the default `scaled` 18.
        assert_eq!(call("squares", &[I32(3)]), [I32(9 + 180 + 18000)]);
        // area 6, `Rect`'s own `twice` 7, `scaled` 18.
        assert_eq!(call("rects", &[I32(2)]), [I32(6 + 70 + 18000)]);
        // Two different types behind `&dyn Shape` in one call.
        assert_eq!(call("both", &[I32(3)]), [I32(9 + 3)]);
    }

    /// A method that takes `self` isn't called through a `dyn` (Rust's
    /// `where Self: Sized`): the trait can still be one.
    #[test]
    fn dyn_with_methods_that_take_self() {
        let compiled = super::compile(
            "trait Grow { fn grow(self) -> i32; }\n\
             struct Seed { n: i32 }\n\
             impl Grow for Seed { fn grow(self) -> i32 { self.n } }\n\
             fn sprout(_g: &dyn Grow) -> i32 { 0 }\n\
             fn plant(n: i32) -> i32 { sprout(&Seed { n }) }",
        )
        .unwrap();
        let notes: Vec<&str> = compiled
            .warnings
            .iter()
            .map(|w| w.message.as_str())
            .collect();
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn borrow_errors_fail_compilation() {
        let errors = super::compile(
            "struct P { x: i32 }\n\
             fn take(p: P) -> i32 { p.x }\n\
             fn twice() -> i32 { let p = P { x: 1 }; take(p) + take(p) }",
        )
        .err()
        .expect("an error");
        assert_eq!(errors[0].message, "use of moved value `p`");
        assert_eq!(errors[0].labels[0].message, "value moved here");
    }

    #[test]
    fn vectors() {
        use oxeon_runtime::Value::I32;
        let src = "struct Point { x: i32, y: i32 }\n\
                   trait Shape { fn area(&self) -> i32; }\n\
                   struct Square { s: i32 }\n\
                   struct Rect { w: i32, h: i32 }\n\
                   impl Shape for Square { fn area(&self) -> i32 { self.s * self.s } }\n\
                   impl Shape for Rect { fn area(&self) -> i32 { self.w * self.h } }\n\
                   fn sum_to(n: i32) -> i32 {\n\
                       let mut v = Vec::new();\n\
                       let mut i = 1;\n\
                       while i <= n { v.push(i); i += 1; }\n\
                       let mut total = 0;\n\
                       for x in &v { total += *x; }\n\
                       total * 1000 + v.len() as i32\n\
                   }\n\
                   fn edit(n: i32) -> i32 {\n\
                       let mut v: Vec<Point> = Vec::new();\n\
                       let mut i = 0;\n\
                       while i < n { v.push(Point { x: i, y: i * 10 }); i += 1; }\n\
                       for p in &mut v { p.x += 1; }\n\
                       v[0].y = 7;\n\
                       let last = v.pop().unwrap();\n\
                       v[0].x + v[0].y + last.x * 100 + last.y * 10000 + v.len() as i32 * 1000000\n\
                   }\n\
                   fn shapes(n: i32) -> i32 {\n\
                       let a = Square { s: n };\n\
                       let b = Rect { w: n, h: 2 };\n\
                       let mut list: Vec<&dyn Shape> = Vec::new();\n\
                       list.push(&a);\n\
                       list.push(&b);\n\
                       let mut total = 0;\n\
                       for s in &list { total += s.area(); }\n\
                       total\n\
                   }\n\
                   fn out_of_range(n: i32) -> i32 { let mut v = Vec::new(); v.push(n); v[3] }\n\
                   fn options(n: i32) -> i32 {\n\
                       let mut v = Vec::new();\n\
                       v.push(n);\n\
                       let a = match v.get(0) { Some(x) => *x, None => -1 };\n\
                       let b = match v.get(5) { Some(x) => *x, None => -1 };\n\
                       a * 10 + b + if v.is_empty() { 1000 } else { 0 }\n\
                   }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args);
        // Growing past the first capacity (4) copies the elements.
        assert_eq!(call("sum_to", &[I32(10)]).unwrap(), [I32(55 * 1000 + 10)]);
        // Elements changed through `&mut`, by index, and popped by value.
        assert_eq!(
            call("edit", &[I32(3)]).unwrap(),
            [I32(1 + 7 + 3 * 100 + 20 * 10000 + 2 * 1000000)]
        );
        // A list of trait objects.
        assert_eq!(call("shapes", &[I32(3)]).unwrap(), [I32(9 + 6)]);
        // Indexing past the end traps instead of reading garbage.
        assert!(call("out_of_range", &[I32(1)]).is_err());
        assert_eq!(call("options", &[I32(4)]).unwrap(), [I32(40 - 1)]);
    }

    #[test]
    fn primitive_methods_match_rust() {
        use oxeon_runtime::Value::{F32, F64, I32, I64};
        let src = "fn ones(x: i32) -> i32 { x.count_ones() as i32 }\n\
                   fn byte(x: i32) -> i32 { let b = x as i8; (b.count_ones() + b.leading_zeros() * 100 + b.trailing_zeros() * 10000) as i32 }\n\
                   fn rot(x: i32, n: i32) -> i32 { (x as u8).rotate_left(n as u32) as i32 * 100000 + (x as u32).rotate_right(n as u32) as i32 }\n\
                   fn wide(x: i64) -> i64 { ((x as u64).count_ones() + (x as u64).leading_zeros() * 100) as i64 + (x as u64).rotate_left(3) as i64 }\n\
                   fn power(x: i32, e: i32) -> i32 { x.pow(e as u32) + x.abs() * 1000 + x.min(e) * 100000 }\n\
                   fn limits() -> i64 { u64::MAX.count_ones() as i64 + i8::MIN.trailing_zeros() as i64 * 100 }\n\
                   fn round(x: f32) -> f32 { x.round() }\n\
                   fn even(x: f32) -> f32 { x.round_ties_even() }\n\
                   fn root(x: f64) -> f64 { x.sqrt() + x.floor() * 1000.0 }\n\
                   fn least(a: f32, b: f32) -> f32 { a.min(b) }\n\
                   fn most(a: f64, b: f64) -> f64 { a.max(b) }\n\
                   fn bits(x: f32) -> i64 { x.to_bits() as i64 }\n\
                   fn unbits(x: i64) -> f64 { f64::from_bits(x as u64) }\n\
                   fn kind(x: f32) -> i32 { x.is_nan() as i32 + x.is_finite() as i32 * 10 + x.is_infinite() as i32 * 100 + x.is_sign_negative() as i32 * 1000 }\n\
                   fn powi(x: f64, n: i32) -> f64 { x.powi(n) }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args).unwrap();
        for x in [0, 1, -1, 0x7F, i32::MIN, 0x1234_5678] {
            assert_eq!(call("ones", &[I32(x)]), [I32(x.count_ones() as i32)], "{x}");
            let b = x as i8;
            let expected = b.count_ones() + b.leading_zeros() * 100 + b.trailing_zeros() * 10000;
            assert_eq!(call("byte", &[I32(x)]), [I32(expected as i32)], "{x}");
            for n in [0, 1, 7, 8, 9, 31, 33] {
                let expected =
                    (x as u8).rotate_left(n) as i32 * 100000 + (x as u32).rotate_right(n) as i32;
                assert_eq!(
                    call("rot", &[I32(x), I32(n as i32)]),
                    [I32(expected)],
                    "{x} {n}"
                );
            }
        }
        for x in [0i64, 1, -1, 1 << 40, i64::MIN] {
            let u = x as u64;
            let expected =
                (u.count_ones() + u.leading_zeros() * 100) as i64 + u.rotate_left(3) as i64;
            assert_eq!(call("wide", &[I64(x)]), [I64(expected)], "{x}");
        }
        assert_eq!(
            call("power", &[I32(-3), I32(5)]),
            [I32((-3i32).pow(5) + 3000 - 300000)]
        );
        assert_eq!(call("limits", &[]), [I64(64 + 700)]);
        for x in [
            2.5f32,
            -2.5,
            0.5,
            -0.5,
            1.4999999,
            3.5,
            -0.0,
            8388609.0,
            f32::INFINITY,
        ] {
            assert_eq!(call("round", &[F32(x)]), [F32(x.round())], "{x}");
            assert_eq!(call("even", &[F32(x)]), [F32(x.round_ties_even())], "{x}");
        }
        assert_eq!(call("root", &[F64(2.0)]), [F64(2f64.sqrt() + 2000.0)]);
        // Rust's `min`/`max` ignore a NaN argument; WebAssembly's return NaN.
        assert_eq!(call("least", &[F32(f32::NAN), F32(3.0)]), [F32(3.0)]);
        assert_eq!(call("least", &[F32(3.0), F32(f32::NAN)]), [F32(3.0)]);
        assert_eq!(call("least", &[F32(-1.0), F32(2.0)]), [F32(-1.0)]);
        assert_eq!(call("most", &[F64(f64::NAN), F64(-7.0)]), [F64(-7.0)]);
        assert_eq!(call("bits", &[F32(1.5)]), [I64(1.5f32.to_bits() as i64)]);
        assert_eq!(
            call("unbits", &[I64(std::f64::consts::PI.to_bits() as i64)]),
            [F64(std::f64::consts::PI)]
        );
        for x in [f32::NAN, 1.0, f32::INFINITY, f32::NEG_INFINITY, -0.0] {
            let expected = x.is_nan() as i32
                + x.is_finite() as i32 * 10
                + x.is_infinite() as i32 * 100
                + x.is_sign_negative() as i32 * 1000;
            assert_eq!(call("kind", &[F32(x)]), [I32(expected)], "{x}");
        }
        assert_eq!(call("powi", &[F64(2.0), I32(10)]), [F64(1024.0)]);
        assert_eq!(call("powi", &[F64(2.0), I32(-2)]), [F64(0.25)]);
    }

    #[test]
    fn prelude_functions_are_compiled_on_demand_and_not_exported() {
        let compiled = super::compile("fn f(x: u32) -> u32 { x.count_ones() }").unwrap();
        let names: Vec<&str> = compiled.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["f"]);
        // `f` and `u32::count_ones`, not the prelude's other few hundred.
        let module = wasmparser::Parser::new(0)
            .parse_all(&compiled.wasm)
            .find_map(|p| match p.unwrap() {
                wasmparser::Payload::FunctionSection(s) => Some(s.count()),
                _ => None,
            })
            .unwrap();
        assert_eq!(module, 2);
    }

    /// Only functions that may panic register a cleanup for unwinding: a
    /// module where nothing that holds a value to drop can panic has no
    /// cleanups, nor the function that runs them.
    #[test]
    fn only_functions_that_may_panic_register_cleanups() {
        let unwinder = |src: &str| {
            let compiled = super::compile(src).unwrap();
            wasmparser::Parser::new(0)
                .parse_all(&compiled.wasm)
                .filter_map(|p| match p.unwrap() {
                    wasmparser::Payload::ExportSection(s) => Some(s),
                    _ => None,
                })
                .flatten()
                .any(|e| e.unwrap().name == "oxeon_unwind_run")
        };
        let holds =
            "fn f(n: u32) -> usize { let s = String::with_capacity(n as usize); s.capacity() }";
        assert!(!unwinder(holds));
        let panics =
            "fn f(v: Vec<u32>, i: usize) -> u32 { let s = String::new(); v[i] + s.len() as u32 }";
        assert!(unwinder(panics));
    }

    /// A test that can't be one is an error, and the rest is still checked:
    /// its other errors are reported with it.
    #[test]
    fn a_bad_test_doesnt_hide_the_other_errors() {
        let options = super::Options {
            test: true,
            ..Default::default()
        };
        let errors: Vec<String> = super::compile_with_options(
            "fn f() { let s: String = 1; }\n#[test]\nfn t(x: i32) {}\n",
            "",
            &options,
        )
        .err()
        .expect("errors")
        .into_iter()
        .map(|d| d.message)
        .collect();
        assert_eq!(
            errors,
            [
                "functions used as tests can't have any arguments",
                "mismatched types: expected `String`, found `{integer}`"
            ]
        );
    }

    /// Mods only borrow-check their own code, so the prelude is checked here.
    #[test]
    fn the_prelude_type_checks_and_borrow_checks() {
        let text = format!("{}{}", super::core_prelude(), super::bevy_prelude());
        let parsed = oxeon_syntax::parse(&text);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let res = oxeon_types::resolve(&parsed.file, &text);
        let types = oxeon_types::check(&parsed.file, &res);
        let errors: Vec<_> = res
            .diagnostics
            .iter()
            .chain(&types.diagnostics)
            .filter(|d| d.severity == super::Severity::Error)
            .map(|d| d.render_plain("prelude", &text))
            .collect();
        assert!(errors.is_empty(), "{errors:#?}");
        let cx = oxeon_mir::Context::new(&parsed.file, &res, &types);
        let borrow: Vec<_> = oxeon_mir::borrowck_file(&cx, &parsed.file, text.len())
            .iter()
            .map(|d| d.render_plain("prelude", &text))
            .collect();
        assert!(borrow.is_empty(), "{borrow:#?}");
    }

    #[test]
    fn mods_cannot_add_methods_to_primitives() {
        let errors = super::compile("impl u32 { fn twice(self) -> u32 { self * 2 } }")
            .err()
            .expect("an error");
        assert_eq!(
            errors[0].message,
            "cannot define inherent `impl` for primitive types"
        );
    }

    #[test]
    fn boxes() {
        use oxeon_runtime::Value::I32;
        let src = "trait Shape { fn area(&self) -> i32; fn grow(&mut self, by: i32); }\n\
                   struct Square { s: i32 }\n\
                   struct Rect { w: i32, h: i32 }\n\
                   impl Shape for Square { fn area(&self) -> i32 { self.s * self.s } fn grow(&mut self, by: i32) { self.s += by; } }\n\
                   impl Shape for Rect { fn area(&self) -> i32 { self.w * self.h } fn grow(&mut self, by: i32) { self.w += by; } }\n\
                   struct P { x: i32, y: i32 }\n\
                   fn values(n: i32) -> i32 {\n\
                       let mut b = Box::new(n);\n\
                       *b += 1;\n\
                       let mut p = Box::new(P { x: 1, y: 2 });\n\
                       p.y = 10;\n\
                       let nested = Box::new(Box::new(100));\n\
                       *b + p.x + p.y + **nested\n\
                   }\n\
                   fn moved_out() -> i32 { let b = Box::new(P { x: 3, y: 4 }); let p = *b; p.x * p.y }\n\
                   fn thin(n: i32) -> i32 { let mut b = Box::new(Square { s: n }); b.grow(1); b.area() }\n\
                   fn one(n: i32) -> i32 { let mut b: Box<dyn Shape> = Box::new(Rect { w: n, h: 2 }); b.grow(1); b.area() }\n\
                   fn make(kind: i32, n: i32) -> Box<dyn Shape> {\n\
                       match kind { 0 => Box::new(Square { s: n }), _ => Box::new(Rect { w: n, h: n + 1 }) }\n\
                   }\n\
                   fn pick(square: i32, n: i32) -> i32 {\n\
                       let s: Box<dyn Shape> = if square == 1 { Box::new(Square { s: n }) } else { Box::new(Rect { w: n, h: 1 }) };\n\
                       s.area()\n\
                   }\n\
                   fn area_of(s: Box<dyn Shape>) -> i32 { s.area() }\n\
                   fn list(n: i32) -> i32 {\n\
                       let mut v: Vec<Box<dyn Shape>> = Vec::new();\n\
                       v.push(make(0, n));\n\
                       v.push(make(1, n));\n\
                       v.push(Box::new(Square { s: 1 }));\n\
                       for s in &mut v { s.grow(1); }\n\
                       let mut total = 0;\n\
                       for s in &v { total += s.area(); }\n\
                       total * 1000 + area_of(Box::new(Rect { w: 2, h: 3 }))\n\
                   }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args).unwrap();
        assert_eq!(call("values", &[I32(5)]), [I32(6 + 1 + 10 + 100)]);
        assert_eq!(call("moved_out", &[]), [I32(12)]);
        assert_eq!(call("thin", &[I32(3)]), [I32(16)]);
        assert_eq!(call("one", &[I32(4)]), [I32(10)]);
        assert_eq!(call("pick", &[I32(1), I32(3)]), [I32(9)]);
        assert_eq!(call("pick", &[I32(0), I32(3)]), [I32(3)]);
        // Square 2, Rect 2x3 and Square 1, each grown by 1: Square 3,
        // Rect 3x3 and Square 2.
        assert_eq!(call("list", &[I32(2)]), [I32((9 + 9 + 4) * 1000 + 6)]);
    }

    #[test]
    fn boxes_are_borrow_checked() {
        let errors = |body: &str| {
            super::compile(&format!("struct P {{ x: i32 }}\nfn f() {{ {body} }}"))
                .err()
                .map(|e| e.into_iter().map(|d| d.message).collect::<Vec<_>>())
                .unwrap_or_default()
        };
        assert_eq!(
            errors("let b = Box::new(1); let c = b; let d = b;"),
            ["use of moved value `b`"]
        );
        assert_eq!(
            errors("let mut b = Box::new(1); let r = &*b; let c = b; let x = *r;"),
            ["cannot move out of `*b` because it is borrowed"]
        );
        assert_eq!(
            errors("let mut b = Box::new(1); let r = &mut *b; let x = *b; *r = 2;"),
            ["cannot use `*b` because it was mutably borrowed"]
        );
        assert_eq!(
            errors("let b = Box::new(1); *b = 2;"),
            ["cannot assign to `*b`, as `b` isn't declared `mut`"]
        );
        // Moving the value out of a box moves the box, as in Rust.
        assert_eq!(
            errors("let b = Box::new(P { x: 1 }); let p = *b; let q = p;"),
            Vec::<String>::new()
        );
        assert_eq!(
            errors("let b = Box::new(P { x: 1 }); let p = *b; let q = b;"),
            ["use of moved value `*b`"]
        );
    }

    #[test]
    fn runaway_loops_and_recursion_run_out_of_fuel() {
        let src = "fn spin() -> i32 { let mut i = 0; loop { i += 1; } }\n\
                   fn deep(n: i32) -> i32 { if n == 0 { 0 } else { deep(n - 1) + 1 } }\n\
                   fn fine() -> i32 { let mut t = 0; let mut i = 0; while i < 1000 { t += i; i += 1; } t }";
        let err = run(src, "spin", &[]).unwrap_err();
        assert!(err.contains("ran out of fuel"), "{err}");
        assert_eq!(
            run(src, "fine", &[]).unwrap(),
            [oxeon_runtime::Value::I32(499500)]
        );
        assert_eq!(
            run(src, "deep", &[oxeon_runtime::Value::I32(100)]).unwrap(),
            [oxeon_runtime::Value::I32(100)]
        );
    }

    #[test]
    fn operators_on_your_own_types() {
        use oxeon_runtime::Value::F32;
        let src = "use std::ops::Add;\n\
                   #[derive(Clone, Copy)] struct V { x: f32, y: f32 }\n\
                   impl Add for V { type Output = V; fn add(self, o: V) -> V { V { x: self.x + o.x, y: self.y + o.y } } }\n\
                   impl Sub for V { type Output = Self; fn sub(self, o: V) -> Self::Output { V { x: self.x - o.x, y: self.y - o.y } } }\n\
                   impl Mul<f32> for V { type Output = V; fn mul(self, k: f32) -> V { V { x: self.x * k, y: self.y * k } } }\n\
                   impl Mul<V> for V { type Output = f32; fn mul(self, o: V) -> f32 { self.x * o.x + self.y * o.y } }\n\
                   impl Mul<V> for f32 { type Output = V; fn mul(self, v: V) -> V { V { x: self * v.x, y: self * v.y } } }\n\
                   impl Neg for V { type Output = V; fn neg(self) -> V { V { x: -self.x, y: -self.y } } }\n\
                   impl AddAssign for V { fn add_assign(&mut self, o: V) { self.x += o.x; self.y += o.y; } }\n\
                   #[derive(Clone, Copy)] struct W<T> { v: T }\n\
                   impl<T: Add<Output = T>> Add for W<T> { type Output = W<T>; fn add(self, o: W<T>) -> W<T> { W { v: self.v + o.v } } }\n\
                   fn arithmetic() -> f32 { let a = V { x: 1.0, y: 2.0 }; let c = a + V { x: 3.0, y: 4.0 } - V { x: 0.5, y: 0.5 }; c.x * 10.0 + c.y }\n\
                   fn by_type() -> f32 { let a = V { x: 1.0, y: 2.0 }; let b = a * 3.0; let c = 2.0 * a; let d = a * a; b.y * 100.0 + c.x * 10.0 + d }\n\
                   fn unary_and_assign() -> f32 { let mut a = V { x: 1.0, y: 2.0 }; a += V { x: 1.0, y: 1.0 }; a += -a * 0.5; a.x * 10.0 + a.y }\n\
                   fn generic() -> f32 { (W { v: 2.0 } + W { v: 40.0 }).v }";
        let call = |f: &str| run(src, f, &[]).unwrap();
        assert_eq!(call("arithmetic"), [F32(40.5)]);
        // `Mul<f32>`, `Mul<V> for f32` and `Mul<V>`, chosen by the operand types.
        assert_eq!(call("by_type"), [F32(600.0 + 20.0 + 5.0)]);
        assert_eq!(call("unary_and_assign"), [F32(10.0 + 1.5)]);
        assert_eq!(call("generic"), [F32(42.0)]);
    }

    #[test]
    fn operators_need_an_impl_and_follow_ownership() {
        let errors = |body: &str| {
            super::compile(&format!(
                "struct P {{ x: i32 }}\n\
                 impl Add for P {{ type Output = P; fn add(self, o: P) -> P {{ P {{ x: self.x + o.x }} }} }}\n\
                 impl AddAssign for P {{ fn add_assign(&mut self, o: P) {{ self.x += o.x; }} }}\n\
                 fn f() {{ {body} }}"
            ))
            .err()
            .map(|e| e.into_iter().map(|d| d.message).collect::<Vec<_>>())
            .unwrap_or_default()
        };
        assert_eq!(
            errors("let a = P { x: 1 }; let c = a * 2;"),
            ["no `*` for `P` and `{integer}`"]
        );
        assert_eq!(
            errors("let a = P { x: 1 }; let c = -a;"),
            ["no `-` for `P`"]
        );
        // `a + b` takes both by value.
        assert_eq!(
            errors("let a = P { x: 1 }; let b = P { x: 2 }; let c = a + b; let d = a;"),
            ["use of moved value `a`"]
        );
        assert_eq!(
            errors("let a = P { x: 1 }; a += P { x: 2 };"),
            ["cannot borrow `a` as mutable, as `a` isn't declared `mut`"]
        );
    }

    #[test]
    fn vec_macro() {
        use oxeon_runtime::Value::{I32, I64};
        let src = "#[derive(Clone, Copy)] struct Point { x: i32, y: i32 }\n\
                   fn list() -> i32 {\n\
                       let v = vec![1, 2, 3, 40];\n\
                       let mut total = 0;\n\
                       for x in &v { total += *x; }\n\
                       total * 100 + v.len() as i32 * 10 + v.capacity() as i32\n\
                   }\n\
                   fn repeat(n: i64) -> i32 {\n\
                       let mut v = vec![Point { x: 1, y: 2 }; n as usize];\n\
                       v[1].y = 10;\n\
                       let mut total = 0;\n\
                       for p in &v { total += p.x + p.y; }\n\
                       total\n\
                   }\n\
                   fn empty() -> i32 { let v: Vec<u8> = vec![]; (v.len() + v.capacity()) as i32 }\n\
                   fn nested() -> i32 { let v = vec![vec![1, 2], vec![3]]; v[0][1] * 10 + v[1][0] }\n\
                   fn captured(a: i32) -> i32 { let f = || vec![a, a + 1]; let v = f(); v[0] + v[1] }\n\
                   fn too_big(n: i64) -> i32 { let v = vec![0u64; n as usize]; v.len() as i32 }";
        let call = |f: &str, args: &[oxeon_runtime::Value]| run(src, f, args);
        assert_eq!(call("list", &[]).unwrap(), [I32(4600 + 40 + 4)]);
        assert_eq!(call("repeat", &[I64(3)]).unwrap(), [I32(3 + 2 + 2 + 10)]);
        assert_eq!(call("empty", &[]).unwrap(), [I32(0)]);
        assert_eq!(call("nested", &[]).unwrap(), [I32(23)]);
        assert_eq!(call("captured", &[I32(4)]).unwrap(), [I32(9)]);
        // 8 GB doesn't fit in a 32-bit address space: it traps, instead of
        // the size wrapping around to a small allocation.
        assert!(call("too_big", &[I64(1 << 30)]).is_err());
    }

    /// `vec![value; n]` clones the value: it must be `Clone`.
    #[test]
    fn vec_repeat_needs_clone() {
        let errors = |body: &str| {
            super::compile(&format!("struct P {{ x: i32 }}\nfn f() {{ {body} }}"))
                .err()
                .expect("an error")
                .into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            errors("let v = vec![P { x: 1 }; 3];"),
            ["the trait bound `P: Clone` is not satisfied"]
        );
        // Copies of a `&mut` would alias it.
        assert_eq!(
            errors("let mut x = 1; let v = vec![&mut x; 2];"),
            ["the trait bound `&mut i32: Clone` is not satisfied"]
        );
    }

    #[test]
    fn compiles_supported_functions() {
        let compiled =
            super::compile("fn square(x: i32) -> i32 { x * x }\nfn later(_v: [u8; 3000000000]) {}")
                .unwrap();
        let names: Vec<&str> = compiled.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["square"]);
        assert_eq!(compiled.functions[0].params, ["i32"]);
        assert_eq!(
            compiled.warnings.len(),
            1,
            "a note explains why `later` is skipped"
        );
    }

    /// What a mod's structs are, for the host: derives, docs and layouts.
    #[test]
    fn declared_types_are_described() {
        let compiled = super::compile(
            "/// How healthy something is.\n\
             #[derive(Component, Clone, Copy)]\n\
             pub struct Health {\n\
                 /// Hit points.\n\
                 #[oxeon(was = \"health\", was = \"life\")]\n\
                 pub hp: f32,\n\
                 pub alive: bool,\n\
             }\n\
             mod enemy {\n\
                 #[derive(Resource, Default)]\n\
                 pub struct Wave(pub u32);\n\
             }\n\
             pub fn f(h: Health) -> f32 { h.hp }\n",
        )
        .unwrap();
        let health = compiled.types.iter().find(|t| t.path == "Health").unwrap();
        assert_eq!(health.derives, ["Component", "Clone", "Copy"]);
        assert!(health.derives("Component"));
        assert_eq!(health.doc.as_deref(), Some("How healthy something is."));
        assert_eq!(health.field_docs, [Some("Hit points.".to_owned()), None]);
        assert_eq!(
            health.field_aliases,
            [vec!["health".to_owned(), "life".to_owned()], vec![]]
        );
        let fields: Vec<(&str, &str, u32)> = health
            .layout
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.ty.as_str(), f.offset))
            .collect();
        assert_eq!(fields, [("hp", "f32", 0), ("alive", "bool", 4)]);
        let wave = compiled
            .types
            .iter()
            .find(|t| t.path == "enemy::Wave")
            .unwrap();
        assert!(wave.derives("Resource"));
        assert_eq!(wave.layout.fields[0].name, "0");
        // The prelude's structs aren't the mod's.
        assert!(compiled.types.iter().all(|t| t.path != "Vec3"));
    }
}
