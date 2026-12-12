//! The game's methods mods call (M10's host table): Rust functions on its
//! resources, declared with [`crate::OxeonAppExt::expose_method_to_mods`].
//!
//! The bindings declare each in an `impl` of its resource's type, whose
//! body puts the arguments in a struct and calls `HostTable.call`; the
//! module lists the methods it calls ([`oxeon_compiler::MethodUse`]), and
//! each is checked against the game's when the mod loads ([`resolve`]).
//!
//! A system that takes `Res<R>` gets, for each call, a copy of `R` as it
//! was when the call started ([`Snapshots`]): the runtime's store holds
//! nothing borrowed from the world, so the game's method runs on that
//! copy. A copy is kept while `R` doesn't change.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

use bevy_ecs::change_detection::Tick;
use bevy_ecs::component::ComponentId;
use bevy_ecs::prelude::*;
use bevy_ecs::world::FilteredEntityRef;
use bevy_reflect::{FromReflect, PartialReflect, TypeInfo, TypePath, Typed};
use oxeon_compiler::layout::{Layouts, OwnedLayout, Scalar};

/// A resource's copy, for the calls of its methods.
pub(crate) type Snapshot = Arc<dyn Any + Send + Sync>;

/// A copy and when its resource last changed.
pub(crate) type Kept = (Tick, Snapshot);

/// A game's method mods may call.
pub struct ModMethod {
    /// The resource's type as mods name it: `ButtonInput<KeyCode>`.
    pub(crate) receiver: String,
    pub(crate) receiver_type: TypeId,
    pub(crate) receiver_info: &'static TypeInfo,
    /// The method's name: `pressed`.
    pub(crate) name: String,
    /// Its arguments' names and types, in order.
    pub(crate) params: Vec<(String, &'static TypeInfo)>,
    pub(crate) ret: &'static TypeInfo,
    #[allow(clippy::type_complexity)]
    call: Box<
        dyn Fn(
                &(dyn Any + Send + Sync),
                Vec<Box<dyn PartialReflect>>,
            ) -> Result<Box<dyn PartialReflect>, String>
            + Send
            + Sync,
    >,
    /// The resource's copy on an entity holding it (the one kept if it
    /// hasn't changed since), and when it last changed.
    pub(crate) snapshot: fn(&FilteredEntityRef, Option<&Kept>) -> Option<Kept>,
    /// The resource's component id.
    pub(crate) component_id: fn(&mut World) -> ComponentId,
}

impl ModMethod {
    /// `ButtonInput<KeyCode>::pressed`: how modules name it.
    pub(crate) fn full_name(&self) -> String {
        format!("{}::{}", self.receiver, self.name)
    }
}

fn snapshot<R: Resource + Clone>(
    e: &FilteredEntityRef,
    kept: Option<&(Tick, Snapshot)>,
) -> Option<(Tick, Snapshot)> {
    let r = e.get_ref::<R>()?;
    let changed = r.last_changed();
    if let Some((tick, kept)) = kept
        && *tick == changed
    {
        return Some((changed, kept.clone()));
    }
    Some((changed, Arc::new(R::clone(&r))))
}

fn component_id<R: Resource>(world: &mut World) -> ComponentId {
    world.register_component::<R>()
}

/// A Rust function a game gives mods as a method of the resource `R`:
/// `|keys: &ButtonInput<KeyCode>, input: KeyCode| keys.pressed(input)`,
/// with up to four arguments. Each argument is a type that crosses the
/// bridge as a field does (numbers, `bool`, `char`, `String`, structs and
/// enums of those, `Option`s and `Vec`s), with `FromReflect`; the result
/// is `()`, a number, `bool` or `char`.
pub trait IntoModMethod<R, Marker>: Send + Sync + 'static {
    #[doc(hidden)]
    fn params() -> Vec<&'static TypeInfo>;
    #[doc(hidden)]
    fn ret() -> &'static TypeInfo;
    #[doc(hidden)]
    fn call(
        &self,
        receiver: &R,
        args: Vec<Box<dyn PartialReflect>>,
    ) -> Result<Box<dyn PartialReflect>, String>;
}

macro_rules! into_mod_method {
    ($($a:ident),*) => {
        impl<R, F, T, $($a),*> IntoModMethod<R, fn($($a),*) -> T> for F
        where
            F: Fn(&R, $($a),*) -> T + Send + Sync + 'static,
            T: PartialReflect + Typed,
            $($a: FromReflect + Typed + TypePath,)*
        {
            fn params() -> Vec<&'static TypeInfo> {
                vec![$($a::type_info()),*]
            }
            fn ret() -> &'static TypeInfo {
                T::type_info()
            }
            #[allow(non_snake_case, unused_mut, unused_variables)]
            fn call(
                &self,
                receiver: &R,
                args: Vec<Box<dyn PartialReflect>>,
            ) -> Result<Box<dyn PartialReflect>, String> {
                let mut args = args.into_iter();
                $(
                    let value = args.next().ok_or("too few arguments")?;
                    let $a = $a::from_reflect(&*value).ok_or_else(|| {
                        format!("an argument isn't a `{}`", $a::type_path())
                    })?;
                )*
                Ok(Box::new(self(receiver, $($a),*)))
            }
        }
    };
}

into_mod_method!();
into_mod_method!(A0);
into_mod_method!(A0, A1);
into_mod_method!(A0, A1, A2);
into_mod_method!(A0, A1, A2, A3);

/// The methods the game declared, in order.
#[derive(Resource, Default)]
pub(crate) struct ExposedMethods(pub Vec<Arc<ModMethod>>);

/// The method `name` of `R`, from `f`, whose arguments are named `params`.
/// Panics if `params` doesn't name each of them, as the game's own
/// mistake.
pub(crate) fn method<R, M, F>(name: &str, params: &[&str], f: F) -> ModMethod
where
    R: Resource + Clone + Typed + TypePath,
    F: IntoModMethod<R, M>,
{
    let types = F::params();
    assert_eq!(
        types.len(),
        params.len(),
        "`{}::{name}` exposed to mods with {} argument name(s) for {} argument(s)",
        R::short_type_path(),
        params.len(),
        types.len()
    );
    let call = move |receiver: &(dyn Any + Send + Sync), args: Vec<Box<dyn PartialReflect>>| {
        let receiver = receiver
            .downcast_ref::<R>()
            .ok_or("the method was given another resource")?;
        f.call(receiver, args)
    };
    ModMethod {
        receiver: R::short_type_path().to_owned(),
        receiver_type: TypeId::of::<R>(),
        receiver_info: R::type_info(),
        name: name.to_owned(),
        params: params.iter().map(|p| (*p).to_owned()).zip(types).collect(),
        ret: F::ret(),
        call: Box::new(call),
        snapshot: snapshot::<R>,
        component_id: component_id::<R>,
    }
}

/// What a method returns, in Oxeon (`bool`, `()`), if mods can take it.
pub(crate) fn ret_name(info: &'static TypeInfo) -> Option<&'static str> {
    let path = info.type_path();
    if path == "()" {
        return Some("()");
    }
    // (Through the import's `i64`: not 128-bit numbers.)
    Scalar::from_name(path)
        .filter(|s| s.size() <= 8)
        .map(|_| path)
}

/// A method a module calls, checked against the game's.
pub(crate) struct Resolved {
    pub method: Arc<ModMethod>,
    /// The layout of the struct of its arguments.
    pub args: Option<OwnedLayout>,
}

/// The game's methods the module `uses` (by index), checked: each must be
/// one the game has, with the struct of its arguments holding a field of
/// each argument's name, in order, and the same result.
pub(crate) fn resolve(
    game: &HashMap<String, Arc<ModMethod>>,
    uses: &[oxeon_compiler::MethodUse],
    layouts: &Layouts,
) -> Result<Vec<Resolved>, String> {
    uses.iter()
        .map(|u| {
            let method = game
                .get(&u.name)
                .ok_or_else(|| format!("the game has no method `{}` for mods", u.name))?;
            let wrong = |why: &str| {
                Err(format!(
                    "the mod calls `{}` {why} than the game's: compile it with the game's bindings",
                    u.name
                ))
            };
            if ret_name(method.ret) != Some(u.ret.as_str()) {
                return wrong("with another result");
            }
            let args = match &u.args {
                None if method.params.is_empty() => None,
                None => return wrong("with fewer arguments"),
                Some(name) => {
                    let layout = layouts
                        .get(name)
                        .ok_or_else(|| format!("the mod has no layout of `{name}`"))?;
                    let fields: Vec<&str> = layout.fields().map(|f| f.name()).collect();
                    let params: Vec<&str> = method.params.iter().map(|(n, _)| n.as_str()).collect();
                    if layout.is_enum() || fields != params {
                        return wrong("with other arguments");
                    }
                    if layout.has_handles() {
                        return Err(format!(
                            "`{}` takes a handle: methods can't be given handles yet",
                            u.name
                        ));
                    }
                    Some(layout.to_owned())
                }
            };
            Ok(Resolved {
                method: method.clone(),
                args,
            })
        })
        .collect()
}

/// The copies of the resources a call's methods run on, by type; or why
/// a resource's methods can't be called in it.
pub(crate) type Snapshots = HashMap<TypeId, Result<Snapshot, String>>;

/// The mod's memory as a method's arguments are read from it: checked,
/// and no more in all than `left`.
struct Guest<'m> {
    memory: &'m mut dyn oxeon_host::Memory,
    left: usize,
}

impl crate::heap::Memory for Guest<'_> {
    fn read(&mut self, ptr: u32, len: usize) -> Result<Vec<u8>, String> {
        self.charge(len)?;
        let n = u32::try_from(len).map_err(|_| "a value longer than memory".to_owned())?;
        self.memory
            .read(ptr, n)
            .ok_or_else(|| format!("a value points past the mod's memory ({len} bytes at {ptr})"))
    }

    fn charge(&mut self, n: usize) -> Result<(), String> {
        self.left = self.left.checked_sub(n).ok_or_else(|| {
            format!(
                "the method's arguments point to more than the mod's memory holds ({n} bytes more)"
            )
        })?;
        Ok(())
    }

    fn handle(&mut self, _: u64, _: &'static TypeInfo) -> Result<Box<dyn PartialReflect>, String> {
        Err("methods can't be given handles yet".to_owned())
    }
}

/// What the module's calls of the game's methods reach, for one call of a
/// system: `methods` (by the module's index), run on `snapshots`; what a
/// call's arguments point to may be no more than `limit` bytes.
pub(crate) fn calls(
    methods: Arc<[Resolved]>,
    snapshots: Snapshots,
    limit: usize,
) -> oxeon_runtime::MethodCalls {
    Box::new(move |index, memory, args, _ret| {
        let r = methods
            .get(index as usize)
            .ok_or_else(|| format!("the mod called a method it doesn't list ({index})"))?;
        let m = &r.method;
        let receiver = snapshots
            .get(&m.receiver_type)
            .ok_or_else(|| {
                format!(
                    "`{}` is called from a system that doesn't take `Res<{}>`",
                    m.full_name(),
                    m.receiver
                )
            })?
            .as_ref()
            .map_err(|why| format!("`{}` {why}", m.full_name()))?;
        let values = match &r.args {
            None => Vec::new(),
            Some(layout) => {
                let layout = layout.get();
                let bytes = memory
                    .read(args, layout.size() as u32)
                    .ok_or("the method's arguments are outside the mod's memory")?;
                let view = layout
                    .view(&bytes)
                    .ok_or("the method's arguments are cut short")?;
                let infos: Vec<_> = m.params.iter().map(|(_, info)| *info).collect();
                let mut mem = Guest {
                    memory,
                    left: limit,
                };
                crate::bridge::argument_values(&infos, view, &mut mem)
                    .map_err(|e| format!("`{}`: {e}", m.full_name()))?
            }
        };
        // A panic in the game's method (on an argument the mod chose)
        // fails the mod's call, as an error of the method would, instead
        // of unwinding through the runtime. It ran on a copy of the
        // resource (`snapshots`), which the system drops when its call
        // fails (`SystemState.snapshots`), so nothing it left
        // half-changed is seen again.
        let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (m.call)(&**receiver, values)
        })) {
            Ok(out) => out.map_err(|e| format!("`{}`: {e}", m.full_name()))?,
            Err(panic) => {
                return Err(format!(
                    "`{}` panicked: {}",
                    m.full_name(),
                    panic_message(&*panic)
                ));
            }
        };
        let Some(s) = ret_name(m.ret).and_then(Scalar::from_name) else {
            return Ok(0);
        };
        let mut bits = [0u8; 8];
        crate::values::write(s, &*out, &mut bits[..s.size()])
            .ok_or_else(|| format!("`{}` returned another type", m.full_name()))?;
        Ok(u64::from_le_bytes(bits))
    })
}

/// A panic's message, as the default hook prints it.
fn panic_message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("Box<dyn Any>")
}
