//! Memory layouts for every type code generation handles, and how values of
//! each type are held: in a WebAssembly local (numbers, `bool`, `char`,
//! references) or in linear memory (structs, enums, tuples).
//!
//! Structs and tuples put their fields in declaration order, each aligned to
//! its own alignment (the same rule as the host-facing [`crate::Layout`]).
//! An enum is a `u32` tag (the variant's index) followed by the variant's
//! fields, laid out like a struct starting after the tag; its size fits the
//! largest variant.

use oxeon_types::fast::{HashMap, HashSet};
use std::cell::RefCell;
use std::rc::Rc;

use oxeon_mir::AdtTable;
use oxeon_types::check::ClosureInfo;
use oxeon_types::{DefId, Resolution, Ty};

use crate::{POINTER, Result, Scalar, align_to, scalar};

/// The largest alignment a type has (an `i64`'s, an `f64`'s).
pub(crate) const MAX_ALIGN: u32 = 8;

#[derive(Debug, Clone)]
pub(crate) struct FieldSlot {
    pub name: String,
    pub ty: Ty,
    pub offset: u32,
}

#[derive(Debug)]
pub(crate) enum Shape {
    Scalar,
    /// Structs and tuples.
    Struct(Vec<FieldSlot>),
    /// Each variant's fields; the tag is a `u32` at offset 0.
    Enum(Vec<(DefId, Vec<FieldSlot>)>),
    /// `[T; N]`: element `i` (the field named `i`) at `i * stride`, so an
    /// array of any length takes no more room here than one of one.
    Array {
        elem: Ty,
        stride: u32,
        len: u64,
    },
}

#[derive(Debug)]
pub(crate) struct TyLayout {
    pub size: u32,
    pub align: u32,
    pub shape: Shape,
}

impl TyLayout {
    /// The fields of a struct or tuple, or of one enum variant.
    pub fn fields(&self, variant: Option<DefId>) -> Option<&[FieldSlot]> {
        match (&self.shape, variant) {
            (Shape::Struct(fields), None) => Some(fields),
            (Shape::Enum(variants), Some(v)) => variants
                .iter()
                .find(|(d, _)| *d == v)
                .map(|(_, f)| f.as_slice()),
            _ => None,
        }
    }

    /// The fields of a struct (`None`) or of the variant with this index.
    pub fn fields_at(&self, variant: Option<usize>) -> Option<&[FieldSlot]> {
        match (&self.shape, variant) {
            (Shape::Struct(fields), None) => Some(fields),
            (Shape::Enum(variants), Some(i)) => variants.get(i).map(|(_, f)| f.as_slice()),
            _ => None,
        }
    }

    /// The offset and type of the field `name` of a struct, tuple or array
    /// (`None`) or of an enum's variant.
    pub fn field(&self, variant: Option<DefId>, name: &str) -> Option<(u32, Ty)> {
        if let Some(element) = self.array_element(variant.is_none(), name) {
            return element;
        }
        let slot = self.fields(variant)?.iter().find(|f| f.name == name)?;
        Some((slot.offset, slot.ty.clone()))
    }

    /// [`Self::field`], with the variant by its index.
    pub fn field_at(&self, variant: Option<usize>, name: &str) -> Option<(u32, Ty)> {
        if let Some(element) = self.array_element(variant.is_none(), name) {
            return element;
        }
        let slot = self.fields_at(variant)?.iter().find(|f| f.name == name)?;
        Some((slot.offset, slot.ty.clone()))
    }

    /// For an array, its element `name` (`Some(None)` when there's no such
    /// element); `None` for anything else.
    fn array_element(&self, no_variant: bool, name: &str) -> Option<Option<(u32, Ty)>> {
        let Shape::Array { elem, stride, len } = &self.shape else {
            return None;
        };
        let i = name.parse::<u64>().ok().filter(|i| no_variant && i < len);
        // The array's size fits in a `u32`, so its offsets do.
        Some(i.map(|i| ((i * u64::from(*stride)) as u32, elem.clone())))
    }
}

/// How a value of some type is held.
#[derive(Debug, Clone)]
pub(crate) enum Class {
    /// `()` and `!`: no runtime value.
    None,
    Scalar(Scalar),
    /// In linear memory; handled through its address.
    Memory(Rc<TyLayout>),
}

pub(crate) struct LayoutCx<'a> {
    pub res: &'a Resolution,
    pub adts: &'a AdtTable,
    /// Closure types are structs of their captures.
    pub closures: &'a HashMap<u32, ClosureInfo>,
    cache: RefCell<HashMap<Ty, Rc<TyLayout>>>,
    in_progress: RefCell<HashSet<Ty>>,
    /// The names the host knows types by.
    pub names: crate::names::HostNames,
}

impl<'a> LayoutCx<'a> {
    pub fn new(
        res: &'a Resolution,
        adts: &'a AdtTable,
        closures: &'a HashMap<u32, ClosureInfo>,
    ) -> Self {
        LayoutCx {
            res,
            adts,
            closures,
            cache: RefCell::default(),
            in_progress: RefCell::default(),
            names: Default::default(),
        }
    }

    /// The name the host knows `ty` by (see [`crate::names::HostNames`]).
    pub fn host_name(&self, ty: &Ty) -> String {
        self.names.name(ty, self.res)
    }

    /// The unsized type a struct is when its only field is one (`str`,
    /// `[T]`, or another such struct): Rust's `Path` and `OsStr` wrap a
    /// `str` this way. A reference to it is laid out as a reference to
    /// that type.
    pub fn unsized_core(&self, ty: &Ty) -> Option<Ty> {
        // A struct ending in a `dyn Trait` (`RcBox<dyn Shape>`): a
        // reference to it is the struct's address and the method table.
        if let Some(d) = self.adts.dyn_tail(ty) {
            return Some(d);
        }
        let mut ty = ty.clone();
        // (A struct can't hold itself, but don't count on it.)
        for _ in 0..8 {
            match &ty {
                Ty::Str | Ty::Slice(_) => return Some(ty),
                Ty::Adt(d, args) if self.adts.structs.contains_key(d) => {
                    let fields = self.adts.fields_in(*d, args)?;
                    let [(_, field)] = fields.as_slice() else {
                        return None;
                    };
                    ty = field.clone();
                }
                _ => return None,
            }
        }
        None
    }

    /// `&Path` as `&str`: a reference to a struct that's unsized
    /// ([`Self::unsized_core`]) as a reference to what it wraps.
    fn wide_ref(&self, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Ref(m, inner) if matches!(inner.as_ref(), Ty::Adt(..)) => {
                Some(Ty::Ref(*m, Box::new(self.unsized_core(inner)?)))
            }
            Ty::Box(inner) if matches!(inner.as_ref(), Ty::Adt(..)) => {
                Some(Ty::Ref(true, Box::new(self.unsized_core(inner)?)))
            }
            _ => None,
        }
    }

    pub fn class(&self, ty: &Ty) -> Result<Class> {
        if let Some(wide) = self.wide_ref(ty) {
            return self.class(&wide);
        }
        Ok(match ty {
            // A box is laid out like a reference to its value.
            Ty::Box(inner) => return self.class(&Ty::Ref(true, inner.clone())),
            Ty::Unit | Ty::Never => Class::None,
            // `&dyn Trait`: the data pointer and the method table index.
            // `&str` and `&[T]`: the address and the length.
            // `&Query`, stored (a closure's capture): the query's rows
            // pointer and count, as it's passed (`ParamRepr::Query`).
            Ty::Ref(_, inner)
                if matches!(
                    inner.as_ref(),
                    Ty::Dyn(..) | Ty::Str | Ty::Slice(_) | Ty::Query(..)
                ) =>
            {
                Class::Memory(self.layout(ty)?)
            }
            Ty::Ref(_, inner) => {
                // Don't compute the pointee's layout: a struct may refer to
                // itself through a reference.
                match inner.as_ref() {
                    Ty::Unknown | Ty::Infer(_) | Ty::Param(_) => {
                        return Err("uses a type that isn't known yet".to_owned());
                    }
                    _ => Class::Scalar(POINTER),
                }
            }
            // A query in memory (a `move` closure's capture of the
            // system's): laid out as a `&Query`, its rows and count.
            Ty::Adt(..) | Ty::Tuple(_) | Ty::Closure(..) | Ty::Array(..) | Ty::Query(..) => {
                Class::Memory(self.layout(ty)?)
            }
            // 128-bit integers: two `u64`s in memory (WebAssembly has no
            // wider number), whose arithmetic the library does.
            Ty::Int(oxeon_types::IntTy::I128 | oxeon_types::IntTy::U128) => {
                Class::Memory(self.layout(ty)?)
            }
            _ => match scalar(ty, self.res, &HashMap::default())? {
                Some(s) => Class::Scalar(s),
                None => Class::None,
            },
        })
    }

    /// The layout of any type with a runtime value.
    pub fn layout(&self, ty: &Ty) -> Result<Rc<TyLayout>> {
        if let Some(wide) = self.wide_ref(ty) {
            return self.layout(&wide);
        }
        // A box is laid out like a reference to its value.
        if let Ty::Box(inner) = ty {
            return self.layout(&Ty::Ref(true, inner.clone()));
        }
        if let Some(l) = self.cache.borrow().get(ty) {
            return Ok(l.clone());
        }
        if !self.in_progress.borrow_mut().insert(ty.clone()) {
            return Err(format!(
                "uses `{}`, which contains itself",
                ty.display(self.res)
            ));
        }
        let result = self.compute(ty);
        self.in_progress.borrow_mut().remove(ty);
        let layout = Rc::new(result?);
        self.cache.borrow_mut().insert(ty.clone(), layout.clone());
        Ok(layout)
    }

    fn compute(&self, ty: &Ty) -> Result<TyLayout> {
        match ty {
            // The low half first, as little-endian memory has it.
            Ty::Int(oxeon_types::IntTy::I128 | oxeon_types::IntTy::U128) => {
                let fields = vec![
                    ("lo".to_owned(), Ty::Int(oxeon_types::IntTy::U64)),
                    ("hi".to_owned(), Ty::Int(oxeon_types::IntTy::U64)),
                ];
                let (fields, size, align) = self.struct_fields(&fields, 0)?;
                Ok(TyLayout {
                    size,
                    align,
                    shape: Shape::Struct(fields),
                })
            }
            Ty::Ref(_, inner) if matches!(inner.as_ref(), Ty::Str | Ty::Slice(_)) => {
                let fields = vec![
                    ("ptr".to_owned(), Ty::Int(oxeon_types::IntTy::Usize)),
                    ("len".to_owned(), Ty::Int(oxeon_types::IntTy::Usize)),
                ];
                let (fields, size, align) = self.struct_fields(&fields, 0)?;
                Ok(TyLayout {
                    size,
                    align,
                    shape: Shape::Struct(fields),
                })
            }
            // A query in memory (a `move` closure's) is laid out as a
            // `&Query`: its rows and count.
            Ty::Query(..) | Ty::Ref(..)
                if matches!(ty, Ty::Query(..))
                    || matches!(ty, Ty::Ref(_, inner) if matches!(**inner, Ty::Query(..))) =>
            {
                let fields = vec![
                    ("rows".to_owned(), Ty::Int(oxeon_types::IntTy::U32)),
                    ("count".to_owned(), Ty::Int(oxeon_types::IntTy::U32)),
                ];
                let (fields, size, align) = self.struct_fields(&fields, 0)?;
                Ok(TyLayout {
                    size,
                    align,
                    shape: Shape::Struct(fields),
                })
            }
            Ty::Ref(_, inner) if matches!(inner.as_ref(), Ty::Dyn(..)) => {
                let fields = vec![
                    ("data".to_owned(), Ty::Int(oxeon_types::IntTy::U32)),
                    ("vtable".to_owned(), Ty::Int(oxeon_types::IntTy::U32)),
                ];
                let (fields, size, align) = self.struct_fields(&fields, 0)?;
                Ok(TyLayout {
                    size,
                    align,
                    shape: Shape::Struct(fields),
                })
            }
            Ty::Closure(id, args) => {
                let info = self.closures.get(id).ok_or("has an untyped closure")?;
                // Its captures, for this instance of the function it's in.
                let map: HashMap<DefId, Ty> = info
                    .generics
                    .iter()
                    .copied()
                    .zip(args.iter().cloned())
                    .collect();
                let fields: Vec<(String, Ty)> = info
                    .captures
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (i.to_string(), c.stored_ty().subst(&map)))
                    .collect();
                let (fields, size, align) = self.struct_fields(&fields, 0)?;
                Ok(TyLayout {
                    size: align_to(size, align),
                    align,
                    shape: Shape::Struct(fields),
                })
            }
            // `[T; N]`: `N` `T`s, each at a multiple of `T`'s size (which
            // is a multiple of its alignment).
            Ty::Array(t, n) => {
                if *n == oxeon_types::check::ARRAY_LEN_UNKNOWN {
                    return Err("uses an array whose length isn't known".to_owned());
                }
                let elem = self.layout(t)?;
                let stride = align_to(elem.size, elem.align);
                let size = u32::try_from(u64::from(stride) * *n)
                    .ok()
                    .filter(|s| *s <= i32::MAX as u32)
                    .ok_or_else(|| {
                        format!(
                            "uses `{}`, which is larger than WebAssembly's memory",
                            ty.display(self.res)
                        )
                    })?;
                Ok(TyLayout {
                    size,
                    align: elem.align,
                    shape: Shape::Array {
                        elem: (**t).clone(),
                        stride,
                        len: *n,
                    },
                })
            }
            Ty::Tuple(ts) => {
                let fields: Vec<(String, Ty)> = ts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i.to_string(), t.clone()))
                    .collect();
                let (fields, size, align) = self.struct_fields(&fields, 0)?;
                Ok(TyLayout {
                    size: align_to(size, align),
                    align,
                    shape: Shape::Struct(fields),
                })
            }
            Ty::Adt(d, args) => {
                // Each instantiation (`Option<i32>`, `Option<Point>`) has
                // its own layout.
                if self.adts.structs.contains_key(d) {
                    let fields = self.adts.fields_in(*d, args).expect("a struct");
                    let (mut fields, mut size, mut align) = self.struct_fields(&fields, 0)?;
                    // A struct that may end in an unsized value: its last
                    // field at a multiple of the largest alignment, the
                    // same for every type it holds (an `RcBox<Circle>` can
                    // become an `RcBox<dyn Shape>`).
                    if self.adts.maybe_unsized.contains(d)
                        && let Some(last) = fields.last_mut()
                    {
                        let l = self.layout(&last.ty)?;
                        last.offset = align_to(last.offset, MAX_ALIGN);
                        size = last.offset + l.size;
                        align = align.max(l.align);
                    }
                    return Ok(TyLayout {
                        size: align_to(size, align),
                        align,
                        shape: Shape::Struct(fields),
                    });
                }
                let variants = self
                    .adts
                    .enums
                    .get(d)
                    .ok_or_else(|| format!("uses `{}`", ty.display(self.res)))?;
                let mut size = 4;
                let mut align = 4;
                let mut laid_out = Vec::new();
                for (vdef, _) in variants {
                    let fields = self.adts.fields_in(*vdef, args).expect("a variant");
                    let (slots, end, a) = self.struct_fields(&fields, 4)?;
                    size = size.max(end);
                    align = align.max(a);
                    laid_out.push((*vdef, slots));
                }
                Ok(TyLayout {
                    size: align_to(size, align),
                    align,
                    shape: Shape::Enum(laid_out),
                })
            }
            // A `dyn Trait` at the end of a struct (`RcBox<dyn Shape>`): its
            // fields before it are laid out, it starts at the largest
            // alignment, and its size is in its method table.
            Ty::Dyn(..) => Ok(TyLayout {
                size: 0,
                align: MAX_ALIGN,
                shape: Shape::Struct(Vec::new()),
            }),
            _ => match self.class(ty)? {
                Class::Scalar(s) => Ok(TyLayout {
                    size: s.size(),
                    align: s.size(),
                    shape: Shape::Scalar,
                }),
                Class::None => Ok(TyLayout {
                    size: 0,
                    align: 1,
                    shape: Shape::Struct(Vec::new()),
                }),
                Class::Memory(_) => unreachable!("handled above"),
            },
        }
    }

    /// Lays out fields one after another from `start`; returns the slots,
    /// the end offset and the alignment.
    fn struct_fields(
        &self,
        fields: &[(String, Ty)],
        start: u32,
    ) -> Result<(Vec<FieldSlot>, u32, u32)> {
        let mut offset = start;
        let mut align = 1;
        let mut slots = Vec::new();
        for (name, ty) in fields {
            let l = self.layout(ty)?;
            let at = align_to(offset, l.align);
            slots.push(FieldSlot {
                name: name.clone(),
                ty: ty.clone(),
                offset: at,
            });
            offset = at + l.size;
            align = align.max(l.align);
        }
        Ok((slots, offset, align))
    }
}
