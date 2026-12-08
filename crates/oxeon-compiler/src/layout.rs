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
/// and so on). The host walks them recursively.
pub const MAX_NESTING: usize = 16;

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
}

impl Kind {
    fn layout(self) -> Option<usize> {
        match self {
            Kind::Scalar(_) => None,
            Kind::Struct(i) | Kind::Enum(i) => Some(i),
        }
    }
}

/// A set of layouts, each checked: names are unique, every field's type is
/// a [`Scalar`] or another layout in the set, every field lies within its
/// struct (an enum's fields after its tag, a `u32` at offset 0), an enum's
/// variants have different names, alignments are powers of two up to
/// [`MAX_ALIGN`], sizes are at most [`MAX_SIZE`], and no layout contains
/// itself or nests more than [`MAX_NESTING`] deep.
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
        // Each field's kind, checked to lie within its layout, past the
        // tag in an enum (`start`).
        let fields_of = |l: &Layout, fields: &[FieldLayout], start: u32| {
            let mut kinds = Vec::with_capacity(fields.len());
            for f in fields {
                let (kind, size) = match Scalar::from_name(&f.ty) {
                    Some(s) => (Kind::Scalar(s), s.size() as u64),
                    None => match by_name.get(&f.ty) {
                        Some(&i) if list[i].variants.is_empty() => {
                            (Kind::Struct(i), u64::from(list[i].size))
                        }
                        Some(&i) => (Kind::Enum(i), u64::from(list[i].size)),
                        None => {
                            return Err(format!(
                                "`{}`'s field `{}` has an unknown type `{}`",
                                l.name, f.name, f.ty
                            ));
                        }
                    },
                };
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
        // layouts it's given, it can't overflow the stack.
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
                    for j in inner.filter_map(|k| k.layout()) {
                        deepest =
                            deepest.max(depth(j, level + 1, kinds, variant_kinds, state)? + 1);
                    }
                    state[i] = State::Done(deepest);
                    deepest
                }
            };
            (level + d <= MAX_NESTING).then_some(d)
        }
        let mut state = vec![State::New; list.len()];
        for (i, l) in list.iter().enumerate() {
            if depth(i, 0, &kinds, &variant_kinds, &mut state).is_none() {
                return Err(format!(
                    "`{}` contains itself, or nests more than {MAX_NESTING} deep",
                    l.name
                ));
            }
        }
        Ok(Layouts(Arc::new(Checked {
            list,
            kinds,
            variant_kinds,
            by_name,
        })))
    }

    /// The layout named `name`.
    pub fn get(&self, name: &str) -> Option<LayoutRef<'_>> {
        let &index = self.0.by_name.get(name)?;
        Some(LayoutRef { set: self, index })
    }

    /// Every layout in the set.
    pub fn iter(&self) -> impl Iterator<Item = LayoutRef<'_>> {
        (0..self.0.list.len()).map(|index| LayoutRef { set: self, index })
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
        let (set, parent) = (self.set, self.index);
        layout
            .fields
            .iter()
            .zip(&set.0.kinds[self.index])
            .map(move |(raw, &kind)| Field {
                set,
                parent,
                raw,
                kind,
            })
    }

    /// A handle to it that keeps its set.
    pub fn to_owned(self) -> OwnedLayout {
        OwnedLayout {
            set: self.set.clone(),
            index: self.index,
        }
    }

    /// The field named `name`.
    pub fn field(self, name: &str) -> Option<Field<'a>> {
        self.fields().find(|f| f.name() == name)
    }

    /// Whether it's an enum's: a tag and variants, no fields of its own.
    pub fn is_enum(self) -> bool {
        !self.layout().variants.is_empty()
    }

    /// An enum's variants, by tag (none for a struct).
    pub fn variants(self) -> impl ExactSizeIterator<Item = Variant<'a>> + 'a {
        let set = self.set;
        let parent = self.index;
        self.layout()
            .variants
            .iter()
            .enumerate()
            .map(move |(index, raw)| Variant {
                set,
                parent,
                index,
                raw,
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
        let (set, parent) = (self.set, self.parent);
        self.raw
            .fields
            .iter()
            .zip(&set.0.variant_kinds[parent][self.index])
            .map(move |(raw, &kind)| Field {
                set,
                parent,
                raw,
                kind,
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
}

impl OwnedLayout {
    pub fn get(&self) -> LayoutRef<'_> {
        LayoutRef {
            set: &self.set,
            index: self.index,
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
}

/// What a [`Field`] holds.
#[derive(Debug, Clone, Copy)]
pub enum FieldType<'a> {
    Scalar(Scalar),
    Struct(LayoutRef<'a>),
    Enum(LayoutRef<'a>),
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
        let set = self.set;
        match self.kind {
            Kind::Scalar(s) => FieldType::Scalar(s),
            Kind::Struct(index) => FieldType::Struct(LayoutRef { set, index }),
            Kind::Enum(index) => FieldType::Enum(LayoutRef { set, index }),
        }
    }

    pub fn offset(self) -> usize {
        self.raw.offset as usize
    }

    pub fn size(self) -> usize {
        match self.ty() {
            FieldType::Scalar(s) => s.size(),
            FieldType::Struct(l) | FieldType::Enum(l) => l.size(),
        }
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
        let bytes = &self.bytes[field.range()];
        match field.ty() {
            FieldType::Scalar(s) => FieldView::Scalar(s, bytes),
            FieldType::Struct(layout) => FieldView::Struct(View { layout, bytes }),
            FieldType::Enum(layout) => FieldView::Enum(View { layout, bytes }),
        }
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
        let bytes = &mut self.bytes[field.range()];
        match field.ty() {
            FieldType::Scalar(s) => FieldViewMut::Scalar(s, bytes),
            FieldType::Struct(layout) => FieldViewMut::Struct(ViewMut { layout, bytes }),
            FieldType::Enum(layout) => FieldViewMut::Enum(ViewMut { layout, bytes }),
        }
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
        refused(vec![layout("A", 4, &[("x", "String", 0)])], "unknown type");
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
