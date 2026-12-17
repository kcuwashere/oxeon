//! What a compiled module needs to run besides its code, kept in the
//! module: a custom section named [`SECTION`], so a module compiled ahead
//! of time (`oxeon build`) loads without the compiler ([`load`]).
//!
//! The section holds a format version, the game bindings' fingerprint (a
//! module only runs with the bindings it was compiled against: the
//! component layouts it reads and writes come from them), and the
//! module's functions, systems, layouts, command components, the game's
//! methods it calls, log sites, types and the names its dependencies' types are
//! shared under.

use crate::{
    Compiled, FieldLayout, FunctionInfo, HeapNode, HeapShape, Layout, MethodUse, QueryComponent,
    SystemInfo, SystemParam, TypeInfo, VariantLayout, format,
};
use oxeon_diagnostics::Span;

/// The custom section's name.
pub const SECTION: &str = "oxeon";

/// The section's format; a module of another one isn't loaded.
const VERSION: u32 = 15;

/// `compiled`'s module with its metadata, for `bindings` (the host
/// prelude it was compiled with), in a custom section at its end.
pub fn embed(compiled: &Compiled, bindings: &str) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.u32(VERSION);
    w.u64(fingerprint(bindings));
    w.len(compiled.functions.len());
    for f in &compiled.functions {
        w.str(&f.name);
        w.strs(&f.params);
        w.opt_str(f.result.as_deref());
    }
    w.len(compiled.systems.len());
    for s in &compiled.systems {
        w.str(&s.name);
        w.opt_str(s.schedule.as_deref());
        w.len(s.params.len());
        for p in &s.params {
            match p {
                SystemParam::Res { ty, mutable } => {
                    w.u8(0);
                    w.str(ty);
                    w.u8(*mutable as u8);
                }
                SystemParam::Query {
                    row_size,
                    components,
                    with,
                    without,
                    changed,
                    added,
                } => {
                    w.u8(1);
                    w.u32(*row_size);
                    w.len(components.len());
                    for c in components {
                        w.str(&c.ty);
                        w.u8(c.mutable as u8);
                        w.u32(c.offset);
                    }
                    for list in [with, without, changed, added] {
                        w.strs(list);
                    }
                }
                SystemParam::Commands => w.u8(2),
                SystemParam::Messages { ty, row_size } => {
                    w.u8(3);
                    w.str(ty);
                    w.u32(*row_size);
                }
                SystemParam::MessageWriter { ty } => {
                    w.u8(4);
                    w.str(ty);
                }
                SystemParam::On { ty, lifecycle } => {
                    w.u8(5);
                    w.str(ty);
                    w.u8(*lifecycle as u8);
                }
                SystemParam::Captures { size, heap, drop } => {
                    w.u8(6);
                    w.u32(*size);
                    w.heap(heap);
                    w.opt_str(drop.as_deref());
                }
                SystemParam::Local {
                    size,
                    heap,
                    default,
                    drop,
                } => {
                    w.u8(7);
                    w.u32(*size);
                    w.heap(heap);
                    w.str(default);
                    w.opt_str(drop.as_deref());
                }
            }
        }
        w.strs(&s.after);
    }
    w.len(compiled.layouts.len());
    for l in &compiled.layouts {
        w.layout(l);
    }
    w.strs(&compiled.command_components);
    w.len(compiled.methods.len());
    for m in &compiled.methods {
        w.str(&m.name);
        w.opt_str(m.args.as_deref());
        w.str(&m.ret);
    }
    w.strs(&compiled.observed);
    w.len(compiled.log_sites.len());
    for site in &compiled.log_sites {
        w.u8(LEVELS.iter().position(|l| *l == site.level).unwrap_or(0) as u8);
        match site.span {
            Some(s) => {
                w.u8(1);
                w.u32(s.start);
                w.u32(s.end);
            }
            None => w.u8(0),
        }
        format::encode_pieces(&mut w.0, &site.pieces);
    }
    w.len(compiled.types.len());
    for t in &compiled.types {
        w.str(&t.path);
        w.strs(&t.derives);
        w.opt_str(t.doc.as_deref());
        w.len(t.field_docs.len());
        for d in &t.field_docs {
            w.opt_str(d.as_deref());
        }
        w.len(t.field_aliases.len());
        for a in &t.field_aliases {
            w.strs(a);
        }
        w.layout(&t.layout);
    }
    w.strs(&compiled.shared_crates);
    let mut out = compiled.wasm.clone();
    custom_section(&mut out, SECTION, &w.0);
    out
}

/// A module compiled ahead of time, with its metadata, for a game whose
/// host prelude is `bindings`. An error if it has no metadata, another
/// format's, or was compiled against other bindings.
pub fn load(wasm: &[u8], bindings: &str) -> Result<Compiled, String> {
    let mut found = None;
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        let payload = payload.map_err(|e| format!("not a WebAssembly module: {e}"))?;
        if let wasmparser::Payload::CustomSection(c) = payload
            && c.name() == SECTION
        {
            found = Some(c.data().to_vec());
        }
    }
    let data = found.ok_or("the module has no Oxeon metadata: compile it with `oxeon build`")?;
    let mut r = Reader(&data);
    let bad = || "the module's Oxeon metadata is damaged".to_owned();
    let version = r.u32().ok_or_else(bad)?;
    if version != VERSION {
        return Err(format!(
            "the module was compiled by another version of Oxeon (metadata format {version}, this one reads {VERSION}): compile it again"
        ));
    }
    if r.u64().ok_or_else(bad)? != fingerprint(bindings) {
        return Err(
            "the module was compiled against other game bindings: compile it again with this game's (`oxeon build --bindings oxeon-bindings.ox`)"
                .to_owned(),
        );
    }
    let decode = |r: &mut Reader| -> Option<Compiled> {
        let mut functions = Vec::new();
        for _ in 0..r.len()? {
            functions.push(FunctionInfo {
                name: r.str()?,
                params: r.strs()?,
                result: r.opt_str()?,
            });
        }
        let mut systems = Vec::new();
        for _ in 0..r.len()? {
            let name = r.str()?;
            let schedule = r.opt_str()?;
            let mut params = Vec::new();
            for _ in 0..r.len()? {
                params.push(match r.u8()? {
                    0 => SystemParam::Res {
                        ty: r.str()?,
                        mutable: r.u8()? != 0,
                    },
                    1 => {
                        let row_size = r.u32()?;
                        let mut components = Vec::new();
                        for _ in 0..r.len()? {
                            components.push(QueryComponent {
                                ty: r.str()?,
                                mutable: r.u8()? != 0,
                                offset: r.u32()?,
                            });
                        }
                        SystemParam::Query {
                            row_size,
                            components,
                            with: r.strs()?,
                            without: r.strs()?,
                            changed: r.strs()?,
                            added: r.strs()?,
                        }
                    }
                    2 => SystemParam::Commands,
                    3 => SystemParam::Messages {
                        ty: r.str()?,
                        row_size: r.u32()?,
                    },
                    4 => SystemParam::MessageWriter { ty: r.str()? },
                    5 => SystemParam::On {
                        ty: r.str()?,
                        lifecycle: r.u8()? != 0,
                    },
                    6 => SystemParam::Captures {
                        size: r.u32()?,
                        heap: r.heap()?,
                        drop: r.opt_str()?,
                    },
                    7 => SystemParam::Local {
                        size: r.u32()?,
                        heap: r.heap()?,
                        default: r.str()?,
                        drop: r.opt_str()?,
                    },
                    _ => return None,
                });
            }
            systems.push(SystemInfo {
                name,
                schedule,
                params,
                after: r.strs()?,
            });
        }
        let mut layouts = Vec::new();
        for _ in 0..r.len()? {
            layouts.push(r.layout()?);
        }
        let command_components = r.strs()?;
        let mut methods = Vec::new();
        for _ in 0..r.len()? {
            methods.push(MethodUse {
                name: r.str()?,
                args: r.opt_str()?,
                ret: r.str()?,
            });
        }
        let observed = r.strs()?;
        let mut log_sites = Vec::new();
        for _ in 0..r.len()? {
            let level = *LEVELS.get(r.u8()? as usize)?;
            let span = match r.u8()? {
                0 => None,
                _ => Some(Span::new(r.u32()?, r.u32()?)),
            };
            let pieces = format::decode_pieces(&mut r.0)?;
            log_sites.push(format::Site {
                level,
                pieces,
                span,
            });
        }
        let mut types = Vec::new();
        for _ in 0..r.len()? {
            let path = r.str()?;
            let derives = r.strs()?;
            let doc = r.opt_str()?;
            let mut field_docs = Vec::new();
            for _ in 0..r.len()? {
                field_docs.push(r.opt_str()?);
            }
            let mut field_aliases = Vec::new();
            for _ in 0..r.len()? {
                field_aliases.push(r.strs()?);
            }
            types.push(TypeInfo {
                path,
                derives,
                doc,
                field_docs,
                field_aliases,
                layout: r.layout()?,
            });
        }
        let shared_crates = r.strs()?;
        Some(Compiled {
            wasm: wasm.to_vec(),
            warnings: Vec::new(),
            functions,
            systems,
            layouts,
            command_components,
            methods,
            observed,
            log_sites,
            types,
            tests: Vec::new(),
            shared_crates,
        })
    };
    let compiled = decode(&mut r).ok_or_else(bad)?;
    validate(&compiled)?;
    Ok(compiled)
}

/// What the host trusts in metadata it didn't make: each layout's fields
/// within its size, and each query's and message's columns within their
/// rows, so a damaged or made-up module is refused rather than read past
/// its rows.
fn validate(c: &Compiled) -> Result<(), String> {
    let wrong = |what: String| {
        Err(format!(
            "the module's Oxeon metadata is inconsistent: {what}"
        ))
    };
    // Every layout, checked as the host relies on (see `Layouts`).
    let layouts = crate::layout::Layouts::new(
        c.layouts
            .iter()
            .chain(c.types.iter().map(|t| &t.layout))
            .cloned(),
    )
    .map_err(|e| format!("the module's Oxeon metadata is inconsistent: {e}"))?;
    // The module's own types go by their path from `crate::`, which no
    // game's or library's type does: one named otherwise (`Health`) would
    // be taken for the game's.
    // A dependency's shared ones by their shared name (`common@0.1::Score`,
    // [`crate::is_shared_type`]), as the path and the layout's name both.
    for t in &c.types {
        if crate::is_shared_type(&t.path) && t.layout.name == t.path {
            continue;
        }
        if t.layout.name.strip_prefix(crate::OWN_PREFIX) != Some(t.path.as_str()) {
            return wrong(format!(
                "its own type `{}` is laid out as `{}`, not `{}{}`",
                t.path,
                t.layout.name,
                crate::OWN_PREFIX,
                t.path
            ));
        }
    }
    // A dependency's shared type only from a dependency it lists: a module
    // claiming another's would read and write the mods' sharing it.
    if let Some((name, krate)) = crate::undeclared_shared(c) {
        return wrong(format!(
            "it names `{name}`, a type shared by mods depending on `{krate}`, which isn't one of its dependencies"
        ));
    }
    let size_of = |ty: &str| -> Option<u64> {
        match crate::layout::Scalar::from_name(ty) {
            Some(s) => Some(s.size() as u64),
            None => Some(layouts.get(ty)?.size() as u64),
        }
    };
    for s in &c.systems {
        for p in &s.params {
            match p {
                SystemParam::Query {
                    row_size,
                    components,
                    ..
                } => {
                    for comp in components {
                        let n = size_of(&comp.ty).unwrap_or(0);
                        if u64::from(comp.offset) + n > u64::from(*row_size) {
                            return wrong(format!(
                                "`{}`'s query reads `{}` past its rows",
                                s.name, comp.ty
                            ));
                        }
                    }
                }
                SystemParam::Messages { ty, row_size }
                    if size_of(ty).is_some_and(|n| n > u64::from(*row_size)) =>
                {
                    return wrong(format!(
                        "`{}`'s messages are larger than their rows",
                        s.name
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// The bindings' fingerprint: their text without plain comments and blank
/// lines (the bindings file's header), hashed.
fn fingerprint(bindings: &str) -> u64 {
    // FNV-1a: the same everywhere, unlike `DefaultHasher`.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for line in bindings.lines() {
        let t = line.trim();
        if t.is_empty() || (t.starts_with("//") && !t.starts_with("///")) {
            continue;
        }
        for b in t.bytes().chain(std::iter::once(b'\n')) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// The levels, by their code in the section. New ones go at the end.
const LEVELS: [format::Level; 14] = [
    format::Level::Trace,
    format::Level::Debug,
    format::Level::Info,
    format::Level::Warn,
    format::Level::Error,
    format::Level::Print,
    format::Level::EPrint,
    format::Level::Panic,
    format::Level::Failure,
    format::Level::Format,
    format::Level::Write,
    format::Level::Assert,
    format::Level::AssertEq,
    format::Level::AssertNe,
];

/// Appends a custom section to a module.
fn custom_section(out: &mut Vec<u8>, name: &str, data: &[u8]) {
    let mut body = Vec::new();
    leb(&mut body, name.len() as u64);
    body.extend_from_slice(name.as_bytes());
    body.extend_from_slice(data);
    out.push(0);
    leb(out, body.len() as u64);
    out.extend_from_slice(&body);
}

fn leb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn len(&mut self, n: usize) {
        self.u32(n as u32);
    }
    fn str(&mut self, s: &str) {
        self.len(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }
    fn opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(s) => {
                self.u8(1);
                self.str(s);
            }
            None => self.u8(0),
        }
    }
    fn strs(&mut self, v: &[String]) {
        self.len(v.len());
        for s in v {
            self.str(s);
        }
    }
    fn heap(&mut self, h: &HeapShape) {
        self.len(h.nodes.len());
        let pairs = |w: &mut Writer, fs: &[(u32, u32)]| {
            w.len(fs.len());
            for (offset, node) in fs {
                w.u32(*offset);
                w.u32(*node);
            }
        };
        let opt = |w: &mut Writer, n: Option<u32>| w.u32(n.unwrap_or(u32::MAX));
        for n in &h.nodes {
            match n {
                HeapNode::Fields(fs) => {
                    self.u8(0);
                    pairs(self, fs);
                }
                HeapNode::Array { stride, len, elem } => {
                    self.u8(1);
                    self.u32(*stride);
                    self.u32(*len);
                    self.u32(*elem);
                }
                HeapNode::Enum(vs) => {
                    self.u8(2);
                    self.len(vs.len());
                    for v in vs {
                        pairs(self, v);
                    }
                }
                HeapNode::Vec { size, align, elem } => {
                    self.u8(3);
                    self.u32(*size);
                    self.u32(*align);
                    opt(self, *elem);
                }
                HeapNode::Box { size, align, inner } => {
                    self.u8(4);
                    self.u32(*size);
                    self.u32(*align);
                    opt(self, *inner);
                }
                HeapNode::Arc {
                    size,
                    align,
                    inner,
                    weak,
                } => {
                    self.u8(if *weak { 7 } else { 6 });
                    self.u32(*size);
                    self.u32(*align);
                    opt(self, *inner);
                }
                HeapNode::Table { key, value } => {
                    self.u8(5);
                    for s in [key, value] {
                        self.u32(s.size);
                        self.u32(s.align);
                        opt(self, s.elem);
                    }
                }
            }
        }
    }
    fn layout(&mut self, l: &Layout) {
        self.str(&l.name);
        self.u32(l.size);
        self.u32(l.align);
        self.fields(&l.fields);
        self.len(l.variants.len());
        for v in &l.variants {
            self.str(&v.name);
            self.fields(&v.fields);
        }
    }
    fn fields(&mut self, fields: &[FieldLayout]) {
        self.len(fields.len());
        for f in fields {
            self.str(&f.name);
            self.str(&f.ty);
            self.u32(f.offset);
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8)
            .map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
    }
    fn len(&mut self) -> Option<usize> {
        let n = self.u32()? as usize;
        // (A length past what's left is damage, not a reason to allocate.)
        (n <= self.0.len()).then_some(n)
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
    fn opt_str(&mut self) -> Option<Option<String>> {
        match self.u8()? {
            0 => Some(None),
            _ => Some(Some(self.str()?)),
        }
    }
    fn strs(&mut self) -> Option<Vec<String>> {
        let mut v = Vec::new();
        for _ in 0..self.len()? {
            v.push(self.str()?);
        }
        Some(v)
    }
    /// A [`HeapShape`], checked as the host follows it
    /// ([`HeapShape::check`]).
    fn heap(&mut self) -> Option<HeapShape> {
        let n = self.len()?;
        let node = |r: &mut Reader| r.u32().filter(|&i| (i as usize) < n);
        let opt = |r: &mut Reader| match r.u32()? {
            u32::MAX => Some(None),
            i if (i as usize) < n => Some(Some(i)),
            _ => None,
        };
        let pairs = |r: &mut Reader| {
            let mut fs = Vec::new();
            for _ in 0..r.len()? {
                fs.push((r.u32()?, node(r)?));
            }
            Some(fs)
        };
        let mut nodes = Vec::new();
        for _ in 0..n {
            nodes.push(match self.u8()? {
                0 => HeapNode::Fields(pairs(self)?),
                1 => HeapNode::Array {
                    stride: self.u32()?,
                    len: self.u32()?,
                    elem: node(self)?,
                },
                2 => {
                    let mut vs = Vec::new();
                    for _ in 0..self.len()? {
                        vs.push(pairs(self)?);
                    }
                    HeapNode::Enum(vs)
                }
                3 => HeapNode::Vec {
                    size: self.u32()?,
                    align: self.u32()?,
                    elem: opt(self)?,
                },
                4 => HeapNode::Box {
                    size: self.u32()?,
                    align: self.u32()?,
                    inner: opt(self)?,
                },
                5 => {
                    let slots = |r: &mut Self| {
                        Some(crate::Slots {
                            size: r.u32()?,
                            align: r.u32()?,
                            elem: opt(r)?,
                        })
                    };
                    HeapNode::Table {
                        key: slots(self)?,
                        value: slots(self)?,
                    }
                }
                t @ (6 | 7) => HeapNode::Arc {
                    size: self.u32()?,
                    align: self.u32()?,
                    inner: opt(self)?,
                    weak: t == 7,
                },
                _ => return None,
            });
        }
        // Followed by the host: no cycle that reads no memory, nothing
        // unfolding without end.
        let shape = HeapShape { nodes };
        shape.check().ok()?;
        Some(shape)
    }
    fn layout(&mut self) -> Option<Layout> {
        let name = self.str()?;
        let size = self.u32()?;
        let align = self.u32()?;
        let fields = self.fields()?;
        let mut variants = Vec::new();
        for _ in 0..self.len()? {
            variants.push(VariantLayout {
                name: self.str()?,
                fields: self.fields()?,
            });
        }
        Some(Layout {
            name,
            size,
            align,
            fields,
            variants,
        })
    }
    fn fields(&mut self) -> Option<Vec<FieldLayout>> {
        let mut fields = Vec::new();
        for _ in 0..self.len()? {
            fields.push(FieldLayout {
                name: self.str()?,
                ty: self.str()?,
                offset: self.u32()?,
            });
        }
        Some(fields)
    }
}
