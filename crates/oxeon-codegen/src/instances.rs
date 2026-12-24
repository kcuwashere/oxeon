//! Function instances, interned data, vtables and function tables, and
//! compiling one instance's body.

use super::*;

/// A function instance: a function and its type arguments (none for
/// ordinary functions).
pub(crate) type Key = (Callee, Vec<Ty>);

/// How many slots a method table has before its methods: the drops, the
/// size and the alignment (see [`Instances::dyn_header`]).
pub(crate) const DYN_HEADER: usize = 4;
/// Slots 2 and 3 of a method table: the value's size and alignment.
pub(crate) const DYN_SIZE_SLOT: u32 = 2;
pub(crate) const DYN_ALIGN_SLOT: u32 = 3;

/// What `commands.entity(e).observe(..)` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Observed {
    Fn(DefId),
    /// A closure, by id.
    Closure(u32),
}

/// The export name of the observer a closure observing an entity is
/// compiled as.
pub(crate) fn observer_name(id: u32) -> String {
    format!("{{closure@{id}}} observer")
}

/// What a function instance is the body of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Callee {
    Fn(DefId),
    /// A closure, by id.
    Closure(u32),
    /// A closure as a `dyn FnOnce`: its body, which drops its captures even
    /// when nothing in it moves out of them ([`oxeon_mir::Body::owns_env`]).
    ClosureOnce(u32),
    /// A closure that captures nothing, called through a `fn` pointer:
    /// its body without the (empty) environment parameter.
    ClosurePointer(u32),
    /// A closure observing an entity
    /// (`commands.entity(e).observe(move |ev: On<E>, ..| ..)`): its body
    /// as the observer the host calls, its environment (the copy of the
    /// captures the host keeps) first, then system parameters.
    Observer(u32),
    /// A closure `plugin` adds as a system
    /// (`app.add_systems(Update, move || ..)`): its body as the system
    /// the host calls, its environment (the host's copy of the captures)
    /// first, then system parameters.
    ClosureSystem(u32),
    /// What drops a closure observer's captures, for the host
    /// ([`crate::capture_drop_name`]): `__dyn_drop_in_place` of the
    /// closure's type.
    CaptureDrop(u32),
    /// What drops a `Local<T>`'s value, for the host
    /// ([`crate::local_drop_name`]): `__dyn_drop_in_place::<T>`, `T` the
    /// key's type argument.
    LocalDrop,
    /// A function returning `Result<(), E>`, compiled as the system the
    /// host calls: it returns nothing, and reports an `Err`.
    System(DefId),
    /// A `#[track_caller]` function, for the call at this place in the
    /// program: its panics say they're there.
    Tracked(DefId, oxeon_diagnostics::Span),
    /// A `static`'s initializer, as a function returning its value.
    StaticInit(DefId),
    /// A function as a `dyn Fn`: its body after a data pointer it doesn't
    /// read, where a closure's body takes its environment.
    FnAsDyn(DefId),
}

/// The functions in the module, in function-index order. Generic functions
/// get an instance per set of type arguments, added when a call first
/// needs it.
pub(crate) struct Instances<'r> {
    pub(crate) res: &'r Resolution,
    /// The names the host knows types by.
    pub(crate) names: &'r crate::names::HostNames,
    /// Where the program's own code ends.
    pub(crate) own_len: usize,
    pub(crate) keys: Vec<Key>,
    pub(crate) index: HashMap<Key, u32>,
    /// Functions compiled per set of type arguments.
    /// The prelude's ordinary functions, compiled when something calls them.
    pub(crate) on_demand: HashSet<DefId>,
    pub(crate) generic: HashSet<DefId>,
    /// Instances that failed, with why.
    pub(crate) skipped: HashMap<Key, String>,
    /// The host functions used, in import order.
    pub(crate) imports: Vec<&'static str>,
    /// The signatures of the extensions' functions used (`wasi:oxeon_ext_test/add`),
    /// from their declarations: the host's table doesn't have them.
    pub(crate) ext_signatures:
        HashMap<&'static str, (Vec<wasm_encoder::ValType>, Vec<wasm_encoder::ValType>)>,
    /// Component types used in commands, by the index `oxeon.insert` gets.
    pub(crate) components: Vec<String>,
    /// The game's methods called, by the index `oxeon.call_method` gets.
    pub(crate) methods: Vec<crate::MethodUse>,
    /// The functions and closures `commands.entity(e).observe(..)` names,
    /// by the index `oxeon.observe` gets.
    pub(crate) observed: Vec<Observed>,
    /// The logging calls, by the index `oxeon.log` gets.
    pub(crate) log_sites: Vec<oxeon_syntax::format::Site>,
    /// The text of string literals, placed after the stack.
    pub(crate) strings: Vec<u8>,
    pub(crate) string_addrs: HashMap<Vec<u8>, u32>,
    /// Each `static`'s state word and value, in the data after the string
    /// literals (zeros: not yet initialized).
    pub(crate) statics: HashMap<DefId, (u32, u32)>,
    /// Where `plugin` leaves each closure system's value for the host
    /// (its captures): a state word (1 once written), then the value, by
    /// closure id. Exported as [`crate::system_captures_name`].
    pub(crate) system_slots: HashMap<u32, (u32, u32)>,
    /// Structs the host can build: those with a host [`Layout`].
    pub(crate) host_layouts: HashSet<DefId>,
    pub(crate) types: &'r TypeckResults,
    /// Each trait's methods, in order (a method table's slots).
    pub(crate) traits: &'r HashMap<DefId, Vec<DefId>>,
    /// Method tables for `&dyn Trait`, by trait and type: where their slots
    /// start in `table`.
    pub(crate) vtables: HashMap<(DefId, Ty), u32>,
    /// The function table `call_indirect` goes through: provisional
    /// function indices, like calls.
    pub(crate) table: Vec<u32>,
    /// Signatures of indirect calls, by provisional type index.
    pub(crate) indirect_types: Vec<(Vec<ValType>, Vec<ValType>)>,
    /// Memory from the free-list allocator ([`CodegenOptions::free_list`]).
    pub(crate) free_list: bool,
    /// A memory threads share ([`CodegenOptions::threads`]).
    pub(crate) threads: bool,
}

impl Instances<'_> {
    pub(crate) fn add(&mut self, key: Key) -> u32 {
        let i = self.keys.len() as u32;
        self.index.insert(key.clone(), i);
        self.keys.push(key);
        i
    }

    /// The provisional function index for a host import (see
    /// [`emit::IMPORT_BASE`]).
    pub(crate) fn import(&mut self, name: &'static str) -> u32 {
        let i = match self.imports.iter().position(|n| *n == name) {
            Some(i) => i,
            None => {
                self.imports.push(name);
                self.imports.len() - 1
            }
        };
        emit::IMPORT_BASE + i as u32
    }

    /// Where the text of a string literal is in the module's memory (each
    /// distinct text once, after the stack).
    pub(crate) fn intern_str(&mut self, text: &str) -> u32 {
        self.intern_bytes(text.as_bytes())
    }

    /// Where a byte-string literal's bytes are (as `intern_str`).
    pub(crate) fn intern_bytes(&mut self, bytes: &[u8]) -> u32 {
        if let Some(&addr) = self.string_addrs.get(bytes) {
            return addr;
        }
        let addr = STACK_TOP + self.strings.len() as u32;
        self.strings.extend_from_slice(bytes);
        self.string_addrs.insert(bytes.to_vec(), addr);
        addr
    }

    /// Where the `static` `def` (of `size` bytes aligned to `align`) is: its
    /// state word, then its value, each its own (unlike literals, never
    /// shared).
    pub(crate) fn static_slot(&mut self, def: DefId, size: u32, align: u32) -> (u32, u32) {
        if let Some(&at) = self.statics.get(&def) {
            return at;
        }
        let pad = |s: &mut Vec<u8>, align: u32| {
            while !(STACK_TOP + s.len() as u32).is_multiple_of(align.max(1)) {
                s.push(0);
            }
        };
        pad(&mut self.strings, 8);
        let state = STACK_TOP + self.strings.len() as u32;
        self.strings.extend_from_slice(&[0; 8]);
        pad(&mut self.strings, align);
        let value = STACK_TOP + self.strings.len() as u32;
        self.strings.extend(std::iter::repeat_n(0, size as usize));
        self.statics.insert(def, (state, value));
        (state, value)
    }

    /// A place of `size` bytes of its own in memory for a promoted
    /// constant ([`oxeon_mir::Intrinsic::Promoted`]), one per use.
    pub(crate) fn promoted_slot(&mut self, size: u32, align: u32) -> u32 {
        while !(STACK_TOP + self.strings.len() as u32).is_multiple_of(align.max(1)) {
            self.strings.push(0);
        }
        let at = STACK_TOP + self.strings.len() as u32;
        // At least a byte, so two zero-sized ones still differ.
        self.strings
            .extend(std::iter::repeat_n(0, size.max(1) as usize));
        at
    }

    /// Where `plugin` writes the closure system `id`'s value of `size`
    /// bytes ([`Self::system_slots`]): its state word and the value, 8
    /// bytes after it (aligned to 8, as closure values need no more).
    pub(crate) fn system_slot(&mut self, id: u32, size: u32) -> (u32, u32) {
        if let Some(&at) = self.system_slots.get(&id) {
            return at;
        }
        while !(STACK_TOP + self.strings.len() as u32).is_multiple_of(8) {
            self.strings.push(0);
        }
        let state = STACK_TOP + self.strings.len() as u32;
        self.strings.extend_from_slice(&[0; 8]);
        let value = STACK_TOP + self.strings.len() as u32;
        self.strings.extend(std::iter::repeat_n(0, size as usize));
        self.system_slots.insert(id, (state, value));
        (state, value)
    }

    /// The function index of a `static`'s initializer.
    pub(crate) fn static_init(&mut self, def: DefId) -> Result<u32> {
        let key = (Callee::StaticInit(def), Vec::new());
        if self.skipped.contains_key(&key) {
            return Err(format!(
                "uses `{}`, whose initializer isn't compiled yet",
                self.res.def(def).name
            ));
        }
        Ok(match self.index.get(&key) {
            Some(&i) => i,
            None => self.add(key),
        })
    }

    /// Asks for the export writing a `Local<T>`'s first value
    /// (`__local_default::<T>`, `T` being `ty`): `Err` if it couldn't be
    /// compiled (`T` isn't `Default`).
    pub(crate) fn local_default(&mut self, ty: &Ty) -> Result<()> {
        let def = self
            .res
            .lang(oxeon_types::LangItem::LocalDefault)
            .ok_or("takes a `Local`, but the library's `__local_default` is missing")?;
        let key = (Callee::Fn(def), vec![ty.clone()]);
        if let Some(why) = self.skipped.get(&key) {
            return Err(format!(
                "takes `Local<{0}>`, which starts from `<{0} as Default>::default()`, and that isn't compiled: it {why}",
                ty.display(self.res)
            ));
        }
        if !self.index.contains_key(&key) {
            self.add(key);
        }
        Ok(())
    }

    /// Asks for the export dropping a `Local<T>`'s value
    /// (`__dyn_drop_in_place::<T>`, `T` being `ty`, `T` having an
    /// `impl Drop`): `Err` if it couldn't be compiled.
    pub(crate) fn local_drop(&mut self, ty: &Ty) -> Result<()> {
        let key = (Callee::LocalDrop, vec![ty.clone()]);
        if let Some(why) = self.skipped.get(&key) {
            return Err(format!(
                "takes `Local<{}>`, whose drop isn't compiled: it {why}",
                ty.display(self.res)
            ));
        }
        if !self.index.contains_key(&key) {
            self.add(key);
        }
        Ok(())
    }

    /// The index of a function or closure observing an entity, for
    /// `oxeon.observe`.
    pub(crate) fn observed(&mut self, observer: Observed) -> u32 {
        match self.observed.iter().position(|o| *o == observer) {
            Some(i) => i as u32,
            None => {
                self.observed.push(observer);
                self.observed.len() as u32 - 1
            }
        }
    }

    /// A closure observing an entity: its body, compiled as the observer
    /// ([`Callee::Observer`]) unless it can't be. Its caller compiles
    /// either way: the host refuses an `observe` of an observer that
    /// wasn't, and the compiler warns.
    pub(crate) fn observer_closure(&mut self, id: u32) {
        let key = (Callee::Observer(id), Vec::new());
        if !self.skipped.contains_key(&key) && !self.index.contains_key(&key) {
            self.add(key);
        }
    }

    /// The index of a logging call, for `oxeon.log`.
    pub(crate) fn log_site(&mut self, site: &oxeon_syntax::format::Site) -> u32 {
        self.log_sites.push(site.clone());
        self.log_sites.len() as u32 - 1
    }

    /// The index of a component type used in a command.
    pub(crate) fn component(&mut self, ty: &Ty) -> Result<u32> {
        let Ty::Adt(d, _) = ty else {
            return Err(format!(
                "spawns `{}`, which isn't a component",
                ty.display(self.res)
            ));
        };
        if !self.host_layouts.contains(d) {
            return Err(format!(
                "spawns `{}`, which the game can't build (only components whose fields are numbers, `bool`, `char`, `String`, handles, or structs, enums, `Option`s and `Vec`s of those)",
                self.res.def(*d).name
            ));
        }
        Ok(self.type_index(self.names.name(ty, self.res)))
    }

    /// The index of the asset type `ty` in the module's list of types the
    /// host is asked about (with the components), for `AssetServer::load`.
    pub(crate) fn asset(&mut self, ty: &Ty) -> Result<u32> {
        let Ty::Adt(..) = ty else {
            return Err(format!(
                "loads a `{}`, which isn't one of the game's asset types",
                ty.display(self.res)
            ));
        };
        Ok(self.type_index(self.names.name(ty, self.res)))
    }

    /// The index of the game's method `name` in the module's list, for
    /// `oxeon.call_method`: its arguments are an `args` (a struct the game
    /// can read, or `()`), and it returns a `ret` (`()`, a number, `bool`
    /// or `char`).
    pub(crate) fn method(&mut self, name: &str, args: &Ty, ret: &Ty) -> Result<u32> {
        let args = match args {
            Ty::Unit => None,
            Ty::Adt(d, _) if self.host_layouts.contains(d) => {
                let name = self.names.name(args, self.res);
                self.type_index(name.clone());
                Some(name)
            }
            _ => {
                return Err(format!(
                    "calls the game's `{name}` with arguments the game can't read (`{}`)",
                    args.display(self.res)
                ));
            }
        };
        let ret = match ret {
            Ty::Unit | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) => ret.display(self.res),
            _ => {
                return Err(format!(
                    "calls the game's `{name}`, which returns `{}`: methods give back only numbers, `bool`, `char` and `()` yet",
                    ret.display(self.res)
                ));
            }
        };
        let used = crate::MethodUse {
            name: name.to_owned(),
            args,
            ret,
        };
        if let Some(i) = self.methods.iter().position(|m| *m == used) {
            return Ok(i as u32);
        }
        if self.methods.iter().any(|m| m.name == used.name) {
            return Err(format!(
                "calls the game's `{name}` with two different signatures"
            ));
        }
        self.methods.push(used);
        Ok(self.methods.len() as u32 - 1)
    }

    fn type_index(&mut self, name: String) -> u32 {
        match self.components.iter().position(|n| *n == name) {
            Some(i) => i as u32,
            None => {
                self.components.push(name);
                self.components.len() as u32 - 1
            }
        }
    }

    /// Where the method table of `ty` as a `dyn trait_def` starts in the
    /// function table, building it the first time.
    pub(crate) fn vtable(&mut self, trait_def: DefId, ty: &Ty) -> Result<u32> {
        if let Some(&base) = self.vtables.get(&(trait_def, ty.clone())) {
            return Ok(base);
        }
        let trait_name = self.res.def(trait_def).name.clone();
        // A closure as a `dyn Fn`: one slot, its body (which takes the
        // closure by address, as the data pointer). A `dyn FnOnce` has
        // another, which frees its box once the body took what's in it
        // (`DYN_FREE`).
        if matches!(trait_name.as_str(), "Fn" | "FnMut" | "FnOnce") {
            let slot = match ty {
                Ty::Closure(id, generics) if trait_name == "FnOnce" => {
                    self.closure_once(*id, generics)?
                }
                Ty::Closure(id, generics) => self.closure(*id, generics)?,
                Ty::FnDef(def, args)
                    if !matches!(self.res.def(*def).kind, DefKind::Struct | DefKind::Variant) =>
                {
                    self.fn_as_dyn(*def, args)?
                }
                // A `fn` pointer, a `Box<dyn Fn>`, a `&dyn Fn`: through
                // the library's `__dyn_call_*`, which calls it.
                other => match dyn_fn_signature(other) {
                    Some((params, ret)) if params.len() <= 3 => {
                        let item = oxeon_types::LangItem::DynCall {
                            once: trait_name == "FnOnce",
                            arity: params.len() as u8,
                        };
                        let f = self.res.lang(item).ok_or_else(|| {
                            format!("needs the `{}` lang item, which is missing", item.name())
                        })?;
                        let mut args = vec![other.clone()];
                        args.extend(params);
                        args.push(ret);
                        self.callee(f, &args, None)?
                    }
                    _ => {
                        return Err(format!(
                            "uses `{}` as a `dyn {trait_name}`",
                            ty.display(self.res)
                        ));
                    }
                },
            };
            let header = self.dyn_header(ty)?;
            let free = match trait_name.as_str() {
                "FnOnce" => {
                    let f = self
                        .res
                        .lang(oxeon_types::LangItem::BoxFree)
                        .ok_or("needs the `box_free` lang item, which is missing")?;
                    Some(self.callee(f, std::slice::from_ref(ty), None)?)
                }
                _ => None,
            };
            let base = self.table.len() as u32;
            self.table.extend(header);
            self.table.push(slot);
            if let Some(free) = free {
                self.table.push(free);
            }
            self.vtables.insert((trait_def, ty.clone()), base);
            return Ok(base);
        }
        let methods = self.traits.get(&trait_def).cloned().unwrap_or_default();
        // Slots 0 to 3: what drops a boxed one (`DYN_DROP`), what drops
        // one where it is, its size and its alignment; the methods follow.
        let mut slots = self.dyn_header(ty)?.to_vec();
        // `dyn Display` (`dyn Debug`) of a type the compiler formats (a
        // number, `Vec`'s `Debug`): no `fmt` to put in the table. Printing a
        // `dyn` goes through `__display` (`__debug`), which the table holds;
        // its slot stands in for `fmt`, which nothing calls through a `dyn`.
        let text_trait = [oxeon_types::LangItem::Display, oxeon_types::LangItem::Debug]
            .into_iter()
            .any(|item| self.res.lang(item) == Some(trait_def));
        let text_slot = |me: &mut Self| -> Result<Option<u32>> {
            let Some(text) = methods
                .iter()
                .find(|m| matches!(me.res.def(**m).name.as_str(), "__display" | "__debug"))
            else {
                return Ok(None);
            };
            Ok(Some(me.callee(*text, std::slice::from_ref(ty), None)?))
        };
        for &m in &methods {
            let (runs, _) = self.resolve_trait_method(m, std::slice::from_ref(ty));
            if text_trait
                && runs == m
                && self.res.def(m).name == "fmt"
                && let Some(slot) = text_slot(self)?
            {
                slots.push(slot);
                continue;
            }
            // Object safety: called through a pointer, a method must take
            // `self` by reference (or in a box). Look at the method that runs (the type's,
            // or the trait's default): a declaration has no typed `self`.
            let (runs, _) = self.resolve_trait_method(m, std::slice::from_ref(ty));
            // Its `self` parameter: the one inside its signature.
            let decl = self.res.def(runs).decl;
            let self_param = self
                .res
                .defs
                .iter()
                .position(|d| {
                    d.kind == DefKind::Param
                        && d.name == "self"
                        && decl.start <= d.name_span.start
                        && d.name_span.end <= decl.end
                })
                .and_then(|p| self.types.binding_types.get(&DefId(p as u32)));
            // A method that takes `self` (`Iterator`'s adapters), or is
            // generic, isn't called through the table (Rust's `where Self:
            // Sized`): a `&mut dyn Iterator` or `Box<dyn Iterator>` is an
            // iterator of its own for those. Its slot is filled below.
            let generic = self.res.defs.iter().any(|d| {
                d.kind == DefKind::GenericParam
                    && decl.start <= d.name_span.start
                    && d.name_span.end <= decl.end
            });
            // (`self: Box<Self>` is a pointer too: the box's block.)
            if !matches!(self_param, Some(Ty::Ref(..) | Ty::Box(_))) || generic {
                slots.push(u32::MAX);
                continue;
            }
            slots.push(self.callee(m, std::slice::from_ref(ty), None)?);
        }
        // The slots of methods not called through the table: another's
        // (slot 0, the drop, is always there).
        let filler = slots[0];
        for s in &mut slots {
            if *s == u32::MAX {
                *s = filler;
            }
        }
        let base = self.table.len() as u32;
        self.table.extend(slots);
        self.vtables.insert((trait_def, ty.clone()), base);
        Ok(base)
    }

    /// The first slots of a `ty`'s method tables ([`DYN_HEADER`] of them):
    /// what drops it behind a `Box<dyn Trait>` and frees its block, what
    /// drops it where it is, its size and its alignment.
    pub(crate) fn dyn_header(&mut self, ty: &Ty) -> Result<[u32; DYN_HEADER]> {
        use oxeon_types::LangItem as L;
        let mut slots = [0; DYN_HEADER];
        for (slot, item) in slots.iter_mut().zip([
            L::DynBoxDrop,
            L::DynDropInPlace,
            L::DynSizeOf,
            L::DynAlignOf,
        ]) {
            let f = self.res.lang(item).ok_or_else(|| {
                format!("needs the `{}` lang item, which is missing", item.name())
            })?;
            *slot = self.callee(f, std::slice::from_ref(ty), None)?;
        }
        Ok(slots)
    }

    /// The function table slot of a function (`Ty::FnDef`) or a closure
    /// that captures nothing (`Ty::Closure`), as a `fn` pointer.
    pub(crate) fn fn_pointer(&mut self, f: &Ty) -> Result<u32> {
        let index = match f {
            Ty::FnDef(def, args) => {
                let d = self.res.def(*def);
                if matches!(d.kind, DefKind::Struct | DefKind::Variant) {
                    return Err(format!(
                        "uses the tuple constructor `{}` as a `fn` pointer",
                        d.name
                    ));
                }
                self.callee(*def, args, None)?
            }
            Ty::Closure(id, generics) => {
                let key = (Callee::ClosurePointer(*id), generics.clone());
                if self.skipped.contains_key(&key) {
                    return Err("uses a closure that isn't compiled yet".to_owned());
                }
                match self.index.get(&key) {
                    Some(&i) => i,
                    None => self.add(key),
                }
            }
            other => {
                return Err(format!(
                    "uses `{}` as a `fn` pointer",
                    other.display(self.res)
                ));
            }
        };
        Ok(self.table_slot(index))
    }

    /// The function table's slot for the function with this index.
    pub(crate) fn table_slot(&mut self, index: u32) -> u32 {
        match self.table.iter().position(|&f| f == index) {
            Some(slot) => slot as u32,
            None => {
                self.table.push(index);
                self.table.len() as u32 - 1
            }
        }
    }

    /// A provisional type index for an indirect call's signature.
    pub(crate) fn indirect_type(&mut self, params: Vec<ValType>, results: Vec<ValType>) -> u32 {
        let sig = (params, results);
        let i = match self.indirect_types.iter().position(|t| *t == sig) {
            Some(i) => i,
            None => {
                self.indirect_types.push(sig);
                self.indirect_types.len() - 1
            }
        };
        i as u32
    }

    /// The function index of a closure's body, for these generic arguments
    /// of the function it's in.
    pub(crate) fn closure(&mut self, id: u32, generics: &[Ty]) -> Result<u32> {
        self.closure_body((Callee::Closure(id), generics.to_vec()))
    }

    /// The function index of a closure's body as a `dyn FnOnce`, which drops
    /// the closure's captures: the same as a direct call's when it holds
    /// none by value.
    fn closure_once(&mut self, id: u32, generics: &[Ty]) -> Result<u32> {
        let owns = self.types.closures.get(&id).is_some_and(|info| {
            info.captures
                .iter()
                .any(|c| c.mode == oxeon_types::check::CaptureMode::Value)
        });
        let callee = match owns {
            true => Callee::ClosureOnce(id),
            false => Callee::Closure(id),
        };
        self.closure_body((callee, generics.to_vec()))
    }

    fn closure_body(&mut self, key: (Callee, Vec<Ty>)) -> Result<u32> {
        if self.skipped.contains_key(&key) {
            return Err("calls a closure that isn't compiled yet".to_owned());
        }
        Ok(match self.index.get(&key) {
            Some(&i) => i,
            None => self.add(key),
        })
    }

    /// A function (`f64::powf`, a generic one's instance) as a `dyn Fn`'s
    /// one method: [`Callee::FnAsDyn`].
    fn fn_as_dyn(&mut self, def: DefId, args: &[Ty]) -> Result<u32> {
        let (def, args) = self.resolve_trait_method(def, args);
        let key = (Callee::FnAsDyn(def), args);
        if self.skipped.contains_key(&key) {
            return Err(format!(
                "uses `{}` as a `dyn Fn`, which isn't compiled yet",
                self.res.def(def).name
            ));
        }
        Ok(match self.index.get(&key) {
            Some(&i) => i,
            None => self.add(key),
        })
    }

    /// A call of a trait method for a concrete type (`Self`, the first type
    /// argument): that type's `impl` method, or else the trait's default
    /// method for that type.
    pub(crate) fn resolve_trait_method(&self, def: DefId, args: &[Ty]) -> (DefId, Vec<Ty>) {
        let d = self.res.def(def);
        let in_trait = d
            .parent
            .is_some_and(|p| self.res.def(p).kind == DefKind::Trait);
        // The impl whose type and trait arguments match the call's: `Self`,
        // then the trait's parameters (`Sum<&i32>` and `Sum<i32>` for `i32`
        // are two impls).
        if in_trait && let (Some(tr), Some(self_ty)) = (d.parent, args.first()) {
            let n = self.types.trait_generics.get(&tr).copied().unwrap_or(0);
            let trait_args = args.get(1..1 + n).unwrap_or(&[]);
            // A blanket impl (`impl<T: Display> Shout for T`) matches any
            // type: a type's own impl comes first.
            let blanket = |i: &&oxeon_types::check::TraitImpl| matches!(i.self_ty, Ty::Param(_));
            let impls = self.types.trait_impls.iter().filter(|i| i.trait_ == tr);
            for imp in impls
                .clone()
                .filter(|i| !blanket(i))
                .chain(impls.filter(blanket))
            {
                let mut map = HashMap::default();
                let matches = imp.match_self(self_ty, &self.types.assoc_values, &mut map)
                    && imp.trait_args.len() == trait_args.len()
                    && imp
                        .trait_args
                        .iter()
                        .zip(trait_args)
                        .all(|(p, a)| oxeon_types::check::match_ty(p, a, &mut map));
                if !matches {
                    continue;
                }
                if let Some((_, m)) = imp.methods.iter().find(|(name, _)| *name == d.name) {
                    let mut impl_args: Vec<Ty> = imp
                        .generics
                        .iter()
                        .map(|g| map.get(g).cloned().unwrap_or(Ty::Unknown))
                        .collect();
                    impl_args.extend(args.iter().skip(1 + n).cloned());
                    // An impl for arrays of any length (`impl<T>
                    // IntoIterator for [T; _]`), which can't be compiled
                    // without the length: the library's `__array_<method>`
                    // (`__array_ref_<method>` for `&[T; _]`, `_mut_` for
                    // `&mut`), given the array's type first.
                    let (kind, array) = match (&imp.self_ty, self_ty) {
                        (Ty::Ref(m, _), Ty::Ref(_, a)) => (if *m { "mut_" } else { "ref_" }, &**a),
                        (_, a) => ("", a),
                    };
                    let impl_array = match &imp.self_ty {
                        Ty::Ref(_, a) => &**a,
                        a => a,
                    };
                    if let Ty::Array(_, len) = impl_array
                        && *len == oxeon_types::check::ARRAY_LEN_UNKNOWN
                        && let Some(f) = self.array_impl_fn(&format!("{kind}{}", d.name))
                    {
                        impl_args.insert(0, array.clone());
                        return (f, impl_args);
                    }
                    return (*m, impl_args);
                }
                // The impl doesn't override it: the trait's default.
                break;
            }
        }
        let (self_def, self_args) = match args.first().filter(|_| in_trait) {
            Some(Ty::Adt(d, a)) => (*d, a.clone()),
            // `impl Trait for u32`: methods on the primitive's definition.
            Some(t @ (Ty::Int(_) | Ty::Float(_) | Ty::Bool | Ty::Char)) => {
                let name = t.display(self.res);
                match self
                    .res
                    .defs
                    .iter()
                    .position(|p| p.kind == DefKind::Primitive && p.name == name)
                {
                    Some(p) => (DefId(p as u32), Vec::new()),
                    None => return (def, args.to_vec()),
                }
            }
            _ => return (def, args.to_vec()),
        };
        let (self_def, self_args) = (&self_def, &self_args);
        let method = self.res.defs.iter().position(|m| {
            m.kind == DefKind::Method && m.parent == Some(*self_def) && m.name == d.name
        });
        match method {
            Some(m) => {
                let m = DefId(m as u32);
                // A generic impl (`impl<T> Shape for Wrapper<T>`) takes the
                // type's arguments, then the method's own.
                let mut impl_args = if self.generic.contains(&m) {
                    self_args.clone()
                } else {
                    Vec::new()
                };
                // Skip `Self` and the trait's own parameters (`A` in
                // `Sum<A>`): the impl method takes the impl's, then its own.
                let trait_params = d
                    .parent
                    .and_then(|p| self.types.trait_generics.get(&p))
                    .copied()
                    .unwrap_or(0);
                impl_args.extend(args.iter().skip(1 + trait_params).cloned());
                (m, impl_args)
            }
            None => (def, args.to_vec()),
        }
    }

    /// The library's `__array_<method>`, which a method of an impl for
    /// arrays of any length calls instead.
    fn array_impl_fn(&self, method: &str) -> Option<DefId> {
        let name = format!("__array_{method}");
        self.res
            .defs
            .iter()
            .position(|d| {
                d.kind == DefKind::Function
                    && d.parent
                        .is_none_or(|p| self.res.def(p).kind == DefKind::Module)
                    && d.name == name
            })
            .map(|i| DefId(i as u32))
    }

    /// The function index to call for `def` with `args`, called at `at`
    /// (the call site that a `#[track_caller]` function reports, if any).
    pub(crate) fn callee(
        &mut self,
        def: DefId,
        args: &[Ty],
        at: Option<oxeon_diagnostics::Span>,
    ) -> Result<u32> {
        let (def, args) = self.resolve_trait_method(def, args);
        let args = &args[..];
        let key = match at {
            Some(at) if self.res.track_caller.contains(&def) => {
                (Callee::Tracked(def, at), args.to_vec())
            }
            _ => (Callee::Fn(def), args.to_vec()),
        };
        let not_compiled = || {
            format!(
                "calls `{}`, which isn't compiled yet",
                self.res.def(def).name
            )
        };
        if self.skipped.contains_key(&key) {
            return Err(not_compiled());
        }
        if let Some(&i) = self.index.get(&key) {
            return Ok(i);
        }
        if !args.is_empty() && self.generic.contains(&def)
            || args.is_empty()
                && (self.on_demand.contains(&def) || matches!(key.0, Callee::Tracked(..)))
        {
            return Ok(self.add(key));
        }
        Err(not_compiled())
    }
}

/// Lowers a candidate to MIR and compiles that. `caller`: for a
/// `#[track_caller]` instance, the call site its panics report.
pub(crate) fn compile_fn(
    c: &Candidate,
    cx: &oxeon_mir::Context,
    lcx: &LayoutCx,
    calls: &RefCell<Instances>,
    caller: Option<oxeon_diagnostics::Span>,
) -> Result<emit::Emitted> {
    oxeon_mir::build::for_caller(caller, || compile_fn_body(c, cx, lcx, calls, caller))
}

pub(crate) fn compile_fn_body(
    c: &Candidate,
    cx: &oxeon_mir::Context,
    lcx: &LayoutCx,
    calls: &RefCell<Instances>,
    caller: Option<oxeon_diagnostics::Span>,
) -> Result<emit::Emitted> {
    let reprs: Vec<ParamRepr> = c.params.iter().map(|(_, r)| r.clone()).collect();
    if c.static_init {
        let mut mir = oxeon_mir::build_static(cx, c.def)?;
        oxeon_mir::passes::lower(cx, &mut mir)?;
        return emit::function(&mir, &reprs, c.ret, lcx, calls, caller);
    }
    if let Some(id) = c.closure {
        let mut mir = oxeon_mir::build_closure(cx, id, &c.subst)?;
        mir.owns_env = c.owns_env;
        oxeon_mir::passes::lower(cx, &mut mir)?;
        return emit::function(&mir, &reprs, c.ret, lcx, calls, caller);
    }
    let item = c.item.expect("functions have items");
    let body = item.body.as_ref().expect("candidates have bodies");
    // The written parameters after `self`, for those that are patterns.
    let skip = usize::from(item.sig.self_param.is_some());
    // A function as a `dyn Fn` takes a data pointer first, unread.
    static DATA: ast::Pat = ast::Pat {
        kind: ast::PatKind::Wild,
        span: oxeon_diagnostics::Span { start: 0, end: 0 },
    };
    let data = usize::from(c.data_param);
    let data_param = (
        oxeon_mir::Param::Pat(&DATA),
        Ty::Ref(false, Box::new(Ty::Unit)),
    );
    let params: Vec<(oxeon_mir::Param, Ty)> = c
        .data_param
        .then_some(data_param)
        .into_iter()
        .chain(
            c.params[data..]
                .iter()
                .zip(&c.param_tys[data..])
                .enumerate()
                .map(|(i, ((def, _), ty))| {
                    let pattern = i
                        .checked_sub(skip)
                        .and_then(|j| item.sig.params.get(j))
                        .filter(|p| !matches!(p.pat.kind, ast::PatKind::Ident { sub: None, .. }));
                    let param = match pattern {
                        Some(p) => oxeon_mir::Param::Pat(&p.pat),
                        None => oxeon_mir::Param::Var(*def),
                    };
                    (param, ty.clone())
                }),
        )
        .collect();
    let mut mir = if c.reports_err {
        // A program's `main` reports its error as Rust does: `Error: {e:?}`.
        let debug = c.system.is_none();
        oxeon_mir::build_fallible_system(cx, body, &params, c.ret_ty.clone(), &c.subst, debug)?
    } else {
        oxeon_mir::build(cx, body, &params, c.ret_ty.clone(), &c.subst)?
    };
    oxeon_mir::passes::lower(cx, &mut mir)?;
    emit::function(&mir, &reprs, c.ret, lcx, calls, caller)
}

/// A closure body, compiled as a function: its environment (the closure
/// value) by pointer, then its parameters.
pub(crate) fn closure_candidate<'a>(
    id: u32,
    generics: &[Ty],
    types: &TypeckResults,
    lcx: &LayoutCx,
) -> Result<Candidate<'a>> {
    closure_candidate_with(id, generics, types, lcx, false)
}

/// [`closure_candidate`]; with `queries`, a query parameter is left for
/// the caller to give its representation (an observer's, as a system's).
pub(crate) fn closure_candidate_with<'a>(
    id: u32,
    generics: &[Ty],
    types: &TypeckResults,
    lcx: &LayoutCx,
    queries: bool,
) -> Result<Candidate<'a>> {
    let info = types.closures.get(&id).ok_or("has an untyped closure")?;
    // The generic parameters of the function it's in, for this instance.
    let subst: HashMap<DefId, Ty> = info
        .generics
        .iter()
        .copied()
        .zip(generics.iter().cloned())
        .collect();
    // Closures aren't functions with definitions; this one is never used.
    let none = DefId(u32::MAX);
    let mut params = vec![(none, ParamRepr::Memory)];
    let mut param_tys = vec![Ty::Closure(id, generics.to_vec())];
    for t in &info.params {
        let t = types.normalize(&t.subst(&subst));
        let repr = match &t {
            Ty::Query(..) if queries => ParamRepr::None,
            _ => param_repr(lcx, &t)?,
        };
        params.push((none, repr));
        param_tys.push(t);
    }
    let ret_ty = types.normalize(&info.ret.subst(&subst));
    let ret = match lcx.class(&ret_ty)? {
        Class::None => RetRepr::None,
        Class::Scalar(s) => RetRepr::Value(s),
        Class::Memory(_) => RetRepr::Memory,
    };
    Ok(Candidate {
        def: none,
        type_args: Vec::new(),
        subst,
        export_name: if generics.is_empty() {
            format!("{{closure@{id}}}")
        } else {
            let tys: Vec<String> = generics.iter().map(|t| t.display(lcx.res)).collect();
            format!("{{closure@{id}}}::<{}>", tys.join(", "))
        },
        item: None,
        closure: Some(id),
        static_init: false,
        owns_env: false,
        params,
        param_tys,
        ret,
        ret_ty,
        system: None,
        fallible_system: None,
        reports_err: false,
        data_param: false,
        host_export: false,
    })
}

/// A `static`'s initializer, compiled as a function of no parameters
/// returning its value.
pub(crate) fn static_candidate<'a>(
    def: DefId,
    types: &TypeckResults,
    cx: &oxeon_mir::Context,
    lcx: &LayoutCx,
) -> Result<Candidate<'a>> {
    let value = cx
        .consts
        .get(&def)
        .ok_or("uses a `static` without a value")?;
    let ret_ty = types.normalize(
        types
            .static_types
            .get(&def)
            .or_else(|| types.expr_types.get(&value.span))
            .ok_or("uses a `static` whose type isn't known")?,
    );
    let ret = match lcx.class(&ret_ty)? {
        Class::None => RetRepr::None,
        Class::Scalar(s) => RetRepr::Value(s),
        Class::Memory(_) => RetRepr::Memory,
    };
    Ok(Candidate {
        def,
        type_args: Vec::new(),
        subst: HashMap::default(),
        export_name: format!("static {}", lcx.res.def(def).name),
        item: None,
        closure: None,
        static_init: true,
        owns_env: false,
        params: Vec::new(),
        param_tys: Vec::new(),
        ret,
        ret_ty,
        system: None,
        fallible_system: None,
        reports_err: false,
        data_param: false,
        host_export: false,
    })
}

pub(crate) fn scalar_name(s: Scalar) -> &'static str {
    match s {
        Scalar::I32 { bits: 1, .. } => "bool",
        Scalar::I32 { .. } | Scalar::I64 { .. } => "an integer",
        Scalar::F32 => "f32",
        Scalar::F64 => "f64",
    }
}

/// The parameters and result of a `fn` pointer, or of the `dyn Fn*` behind
/// a box or a reference: what calls it as a `dyn Fn*` takes.
fn dyn_fn_signature(ty: &Ty) -> Option<(Vec<Ty>, Ty)> {
    match ty {
        Ty::FnPtr(params, ret) => Some((params.clone(), (**ret).clone())),
        Ty::Box(inner) | Ty::Ref(_, inner) => match &**inner {
            Ty::Dyn(_, args, _) => {
                let Some(Ty::Tuple(params)) = args.first() else {
                    return None;
                };
                Some((params.clone(), args.get(1).cloned().unwrap_or(Ty::Unit)))
            }
            _ => None,
        },
        _ => None,
    }
}
