//! Struct layouts the host can trust, and views of bytes laid out by them.
//!
//! A mod's components, resources and messages cross into the game as bytes
//! laid out as [`Layout`]s say. Those layouts come from the compiler, or,
//! for a mod compiled ahead of time, from metadata anyone could have made
//! up. [`Layouts::new`] is the only way to get a set of them, and it refuses
//! one the host couldn't walk safely; [`LayoutRef::view`] is the only way to
//! read bytes by one, and it checks their length once. Code that walks a
//! value then can't index past its bytes, recurse without end or meet a
//! type it doesn't know, whoever made the layouts.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::{FieldLayout, Layout, VariantLayout};

/// How deep layouts may nest (a struct field laid out by its own layout,
/// and so on), and how many `Vec`s deep a value of a layout that holds
/// itself through a `Vec` (`FontSource`, whose `List` holds
/// `FontSource`s) may nest. The host walks them recursively.
pub const MAX_NESTING: usize = 16;

/// How many structs, enums and `Vec`s together a value of a layout that
/// holds itself through a `Vec` may nest (each `Vec` crossing may pass
/// through up to [`MAX_NESTING`] structs): the host's walks of such values
/// stay this deep ([`Elem::nests_too_deep`]).
pub const MAX_LEVELS: usize = 64;

/// The largest struct a layout may describe: 1 MiB.
pub const MAX_SIZE: u32 = 1 << 20;

/// The largest alignment a layout may ask for.
pub const MAX_ALIGN: u32 = 16;

/// An enum's tag: a `u32` at offset 0, the variant's index.
const TAG: u32 = 4;

/// A field type that isn't a struct, as layouts name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scalar {
    Bool,
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    F32,
    Char,
    /// 32-bit, as in WebAssembly.
    Usize,
    /// 32-bit, as in WebAssembly.
    Isize,
    U64,
    I64,
    F64,
    U128,
    I128,
}

impl Scalar {
    /// Its name, as layouts write it: `f32`, `u8`, ...
    pub fn name(self) -> &'static str {
        match self {
            Scalar::Bool => "bool",
            Scalar::U8 => "u8",
            Scalar::I8 => "i8",
            Scalar::U16 => "u16",
            Scalar::I16 => "i16",
            Scalar::U32 => "u32",
            Scalar::I32 => "i32",
            Scalar::F32 => "f32",
            Scalar::Char => "char",
            Scalar::Usize => "usize",
            Scalar::Isize => "isize",
            Scalar::U64 => "u64",
            Scalar::I64 => "i64",
            Scalar::F64 => "f64",
            Scalar::U128 => "u128",
            Scalar::I128 => "i128",
        }
    }

    /// The scalar a layout's field type names, if it names one.
    pub fn from_name(name: &str) -> Option<Scalar> {
        Some(match name {
            "bool" => Scalar::Bool,
            "u8" => Scalar::U8,
            "i8" => Scalar::I8,
            "u16" => Scalar::U16,
            "i16" => Scalar::I16,
            "u32" => Scalar::U32,
            "i32" => Scalar::I32,
            "f32" => Scalar::F32,
            "char" => Scalar::Char,
            "usize" => Scalar::Usize,
            "isize" => Scalar::Isize,
            "u64" => Scalar::U64,
            "i64" => Scalar::I64,
            "f64" => Scalar::F64,
            "u128" => Scalar::U128,
            "i128" => Scalar::I128,
            _ => return None,
        })
    }

    /// How many bytes it takes in a mod's memory.
    pub fn size(self) -> usize {
        match self {
            Scalar::Bool | Scalar::U8 | Scalar::I8 => 1,
            Scalar::U16 | Scalar::I16 => 2,
            Scalar::U32
            | Scalar::I32
            | Scalar::F32
            | Scalar::Char
            | Scalar::Usize
            | Scalar::Isize => 4,
            Scalar::U64 | Scalar::I64 | Scalar::F64 => 8,
            Scalar::U128 | Scalar::I128 => 16,
        }
    }
}

/// What a field holds, resolved when the set was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Scalar(Scalar),
    /// A struct, by its index in the set.
    Struct(usize),
    /// An enum, by its index in the set.
    Enum(usize),
    /// A `String`: where its UTF-8 is in the mod's memory ([`HEAP_PARTS`]).
    String,
    /// A `Vec`: where its elements are in the mod's memory, by the index of
    /// their kind in the set's element kinds.
    Vec(usize),
    /// A `Handle<A>`: the id the mod holds ([`HANDLE_SIZE`] bytes), by the
    /// index of `A`'s name in the set's asset types.
    Handle(usize),
}

impl Kind {
    /// The layout it is, or a `Vec`'s elements are, if any.
    fn layout(self, elems: &[Kind]) -> Option<usize> {
        match self {
            Kind::Scalar(_) | Kind::String | Kind::Handle(_) => None,
            Kind::Struct(i) | Kind::Enum(i) => Some(i),
            Kind::Vec(e) => elems[e].layout(elems),
        }
    }

    /// The bytes it takes inline (a `Vec`'s or `String`'s three numbers).
    fn size(self, list: &[Layout]) -> u64 {
        match self {
            Kind::Scalar(s) => s.size() as u64,
            Kind::Struct(i) | Kind::Enum(i) => u64::from(list[i].size),
            Kind::String | Kind::Vec(_) => HEAP_PARTS as u64,
            Kind::Handle(_) => HANDLE_SIZE as u64,
        }
    }
}

/// The bytes a `String` or `Vec` takes in a struct: its address, length
/// and capacity, each a `u32`.
pub const HEAP_PARTS: usize = 12;

/// The bytes a `Handle` takes: the `u64` id the host knows the asset by.
pub const HANDLE_SIZE: usize = 8;

/// Where a `String`'s or `Vec`'s contents are in the mod's memory: what
/// its bytes say, not checked (the mod could have written anything).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HeapParts {
    pub ptr: u32,
    /// Bytes in a `String`, elements in a `Vec`.
    pub len: u32,
    pub cap: u32,
}

impl HeapParts {
    fn read(b: &[u8]) -> HeapParts {
        let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().expect("4 bytes"));
        HeapParts {
            ptr: word(0),
            len: word(4),
            cap: word(8),
        }
    }

    /// Writes them into a `String`'s or `Vec`'s bytes.
    ///
    /// # Panics
    ///
    /// If `b` isn't [`HEAP_PARTS`] long (a view's are).
    pub fn write(self, b: &mut [u8]) {
        assert_eq!(b.len(), HEAP_PARTS, "a `String`'s or `Vec`'s bytes");
        b[0..4].copy_from_slice(&self.ptr.to_le_bytes());
        b[4..8].copy_from_slice(&self.len.to_le_bytes());
        b[8..12].copy_from_slice(&self.cap.to_le_bytes());
    }
}

/// A set of layouts, each checked: names are unique, every field's type is
/// a [`Scalar`], another layout in the set, `String`, or `Vec<T>` of any of
/// those, every field lies within its struct (an enum's fields after its
/// tag, a `u32` at offset 0), an enum's
/// variants have different names, alignments are powers of two up to
/// [`MAX_ALIGN`], sizes are at most [`MAX_SIZE`], and no layout contains
/// itself (but as a `Vec`'s elements) or nests more than [`MAX_NESTING`]
/// deep. A layout holding itself through a `Vec` is walked by value: each
/// [`Elem`] knows how many `Vec`s deep it is, and one past
/// [`MAX_NESTING`] has no view ([`Elem::nests_too_deep`]).
///
/// Only [`Layouts::new`] makes one, so a function that takes one can rely on
/// all of that. Cloning one shares it.
#[derive(Debug, Clone, Default)]
pub struct Layouts(Arc<Checked>);

#[derive(Debug, Default)]
struct Checked {
    list: Vec<Layout>,
    /// Each struct's fields' kinds.
    kinds: Vec<Vec<Kind>>,
    /// Each enum's variants' fields' kinds.
    variant_kinds: Vec<Vec<Vec<Kind>>>,
    /// `Vec`s' elements' kinds ([`Kind::Vec`]).
    elems: Vec<Kind>,
    /// Whether each layout holds a `String` or a `Vec`, itself or in a
    /// struct or enum it holds.
    heap: Vec<bool>,
    /// Asset types' names ([`Kind::Handle`]).
    assets: Vec<String>,
    /// Whether each layout holds a handle, as `heap`.
    handles: Vec<bool>,
    by_name: HashMap<String, usize>,
}

impl Layouts {
    /// Checks `layouts` and makes a set of them. A name may come more than
    /// once only with the same layout each time.
    pub fn new(layouts: impl IntoIterator<Item = Layout>) -> Result<Layouts, String> {
        let mut list: Vec<Layout> = Vec::new();
        let mut by_name = HashMap::new();
        for l in layouts {
            match by_name.get(&l.name) {
                Some(&i) if list[i] == l => continue,
                Some(_) => return Err(format!("`{}` has two different layouts", l.name)),
                None => {
                    by_name.insert(l.name.clone(), list.len());
                    list.push(l);
                }
            }
        }
        for l in &list {
            if l.size > MAX_SIZE {
                return Err(format!("`{}` is larger than {MAX_SIZE} bytes", l.name));
            }
            if !l.align.is_power_of_two() || l.align > MAX_ALIGN {
                return Err(format!("`{}` has an invalid alignment {}", l.name, l.align));
            }
        }
        let mut elems = Vec::new();
        let mut assets: Vec<String> = Vec::new();
        // A type's kind: `Vec<..>`s nest no deeper than layouts may.
        fn kind_of(
            ty: &str,
            by_name: &HashMap<String, usize>,
            list: &[Layout],
            elems: &mut Vec<Kind>,
            assets: &mut Vec<String>,
            level: usize,
        ) -> Option<Kind> {
            if let Some(s) = Scalar::from_name(ty) {
                return Some(Kind::Scalar(s));
            }
            if ty == "String" {
                return Some(Kind::String);
            }
            if let Some(asset) = ty.strip_prefix("Handle<").and_then(|t| t.strip_suffix('>')) {
                if asset.is_empty() || asset.contains(['<', '>', ',']) {
                    return None;
                }
                let i = match assets.iter().position(|a| a == asset) {
                    Some(i) => i,
                    None => {
                        assets.push(asset.to_owned());
                        assets.len() - 1
                    }
                };
                return Some(Kind::Handle(i));
            }
            if let Some(inner) = ty.strip_prefix("Vec<").and_then(|t| t.strip_suffix('>')) {
                if level >= MAX_NESTING {
                    return None;
                }
                let elem = kind_of(inner, by_name, list, elems, assets, level + 1)?;
                elems.push(elem);
                return Some(Kind::Vec(elems.len() - 1));
            }
            let &i = by_name.get(ty)?;
            Some(if list[i].variants.is_empty() {
                Kind::Struct(i)
            } else {
                Kind::Enum(i)
            })
        }
        // Each field's kind, checked to lie within its layout, past the
        // tag in an enum (`start`).
        let mut fields_of = |l: &Layout, fields: &[FieldLayout], start: u32| {
            let mut kinds = Vec::with_capacity(fields.len());
            for f in fields {
                let Some(kind) = kind_of(&f.ty, &by_name, &list, &mut elems, &mut assets, 0) else {
                    return Err(format!(
                        "`{}`'s field `{}` has an unknown type `{}`",
                        l.name, f.name, f.ty
                    ));
                };
                let size = kind.size(&list);
                if f.offset < start || u64::from(f.offset) + size > u64::from(l.size) {
                    return Err(format!("`{}`'s field `{}` is past its end", l.name, f.name));
                }
                kinds.push(kind);
            }
            Ok(kinds)
        };
        let mut kinds = Vec::with_capacity(list.len());
        let mut variant_kinds = Vec::with_capacity(list.len());
        for l in &list {
            kinds.push(fields_of(l, &l.fields, 0)?);
            let mut variants = Vec::with_capacity(l.variants.len());
            if !l.variants.is_empty() {
                if !l.fields.is_empty() {
                    return Err(format!("`{}` has both fields and variants", l.name));
                }
                if l.size < TAG || l.align < TAG {
                    return Err(format!("`{}` has no room for its tag", l.name));
                }
            }
            for (i, v) in l.variants.iter().enumerate() {
                if l.variants[..i]
                    .iter()
                    .any(|w: &VariantLayout| w.name == v.name)
                {
                    return Err(format!("`{}` has two variants named `{}`", l.name, v.name));
                }
                variants.push(fields_of(l, &v.fields, TAG)?);
            }
            variant_kinds.push(variants);
        }
        // Each layout's depth (how many structs nest inside it), found
        // once: a layout used by many fields is still walked once, so
        // checking can't take exponential time. `level` is how deep the walk
        // is; it stops past `MAX_NESTING`, so however long a chain of
        // layouts it's given, it can't overflow the stack. A `Vec` whose
        // elements are a layout being walked (one holding itself through
        // the `Vec`) isn't followed: its values' depth is checked as
        // they're walked ([`Elem::nests_too_deep`]).
        #[derive(Clone, Copy, PartialEq)]
        enum State {
            New,
            Visiting,
            Done(usize),
        }
        fn depth(
            i: usize,
            level: usize,
            kinds: &[Vec<Kind>],
            variant_kinds: &[Vec<Vec<Kind>>],
            elems: &[Kind],
            state: &mut [State],
        ) -> Option<usize> {
            let d = match state[i] {
                State::Done(d) => d,
                State::Visiting => return None,
                State::New if level > MAX_NESTING => return None,
                State::New => {
                    state[i] = State::Visiting;
                    let mut deepest = 0;
                    let inner = kinds[i].iter().chain(variant_kinds[i].iter().flatten());
                    for k in inner {
                        let Some(j) = k.layout(elems) else { continue };
                        if matches!(k, Kind::Vec(_)) && state[j] == State::Visiting {
                            continue;
                        }
                        deepest = deepest
                            .max(depth(j, level + 1, kinds, variant_kinds, elems, state)? + 1);
                    }
                    state[i] = State::Done(deepest);
                    deepest
                }
            };
            (level + d <= MAX_NESTING).then_some(d)
        }
        let mut state = vec![State::New; list.len()];
        for (i, l) in list.iter().enumerate() {
            if depth(i, 0, &kinds, &variant_kinds, &elems, &mut state).is_none() {
                return Err(format!(
                    "`{}` contains itself, or nests more than {MAX_NESTING} deep",
                    l.name
                ));
            }
        }
        // Which hold a `String` or `Vec`: in depth order, so the layouts a
        // layout holds are mostly known first; again until nothing
        // changes, for those holding themselves through a `Vec`.
        let mut order: Vec<usize> = (0..list.len()).collect();
        order.sort_by_key(|&i| match state[i] {
            State::Done(d) => d,
            _ => 0,
        });
        let mut heap = vec![false; list.len()];
        let mut handles = vec![false; list.len()];
        // (A `Vec`'s elements count: a `Vec<Handle<..>>` holds handles.)
        fn holds_handle(k: Kind, elems: &[Kind], handles: &[bool]) -> bool {
            match k {
                Kind::Handle(_) => true,
                Kind::Vec(e) => holds_handle(elems[e], elems, handles),
                Kind::Struct(j) | Kind::Enum(j) => handles[j],
                Kind::Scalar(_) | Kind::String => false,
            }
        }
        let mut changed = true;
        while changed {
            changed = false;
            for &i in &order {
                let all = || kinds[i].iter().chain(variant_kinds[i].iter().flatten());
                let h = all().any(|k| match *k {
                    Kind::String | Kind::Vec(_) => true,
                    Kind::Struct(j) | Kind::Enum(j) => heap[j],
                    Kind::Scalar(_) | Kind::Handle(_) => false,
                });
                let a = all().any(|k| holds_handle(*k, &elems, &handles));
                changed |= h != heap[i] || a != handles[i];
                (heap[i], handles[i]) = (h, a);
            }
        }
        Ok(Layouts(Arc::new(Checked {
            list,
            kinds,
            variant_kinds,
            elems,
            heap,
            assets,
            handles,
            by_name,
        })))
    }

    /// The layout named `name`.
    pub fn get(&self, name: &str) -> Option<LayoutRef<'_>> {
        let &index = self.0.by_name.get(name)?;
        Some(LayoutRef {
            set: self,
            index,
            depth: Depth::default(),
        })
    }

    /// Every layout in the set.
    pub fn iter(&self) -> impl Iterator<Item = LayoutRef<'_>> {
        (0..self.0.list.len()).map(|index| LayoutRef {
            set: self,
            index,
            depth: Depth::default(),
        })
    }

    pub fn len(&self) -> usize {
        self.0.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.list.is_empty()
    }
}

/// A layout in a [`Layouts`] set.
#[derive(Debug, Clone, Copy)]
pub struct LayoutRef<'a> {
    set: &'a Layouts,
    index: usize,
    /// How deep a value viewed as it is (none for one viewed whole;
    /// [`Elem::nests_too_deep`]).
    depth: Depth,
}

impl<'a> LayoutRef<'a> {
    /// The layout as the compiler wrote it.
    pub fn layout(self) -> &'a Layout {
        &self.set.0.list[self.index]
    }

    pub fn name(self) -> &'a str {
        &self.layout().name
    }

    /// Its size in bytes, at most [`MAX_SIZE`].
    pub fn size(self) -> usize {
        self.layout().size as usize
    }

    /// Its alignment, a power of two up to [`MAX_ALIGN`].
    pub fn align(self) -> usize {
        self.layout().align as usize
    }

    /// The set it's in, where its struct fields' layouts are.
    pub fn set(self) -> &'a Layouts {
        self.set
    }

    /// Its fields, in the layout's order.
    pub fn fields(self) -> impl ExactSizeIterator<Item = Field<'a>> + 'a {
        let layout = self.layout();
        let (set, parent, depth) = (self.set, self.index, self.depth);
        layout
            .fields
            .iter()
            .zip(&set.0.kinds[self.index])
            .map(move |(raw, &kind)| Field {
                set,
                parent,
                raw,
                kind,
                depth,
            })
    }

    /// A handle to it that keeps its set.
    pub fn to_owned(self) -> OwnedLayout {
        OwnedLayout {
            set: self.set.clone(),
            index: self.index,
            depth: self.depth,
        }
    }

    /// The field named `name`.
    pub fn field(self, name: &str) -> Option<Field<'a>> {
        self.fields().find(|f| f.name() == name)
    }

    /// Whether it holds a `String` or a `Vec` (in a field, a variant, or a
    /// struct or enum it holds): values with contents elsewhere in the
    /// mod's memory.
    pub fn has_heap(self) -> bool {
        self.set.0.heap[self.index]
    }

    /// Whether it holds a handle (itself, in a `Vec`, or in a struct or
    /// enum it holds): ids the host turns into the game's handles.
    pub fn has_handles(self) -> bool {
        self.set.0.handles[self.index]
    }

    /// Whether it's an enum's: a tag and variants, no fields of its own.
    pub fn is_enum(self) -> bool {
        !self.layout().variants.is_empty()
    }

    /// An enum's variants, by tag (none for a struct).
    pub fn variants(self) -> impl ExactSizeIterator<Item = Variant<'a>> + 'a {
        let (set, parent, depth) = (self.set, self.index, self.depth);
        self.layout()
            .variants
            .iter()
            .enumerate()
            .map(move |(index, raw)| Variant {
                set,
                parent,
                index,
                raw,
                depth,
            })
    }

    /// The variant named `name`.
    pub fn variant(self, name: &str) -> Option<Variant<'a>> {
        self.variants().find(|v| v.name() == name)
    }

    /// Reads `bytes` as this layout: the first [`size`](Self::size) of
    /// them. `None` if there are fewer.
    pub fn view<'b>(self, bytes: &'b [u8]) -> Option<View<'a, 'b>> {
        let bytes = bytes.get(..self.size())?;
        Some(View {
            layout: self,
            bytes,
        })
    }

    /// Reads and writes `bytes` as this layout: the first
    /// [`size`](Self::size) of them. `None` if there are fewer.
    pub fn view_mut<'b>(self, bytes: &'b mut [u8]) -> Option<ViewMut<'a, 'b>> {
        let bytes = bytes.get_mut(..self.size())?;
        Some(ViewMut {
            layout: self,
            bytes,
        })
    }
}

/// A variant of an enum's layout in a [`Layouts`] set.
#[derive(Debug, Clone, Copy)]
pub struct Variant<'a> {
    set: &'a Layouts,
    /// The enum's layout, by index.
    parent: usize,
    index: usize,
    raw: &'a VariantLayout,
    depth: Depth,
}

impl<'a> Variant<'a> {
    pub fn name(self) -> &'a str {
        &self.raw.name
    }

    /// Its tag.
    pub fn index(self) -> usize {
        self.index
    }

    /// Its fields, after the tag: read with the enum's view.
    pub fn fields(self) -> impl ExactSizeIterator<Item = Field<'a>> + 'a {
        let (set, parent, depth) = (self.set, self.parent, self.depth);
        self.raw
            .fields
            .iter()
            .zip(&set.0.variant_kinds[parent][self.index])
            .map(move |(raw, &kind)| Field {
                set,
                parent,
                raw,
                kind,
                depth,
            })
    }

    /// Whether its fields are named `0`, `1`, ...: a tuple variant (or a
    /// unit one).
    pub fn is_tuple(self) -> bool {
        self.raw.fields.first().is_none_or(|f| f.name == "0")
    }
}

/// A layout in a [`Layouts`] set, holding the set (shared).
#[derive(Debug, Clone)]
pub struct OwnedLayout {
    set: Layouts,
    index: usize,
    depth: Depth,
}

impl OwnedLayout {
    pub fn get(&self) -> LayoutRef<'_> {
        LayoutRef {
            set: &self.set,
            index: self.index,
            depth: self.depth,
        }
    }
}

/// A field of a layout in a [`Layouts`] set: within its struct.
#[derive(Debug, Clone, Copy)]
pub struct Field<'a> {
    set: &'a Layouts,
    /// The layout it's a field of, by index.
    parent: usize,
    raw: &'a FieldLayout,
    kind: Kind,
    /// Its struct's [`LayoutRef::depth`].
    depth: Depth,
}

/// What a [`Field`] holds.
#[derive(Debug, Clone, Copy)]
pub enum FieldType<'a> {
    Scalar(Scalar),
    Struct(LayoutRef<'a>),
    Enum(LayoutRef<'a>),
    String,
    /// A `Vec` of elements of this type.
    Vec(Elem<'a>),
    /// A `Handle` to an asset of this type (its name).
    Handle(&'a str),
}

/// The type of a `Vec`'s elements.
#[derive(Debug, Clone, Copy)]
pub struct Elem<'a> {
    set: &'a Layouts,
    kind: Kind,
    /// How deep its elements are (1 `Vec` in a `Vec` that isn't in one).
    depth: Depth,
}

impl<'a> Elem<'a> {
    pub fn ty(self) -> FieldType<'a> {
        kind_type(self.set, self.kind, self.depth)
    }

    /// Whether its elements are more than [`MAX_NESTING`] `Vec`s deep, or
    /// more than [`MAX_LEVELS`] structs, enums and `Vec`s deep together: a
    /// `Vec` of them that isn't empty is refused (its elements have no
    /// [`view`](Self::view)), as a layout holding itself through a `Vec`
    /// could otherwise nest as deep as memory allows. (Below an element,
    /// structs and enums nest at most [`MAX_NESTING`] deep, so a walk
    /// goes at most `MAX_LEVELS + MAX_NESTING` deep.)
    pub fn nests_too_deep(self) -> bool {
        self.depth.vecs > MAX_NESTING || self.depth.levels > MAX_LEVELS
    }

    /// The error for a `Vec` of these elements that [nests too
    /// deep](Self::nests_too_deep), `what` naming the value.
    pub fn too_deep(self, what: &str) -> String {
        if self.depth.vecs > MAX_NESTING {
            format!("{what} nests `Vec`s more than {MAX_NESTING} deep")
        } else {
            format!("{what} nests structs, enums and `Vec`s more than {MAX_LEVELS} deep")
        }
    }

    /// Its name: `f32`, `Vec2`, `String`, `Vec<u8>`, ...
    pub fn type_name(self) -> String {
        match self.ty() {
            FieldType::Scalar(s) => s.name().to_owned(),
            FieldType::Struct(l) | FieldType::Enum(l) => l.name().to_owned(),
            FieldType::String => "String".to_owned(),
            FieldType::Vec(e) => format!("Vec<{}>", e.type_name()),
            FieldType::Handle(asset) => format!("Handle<{asset}>"),
        }
    }

    /// How far apart elements are: each one's size.
    pub fn size(self) -> usize {
        self.kind.size(&self.set.0.list) as usize
    }

    /// An element's bytes: the first [`size`](Self::size) of `bytes`.
    /// `None` if there are fewer, or it [nests too
    /// deep](Self::nests_too_deep).
    pub fn view<'b>(self, bytes: &'b [u8]) -> Option<FieldView<'a, 'b>> {
        if self.nests_too_deep() {
            return None;
        }
        Some(field_view(self.ty(), bytes.get(..self.size())?))
    }

    /// An element's bytes, to write: as [`view`](Self::view).
    pub fn view_mut<'b>(self, bytes: &'b mut [u8]) -> Option<FieldViewMut<'a, 'b>> {
        if self.nests_too_deep() {
            return None;
        }
        let size = self.size();
        Some(field_view_mut(self.ty(), bytes.get_mut(..size)?))
    }
}

/// How deep a value is in the value it's walked from: how many `Vec`s,
/// and how many structs, enums and `Vec`s together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Depth {
    vecs: usize,
    levels: usize,
}

fn kind_type(set: &Layouts, kind: Kind, depth: Depth) -> FieldType<'_> {
    let inner = Depth {
        levels: depth.levels + 1,
        ..depth
    };
    match kind {
        Kind::Scalar(s) => FieldType::Scalar(s),
        Kind::Struct(index) => FieldType::Struct(LayoutRef {
            set,
            index,
            depth: inner,
        }),
        Kind::Enum(index) => FieldType::Enum(LayoutRef {
            set,
            index,
            depth: inner,
        }),
        Kind::String => FieldType::String,
        Kind::Vec(e) => FieldType::Vec(Elem {
            set,
            kind: set.0.elems[e],
            depth: Depth {
                vecs: depth.vecs + 1,
                ..inner
            },
        }),
        Kind::Handle(a) => FieldType::Handle(&set.0.assets[a]),
    }
}

fn field_view<'a, 'b>(ty: FieldType<'a>, bytes: &'b [u8]) -> FieldView<'a, 'b> {
    match ty {
        FieldType::Scalar(s) => FieldView::Scalar(s, bytes),
        FieldType::Struct(layout) => FieldView::Struct(View { layout, bytes }),
        FieldType::Enum(layout) => FieldView::Enum(View { layout, bytes }),
        FieldType::String => FieldView::String(HeapParts::read(bytes)),
        FieldType::Vec(e) => FieldView::Vec(HeapParts::read(bytes), e),
        FieldType::Handle(asset) => FieldView::Handle(
            u64::from_le_bytes(bytes.try_into().expect("a handle's 8 bytes")),
            asset,
        ),
    }
}

fn field_view_mut<'a, 'b>(ty: FieldType<'a>, bytes: &'b mut [u8]) -> FieldViewMut<'a, 'b> {
    match ty {
        FieldType::Scalar(s) => FieldViewMut::Scalar(s, bytes),
        FieldType::Struct(layout) => FieldViewMut::Struct(ViewMut { layout, bytes }),
        FieldType::Enum(layout) => FieldViewMut::Enum(ViewMut { layout, bytes }),
        FieldType::String => FieldViewMut::String(bytes),
        FieldType::Vec(e) => FieldViewMut::Vec(bytes, e),
        FieldType::Handle(asset) => FieldViewMut::Handle(bytes, asset),
    }
}

impl<'a> Field<'a> {
    /// Whether it's a field of `layout`.
    fn of(self, layout: LayoutRef<'_>) -> bool {
        Arc::ptr_eq(&self.set.0, &layout.set.0) && self.parent == layout.index
    }

    /// Its name, or its index (`"0"`) in a tuple struct.
    pub fn name(self) -> &'a str {
        &self.raw.name
    }

    /// Its type's name: `f32`, `Vec3`, `Entity`, ...
    pub fn type_name(self) -> &'a str {
        &self.raw.ty
    }

    pub fn ty(self) -> FieldType<'a> {
        kind_type(self.set, self.kind, self.depth)
    }

    pub fn offset(self) -> usize {
        self.raw.offset as usize
    }

    pub fn size(self) -> usize {
        self.kind.size(&self.set.0.list) as usize
    }

    /// Where it is in its struct's bytes: within them, as the set checked.
    pub fn range(self) -> Range<usize> {
        self.offset()..self.offset() + self.size()
    }
}

/// Bytes read as a layout: exactly as many as it takes.
#[derive(Debug, Clone, Copy)]
pub struct View<'a, 'b> {
    layout: LayoutRef<'a>,
    bytes: &'b [u8],
}

/// A field's bytes in a [`View`].
#[derive(Debug, Clone, Copy)]
pub enum FieldView<'a, 'b> {
    /// A scalar's bytes, exactly its [`Scalar::size`].
    Scalar(Scalar, &'b [u8]),
    Struct(View<'a, 'b>),
    Enum(View<'a, 'b>),
    /// A `String`'s address and length in the mod's memory.
    String(HeapParts),
    /// A `Vec`'s address and length in the mod's memory, and its elements'
    /// type.
    Vec(HeapParts, Elem<'a>),
    /// A handle's id, and its asset type's name.
    Handle(u64, &'a str),
}

impl<'a, 'b> View<'a, 'b> {
    pub fn layout(self) -> LayoutRef<'a> {
        self.layout
    }

    pub fn bytes(self) -> &'b [u8] {
        self.bytes
    }

    /// The bytes of `field`.
    ///
    /// # Panics
    ///
    /// If `field` isn't one of this layout's.
    pub fn field(self, field: Field<'a>) -> FieldView<'a, 'b> {
        assert!(field.of(self.layout), "a field of another layout");
        field_view(field.ty(), &self.bytes[field.range()])
    }

    /// Each field with its bytes (a struct's; an enum has none of its own).
    pub fn fields(self) -> impl Iterator<Item = (Field<'a>, FieldView<'a, 'b>)> {
        self.layout.fields().map(move |f| (f, self.field(f)))
    }

    /// An enum's variant, by its tag. `None` for a struct, or a tag no
    /// variant has.
    pub fn variant(self) -> Option<Variant<'a>> {
        if !self.layout.is_enum() {
            return None;
        }
        let tag = u32::from_le_bytes(self.bytes[..4].try_into().expect("room for the tag"));
        self.layout.variants().nth(tag as usize)
    }

    /// An enum's variant and its fields with their bytes; `None` as
    /// [`View::variant`].
    pub fn variant_fields(
        self,
    ) -> Option<(
        Variant<'a>,
        impl Iterator<Item = (Field<'a>, FieldView<'a, 'b>)>,
    )> {
        let variant = self.variant()?;
        Some((variant, variant.fields().map(move |f| (f, self.field(f)))))
    }
}

/// Bytes read and written as a layout: exactly as many as it takes.
#[derive(Debug)]
pub struct ViewMut<'a, 'b> {
    layout: LayoutRef<'a>,
    bytes: &'b mut [u8],
}

/// A field's bytes in a [`ViewMut`].
#[derive(Debug)]
pub enum FieldViewMut<'a, 'c> {
    /// A scalar's bytes, exactly its [`Scalar::size`].
    Scalar(Scalar, &'c mut [u8]),
    Struct(ViewMut<'a, 'c>),
    Enum(ViewMut<'a, 'c>),
    /// A `String`'s [`HEAP_PARTS`] bytes: see [`HeapParts::write`].
    String(&'c mut [u8]),
    /// A `Vec`'s [`HEAP_PARTS`] bytes, and its elements' type.
    Vec(&'c mut [u8], Elem<'a>),
    /// A handle's [`HANDLE_SIZE`] bytes (its id), and its asset type's name.
    Handle(&'c mut [u8], &'a str),
}

impl<'a, 'b> ViewMut<'a, 'b> {
    pub fn layout(&self) -> LayoutRef<'a> {
        self.layout
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        self.bytes
    }

    pub fn as_view(&self) -> View<'a, '_> {
        View {
            layout: self.layout,
            bytes: self.bytes,
        }
    }

    /// The bytes of `field`.
    ///
    /// # Panics
    ///
    /// If `field` isn't one of this layout's.
    pub fn field(&mut self, field: Field<'a>) -> FieldViewMut<'a, '_> {
        assert!(field.of(self.layout), "a field of another layout");
        field_view_mut(field.ty(), &mut self.bytes[field.range()])
    }

    /// Makes an enum `variant`, with its fields zero: its tag set, and the
    /// rest of its bytes cleared.
    ///
    /// # Panics
    ///
    /// If `variant` isn't one of this layout's.
    pub fn set_variant(&mut self, variant: Variant<'a>) {
        assert!(
            Arc::ptr_eq(&variant.set.0, &self.layout.set.0) && variant.parent == self.layout.index,
            "a variant of another layout"
        );
        self.bytes.fill(0);
        self.bytes[..4].copy_from_slice(&(variant.index as u32).to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(name: &str, size: u32, fields: &[(&str, &str, u32)]) -> Layout {
        Layout {
            name: name.to_owned(),
            size,
            align: 4,
            fields: fields
                .iter()
                .map(|&(name, ty, offset)| FieldLayout {
                    name: name.to_owned(),
                    ty: ty.to_owned(),
                    offset,
                })
                .collect(),
            ..Layout::default()
        }
    }

    type Fields<'a> = &'a [(&'a str, &'a str, u32)];

    fn enum_layout(name: &str, size: u32, variants: &[(&str, Fields<'_>)]) -> Layout {
        Layout {
            name: name.to_owned(),
            size,
            align: 4,
            variants: variants
                .iter()
                .map(|&(variant, fields)| VariantLayout {
                    name: variant.to_owned(),
                    fields: layout("", 0, fields).fields,
                })
                .collect(),
            ..Layout::default()
        }
    }

    #[test]
    fn enums_are_walked_by_their_tag() {
        let set = Layouts::new([
            enum_layout(
                "Shape",
                12,
                &[
                    ("Dot", &[]),
                    ("Circle", &[("0", "f32", 4)]),
                    ("Box", &[("w", "f32", 4), ("h", "f32", 8)]),
                ],
            ),
            layout("Body", 16, &[("id", "u32", 0), ("shape", "Shape", 4)]),
        ])
        .unwrap();
        let body = set.get("Body").unwrap();
        let mut bytes = vec![0u8; 16];
        let mut view = body.view_mut(&mut bytes).unwrap();
        let shape = body.field("shape").unwrap();
        let FieldViewMut::Enum(mut inner) = view.field(shape) else {
            panic!("`shape` is an enum");
        };
        assert!(inner.layout().is_enum());
        let boxed = inner.layout().variant("Box").unwrap();
        assert_eq!((boxed.index(), boxed.is_tuple()), (2, false));
        inner.bytes()[4..].fill(0xff);
        inner.set_variant(boxed);
        assert_eq!(
            inner.bytes()[..8],
            [2, 0, 0, 0, 0, 0, 0, 0],
            "the tag, and the fields cleared"
        );
        let h = boxed.fields().nth(1).unwrap();
        let FieldViewMut::Scalar(Scalar::F32, b) = inner.field(h) else {
            panic!("`h` is an f32");
        };
        b.copy_from_slice(&3.5f32.to_le_bytes());
        let FieldView::Enum(shape) = body.view(&bytes).unwrap().field(shape) else {
            panic!("`shape` is an enum");
        };
        let (variant, mut fields) = shape.variant_fields().unwrap();
        assert_eq!(variant.name(), "Box");
        let (_, FieldView::Scalar(_, w)) = fields.next().unwrap() else {
            panic!("`w` is a scalar");
        };
        assert_eq!(w, [0; 4]);
        let (h, FieldView::Scalar(_, b)) = fields.next().unwrap() else {
            panic!("`h` is a scalar");
        };
        assert_eq!(
            (h.name(), f32::from_le_bytes(b.try_into().unwrap())),
            ("h", 3.5)
        );
        drop(fields);
        // A tag no variant has.
        bytes[4] = 3;
        let FieldView::Enum(shape) = body
            .view(&bytes)
            .unwrap()
            .field(body.field("shape").unwrap())
        else {
            panic!("`shape` is an enum");
        };
        assert!(shape.variant().is_none());
        assert!(body.view(&bytes).unwrap().variant().is_none(), "a struct");
    }

    #[test]
    fn enums_the_host_couldnt_walk_are_refused() {
        let refused = |layouts: Vec<Layout>, why: &str| {
            let err = Layouts::new(layouts).unwrap_err();
            assert!(err.contains(why), "{err}");
        };
        refused(
            vec![enum_layout("E", 8, &[("A", &[("0", "u32", 0)])])],
            "past its end",
        );
        refused(
            vec![enum_layout("E", 8, &[("A", &[("0", "u64", 4)])])],
            "past its end",
        );
        refused(
            vec![enum_layout("E", 2, &[("A", &[])])],
            "no room for its tag",
        );
        refused(
            vec![enum_layout("E", 4, &[("A", &[]), ("A", &[])])],
            "two variants named `A`",
        );
        let mut both = enum_layout("E", 8, &[("A", &[])]);
        both.fields = layout("", 0, &[("x", "u32", 4)]).fields;
        refused(vec![both], "both fields and variants");
    }

    #[test]
    fn a_valid_set_is_walked_through_views() {
        let set = Layouts::new([
            layout("Vec2", 8, &[("x", "f32", 0), ("y", "f32", 4)]),
            layout("Body", 16, &[("at", "Vec2", 0), ("owner", "u64", 8)]),
            // The same layout again is fine.
            layout("Vec2", 8, &[("x", "f32", 0), ("y", "f32", 4)]),
        ])
        .unwrap();
        assert_eq!(set.len(), 2);
        let body = set.get("Body").unwrap();
        let mut bytes = vec![0u8; 20];
        bytes[4..8].copy_from_slice(&2.5f32.to_le_bytes());
        let view = body.view(&bytes).unwrap();
        assert_eq!(
            view.bytes().len(),
            16,
            "a view takes exactly the layout's size"
        );
        let (at, FieldView::Struct(inner)) = view.fields().next().unwrap() else {
            panic!("`at` is a struct");
        };
        assert_eq!(at.name(), "at");
        let y = inner.layout().field("y").unwrap();
        let FieldView::Scalar(Scalar::F32, b) = inner.field(y) else {
            panic!("`y` is an f32");
        };
        assert_eq!(f32::from_le_bytes(b.try_into().unwrap()), 2.5);
        assert!(body.view(&bytes[..15]).is_none(), "too few bytes");
    }

    #[test]
    fn strings_and_vecs_are_their_three_numbers() {
        let set = Layouts::new([
            layout("Vec2", 8, &[("x", "f32", 0), ("y", "f32", 4)]),
            layout(
                "Bag",
                28,
                &[
                    ("name", "String", 0),
                    ("at", "Vec<Vec<Vec2>>", 12),
                    ("n", "u32", 24),
                ],
            ),
            layout("Holder", 28, &[("bag", "Bag", 0)]),
            layout("Plain", 8, &[("at", "Vec2", 0)]),
        ])
        .unwrap();
        let bag = set.get("Bag").unwrap();
        assert!(bag.has_heap());
        assert!(set.get("Holder").unwrap().has_heap(), "through a field");
        assert!(!set.get("Plain").unwrap().has_heap());
        let mut bytes = vec![0u8; 28];
        HeapParts {
            ptr: 64,
            len: 5,
            cap: 8,
        }
        .write(&mut bytes[0..12]);
        HeapParts {
            ptr: 128,
            len: 2,
            cap: 2,
        }
        .write(&mut bytes[12..24]);
        let view = bag.view(&bytes).unwrap();
        let fields: Vec<_> = view.fields().collect();
        let FieldView::String(name) = fields[0].1 else {
            panic!("`name` is a `String`");
        };
        assert_eq!((name.ptr, name.len, name.cap), (64, 5, 8));
        let (at, FieldView::Vec(parts, outer)) = fields[1] else {
            panic!("`at` is a `Vec`");
        };
        assert_eq!(at.type_name(), "Vec<Vec<Vec2>>");
        assert_eq!((parts.ptr, parts.len), (128, 2));
        assert_eq!(
            (outer.size(), outer.type_name()),
            (12, "Vec<Vec2>".to_owned())
        );
        // An element's bytes: the inner `Vec`'s three numbers.
        let mut elem = [0u8; 12];
        HeapParts {
            ptr: 256,
            len: 1,
            cap: 1,
        }
        .write(&mut elem);
        let Some(FieldView::Vec(inner_parts, inner)) = outer.view(&elem) else {
            panic!("a `Vec<Vec2>`");
        };
        assert_eq!(inner_parts.ptr, 256);
        assert_eq!((inner.size(), inner.type_name()), (8, "Vec2".to_owned()));
        let v2 = 1.5f32
            .to_le_bytes()
            .into_iter()
            .chain(2.5f32.to_le_bytes())
            .collect::<Vec<_>>();
        let Some(FieldView::Struct(v)) = inner.view(&v2) else {
            panic!("a `Vec2`");
        };
        let y = v.layout().field("y").unwrap();
        let FieldView::Scalar(Scalar::F32, b) = v.field(y) else {
            panic!("`y` is an f32");
        };
        assert_eq!(f32::from_le_bytes(b.try_into().unwrap()), 2.5);
        assert!(inner.view(&v2[..7]).is_none(), "too few bytes");
        // Writing through a view.
        let mut out = vec![0u8; 28];
        let mut view = bag.view_mut(&mut out).unwrap();
        let name = view.layout().field("name").unwrap();
        let FieldViewMut::String(b) = view.field(name) else {
            panic!("`name` is a `String`");
        };
        HeapParts {
            ptr: 8,
            len: 1,
            cap: 1,
        }
        .write(b);
        assert_eq!(&out[0..12], &[8, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    }

    #[test]
    fn handles_are_their_ids() {
        let set = Layouts::new([
            layout("Plain", 4, &[("n", "u32", 0)]),
            layout(
                "Badge",
                24,
                &[
                    ("picture", "Handle<Picture>", 0),
                    ("all", "Vec<Handle<Sound>>", 8),
                ],
            ),
            layout("Holder", 24, &[("badge", "Badge", 0)]),
        ])
        .unwrap();
        let badge = set.get("Badge").unwrap();
        assert!(badge.has_handles() && badge.has_heap());
        assert!(set.get("Holder").unwrap().has_handles(), "through a field");
        assert!(!set.get("Plain").unwrap().has_handles());
        let mut bytes = vec![0u8; 24];
        bytes[0..8].copy_from_slice(&77u64.to_le_bytes());
        let view = badge.view(&bytes).unwrap();
        let fields: Vec<_> = view.fields().collect();
        let FieldView::Handle(77, "Picture") = fields[0].1 else {
            panic!("`picture` is a handle: {:?}", fields[0].1);
        };
        let (_, FieldView::Vec(_, elem)) = fields[1] else {
            panic!("`all` is a `Vec`");
        };
        assert_eq!(
            (elem.size(), elem.type_name()),
            (8, "Handle<Sound>".to_owned())
        );
        refused(
            vec![layout("A", 8, &[("h", "Handle<>", 0)])],
            "unknown type",
        );
        refused(
            vec![layout("A", 8, &[("h", "Handle<Vec<u8>>", 0)])],
            "unknown type",
        );
        refused(
            vec![layout("A", 4, &[("h", "Handle<P>", 0)])],
            "past its end",
        );
    }

    fn refused(layouts: Vec<Layout>, why: &str) {
        let err = Layouts::new(layouts).unwrap_err();
        assert!(err.contains(why), "{err}");
    }

    #[test]
    fn layouts_the_host_couldnt_walk_are_refused() {
        let refused = |layouts: Vec<Layout>, why: &str| {
            let err = Layouts::new(layouts).unwrap_err();
            assert!(err.contains(why), "{err}");
        };
        refused(vec![layout("A", 4, &[("a", "A", 0)])], "contains itself");
        refused(
            vec![
                layout("A", 4, &[("b", "B", 0)]),
                layout("B", 4, &[("a", "A", 0)]),
            ],
            "contains itself",
        );
        // A name twice with different layouts: one may hide a loop the
        // other's checks don't see.
        refused(
            vec![layout("A", 4, &[("a", "A", 0)]), layout("A", 4, &[])],
            "two different layouts",
        );
        refused(vec![layout("A", 4, &[("x", "f64", 0)])], "past its end");
        refused(
            vec![layout("A", 4, &[("x", "u8", u32::MAX)])],
            "past its end",
        );
        refused(
            vec![layout("A", 4, &[("x", "Box<u32>", 0)])],
            "unknown type",
        );
        refused(vec![layout("A", 4, &[("x", "Vec<B>", 0)])], "unknown type");
        refused(vec![layout("A", 8, &[("x", "String", 0)])], "past its end");
        let deep = format!(
            "{}u8{}",
            "Vec<".repeat(MAX_NESTING + 1),
            ">".repeat(MAX_NESTING + 1)
        );
        refused(vec![layout("A", 12, &[("x", &deep, 0)])], "unknown type");
        refused(vec![layout("A", MAX_SIZE + 4, &[])], "larger than");
        let mut odd = layout("A", 4, &[]);
        odd.align = 3;
        refused(vec![odd], "alignment");
        let chain: Vec<Layout> = (0..=MAX_NESTING + 1)
            .map(|i| {
                let next = format!("L{}", i + 1);
                if i == MAX_NESTING + 1 {
                    layout(&format!("L{i}"), 4, &[])
                } else {
                    layout(&format!("L{i}"), 4, &[("n", &next, 0)])
                }
            })
            .collect();
        refused(chain, "nests more than");
    }

    /// A layout may hold itself as a `Vec`'s elements (Bevy's
    /// `FontSource::List`), directly or through another: values are walked
    /// no more than [`MAX_NESTING`] `Vec`s deep, an element past that has
    /// no view. Inline, it's still refused.
    #[test]
    fn a_layout_may_hold_itself_through_a_vec() {
        let set = Layouts::new([layout("T", 12, &[("kids", "Vec<T>", 0)])]).unwrap();
        let t = set.get("T").unwrap();
        assert!(t.has_heap());
        let set2 = Layouts::new([
            layout("A", 12, &[("b", "B", 0)]),
            layout("B", 12, &[("a", "Vec<Vec<A>>", 0)]),
        ])
        .unwrap();
        assert!(set2.get("A").unwrap().has_heap());
        // One `Vec` deeper each time round: the 17th has no view.
        let bytes = [0u8; 12];
        let mut view = t.view(&bytes).unwrap();
        for depth in 1..=MAX_NESTING + 1 {
            let (_, FieldView::Vec(_, elem)) = view.fields().next().unwrap() else {
                panic!("`kids` is a `Vec`");
            };
            assert_eq!(elem.nests_too_deep(), depth > MAX_NESTING);
            match elem.view(&bytes) {
                Some(FieldView::Struct(inner)) => view = inner,
                Some(_) => panic!("a `T`"),
                None => assert_eq!(depth, MAX_NESTING + 1),
            }
        }
        refused(
            vec![
                layout("A", 12, &[("b", "B", 0)]),
                layout("B", 12, &[("a", "A", 0)]),
            ],
            "contains itself",
        );
    }

    /// Structs, enums and `Vec`s count together toward [`MAX_LEVELS`]: a
    /// cycle of 15 layouts closed by a `Vec` goes 16 levels deeper each
    /// time round, so its fifth `Vec` (5 of [`MAX_NESTING`]) is too deep.
    #[test]
    fn a_long_cycle_through_a_vec_stops_at_max_levels() {
        let n = 15;
        let layouts: Vec<Layout> = (0..n)
            .map(|i| {
                if i + 1 < n {
                    layout(&format!("L{i}"), 12, &[("n", &format!("L{}", i + 1), 0)])
                } else {
                    layout(&format!("L{i}"), 12, &[("kids", "Vec<L0>", 0)])
                }
            })
            .collect();
        let set = Layouts::new(layouts).unwrap();
        let bytes = [0u8; 12];
        let mut view = set.get("L0").unwrap().view(&bytes).unwrap();
        let mut crossings = 0;
        loop {
            match view.fields().next().unwrap().1 {
                FieldView::Struct(inner) => view = inner,
                FieldView::Vec(_, elem) => {
                    crossings += 1;
                    if elem.nests_too_deep() {
                        assert!(elem.view(&bytes).is_none());
                        let err = elem.too_deep("the value");
                        assert_eq!(
                            err,
                            format!(
                                "the value nests structs, enums and `Vec`s more than \
                                 {MAX_LEVELS} deep"
                            )
                        );
                        break;
                    }
                    let Some(FieldView::Struct(inner)) = elem.view(&bytes) else {
                        panic!("an `L0`");
                    };
                    view = inner;
                }
                _ => panic!("a struct or a `Vec`"),
            }
        }
        assert_eq!(crossings, MAX_LEVELS / 16 + 1);
        assert!(crossings <= MAX_NESTING);
    }

    #[test]
    #[should_panic(expected = "a field of another layout")]
    fn a_field_of_another_layout_is_refused() {
        let set = Layouts::new([
            layout("A", 4, &[("a", "u32", 0)]),
            layout("B", 8, &[("b", "u64", 0)]),
        ])
        .unwrap();
        let b = set.get("B").unwrap().fields().next().unwrap();
        set.get("A").unwrap().view(&[0; 4]).unwrap().field(b);
    }

    #[test]
    fn a_long_chain_is_refused_without_overflowing_the_stack() {
        let n = 200_000;
        let layouts = (0..n).map(|i| {
            let next = format!("L{}", i + 1);
            let fields: Vec<(&str, &str, u32)> = if i + 1 < n {
                vec![("n", next.as_str(), 0)]
            } else {
                Vec::new()
            };
            layout(&format!("L{i}"), 4, &fields)
        });
        let err = Layouts::new(layouts.collect::<Vec<_>>()).unwrap_err();
        assert!(err.contains("nests more than"), "{err}");
    }

    #[test]
    fn checking_wide_nesting_is_fast() {
        // Each layout has many fields of the next: walking every path would
        // take 64^15 steps.
        let fields: Vec<(String, String)> =
            (0..64).map(|k| (format!("f{k}"), String::new())).collect();
        let mut layouts = Vec::new();
        for i in 0..MAX_NESTING {
            let next = format!("L{}", i + 1);
            let f: Vec<(&str, &str, u32)> = fields
                .iter()
                .map(|(n, _)| (n.as_str(), next.as_str(), 0))
                .collect();
            layouts.push(layout(&format!("L{i}"), 4, &f));
        }
        layouts.push(layout(&format!("L{MAX_NESTING}"), 4, &[]));
        let start = std::time::Instant::now();
        Layouts::new(layouts).unwrap();
        assert!(start.elapsed().as_secs() < 5);
    }
}
