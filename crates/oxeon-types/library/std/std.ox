/// A value's hash, computed by code generation from its fields (as `==`
/// compares them): for `HashMap`'s keys.
#[intrinsic]
pub fn __hash<T>(value: &T) -> u64;
/// Whether a key equals one being looked up, which may be a borrowed form
/// of it (a `&str` for a `String` key).
#[intrinsic]
pub fn __key_eq<K, Q>(key: &K, query: &Q) -> bool;
/// -1, 0 or 1 as a key is before, equal to or after one being looked up,
/// which may be a borrowed form of it: for `BTreeMap`'s keys.
#[intrinsic]
pub fn __key_cmp<K, Q>(key: &K, query: &Q) -> i32;

/// Rust's `std` paths for what the prelude provides, so code says
/// `use std::fmt;` and `std::cmp::Ordering` as in Rust. Paths it doesn't
/// have (`std::collections::HashMap`) stay names of another crate.
pub mod std {
    /// Formatting your own types: `impl fmt::Display for Point`.
    pub mod fmt {
        /// The error a formatting function returns.
        #[derive(Debug, Clone, Copy, PartialEq)]
        #[lang = "fmt_error"]
        pub struct Error;

        /// What `Display::fmt` and `Debug::fmt` return.
        pub type Result = crate::Result<(), Error>;

        /// Where a `fmt` function writes its text, with `write!(f, ..)` or
        /// `f.write_str(..)`.
        #[lang = "formatter"]
        pub struct Formatter {
            buf: crate::String,
            /// The placeholder's: `{:>8.2}` is a width of 8, a precision of
            /// 2 and right-aligned (none: `usize::MAX`, alignment 0).
            width: usize,
            precision: usize,
            fill: char,
            align: u8,
            alternate: bool,
            plus: bool,
        }

        /// How `{:<}`, `{:^}` and `{:>}` align text: `f.align()`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Alignment {
            Left,
            Right,
            Center,
        }

        impl Formatter {
            /// An empty one, for a plain `{}`.
            pub fn new() -> Formatter {
                Formatter::with_spec(usize::MAX, usize::MAX, ' ', 0, false, false)
            }
            /// An empty one for a placeholder's spec (the compiler makes one
            /// for each value it formats with your `fmt`).
            pub fn with_spec(width: usize, precision: usize, fill: char, align: u8, alternate: bool, plus: bool) -> Formatter {
                Formatter { buf: crate::String::new(), width, precision, fill, align, alternate, plus }
            }
            /// The placeholder's width: 8 for `{:8}`.
            pub fn width(&self) -> Option<usize> {
                if self.width == usize::MAX { None } else { Some(self.width) }
            }
            /// The placeholder's precision: 2 for `{:.2}`.
            pub fn precision(&self) -> Option<usize> {
                if self.precision == usize::MAX { None } else { Some(self.precision) }
            }
            /// The character padding fills with (a space unless `{:*>8}`).
            pub fn fill(&self) -> char {
                self.fill
            }
            /// The placeholder's alignment, if it says one.
            pub fn align(&self) -> Option<Alignment> {
                match self.align {
                    1 => Some(Alignment::Left),
                    2 => Some(Alignment::Center),
                    3 => Some(Alignment::Right),
                    _ => None,
                }
            }
            /// Whether it's `{:#}` (or `{:#?}`).
            pub fn alternate(&self) -> bool {
                self.alternate
            }
            /// Whether it's `{:+}`.
            pub fn sign_plus(&self) -> bool {
                self.plus
            }
            /// Writes `s` as the placeholder says text is written: cut to
            /// the precision, then padded to the width (on the right,
            /// unless aligned otherwise).
            pub fn pad(&mut self, s: &str) -> Result {
                let mut count = 0;
                let mut text = crate::String::new();
                for c in s.chars() {
                    if self.precision != usize::MAX && count == self.precision {
                        break;
                    }
                    text.push(c);
                    count += 1;
                }
                let missing = if self.width != usize::MAX && self.width > count {
                    self.width - count
                } else {
                    0
                };
                let (before, after) = match self.align {
                    2 => (missing / 2, missing - missing / 2),
                    3 => (missing, 0),
                    _ => (0, missing),
                };
                let mut i = 0;
                while i < before {
                    self.buf.push(self.fill);
                    i += 1;
                }
                self.buf.push_str(text.as_str());
                let mut j = 0;
                while j < after {
                    self.buf.push(self.fill);
                    j += 1;
                }
                Ok(())
            }
            /// Writes a number's digits (`-` and all) as the placeholder
            /// says numbers are written: `+` if asked for, padded on the
            /// left unless aligned otherwise, or with zeros after the sign
            /// (`{:05}`, alignment 4).
            pub fn __pad_number(&mut self, digits: &str) -> Result {
                let negative = digits.starts_with('-');
                let sign = if negative { "-" } else if self.plus { "+" } else { "" };
                let body = if negative { &digits[1..] } else { digits };
                self.__pad_parts(sign, body)
            }
            /// Digits in another base: as [`__pad_number`](Self::__pad_number),
            /// with `prefix` (`0x`) after the sign when `#` asks for it.
            pub fn __pad_radix(&mut self, prefix: &str, digits: &str) -> Result {
                let mut head = crate::String::from(if self.plus { "+" } else { "" });
                if self.alternate {
                    head.push_str(prefix);
                }
                self.__pad_parts(&head, digits)
            }
            /// `sign` (and any prefix), then `body`, padded: zeros between
            /// them for `{:05}`, else the fill on the alignment's side.
            fn __pad_parts(&mut self, sign: &str, body: &str) -> Result {
                let count = sign.len() + body.len();
                let missing = if self.width != usize::MAX && self.width > count {
                    self.width - count
                } else {
                    0
                };
                if self.align == 4 {
                    self.buf.push_str(sign);
                    let mut i = 0;
                    while i < missing {
                        self.buf.push('0');
                        i += 1;
                    }
                    self.buf.push_str(body);
                    return Ok(());
                }
                let (before, after) = match self.align {
                    1 => (0, missing),
                    2 => (missing / 2, missing - missing / 2),
                    _ => (missing, 0),
                };
                let mut i = 0;
                while i < before {
                    self.buf.push(self.fill);
                    i += 1;
                }
                self.buf.push_str(sign);
                self.buf.push_str(body);
                let mut j = 0;
                while j < after {
                    self.buf.push(self.fill);
                    j += 1;
                }
                Ok(())
            }
            /// Writes `s`.
            pub fn write_str(&mut self, s: &str) -> Result {
                self.buf.push_str(s);
                Ok(())
            }
            /// Writes `c`.
            pub fn write_char(&mut self, c: char) -> Result {
                self.buf.push(c);
                Ok(())
            }
            /// One entry of a collection's `{:#?}` (`[`, `{` and the
            /// closing one are the caller's): on a line of its own,
            /// indented, with a comma after it.
            pub fn __pretty_entry(&mut self, text: &str) -> Result {
                self.buf.push_str("    ");
                self.buf.push_str(text.replace("\n", "\n    ").as_str());
                self.buf.push_str(",\n");
                Ok(())
            }
            /// What was written.
            pub fn into_text(self) -> crate::String {
                self.buf
            }
        }

        /// What text can be written into with `write!(w, ..)`: a `String`.
        pub trait Write {
            /// Writes `s`.
            fn write_str(&mut self, s: &str) -> Result;
            /// Writes `c`.
            fn write_char(&mut self, c: char) -> Result {
                let mut t = crate::String::new();
                t.push(c);
                self.write_str(t.as_str())
            }
        }

        impl Write for crate::String {
            fn write_str(&mut self, s: &str) -> Result {
                self.push_str(s);
                Ok(())
            }
        }

        /// How a type prints with `{}`, and its `to_string()`.
        #[lang = "display"]
        pub trait Display {
            fn fmt(&self, f: &mut Formatter) -> Result;

            /// Its text, for printing a `dyn Display` and its `to_string`.
            /// (Not Rust's: Oxeon's method tables can't hold its built-in
            /// formatting.)
            fn __display(&self) -> crate::String {
                format!("{}", self)
            }
        }

        /// How a type prints with `{:?}`, when `#[derive(Debug)]` isn't what
        /// you want.
        #[lang = "debug"]
        pub trait Debug {
            fn fmt(&self, f: &mut Formatter) -> Result;

            /// Its `{:?}` text, for printing a `dyn Debug` (and a type inside
            /// itself, `Tree { kids: Vec<Tree> }`).
            fn __debug(&self) -> crate::String {
                format!("{:?}", self)
            }
            /// Its `{:#?}` text, for a type printed inside itself.
            fn __debug_pretty(&self) -> crate::String {
                format!("{:#?}", self)
            }
        }

        /// `v` as `{:?}` prints it, or `{:#?}` when `f` is for `{:#?}`: for
        /// a type that prints as the value it holds (`Rc`, `Cow`, ..).
        pub fn __debug_as<T: ?Sized + Debug>(f: &mut Formatter, v: &T) -> Result {
            if f.alternate() {
                write!(f, "{:#?}", v)
            } else {
                write!(f, "{:?}", v)
            }
        }

        /// A box prints as its value. The compiler calls this for a box in
        /// a `#[derive(Debug)]` type that holds itself
        /// (`Add(Box<Expr>, Box<Expr>)`), so it's printed call by call.
        impl<T: Debug> Debug for crate::Box<T> {
            fn fmt(&self, f: &mut Formatter) -> Result {
                let v: &T = &**self;
                __debug_as(f, v)
            }
        }

        /// Ranges print as they're written: `2..5`, `0..=255`, `3..`.
        impl<Idx: Debug> Debug for crate::Range<Idx> {
            fn fmt(&self, f: &mut Formatter) -> Result {
                __debug_as(f, &self.start)?;
                f.write_str("..")?;
                __debug_as(f, &self.end)
            }
        }
        impl<Idx: Debug> Debug for crate::RangeInclusive<Idx> {
            fn fmt(&self, f: &mut Formatter) -> Result {
                __debug_as(f, &self.start)?;
                f.write_str("..=")?;
                __debug_as(f, &self.end)?;
                if self.exhausted {
                    f.write_str(" (exhausted)")?;
                }
                Ok(())
            }
        }
        impl<Idx: Debug> Debug for crate::RangeFrom<Idx> {
            fn fmt(&self, f: &mut Formatter) -> Result {
                __debug_as(f, &self.start)?;
                f.write_str("..")
            }
        }
        impl<Idx: Debug> Debug for crate::RangeTo<Idx> {
            fn fmt(&self, f: &mut Formatter) -> Result {
                f.write_str("..")?;
                __debug_as(f, &self.end)
            }
        }
        impl<Idx: Debug> Debug for crate::RangeToInclusive<Idx> {
            fn fmt(&self, f: &mut Formatter) -> Result {
                f.write_str("..=")?;
                __debug_as(f, &self.end)
            }
        }
        impl Debug for crate::RangeFull {
            fn fmt(&self, f: &mut Formatter) -> Result {
                f.write_str("..")
            }
        }
    }

    /// `HashMap` and `HashSet`.
    pub mod collections {
        /// A map from keys to values, found by the keys' hashes: keys are
        /// numbers, text, `bool`, `char`, tuples, `Option`s, `Vec`s or
        /// types that derive `Hash` and `PartialEq`. The order of its
        /// entries is unspecified, as in Rust.
        #[lang = "hash_map"]
        pub struct HashMap<K, V> {
            /// Each slot: 0 empty, 1 holding an entry, 2 emptied by `remove`.
            states: crate::Vec<u8>,
            /// The address of `cap` keys, and of `cap` values.
            keys: usize,
            values: usize,
            cap: usize,
            len: usize,
            /// Slots that aren't empty (holding an entry, or emptied).
            used: usize,
        }

        impl<T> crate::IntoIterator for HashSet<T> {
            type Item = T;
            type IntoIter = SetIntoIter<T>;
            /// The values themselves: `set.into_iter()`, `for x in set`.
            fn into_iter(self) -> SetIntoIter<T> {
                SetIntoIter { entries: self.map.into_iter() }
            }
        }

        /// A set's values themselves (its map's keys).
        pub struct SetIntoIter<T> {
            entries: IntoIter<T, bool>,
        }

        impl<T> crate::Iterator for SetIntoIter<T> {
            type Item = T;
            fn next(&mut self) -> Option<T> {
                match self.entries.next() {
                    Some((x, _)) => Some(x),
                    None => None,
                }
            }
        }

        impl<K, V> crate::IntoIterator for HashMap<K, V> {
            type Item = (K, V);
            type IntoIter = IntoIter<K, V>;
            /// The entries themselves, as `(key, value)`.
            fn into_iter(self) -> IntoIter<K, V> {
                IntoIter { map: self, i: 0 }
            }
        }

        /// A copy of each entry, in the same slots (no hashing again, so
        /// keys need only be `Clone`, as in Rust).
        impl<K: Clone, V: Clone> Clone for HashMap<K, V> {
            fn clone(&self) -> HashMap<K, V> {
                let mut map = HashMap {
                    states: self.states.clone(),
                    keys: 0,
                    values: 0,
                    cap: self.cap,
                    len: self.len,
                    used: self.used,
                };
                if self.cap > 0 {
                    map.keys = crate::__alloc(crate::__array_bytes::<K>(self.cap), crate::__align_of::<K>());
                    map.values = crate::__alloc(crate::__array_bytes::<V>(self.cap), crate::__align_of::<V>());
                    let mut i = 0;
                    while i < self.cap {
                        if self.states[i] == 1 {
                            let k: &K = crate::__ref(self.keys + i * crate::__size_of::<K>());
                            let v: &V = crate::__ref(self.values + i * crate::__size_of::<V>());
                            crate::__write(map.keys + i * crate::__size_of::<K>(), k.clone());
                            crate::__write(map.values + i * crate::__size_of::<V>(), v.clone());
                        }
                        i += 1;
                    }
                }
                map
            }
        }

        /// A map drops its entries and gives back its slots when it's
        /// dropped.
        impl<K, V> crate::Drop for HashMap<K, V> {
            fn drop(&mut self) {
                if self.cap > 0 {
                    self.drop_entries();
                    crate::__free(self.keys, crate::__array_bytes::<K>(self.cap), crate::__align_of::<K>());
                    crate::__free(self.values, crate::__array_bytes::<V>(self.cap), crate::__align_of::<V>());
                }
            }
        }

        impl<K, V> crate::Default for HashMap<K, V> {
            fn default() -> HashMap<K, V> {
                HashMap::new()
            }
        }

        impl<'a, K, V> crate::IntoIterator for &'a HashMap<K, V> {
            type Item = (&'a K, &'a V);
            type IntoIter = Iter<'a, K, V>;
            fn into_iter(self) -> Iter<'a, K, V> {
                self.iter()
            }
        }
        impl<'a, K, V> crate::IntoIterator for &'a mut HashMap<K, V> {
            type Item = (&'a K, &'a mut V);
            type IntoIter = IterMut<'a, K, V>;
            fn into_iter(self) -> IterMut<'a, K, V> {
                self.iter_mut()
            }
        }
        impl<'a, T> crate::IntoIterator for &'a HashSet<T> {
            type Item = &'a T;
            type IntoIter = Keys<'a, T, bool>;
            fn into_iter(self) -> Keys<'a, T, bool> {
                self.iter()
            }
        }
        impl<'a, T> crate::IntoIterator for &'a VecDeque<T> {
            type Item = &'a T;
            type IntoIter = crate::iter::Iter<'a, T>;
            fn into_iter(self) -> crate::iter::Iter<'a, T> {
                self.iter()
            }
        }
        impl<'a, K: Ord, V> crate::IntoIterator for &'a BTreeMap<K, V> {
            type Item = (&'a K, &'a V);
            type IntoIter = BTreeIter<'a, K, V>;
            fn into_iter(self) -> BTreeIter<'a, K, V> {
                self.iter()
            }
        }
        impl<'a, K: Ord, V> crate::IntoIterator for &'a mut BTreeMap<K, V> {
            type Item = (&'a K, &'a mut V);
            type IntoIter = BTreeIterMut<'a, K, V>;
            fn into_iter(self) -> BTreeIterMut<'a, K, V> {
                self.iter_mut()
            }
        }
        impl<'a, T: Ord> crate::IntoIterator for &'a BTreeSet<T> {
            type Item = &'a T;
            type IntoIter = crate::iter::Iter<'a, T>;
            fn into_iter(self) -> crate::iter::Iter<'a, T> {
                self.iter()
            }
        }

        impl<K, V> HashMap<K, V> {
            /// A map of these entries (`HashMap::from([(1, "a"), (2, "b")])`);
            /// a later entry with the same key replaces an earlier one.
            pub fn from(entries: crate::Vec<(K, V)>) -> HashMap<K, V> {
                let mut map = HashMap::with_capacity(entries.len());
                for (k, v) in entries {
                    map.insert(k, v);
                }
                map
            }
            /// An empty map.
            pub fn new() -> HashMap<K, V> {
                HashMap { states: crate::Vec::new(), keys: 0, values: 0, cap: 0, len: 0, used: 0 }
            }
            /// An empty map with room for `capacity` entries before it grows.
            pub fn with_capacity(capacity: usize) -> HashMap<K, V> {
                let mut map = HashMap::new();
                if capacity > 0 {
                    let mut cap = 8;
                    while cap * 3 < capacity * 4 {
                        cap = cap * 2;
                    }
                    map.resize(cap);
                }
                map
            }
            /// How many entries it has.
            pub fn len(&self) -> usize {
                self.len
            }
            /// Whether it has no entries.
            pub fn is_empty(&self) -> bool {
                self.len == 0
            }
            /// How many entries it can hold before it grows.
            pub fn capacity(&self) -> usize {
                self.cap * 3 / 4
            }
            /// Removes every entry.
            pub fn clear(&mut self) {
                self.drop_entries();
                let mut i = 0;
                while i < self.cap {
                    self.states[i] = 0;
                    i += 1;
                }
                self.len = 0;
                self.used = 0;
            }
            /// Adds an entry; if the key was there, its old value.
            pub fn insert(&mut self, key: K, value: V) -> Option<V> {
                match self.find(&key) {
                    Some(i) => {
                        let at = self.values + i * crate::__size_of::<V>();
                        let old: V = crate::__read(at);
                        crate::__write(at, value);
                        Some(old)
                    }
                    None => {
                        self.insert_absent(key, value);
                        None
                    }
                }
            }
            /// The value for `key`.
            pub fn get<Q>(&self, key: &Q) -> Option<&V> {
                match self.find(key) {
                    Some(i) => Some(crate::__ref(self.values + i * crate::__size_of::<V>())),
                    None => None,
                }
            }
            /// `map[&key]`: the value for `key`, which must be there (as Rust's
            /// `Index`).
            #[track_caller]
            pub fn index<Q>(&self, key: &Q) -> &V {
                match self.find(key) {
                    Some(i) => crate::__ref(self.values + i * crate::__size_of::<V>()),
                    None => panic!("no entry found for key"),
                }
            }
            /// The value for `key`, to change.
            pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V> {
                match self.find(key) {
                    Some(i) => Some(crate::__mut(self.values + i * crate::__size_of::<V>())),
                    None => None,
                }
            }
            /// The key and value stored for `key`.
            pub fn get_key_value<Q>(&self, key: &Q) -> Option<(&K, &V)> {
                match self.find(key) {
                    Some(i) => Some((
                        crate::__ref(self.keys + i * crate::__size_of::<K>()),
                        crate::__ref(self.values + i * crate::__size_of::<V>()),
                    )),
                    None => None,
                }
            }
            /// Whether it has an entry for `key`.
            pub fn contains_key<Q>(&self, key: &Q) -> bool {
                self.find(key).is_some()
            }
            /// Removes the entry for `key`; its value, if there was one.
            pub fn remove<Q>(&mut self, key: &Q) -> Option<V> {
                match self.find(key) {
                    Some(i) => {
                        self.states[i] = 2;
                        self.len -= 1;
                        self.drop_key(i);
                        Some(crate::__read(self.values + i * crate::__size_of::<V>()))
                    }
                    None => None,
                }
            }
            /// The entry for `key`, to fill in or change:
            /// `*map.entry(word).or_insert(0) += 1`.
            pub fn entry(&mut self, key: K) -> Entry<K, V> {
                match self.find(&key) {
                    Some(i) => Entry::Occupied(OccupiedEntry { map: self, key: key, index: i }),
                    None => Entry::Vacant(VacantEntry { map: self, key: key }),
                }
            }
            /// Keeps only the entries for which `keep` says `true`.
            pub fn retain<F: FnMut(&K, &mut V) -> bool>(&mut self, mut keep: F) {
                let mut i = 0;
                while i < self.cap {
                    if self.states[i] == 1 {
                        let k: &K = crate::__ref(self.keys + i * crate::__size_of::<K>());
                        let v: &mut V = crate::__mut(self.values + i * crate::__size_of::<V>());
                        if !keep(k, v) {
                            self.states[i] = 2;
                            self.len -= 1;
                            self.drop_key(i);
                            if crate::__needs_drop::<V>() {
                                crate::__drop_glue(crate::__mut::<V>(self.values + i * crate::__size_of::<V>()));
                            }
                        }
                    }
                    i += 1;
                }
            }
            /// The entries, as `(&key, &value)`.
            pub fn iter(&self) -> Iter<K, V> {
                Iter { map: self, i: 0 }
            }
            /// The entries, as `(&key, &mut value)`.
            pub fn iter_mut(&mut self) -> IterMut<K, V> {
                IterMut { states: self.states.clone(), keys: self.keys, values: self.values, i: 0 }
            }
            /// The keys.
            pub fn keys(&self) -> Keys<K, V> {
                Keys { map: self, i: 0 }
            }
            /// The values.
            pub fn values(&self) -> Values<K, V> {
                Values { map: self, i: 0 }
            }
            /// The keys themselves, the map used up.
            pub fn into_keys(self) -> IntoKeys<K, V> {
                IntoKeys { inner: IntoIter { map: self, i: 0 } }
            }
            /// The values themselves, the map used up.
            pub fn into_values(self) -> IntoValues<K, V> {
                IntoValues { inner: IntoIter { map: self, i: 0 } }
            }
            /// The values, to change.
            pub fn values_mut(&mut self) -> ValuesMut<K, V> {
                ValuesMut { states: self.states.clone(), values: self.values, i: 0 }
            }
            /// Adds every `(key, value)` of `iter` (any `IntoIterator`).
            pub fn extend<I: crate::IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
                for (k, v) in iter.into_iter() {
                    self.insert(k, v);
                }
            }

            /// Drops the key in slot `i`, whose entry is gone.
            fn drop_key(&mut self, i: usize) {
                if crate::__needs_drop::<K>() {
                    crate::__drop_glue(crate::__mut::<K>(self.keys + i * crate::__size_of::<K>()));
                }
            }
            /// Drops every entry's key and value (their slots are left as
            /// they are).
            fn drop_entries(&mut self) {
                if !crate::__needs_drop::<K>() && !crate::__needs_drop::<V>() {
                    return;
                }
                let mut i = 0;
                while i < self.cap {
                    if self.states[i] == 1 {
                        self.drop_key(i);
                        if crate::__needs_drop::<V>() {
                            crate::__drop_glue(crate::__mut::<V>(self.values + i * crate::__size_of::<V>()));
                        }
                    }
                    i += 1;
                }
            }
            /// The slot holding `key`'s entry.
            fn find<Q>(&self, key: &Q) -> Option<usize> {
                if self.cap == 0 {
                    return None;
                }
                let mask = self.cap - 1;
                let mut i = (crate::__hash(key) as usize) & mask;
                let mut probes = 0;
                while probes < self.cap {
                    let state = self.states[i];
                    if state == 0 {
                        return None;
                    }
                    if state == 1 {
                        let k: &K = crate::__ref(self.keys + i * crate::__size_of::<K>());
                        if crate::__key_eq(k, key) {
                            return Some(i);
                        }
                    }
                    i = (i + 1) & mask;
                    probes += 1;
                }
                None
            }
            /// Adds an entry whose key isn't there; the slot it's in.
            fn insert_absent(&mut self, key: K, value: V) -> usize {
                if (self.used + 1) * 4 > self.cap * 3 {
                    let cap = if self.cap == 0 {
                        8
                    } else if (self.len + 1) * 2 > self.cap {
                        self.cap * 2
                    } else {
                        self.cap
                    };
                    self.resize(cap);
                }
                let mask = self.cap - 1;
                let mut i = (crate::__hash(&key) as usize) & mask;
                while self.states[i] == 1 {
                    i = (i + 1) & mask;
                }
                if self.states[i] == 0 {
                    self.used += 1;
                }
                self.states[i] = 1;
                crate::__write(self.keys + i * crate::__size_of::<K>(), key);
                crate::__write(self.values + i * crate::__size_of::<V>(), value);
                self.len += 1;
                i
            }
            /// Moves the entries to `cap` new slots.
            fn resize(&mut self, cap: usize) {
                let old_states = self.states.clone();
                let (old_keys, old_values, old_cap) = (self.keys, self.values, self.cap);
                self.states = crate::Vec::with_capacity(cap);
                let mut i = 0;
                while i < cap {
                    self.states.push(0);
                    i += 1;
                }
                self.keys = crate::__alloc(crate::__array_bytes::<K>(cap), crate::__align_of::<K>());
                self.values = crate::__alloc(crate::__array_bytes::<V>(cap), crate::__align_of::<V>());
                self.cap = cap;
                self.len = 0;
                self.used = 0;
                let mut j = 0;
                while j < old_cap {
                    if old_states[j] == 1 {
                        let k: K = crate::__read(old_keys + j * crate::__size_of::<K>());
                        let v: V = crate::__read(old_values + j * crate::__size_of::<V>());
                        self.insert_absent(k, v);
                    }
                    j += 1;
                }
                if old_cap > 0 {
                    crate::__free(old_keys, crate::__array_bytes::<K>(old_cap), crate::__align_of::<K>());
                    crate::__free(old_values, crate::__array_bytes::<V>(old_cap), crate::__align_of::<V>());
                }
            }
        }

        /// An entry of a map, there or not: `map.entry(key)`.
        /// A map's entry for a key, there or not: `map.entry(key)`. Fill it in
        /// (`or_insert`, `or_default`), or `match` it as Rust's: `Entry::Occupied(e)`
        /// or `Entry::Vacant(e)`.
        pub enum Entry<'a, K, V> {
            Occupied(OccupiedEntry<'a, K, V>),
            Vacant(VacantEntry<'a, K, V>),
        }

        /// An entry that has a value.
        pub struct OccupiedEntry<'a, K, V> {
            map: &'a mut HashMap<K, V>,
            /// The key given (dropped with the entry, as Rust's).
            key: K,
            index: usize,
        }

        /// An entry without a value yet.
        pub struct VacantEntry<'a, K, V> {
            map: &'a mut HashMap<K, V>,
            key: K,
        }

        impl<'a, K, V> Entry<'a, K, V> {
            /// The value, after adding `default` if there was none.
            pub fn or_insert(self, default: V) -> &'a mut V {
                match self {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(default),
                }
            }
            /// The value, after adding what `make` gives if there was none.
            pub fn or_insert_with<F: FnOnce() -> V>(self, make: F) -> &'a mut V {
                match self {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(make()),
                }
            }
            /// The value, after adding what `make` gives for the key if there
            /// was none.
            pub fn or_insert_with_key<F: FnOnce(&K) -> V>(self, make: F) -> &'a mut V {
                match self {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => {
                        // The key by its address: `make`'s result can't
                        // borrow it (`FnOnce(&K) -> V`), which the borrow
                        // checker doesn't know of a call through a bound.
                        let at: usize = crate::__reinterpret::<&K, usize>(&e.key);
                        let value = make(crate::__ref(at));
                        e.insert(value)
                    }
                }
            }
            /// The value, after adding `V::default()` if there was none:
            /// `*counts.entry(word).or_default() += 1`.
            pub fn or_default(self) -> &'a mut V where V: crate::Default {
                match self {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(V::default()),
                }
            }
            /// Changes the value with `f`, if there is one.
            pub fn and_modify<F: FnOnce(&mut V)>(self, f: F) -> Entry<'a, K, V> {
                match self {
                    Entry::Occupied(mut e) => {
                        f(e.get_mut());
                        Entry::Occupied(e)
                    }
                    Entry::Vacant(e) => Entry::Vacant(e),
                }
            }
            /// The entry's key.
            pub fn key(&self) -> &K {
                match self {
                    Entry::Occupied(e) => e.key(),
                    Entry::Vacant(e) => e.key(),
                }
            }
        }

        impl<'a, K, V> OccupiedEntry<'a, K, V> {
            /// The key in the map.
            pub fn key(&self) -> &K {
                crate::__ref(self.map.keys + self.index * crate::__size_of::<K>())
            }
            /// The value.
            pub fn get(&self) -> &V {
                crate::__ref(self.map.values + self.index * crate::__size_of::<V>())
            }
            /// The value, to change.
            pub fn get_mut(&mut self) -> &mut V {
                crate::__mut(self.map.values + self.index * crate::__size_of::<V>())
            }
            /// The value, to change, for as long as the map was borrowed.
            pub fn into_mut(self) -> &'a mut V {
                let at = self.map.values + self.index * crate::__size_of::<V>();
                crate::__mut(at)
            }
            /// Puts `value` there; the old one.
            pub fn insert(&mut self, value: V) -> V {
                crate::std::mem::replace(self.get_mut(), value)
            }
            /// Takes the entry out of the map; its value.
            pub fn remove(self) -> V {
                let map = self.map;
                match map.remove(&self.key) {
                    Some(v) => v,
                    None => panic!("the entry was removed"),
                }
            }
            /// Takes the entry out of the map: its key and value.
            pub fn remove_entry(self) -> (K, V) {
                let map = self.map;
                let key = self.key;
                match map.remove(&key) {
                    Some(v) => (key, v),
                    None => panic!("the entry was removed"),
                }
            }
        }

        impl<'a, K, V> VacantEntry<'a, K, V> {
            /// The key it would have.
            pub fn key(&self) -> &K {
                &self.key
            }
            /// The key, without adding the entry.
            pub fn into_key(self) -> K {
                self.key
            }
            /// Adds the entry with `value`; the value, to change.
            pub fn insert(self, value: V) -> &'a mut V {
                let map = self.map;
                let i = map.insert_absent(self.key, value);
                crate::__mut(map.values + i * crate::__size_of::<V>())
            }
        }

        /// A map's entries, as `(&key, &value)`: `map.iter()`, `for (k, v) in &map`.
        pub struct Iter<'a, K, V> {
            map: &'a HashMap<K, V>,
            i: usize,
        }

        impl<'a, K, V> crate::Iterator for Iter<'a, K, V> {
            type Item = (&'a K, &'a V);
            fn next(&mut self) -> Option<(&'a K, &'a V)> {
                while self.i < self.map.cap {
                    let i = self.i;
                    self.i += 1;
                    if self.map.states[i] == 1 {
                        return Some((
                            crate::__ref(self.map.keys + i * crate::__size_of::<K>()),
                            crate::__ref(self.map.values + i * crate::__size_of::<V>()),
                        ));
                    }
                }
                None
            }
        }

        /// A map's entries, as `(&key, &mut value)`: `for (k, v) in &mut map`.
        pub struct IterMut<'a, K, V> {
            states: crate::Vec<u8>,
            keys: usize,
            values: usize,
            i: usize,
        }

        impl<'a, K, V> crate::Iterator for IterMut<'a, K, V> {
            type Item = (&'a K, &'a mut V);
            fn next(&mut self) -> Option<(&'a K, &'a mut V)> {
                while self.i < self.states.len() {
                    let i = self.i;
                    self.i += 1;
                    if self.states[i] == 1 {
                        return Some((
                            crate::__ref(self.keys + i * crate::__size_of::<K>()),
                            crate::__mut(self.values + i * crate::__size_of::<V>()),
                        ));
                    }
                }
                None
            }
        }

        /// A map's keys: `map.keys()`.
        pub struct Keys<'a, K, V> {
            map: &'a HashMap<K, V>,
            i: usize,
        }

        impl<'a, K, V> crate::Iterator for Keys<'a, K, V> {
            type Item = &'a K;
            fn next(&mut self) -> Option<&'a K> {
                while self.i < self.map.cap {
                    let i = self.i;
                    self.i += 1;
                    if self.map.states[i] == 1 {
                        return Some(crate::__ref(self.map.keys + i * crate::__size_of::<K>()));
                    }
                }
                None
            }
        }

        /// A map's values: `map.values()`.
        pub struct Values<'a, K, V> {
            map: &'a HashMap<K, V>,
            i: usize,
        }

        impl<'a, K, V> crate::Iterator for Values<'a, K, V> {
            type Item = &'a V;
            fn next(&mut self) -> Option<&'a V> {
                while self.i < self.map.cap {
                    let i = self.i;
                    self.i += 1;
                    if self.map.states[i] == 1 {
                        return Some(crate::__ref(self.map.values + i * crate::__size_of::<V>()));
                    }
                }
                None
            }
        }

        /// A map's values, to change: `map.values_mut()`.
        pub struct ValuesMut<'a, K, V> {
            states: crate::Vec<u8>,
            values: usize,
            i: usize,
        }

        impl<'a, K, V> crate::Iterator for ValuesMut<'a, K, V> {
            type Item = &'a mut V;
            fn next(&mut self) -> Option<&'a mut V> {
                while self.i < self.states.len() {
                    let i = self.i;
                    self.i += 1;
                    if self.states[i] == 1 {
                        return Some(crate::__mut(self.values + i * crate::__size_of::<V>()));
                    }
                }
                None
            }
        }

        /// A map's entries themselves: `map.into_iter()`, `for (k, v) in map`.
        pub struct IntoIter<K, V> {
            map: HashMap<K, V>,
            i: usize,
        }

        impl<K, V> crate::Iterator for IntoIter<K, V> {
            type Item = (K, V);
            fn next(&mut self) -> Option<(K, V)> {
                while self.i < self.map.cap {
                    let i = self.i;
                    self.i += 1;
                    if self.map.states[i] == 1 {
                        // Handed out: the map no longer drops it.
                        self.map.states[i] = 2;
                        self.map.len -= 1;
                        return Some((
                            crate::__read(self.map.keys + i * crate::__size_of::<K>()),
                            crate::__read(self.map.values + i * crate::__size_of::<V>()),
                        ));
                    }
                }
                None
            }
        }

        /// A map's keys themselves: `map.into_keys()`.
        pub struct IntoKeys<K, V> {
            inner: IntoIter<K, V>,
        }

        impl<K, V> crate::Iterator for IntoKeys<K, V> {
            type Item = K;
            fn next(&mut self) -> Option<K> {
                match self.inner.next() {
                    Some((k, _)) => Some(k),
                    None => None,
                }
            }
        }

        /// A map's values themselves: `map.into_values()`.
        pub struct IntoValues<K, V> {
            inner: IntoIter<K, V>,
        }

        impl<K, V> crate::Iterator for IntoValues<K, V> {
            type Item = V;
            fn next(&mut self) -> Option<V> {
                match self.inner.next() {
                    Some((_, v)) => Some(v),
                    None => None,
                }
            }
        }

        impl<K: super::fmt::Debug, V: super::fmt::Debug> super::fmt::Debug for HashMap<K, V> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if f.alternate() {
                    f.write_str(if self.is_empty() { "{" } else { "{\n" })?;
                    for (k, v) in self.iter() {
                        f.__pretty_entry(&format!("{:#?}: {:#?}", k, v))?;
                    }
                    return f.write_str("}");
                }
                f.write_str("{")?;
                let mut first = true;
                for (k, v) in self.iter() {
                    if !first {
                        f.write_str(", ")?;
                    }
                    first = false;
                    write!(f, "{:?}: {:?}", k, v)?;
                }
                f.write_str("}")
            }
        }

        /// A set of values, found by their hashes (see `HashMap`).
        #[lang = "hash_set"]
        #[derive(Clone)]
        pub struct HashSet<T> {
            map: HashMap<T, bool>,
        }

        impl<T> crate::Default for HashSet<T> {
            fn default() -> HashSet<T> {
                HashSet::new()
            }
        }

        impl<T> HashSet<T> {
            /// A set of these values (`HashSet::from([1, 2])`).
            pub fn from(values: crate::Vec<T>) -> HashSet<T> {
                let mut set = HashSet::with_capacity(values.len());
                for v in values {
                    set.insert(v);
                }
                set
            }
            /// An empty set.
            pub fn new() -> HashSet<T> {
                HashSet { map: HashMap::new() }
            }
            /// An empty set with room for `capacity` values before it grows.
            pub fn with_capacity(capacity: usize) -> HashSet<T> {
                HashSet { map: HashMap::with_capacity(capacity) }
            }
            /// How many values it has.
            pub fn len(&self) -> usize {
                self.map.len()
            }
            /// Whether it has no values.
            pub fn is_empty(&self) -> bool {
                self.map.is_empty()
            }
            /// Adds `value`; whether it wasn't there.
            pub fn insert(&mut self, value: T) -> bool {
                if self.map.contains_key(&value) {
                    return false;
                }
                self.map.insert(value, true);
                true
            }
            /// Whether `value` is in it.
            pub fn contains<Q>(&self, value: &Q) -> bool {
                self.map.contains_key(value)
            }
            /// Removes `value`; whether it was there.
            pub fn remove<Q>(&mut self, value: &Q) -> bool {
                self.map.remove(value).is_some()
            }
            /// Removes every value.
            pub fn clear(&mut self) {
                self.map.clear();
            }
            /// Keeps only the values for which `keep` says `true`.
            pub fn retain<F: FnMut(&T) -> bool>(&mut self, mut keep: F) {
                self.map.retain(|k: &T, _v: &mut bool| keep(k));
            }
            /// The values.
            pub fn iter(&self) -> Keys<T, bool> {
                self.map.keys()
            }
            /// Adds every value of `iter`.
            pub fn extend<A: crate::ExtendItem<T>, I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                for x in iter.into_iter() {
                    self.insert(x.__item());
                }
            }
            /// The values in this set or `other` (each once).
            pub fn union<'a>(&'a self, other: &'a HashSet<T>) -> crate::iter::IntoIter<&'a T> {
                let mut out = crate::Vec::new();
                for x in self.iter() {
                    out.push(x);
                }
                for x in other.iter() {
                    if !self.contains(x) {
                        out.push(x);
                    }
                }
                out.into_iter()
            }
            /// The values in both this set and `other`.
            pub fn intersection<'a>(&'a self, other: &'a HashSet<T>) -> crate::iter::IntoIter<&'a T> {
                let mut out = crate::Vec::new();
                for x in self.iter() {
                    if other.contains(x) {
                        out.push(x);
                    }
                }
                out.into_iter()
            }
            /// The values in this set but not `other`.
            pub fn difference<'a>(&'a self, other: &'a HashSet<T>) -> crate::iter::IntoIter<&'a T> {
                let mut out = crate::Vec::new();
                for x in self.iter() {
                    if !other.contains(x) {
                        out.push(x);
                    }
                }
                out.into_iter()
            }
            /// The values in one of the sets but not both.
            pub fn symmetric_difference<'a>(&'a self, other: &'a HashSet<T>) -> crate::iter::IntoIter<&'a T> {
                let mut out = crate::Vec::new();
                for x in self.iter() {
                    if !other.contains(x) {
                        out.push(x);
                    }
                }
                for x in other.iter() {
                    if !self.contains(x) {
                        out.push(x);
                    }
                }
                out.into_iter()
            }
            /// Whether every value of this set is in `other`.
            pub fn is_subset(&self, other: &HashSet<T>) -> bool {
                for x in self.iter() {
                    if !other.contains(x) {
                        return false;
                    }
                }
                true
            }
            /// Whether every value of `other` is in this set.
            pub fn is_superset(&self, other: &HashSet<T>) -> bool {
                other.is_subset(self)
            }
            /// Whether the sets have no value in common.
            pub fn is_disjoint(&self, other: &HashSet<T>) -> bool {
                for x in self.iter() {
                    if other.contains(x) {
                        return false;
                    }
                }
                true
            }
        }

        /// `pairs.collect::<HashMap<_, _>>()`: a later pair's value
        /// replaces an earlier one's with the same key.
        impl<K, V> crate::FromIterator<(K, V)> for HashMap<K, V> {
            fn from_iter<I: crate::IntoIterator<Item = (K, V)>>(iter: I) -> HashMap<K, V> {
                let mut iter = iter.into_iter();
                let mut map = HashMap::new();
                while let Some((k, v)) = iter.next() {
                    map.insert(k, v);
                }
                map
            }
        }

        impl<T> crate::FromIterator<T> for HashSet<T> {
            fn from_iter<I: crate::IntoIterator<Item = T>>(iter: I) -> HashSet<T> {
                let mut iter = iter.into_iter();
                let mut set = HashSet::new();
                while let Some(x) = iter.next() {
                    set.insert(x);
                }
                set
            }
        }

        impl<T: super::fmt::Debug> super::fmt::Debug for HashSet<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if f.alternate() {
                    f.write_str(if self.is_empty() { "{" } else { "{\n" })?;
                    for v in self.iter() {
                        f.__pretty_entry(&format!("{:#?}", v))?;
                    }
                    return f.write_str("}");
                }
                f.write_str("{")?;
                let mut first = true;
                for v in self.iter() {
                    if !first {
                        f.write_str(", ")?;
                    }
                    first = false;
                    write!(f, "{:?}", v)?;
                }
                f.write_str("}")
            }
        }

        /// A queue that can grow and shrink at both ends (Rust's `VecDeque`).
        /// (Adding or taking at the front moves the others along.)
        #[derive(Clone)]
        #[lang = "vec_deque"]
        pub struct VecDeque<T> {
            items: crate::Vec<T>,
        }

        /// `deque[i]`, which must be there.
        impl<T> crate::Index<usize> for VecDeque<T> {
            type Output = T;
            #[track_caller]
            fn index(&self, index: usize) -> &T {
                match self.items.get(index) {
                    Some(v) => v,
                    None => panic!("out of bounds access"),
                }
            }
        }

        impl<T> crate::IndexMut<usize> for VecDeque<T> {
            #[track_caller]
            fn index_mut(&mut self, index: usize) -> &mut T {
                match self.items.get_mut(index) {
                    Some(v) => v,
                    None => panic!("out of bounds access"),
                }
            }
        }

        impl<T> VecDeque<T> {
            pub fn new() -> VecDeque<T> {
                VecDeque { items: crate::Vec::new() }
            }
            pub fn with_capacity(capacity: usize) -> VecDeque<T> {
                VecDeque { items: crate::Vec::with_capacity(capacity) }
            }
            pub fn len(&self) -> usize {
                self.items.len()
            }
            pub fn is_empty(&self) -> bool {
                self.items.is_empty()
            }
            pub fn push_back(&mut self, value: T) {
                self.items.push(value);
            }
            pub fn push_front(&mut self, value: T) {
                self.items.insert(0, value);
            }
            pub fn pop_back(&mut self) -> Option<T> {
                self.items.pop()
            }
            pub fn pop_front(&mut self) -> Option<T> {
                if self.items.is_empty() {
                    None
                } else {
                    Some(self.items.remove(0))
                }
            }
            pub fn front(&self) -> Option<&T> {
                self.items.first()
            }
            pub fn back(&self) -> Option<&T> {
                self.items.last()
            }
            pub fn front_mut(&mut self) -> Option<&mut T> {
                self.items.first_mut()
            }
            pub fn back_mut(&mut self) -> Option<&mut T> {
                self.items.last_mut()
            }
            pub fn get(&self, index: usize) -> Option<&T> {
                self.items.get(index)
            }
            pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
                self.items.get_mut(index)
            }
            pub fn contains(&self, x: &T) -> bool where T: PartialEq {
                self.items.contains(x)
            }
            pub fn clear(&mut self) {
                self.items.clear();
            }
            pub fn truncate(&mut self, len: usize) {
                self.items.truncate(len);
            }
            pub fn retain<F: FnMut(&T) -> bool>(&mut self, keep: F) {
                self.items.retain(keep);
            }
            pub fn iter(&self) -> crate::iter::Iter<T> {
                self.items.iter()
            }
            pub fn iter_mut(&mut self) -> crate::iter::IterMut<T> {
                self.items.iter_mut()
            }
            pub fn extend<A: crate::ExtendItem<T>, I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                self.items.extend(iter);
            }
            /// The values, in order, as one slice.
            pub fn make_contiguous(&mut self) -> &mut [T] {
                self.items.as_mut_slice()
            }
            /// Moves the first `n` values to the back.
            pub fn rotate_left(&mut self, n: usize) {
                self.items.rotate_left(n);
            }
            /// Moves the last `n` values to the front.
            pub fn rotate_right(&mut self, n: usize) {
                self.items.rotate_right(n);
            }
            /// Puts `value` at `index`, moving what follows back by one.
            pub fn insert(&mut self, index: usize, value: T) {
                self.items.insert(index, value);
            }
            /// Takes the value at `index`, if there is one.
            pub fn remove(&mut self, index: usize) -> Option<T> {
                if index < self.items.len() { Some(self.items.remove(index)) } else { None }
            }
            /// Moves all of `other`'s values to the back, leaving it empty.
            pub fn append(&mut self, other: &mut VecDeque<T>) {
                self.items.append(&mut other.items);
            }
            /// Takes out the values in `range`.
            pub fn drain<R: crate::RangeBounds<usize>>(&mut self, range: R) -> crate::iter::IntoIter<T> {
                self.items.drain(range)
            }
            pub fn swap(&mut self, a: usize, b: usize) {
                self.items.swap(a, b);
            }
        }

        impl<T> crate::Default for VecDeque<T> {
            fn default() -> VecDeque<T> {
                VecDeque::new()
            }
        }

        impl<T> crate::IntoIterator for VecDeque<T> {
            type Item = T;
            type IntoIter = crate::iter::IntoIter<T>;
            fn into_iter(self) -> crate::iter::IntoIter<T> {
                self.items.into_iter()
            }
        }

        impl<T> crate::FromIterator<T> for VecDeque<T> {
            fn from_iter<I: crate::IntoIterator<Item = T>>(iter: I) -> VecDeque<T> {
                let mut iter = iter.into_iter();
                VecDeque { items: crate::Vec::from_iter(iter) }
            }
        }

        impl<T> crate::From<crate::Vec<T>> for VecDeque<T> {
            fn from(items: crate::Vec<T>) -> VecDeque<T> {
                VecDeque { items: items }
            }
        }

        impl<T: super::fmt::Debug> super::fmt::Debug for VecDeque<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                super::fmt::__debug_as(f, &self.items)
            }
        }

        /// A queue that gives its largest value first (Rust's `BinaryHeap`).
        #[derive(Clone)]
        #[lang = "binary_heap"]
        pub struct BinaryHeap<T> {
            items: crate::Vec<T>,
        }

        impl<T: Ord> BinaryHeap<T> {
            pub fn new() -> BinaryHeap<T> {
                BinaryHeap { items: crate::Vec::new() }
            }
            pub fn len(&self) -> usize {
                self.items.len()
            }
            pub fn is_empty(&self) -> bool {
                self.items.is_empty()
            }
            /// The largest value.
            pub fn peek(&self) -> Option<&T> {
                self.items.first()
            }
            pub fn push(&mut self, value: T) {
                self.items.push(value);
                let mut i = self.items.len() - 1;
                while i > 0 {
                    let parent = (i - 1) / 2;
                    if self.items[i] <= self.items[parent] {
                        break;
                    }
                    self.items.swap(i, parent);
                    i = parent;
                }
            }
            /// Takes the largest value.
            pub fn pop(&mut self) -> Option<T> {
                let n = self.items.len();
                if n == 0 {
                    return None;
                }
                self.items.swap(0, n - 1);
                let top = self.items.pop();
                let n = self.items.len();
                let mut i = 0;
                loop {
                    let (l, r) = (2 * i + 1, 2 * i + 2);
                    let mut largest = i;
                    if l < n && self.items[l] > self.items[largest] {
                        largest = l;
                    }
                    if r < n && self.items[r] > self.items[largest] {
                        largest = r;
                    }
                    if largest == i {
                        break;
                    }
                    self.items.swap(i, largest);
                    i = largest;
                }
                top
            }
            pub fn clear(&mut self) {
                self.items.clear();
            }
            /// The values in no particular order.
            pub fn iter(&self) -> crate::iter::Iter<T> {
                self.items.iter()
            }
            pub fn into_vec(self) -> crate::Vec<T> {
                self.items
            }
            /// The values, smallest first.
            pub fn into_sorted_vec(self) -> crate::Vec<T> {
                let mut v = self.items;
                v.sort();
                v
            }
            pub fn extend<A: crate::ExtendItem<T>, I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                for x in iter.into_iter() {
                    self.push(x.__item());
                }
            }
        }

        impl<T: Ord> crate::Default for BinaryHeap<T> {
            fn default() -> BinaryHeap<T> {
                BinaryHeap::new()
            }
        }

        impl<T: Ord> crate::FromIterator<T> for BinaryHeap<T> {
            fn from_iter<I: crate::IntoIterator<Item = T>>(iter: I) -> BinaryHeap<T> {
                let mut iter = iter.into_iter();
                let mut h = BinaryHeap::new();
                while let Some(x) = iter.next() {
                    h.push(x);
                }
                h
            }
        }

        impl<T: Ord> crate::From<crate::Vec<T>> for BinaryHeap<T> {
            fn from(items: crate::Vec<T>) -> BinaryHeap<T> {
                let mut h: BinaryHeap<T> = BinaryHeap::new();
                h.extend(items);
                h
            }
        }

        impl<T: super::fmt::Debug> super::fmt::Debug for BinaryHeap<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                super::fmt::__debug_as(f, &self.items)
            }
        }

        /// A map kept in key order (Rust's `BTreeMap`): iterating gives the
        /// entries from the smallest key. (A sorted list: finding is
        /// quick, adding moves the entries after it along.)
        #[derive(Clone)]
        #[lang = "btree_map"]
        pub struct BTreeMap<K, V> {
            entries: crate::Vec<(K, V)>,
        }

        /// `map[&key]`: the value for `key`, which must be there.
        impl<K: Ord, V, Q: ?Sized> crate::Index<&Q> for BTreeMap<K, V> {
            type Output = V;
            #[track_caller]
            fn index(&self, key: &Q) -> &V {
                match self.get(key) {
                    Some(v) => v,
                    None => panic!("no entry found for key"),
                }
            }
        }

        impl<K: Ord, V> BTreeMap<K, V> {
            /// A map of these entries (`BTreeMap::from([(1, "a"), (2, "b")])`);
            /// a later entry with the same key replaces an earlier one.
            pub fn from(entries: crate::Vec<(K, V)>) -> BTreeMap<K, V> {
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    map.insert(k, v);
                }
                map
            }
            pub fn new() -> BTreeMap<K, V> {
                BTreeMap { entries: crate::Vec::new() }
            }
            /// Where `key` is (`Ok`), or would go (`Err`).
            /// Where `key` is (or a borrowed form of it: a `&str` for a
            /// `String` key), or where it would go.
            fn find<Q: ?Sized>(&self, key: &Q) -> crate::Result<usize, usize> {
                let (mut lo, mut hi) = (0, self.entries.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let c = crate::__key_cmp(&self.entries[mid].0, key);
                    if c < 0 {
                        lo = mid + 1;
                    } else if c > 0 {
                        hi = mid;
                    } else {
                        return Ok(mid);
                    }
                }
                Err(lo)
            }
            pub fn len(&self) -> usize {
                self.entries.len()
            }
            pub fn is_empty(&self) -> bool {
                self.entries.is_empty()
            }
            pub fn clear(&mut self) {
                self.entries.clear();
            }
            /// Adds or replaces `key`'s value, giving back the old one.
            pub fn insert(&mut self, key: K, value: V) -> Option<V> {
                match self.find(&key) {
                    Ok(i) => Some(crate::std::mem::replace(&mut self.entries[i].1, value)),
                    Err(i) => {
                        self.entries.insert(i, (key, value));
                        None
                    }
                }
            }
            pub fn get<Q: ?Sized>(&self, key: &Q) -> Option<&V> {
                match self.find(key) {
                    Ok(i) => Some(&self.entries[i].1),
                    Err(_) => None,
                }
            }
            pub fn get_mut<Q: ?Sized>(&mut self, key: &Q) -> Option<&mut V> {
                match self.find(key) {
                    Ok(i) => Some(&mut self.entries[i].1),
                    Err(_) => None,
                }
            }
            pub fn contains_key<Q: ?Sized>(&self, key: &Q) -> bool {
                self.find(key).is_ok()
            }
            pub fn remove<Q: ?Sized>(&mut self, key: &Q) -> Option<V> {
                match self.find(key) {
                    Ok(i) => Some(self.entries.remove(i).1),
                    Err(_) => None,
                }
            }
            /// `key`'s place, to fill: `*map.entry(k).or_insert(0) += 1`.
            pub fn entry(&mut self, key: K) -> BTreeEntry<'_, K, V> {
                match self.find(&key) {
                    Ok(i) => BTreeEntry::Occupied(BTreeOccupiedEntry { map: self, key: key, index: i }),
                    Err(i) => BTreeEntry::Vacant(BTreeVacantEntry { map: self, key: key, index: i }),
                }
            }
            pub fn first_key_value(&self) -> Option<(&K, &V)> {
                match self.entries.first() {
                    Some(e) => Some((&e.0, &e.1)),
                    None => None,
                }
            }
            pub fn last_key_value(&self) -> Option<(&K, &V)> {
                match self.entries.last() {
                    Some(e) => Some((&e.0, &e.1)),
                    None => None,
                }
            }
            pub fn pop_first(&mut self) -> Option<(K, V)> {
                if self.entries.is_empty() {
                    None
                } else {
                    Some(self.entries.remove(0))
                }
            }
            pub fn pop_last(&mut self) -> Option<(K, V)> {
                self.entries.pop()
            }
            pub fn retain<F: FnMut(&K, &mut V) -> bool>(&mut self, mut keep: F) {
                let mut i = 0;
                while i < self.entries.len() {
                    let e = &mut self.entries[i];
                    if keep(&e.0, &mut e.1) {
                        i += 1;
                    } else {
                        self.entries.remove(i);
                    }
                }
            }
            /// The entries, from the smallest key.
            pub fn iter(&self) -> BTreeIter<'_, K, V> {
                BTreeIter { entries: &self.entries, i: 0, end: self.entries.len() }
            }
            /// The keys, smallest first.
            pub fn keys(&self) -> BTreeKeys<'_, K, V> {
                BTreeKeys { entries: &self.entries, i: 0, end: self.entries.len() }
            }
            /// The values, by their keys' order.
            pub fn values(&self) -> BTreeValues<'_, K, V> {
                BTreeValues { entries: &self.entries, i: 0, end: self.entries.len() }
            }
            /// The keys themselves, smallest first, the map used up.
            pub fn into_keys(self) -> BTreeIntoKeys<K, V> {
                BTreeIntoKeys { inner: self.entries.into_iter() }
            }
            /// The values themselves, by their keys' order, the map used up.
            pub fn into_values(self) -> BTreeIntoValues<K, V> {
                BTreeIntoValues { inner: self.entries.into_iter() }
            }
            /// The entries, from the smallest key, with each value to change.
            pub fn iter_mut(&mut self) -> BTreeIterMut<'_, K, V> {
                BTreeIterMut { entries: self.entries.iter_mut() }
            }
            /// The values to change, by their keys' order.
            pub fn values_mut(&mut self) -> BTreeValuesMut<'_, K, V> {
                BTreeValuesMut { entries: self.entries.iter_mut() }
            }
            /// The entries whose keys are in `range` (`map.range(2..6)`,
            /// `map.range(..=k)`), smallest first. Panics if it starts after
            /// it ends, as Rust's does.
            #[track_caller]
            pub fn range<R: KeyRange<K>>(&self, range: R) -> BTreeRange<'_, K, V> {
                if range.__backwards() {
                    panic!("range start is greater than range end in BTreeMap");
                }
                let (i, end) = __key_range_in(&self.entries, &range, |e: &(K, V)| &e.0);
                BTreeRange { entries: &self.entries, i: i, end: end }
            }
            pub fn extend<I: crate::IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
                for (k, v) in iter.into_iter() {
                    self.insert(k, v);
                }
            }
        }

        /// A `BTreeMap` key's place, from `entry`.
        /// A `BTreeMap`'s entry for a key, there or not (`btree_map::Entry`).
        pub enum BTreeEntry<'a, K, V> {
            Occupied(BTreeOccupiedEntry<'a, K, V>),
            Vacant(BTreeVacantEntry<'a, K, V>),
        }

        /// An entry that has a value (`btree_map::OccupiedEntry`).
        pub struct BTreeOccupiedEntry<'a, K, V> {
            map: &'a mut BTreeMap<K, V>,
            key: K,
            index: usize,
        }

        /// An entry without a value yet (`btree_map::VacantEntry`): where it
        /// would go.
        pub struct BTreeVacantEntry<'a, K, V> {
            map: &'a mut BTreeMap<K, V>,
            key: K,
            index: usize,
        }

        impl<'a, K: Ord, V> BTreeEntry<'a, K, V> {
            /// The value, after putting `default` there if there was none.
            pub fn or_insert(self, default: V) -> &'a mut V {
                match self {
                    BTreeEntry::Occupied(e) => e.into_mut(),
                    BTreeEntry::Vacant(e) => e.insert(default),
                }
            }
            /// The value, after putting `make()` there if there was none.
            pub fn or_insert_with<F: FnOnce() -> V>(self, make: F) -> &'a mut V {
                match self {
                    BTreeEntry::Occupied(e) => e.into_mut(),
                    BTreeEntry::Vacant(e) => e.insert(make()),
                }
            }
            /// The value, after putting what `make` gives for the key there if
            /// there was none.
            pub fn or_insert_with_key<F: FnOnce(&K) -> V>(self, make: F) -> &'a mut V {
                match self {
                    BTreeEntry::Occupied(e) => e.into_mut(),
                    BTreeEntry::Vacant(e) => {
                        // (By its address, as `HashMap`'s.)
                        let at: usize = crate::__reinterpret::<&K, usize>(&e.key);
                        let value = make(crate::__ref(at));
                        e.insert(value)
                    }
                }
            }
            /// The value, after putting its default there if there was none.
            pub fn or_default(self) -> &'a mut V where V: crate::Default {
                match self {
                    BTreeEntry::Occupied(e) => e.into_mut(),
                    BTreeEntry::Vacant(e) => e.insert(V::default()),
                }
            }
            /// Changes the value with `f`, if there is one.
            pub fn and_modify<F: FnOnce(&mut V)>(self, f: F) -> BTreeEntry<'a, K, V> {
                match self {
                    BTreeEntry::Occupied(mut e) => {
                        f(e.get_mut());
                        BTreeEntry::Occupied(e)
                    }
                    BTreeEntry::Vacant(e) => BTreeEntry::Vacant(e),
                }
            }
            pub fn key(&self) -> &K {
                match self {
                    BTreeEntry::Occupied(e) => e.key(),
                    BTreeEntry::Vacant(e) => e.key(),
                }
            }
        }

        impl<'a, K: Ord, V> BTreeOccupiedEntry<'a, K, V> {
            pub fn key(&self) -> &K {
                &self.map.entries[self.index].0
            }
            pub fn get(&self) -> &V {
                &self.map.entries[self.index].1
            }
            pub fn get_mut(&mut self) -> &mut V {
                &mut self.map.entries[self.index].1
            }
            pub fn into_mut(self) -> &'a mut V {
                let map = self.map;
                &mut map.entries[self.index].1
            }
            /// Puts `value` there; the old one.
            pub fn insert(&mut self, value: V) -> V {
                crate::std::mem::replace(self.get_mut(), value)
            }
            /// Takes the entry out of the map; its value.
            pub fn remove(self) -> V {
                self.map.entries.remove(self.index).1
            }
            /// Takes the entry out of the map: its key and value.
            pub fn remove_entry(self) -> (K, V) {
                self.map.entries.remove(self.index)
            }
        }

        impl<'a, K: Ord, V> BTreeVacantEntry<'a, K, V> {
            pub fn key(&self) -> &K {
                &self.key
            }
            pub fn into_key(self) -> K {
                self.key
            }
            /// Puts the entry there with `value`; the value, to change.
            pub fn insert(self, value: V) -> &'a mut V {
                let map = self.map;
                map.entries.insert(self.index, (self.key, value));
                &mut map.entries[self.index].1
            }
        }

        pub struct BTreeIter<'a, K, V> {
            entries: &'a crate::Vec<(K, V)>,
            i: usize,
            end: usize,
        }

        impl<'a, K, V> crate::Iterator for BTreeIter<'a, K, V> {
            type Item = (&'a K, &'a V);
            fn next(&mut self) -> Option<(&'a K, &'a V)> {
                if self.i >= self.end {
                    return None;
                }
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.i];
                self.i += 1;
                Some((&e.0, &e.1))
            }
        }

        impl<'a, K, V> crate::DoubleEndedIterator for BTreeIter<'a, K, V> {
            type Item = (&'a K, &'a V);
            fn next_back(&mut self) -> Option<(&'a K, &'a V)> {
                if self.i >= self.end {
                    return None;
                }
                self.end -= 1;
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.end];
                Some((&e.0, &e.1))
            }
        }

        /// The keys in a range, as `BTreeMap::range` and `BTreeSet::range`
        /// take it: `a..b`, `a..=b`, `a..`, `..b`, `..=b` or `..`.
        pub trait KeyRange<K> {
            /// Whether `k` is at or after the range's start.
            fn __from(&self, k: &K) -> bool;
            /// Whether `k` is before the range's end (or at it, inclusive).
            fn __upto(&self, k: &K) -> bool;
            /// Whether it starts after it ends.
            fn __backwards(&self) -> bool;
        }
        impl<K: Ord> KeyRange<K> for crate::Range<K> {
            fn __from(&self, k: &K) -> bool { *k >= self.start }
            fn __upto(&self, k: &K) -> bool { *k < self.end }
            fn __backwards(&self) -> bool { self.start > self.end }
        }
        impl<K: Ord> KeyRange<K> for crate::RangeInclusive<K> {
            fn __from(&self, k: &K) -> bool { *k >= self.start }
            fn __upto(&self, k: &K) -> bool { *k <= self.end }
            fn __backwards(&self) -> bool { self.start > self.end }
        }
        impl<K: Ord> KeyRange<K> for crate::RangeFrom<K> {
            fn __from(&self, k: &K) -> bool { *k >= self.start }
            fn __upto(&self, _k: &K) -> bool { true }
            fn __backwards(&self) -> bool { false }
        }
        impl<K: Ord> KeyRange<K> for crate::RangeTo<K> {
            fn __from(&self, _k: &K) -> bool { true }
            fn __upto(&self, k: &K) -> bool { *k < self.end }
            fn __backwards(&self) -> bool { false }
        }
        impl<K: Ord> KeyRange<K> for crate::RangeToInclusive<K> {
            fn __from(&self, _k: &K) -> bool { true }
            fn __upto(&self, k: &K) -> bool { *k <= self.end }
            fn __backwards(&self) -> bool { false }
        }
        impl<K> KeyRange<K> for crate::RangeFull {
            fn __from(&self, _k: &K) -> bool { true }
            fn __upto(&self, _k: &K) -> bool { true }
            fn __backwards(&self) -> bool { false }
        }

        /// Where the sorted `items` whose keys are in `range` are: the
        /// first, and the one after the last.
        fn __key_range_in<T, K, R: KeyRange<K>, F: Fn(&T) -> &K>(
            items: &crate::Vec<T>,
            range: &R,
            key: F,
        ) -> (usize, usize) {
            let (mut lo, mut hi) = (0, items.len());
            while lo < hi {
                let mid = (lo + hi) / 2;
                if range.__from(key(&items[mid])) { hi = mid; } else { lo = mid + 1; }
            }
            let start = lo;
            hi = items.len();
            while lo < hi {
                let mid = (lo + hi) / 2;
                if range.__upto(key(&items[mid])) { lo = mid + 1; } else { hi = mid; }
            }
            (start, lo)
        }

        /// `map.range(a..b)`: the entries with keys in it.
        pub struct BTreeRange<'a, K, V> {
            entries: &'a crate::Vec<(K, V)>,
            i: usize,
            end: usize,
        }

        impl<'a, K, V> crate::Iterator for BTreeRange<'a, K, V> {
            type Item = (&'a K, &'a V);
            fn next(&mut self) -> Option<(&'a K, &'a V)> {
                if self.i >= self.end {
                    return None;
                }
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.i];
                self.i += 1;
                Some((&e.0, &e.1))
            }
        }

        impl<'a, K, V> crate::DoubleEndedIterator for BTreeRange<'a, K, V> {
            type Item = (&'a K, &'a V);
            fn next_back(&mut self) -> Option<(&'a K, &'a V)> {
                if self.i >= self.end {
                    return None;
                }
                self.end -= 1;
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.end];
                Some((&e.0, &e.1))
            }
        }

        pub struct BTreeKeys<'a, K, V> {
            entries: &'a crate::Vec<(K, V)>,
            i: usize,
            end: usize,
        }

        impl<'a, K, V> crate::Iterator for BTreeKeys<'a, K, V> {
            type Item = &'a K;
            fn next(&mut self) -> Option<&'a K> {
                if self.i >= self.end {
                    return None;
                }
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.i];
                self.i += 1;
                Some(&e.0)
            }
        }

        impl<'a, K, V> crate::DoubleEndedIterator for BTreeKeys<'a, K, V> {
            type Item = &'a K;
            fn next_back(&mut self) -> Option<&'a K> {
                if self.i >= self.end {
                    return None;
                }
                self.end -= 1;
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.end];
                Some(&e.0)
            }
        }

        pub struct BTreeValues<'a, K, V> {
            entries: &'a crate::Vec<(K, V)>,
            i: usize,
            end: usize,
        }

        impl<'a, K, V> crate::Iterator for BTreeValues<'a, K, V> {
            type Item = &'a V;
            fn next(&mut self) -> Option<&'a V> {
                if self.i >= self.end {
                    return None;
                }
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.i];
                self.i += 1;
                Some(&e.1)
            }
        }

        impl<'a, K, V> crate::DoubleEndedIterator for BTreeValues<'a, K, V> {
            type Item = &'a V;
            fn next_back(&mut self) -> Option<&'a V> {
                if self.i >= self.end {
                    return None;
                }
                self.end -= 1;
                let entries: &'a crate::Vec<(K, V)> = self.entries;
                let e: &'a (K, V) = &entries[self.end];
                Some(&e.1)
            }
        }

        pub struct BTreeIterMut<'a, K, V> {
            entries: crate::iter::IterMut<'a, (K, V)>,
        }

        impl<'a, K, V> crate::Iterator for BTreeIterMut<'a, K, V> {
            type Item = (&'a K, &'a mut V);
            fn next(&mut self) -> Option<(&'a K, &'a mut V)> {
                let e: &'a mut (K, V) = self.entries.next()?;
                Some((&e.0, &mut e.1))
            }
        }

        pub struct BTreeValuesMut<'a, K, V> {
            entries: crate::iter::IterMut<'a, (K, V)>,
        }

        impl<'a, K, V> crate::Iterator for BTreeValuesMut<'a, K, V> {
            type Item = &'a mut V;
            fn next(&mut self) -> Option<&'a mut V> {
                let e: &'a mut (K, V) = self.entries.next()?;
                Some(&mut e.1)
            }
        }

        /// A map's keys themselves: `map.into_keys()`.
        pub struct BTreeIntoKeys<K, V> {
            inner: crate::iter::IntoIter<(K, V)>,
        }

        impl<K, V> crate::Iterator for BTreeIntoKeys<K, V> {
            type Item = K;
            fn next(&mut self) -> Option<K> {
                match self.inner.next() {
                    Some((k, _)) => Some(k),
                    None => None,
                }
            }
        }

        /// A map's values themselves: `map.into_values()`.
        pub struct BTreeIntoValues<K, V> {
            inner: crate::iter::IntoIter<(K, V)>,
        }

        impl<K, V> crate::Iterator for BTreeIntoValues<K, V> {
            type Item = V;
            fn next(&mut self) -> Option<V> {
                match self.inner.next() {
                    Some((_, v)) => Some(v),
                    None => None,
                }
            }
        }

        impl<K: Ord, V> crate::Default for BTreeMap<K, V> {
            fn default() -> BTreeMap<K, V> {
                BTreeMap::new()
            }
        }

        impl<K: Ord, V> crate::IntoIterator for BTreeMap<K, V> {
            type Item = (K, V);
            type IntoIter = crate::iter::IntoIter<(K, V)>;
            fn into_iter(self) -> crate::iter::IntoIter<(K, V)> {
                self.entries.into_iter()
            }
        }

        impl<K: Ord, V> crate::FromIterator<(K, V)> for BTreeMap<K, V> {
            fn from_iter<I: crate::IntoIterator<Item = (K, V)>>(iter: I) -> BTreeMap<K, V> {
                let mut iter = iter.into_iter();
                let mut m = BTreeMap::new();
                while let Some((k, v)) = iter.next() {
                    m.insert(k, v);
                }
                m
            }
        }

        impl<K: Ord + super::fmt::Debug, V: super::fmt::Debug> super::fmt::Debug for BTreeMap<K, V> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if f.alternate() {
                    f.write_str(if self.is_empty() { "{" } else { "{\n" })?;
                    for (k, v) in self.iter() {
                        f.__pretty_entry(&format!("{:#?}: {:#?}", k, v))?;
                    }
                    return f.write_str("}");
                }
                f.write_str("{")?;
                let mut first = true;
                for (k, v) in self.iter() {
                    if !first {
                        f.write_str(", ")?;
                    }
                    first = false;
                    write!(f, "{:?}: {:?}", k, v)?;
                }
                f.write_str("}")
            }
        }

        /// A set kept in order (Rust's `BTreeSet`): iterating gives the
        /// values from the smallest.
        #[derive(Clone)]
        #[lang = "btree_set"]
        pub struct BTreeSet<T> {
            items: crate::Vec<T>,
        }

        impl<T: Ord> BTreeSet<T> {
            /// A set of these values (`BTreeSet::from([1, 2])`).
            pub fn from(values: crate::Vec<T>) -> BTreeSet<T> {
                let mut set = BTreeSet::new();
                for v in values {
                    set.insert(v);
                }
                set
            }
            pub fn new() -> BTreeSet<T> {
                BTreeSet { items: crate::Vec::new() }
            }
            /// Where `value` is (`Ok`), or would go (`Err`).
            fn find<Q: ?Sized>(&self, value: &Q) -> crate::Result<usize, usize> {
                let (mut lo, mut hi) = (0, self.items.len());
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let c = crate::__key_cmp(&self.items[mid], value);
                    if c < 0 {
                        lo = mid + 1;
                    } else if c > 0 {
                        hi = mid;
                    } else {
                        return Ok(mid);
                    }
                }
                Err(lo)
            }
            pub fn len(&self) -> usize {
                self.items.len()
            }
            pub fn is_empty(&self) -> bool {
                self.items.is_empty()
            }
            /// Adds `value`: `false` if it was already there.
            pub fn insert(&mut self, value: T) -> bool {
                match self.find(&value) {
                    Ok(_) => false,
                    Err(i) => {
                        self.items.insert(i, value);
                        true
                    }
                }
            }
            pub fn contains<Q: ?Sized>(&self, value: &Q) -> bool {
                self.find(value).is_ok()
            }
            pub fn remove<Q: ?Sized>(&mut self, value: &Q) -> bool {
                match self.find(value) {
                    Ok(i) => {
                        self.items.remove(i);
                        true
                    }
                    Err(_) => false,
                }
            }
            pub fn clear(&mut self) {
                self.items.clear();
            }
            pub fn first(&self) -> Option<&T> {
                self.items.first()
            }
            pub fn last(&self) -> Option<&T> {
                self.items.last()
            }
            pub fn pop_first(&mut self) -> Option<T> {
                if self.items.is_empty() {
                    None
                } else {
                    Some(self.items.remove(0))
                }
            }
            pub fn pop_last(&mut self) -> Option<T> {
                self.items.pop()
            }
            /// The values, smallest first.
            pub fn iter(&self) -> crate::iter::Iter<T> {
                self.items.iter()
            }
            /// The values in `range` (`set.range(3..8)`), smallest first.
            /// Panics if it starts after it ends, as Rust's does.
            #[track_caller]
            pub fn range<R: KeyRange<T>>(&self, range: R) -> crate::iter::Iter<T> {
                if range.__backwards() {
                    panic!("range start is greater than range end in BTreeSet");
                }
                let (i, end) = __key_range_in(&self.items, &range, |x: &T| x);
                self.items[i..end].iter()
            }
            pub fn extend<A: crate::ExtendItem<T>, I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                for x in iter.into_iter() {
                    self.insert(x.__item());
                }
            }
        }

        impl<T: Ord> crate::IntoIterator for BTreeSet<T> {
            type Item = T;
            type IntoIter = crate::iter::IntoIter<T>;
            fn into_iter(self) -> crate::iter::IntoIter<T> {
                self.items.into_iter()
            }
        }

        impl<T: Ord> crate::Default for BTreeSet<T> {
            fn default() -> BTreeSet<T> {
                BTreeSet::new()
            }
        }

        impl<T: Ord> crate::FromIterator<T> for BTreeSet<T> {
            fn from_iter<I: crate::IntoIterator<Item = T>>(iter: I) -> BTreeSet<T> {
                let mut iter = iter.into_iter();
                let mut s = BTreeSet::new();
                while let Some(x) = iter.next() {
                    s.insert(x);
                }
                s
            }
        }

        impl<T: Ord + super::fmt::Debug> super::fmt::Debug for BTreeSet<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if f.alternate() {
                    f.write_str(if self.is_empty() { "{" } else { "{\n" })?;
                    for x in self.iter() {
                        f.__pretty_entry(&format!("{:#?}", x))?;
                    }
                    return f.write_str("}");
                }
                f.write_str("{")?;
                let mut first = true;
                for x in self.iter() {
                    if !first {
                        f.write_str(", ")?;
                    }
                    first = false;
                    write!(f, "{:?}", x)?;
                }
                f.write_str("}")
            }
        }

        // For the compiler: hashes of the values it takes apart.

        /// `h` with `x` mixed in.
        #[lang = "hash_mix"]
        pub fn hash_mix(h: u64, x: u64) -> u64 {
            let mut z = (h ^ x).wrapping_add(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        /// The hash of text (FNV-1a over its bytes, then mixed).
        #[lang = "hash_str"]
        pub fn hash_str(s: &str) -> u64 {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in s.bytes() {
                h = (h ^ (b as u64)).wrapping_mul(0x0000_0100_0000_01b3);
            }
            hash_mix(h, s.len() as u64)
        }

        // `Extend` for each collection (generic code, `partition`), as
        // their own `extend` methods do.
        impl<K, V> crate::Extend<(K, V)> for HashMap<K, V> {
            fn extend<I: crate::IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
                for (k, v) in iter.into_iter() {
                    self.insert(k, v);
                }
            }
        }
        impl<K: Ord, V> crate::Extend<(K, V)> for BTreeMap<K, V> {
            fn extend<I: crate::IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
                for (k, v) in iter.into_iter() {
                    self.insert(k, v);
                }
            }
        }
        impl<T, A: crate::ExtendItem<T>> crate::Extend<A> for HashSet<T> {
            fn extend<I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                for x in iter.into_iter() {
                    self.insert(x.__item());
                }
            }
        }
        impl<T: Ord, A: crate::ExtendItem<T>> crate::Extend<A> for BTreeSet<T> {
            fn extend<I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                for x in iter.into_iter() {
                    self.insert(x.__item());
                }
            }
        }
        impl<T, A: crate::ExtendItem<T>> crate::Extend<A> for VecDeque<T> {
            fn extend<I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                for x in iter.into_iter() {
                    self.push_back(x.__item());
                }
            }
        }
        impl<T: Ord, A: crate::ExtendItem<T>> crate::Extend<A> for BinaryHeap<T> {
            fn extend<I: crate::IntoIterator<Item = A>>(&mut self, iter: I) {
                for x in iter.into_iter() {
                    self.push(x.__item());
                }
            }
        }

        /// `HashMap`, with its entries and iterators, at Rust's path.
        pub mod hash_map {
            pub use super::{Entry, HashMap, IntoIter, IntoKeys, IntoValues, Iter, IterMut, Keys, OccupiedEntry, Values, ValuesMut, VacantEntry};
        }
        /// `HashSet` and its iterators.
        pub mod hash_set {
            pub use super::HashSet;
            pub use super::SetIntoIter as IntoIter;
            /// `set.iter()`.
            pub type Iter<'a, T> = super::Keys<'a, T, bool>;
        }
        /// `BTreeMap`, with its entries and iterators.
        pub mod btree_map {
            pub use super::BTreeMap;
            pub use super::BTreeEntry as Entry;
            pub use super::BTreeOccupiedEntry as OccupiedEntry;
            pub use super::BTreeVacantEntry as VacantEntry;
            pub use super::BTreeIter as Iter;
            pub use super::BTreeKeys as Keys;
            pub use super::BTreeValues as Values;
            pub use super::BTreeIntoKeys as IntoKeys;
            pub use super::BTreeIntoValues as IntoValues;
            pub use super::BTreeRange as Range;
            /// `map.into_iter()`.
            pub type IntoIter<K, V> = crate::iter::IntoIter<(K, V)>;
        }
        /// `BTreeSet` and its iterators.
        pub mod btree_set {
            pub use super::BTreeSet;
            pub use crate::iter::{IntoIter, Iter};
            /// `set.range(a..b)`.
            pub type Range<'a, T> = crate::iter::Iter<'a, T>;
        }
        /// `VecDeque` and its iterators.
        pub mod vec_deque {
            pub use super::VecDeque;
            pub use crate::iter::{IntoIter, Iter, IterMut};
            /// `deque.drain(..)`.
            pub type Drain<'a, T> = crate::iter::IntoIter<T>;
        }
        /// `BinaryHeap` and its iterator.
        pub mod binary_heap {
            pub use super::BinaryHeap;
            pub use crate::iter::Iter;
        }
    }

    /// `f32`'s constants: `std::f32::consts::PI`.
    pub mod f32 {
        pub mod consts {
            /// π.
            pub const PI: f32 = 3.14159265358979323846264338327950288_f32;
            /// τ = 2π, a full turn in radians.
            pub const TAU: f32 = 6.28318530717958647692528676655900577_f32;
            /// π/2.
            pub const FRAC_PI_2: f32 = 1.57079632679489661923132169163975144_f32;
            /// π/3.
            pub const FRAC_PI_3: f32 = 1.04719755119659774615421446109316763_f32;
            /// π/4.
            pub const FRAC_PI_4: f32 = 0.785398163397448309615660845819875721_f32;
            /// π/6.
            pub const FRAC_PI_6: f32 = 0.52359877559829887307710723054658381_f32;
            /// π/8.
            pub const FRAC_PI_8: f32 = 0.39269908169872415480783042290993786_f32;
            /// 1/π.
            pub const FRAC_1_PI: f32 = 0.318309886183790671537767526745028724_f32;
            /// 2/π.
            pub const FRAC_2_PI: f32 = 0.636619772367581343075535053490057448_f32;
            /// √2.
            pub const SQRT_2: f32 = 1.41421356237309504880168872420969808_f32;
            /// 1/√2.
            pub const FRAC_1_SQRT_2: f32 = 0.707106781186547524400844362104849039_f32;
            /// e, Euler's number.
            pub const E: f32 = 2.71828182845904523536028747135266250_f32;
            /// ln(2).
            pub const LN_2: f32 = 0.693147180559945309417232121458176568_f32;
            /// ln(10).
            pub const LN_10: f32 = 2.30258509299404568401799145468436421_f32;
            /// log₂(e).
            pub const LOG2_E: f32 = 1.44269504088896340735992468100189214_f32;
            /// log₁₀(e).
            pub const LOG10_E: f32 = 0.434294481903251827651128918916605082_f32;
        }
    }

    /// `f64`'s constants: `std::f64::consts::PI`.
    pub mod f64 {
        pub mod consts {
            /// π.
            pub const PI: f64 = 3.14159265358979323846264338327950288_f64;
            /// τ = 2π, a full turn in radians.
            pub const TAU: f64 = 6.28318530717958647692528676655900577_f64;
            /// π/2.
            pub const FRAC_PI_2: f64 = 1.57079632679489661923132169163975144_f64;
            /// π/3.
            pub const FRAC_PI_3: f64 = 1.04719755119659774615421446109316763_f64;
            /// π/4.
            pub const FRAC_PI_4: f64 = 0.785398163397448309615660845819875721_f64;
            /// π/6.
            pub const FRAC_PI_6: f64 = 0.52359877559829887307710723054658381_f64;
            /// π/8.
            pub const FRAC_PI_8: f64 = 0.39269908169872415480783042290993786_f64;
            /// 1/π.
            pub const FRAC_1_PI: f64 = 0.318309886183790671537767526745028724_f64;
            /// 2/π.
            pub const FRAC_2_PI: f64 = 0.636619772367581343075535053490057448_f64;
            /// √2.
            pub const SQRT_2: f64 = 1.41421356237309504880168872420969808_f64;
            /// 1/√2.
            pub const FRAC_1_SQRT_2: f64 = 0.707106781186547524400844362104849039_f64;
            /// e, Euler's number.
            pub const E: f64 = 2.71828182845904523536028747135266250_f64;
            /// ln(2).
            pub const LN_2: f64 = 0.693147180559945309417232121458176568_f64;
            /// ln(10).
            pub const LN_10: f64 = 2.30258509299404568401799145468436421_f64;
            /// log₂(e).
            pub const LOG2_E: f64 = 1.44269504088896340735992468100189214_f64;
            /// log₁₀(e).
            pub const LOG10_E: f64 = 0.434294481903251827651128918916605082_f64;
        }
    }

    // Rust's paths for the prelude's types and traits, which are defined at
    // its root (and are in scope everywhere, as Rust's prelude is).

    /// `Option`.
    /// `std::array`: arrays built by a function.
    pub mod array {
        /// The array `[f(0), f(1), ..]`, as long as the type expected says
        /// (`let a: [u32; 4] = from_fn(|i| ..)`). Without const generics,
        /// the type checker gives it its length, and the compiler builds it
        /// (`Vec::__array_from_fn`).
        #[lang = "array_from_fn"]
        pub fn from_fn<T, F: FnMut(usize) -> T>(f: F) -> [T; 0] { panic!() }
    }
    pub mod option {
        pub use crate::Option;
        /// `opt.iter()`: the value's reference, if there is one.
        pub type Iter<'a, T> = crate::iter::OptionIter<&'a T>;
        /// `opt.iter_mut()`.
        pub type IterMut<'a, T> = crate::iter::OptionIter<&'a mut T>;
        /// `opt.into_iter()`.
        pub type IntoIter<T> = crate::iter::OptionIter<T>;
    }
    /// `Result`.
    pub mod result {
        pub use crate::Result;
    }
    /// `Vec`, and the iterators `into_iter` and `drain` give.
    pub mod vec {
        pub use crate::Vec;
        pub use crate::iter::IntoIter;
        /// `v.drain(..)`: the elements taken out, by value.
        pub type Drain<'a, T> = crate::iter::IntoIter<T>;
    }
    /// Slices' iterators: `v.iter()`, `v.iter_mut()`, `v.windows(n)`,
    /// `v.chunks(n)`.
    pub mod slice {
        pub use crate::iter::{ChunkBy, Chunks, ChunksExact, ChunksMut, Iter, IterMut, RChunks, Windows};
    }
    /// `String`.
    pub mod string {
        pub use crate::{FromUtf8Error, String};
    }
    /// `Box`.
    pub mod boxed {
        pub use crate::Box;
    }
    /// Borrowed or owned values: `Cow`, `ToOwned` and `Borrow`.
    pub mod borrow {
        use crate::{Deref, String, Vec};
        use super::fmt;

        /// A type that a reference to it can be made an owned value of
        /// (`str` into a `String`, `[T]` into a `Vec<T>`, a `Clone` type
        /// into a clone).
        pub trait ToOwned {
            type Owned;
            fn to_owned(&self) -> Self::Owned;
            /// The owned value borrowed as this type again (`Cow`'s
            /// `Deref`; Rust's `Owned: Borrow<Self>`).
            fn __borrow_owned(owned: &Self::Owned) -> &Self;
        }
        impl ToOwned for str {
            type Owned = String;
            fn to_owned(&self) -> String { String::from(self) }
            fn __borrow_owned(owned: &String) -> &str { owned.as_str() }
        }
        impl<T: Clone> ToOwned for [T] {
            type Owned = Vec<T>;
            fn to_owned(&self) -> Vec<T> { self.to_vec() }
            fn __borrow_owned(owned: &Vec<T>) -> &[T] { owned.as_slice() }
        }
        impl<T: Clone> ToOwned for T {
            type Owned = T;
            fn to_owned(&self) -> T { self.clone() }
            fn __borrow_owned(owned: &T) -> &T { owned }
        }

        /// A type a `&B` can be borrowed from (`String` as `&str`).
        pub trait Borrow<B: ?Sized> {
            fn borrow(&self) -> &B;
        }
        impl Borrow<str> for String {
            fn borrow(&self) -> &str { self.as_str() }
        }
        impl<T> Borrow<[T]> for Vec<T> {
            fn borrow(&self) -> &[T] { self.as_slice() }
        }

        /// A value that's borrowed until it needs changing (clone on write):
        /// `Cow<'a, str>` is a `&'a str` or a `String`.
        pub enum Cow<'a, B: ?Sized + ToOwned> {
            Borrowed(&'a B),
            Owned(<B as ToOwned>::Owned),
        }

        impl<'a, B: ?Sized + ToOwned> Cow<'a, B> {
            /// The owned value: the one it has, or a copy of what it borrows.
            pub fn into_owned(self) -> <B as ToOwned>::Owned {
                match self {
                    Cow::Borrowed(b) => b.to_owned(),
                    Cow::Owned(o) => o,
                }
            }
            /// The owned value to change, made from what it borrows first if
            /// it borrows.
            pub fn to_mut(&mut self) -> &mut <B as ToOwned>::Owned {
                if let Cow::Borrowed(b) = self {
                    let owned = (*b).to_owned();
                    *self = Cow::Owned(owned);
                }
                match self {
                    Cow::Owned(o) => o,
                    Cow::Borrowed(_) => unreachable!(),
                }
            }
        }

        impl<'a, B: ?Sized + ToOwned> Deref for Cow<'a, B> {
            type Target = B;
            fn deref(&self) -> &B {
                match self {
                    Cow::Borrowed(b) => *b,
                    Cow::Owned(o) => B::__borrow_owned(o),
                }
            }
        }

        impl<'a, B: ?Sized + ToOwned> Clone for Cow<'a, B> where <B as ToOwned>::Owned: Clone {
            fn clone(&self) -> Cow<'a, B> {
                match self {
                    Cow::Borrowed(b) => Cow::Borrowed(*b),
                    Cow::Owned(o) => Cow::Owned(o.clone()),
                }
            }
        }

        impl<'a, B: ?Sized + ToOwned + fmt::Display> fmt::Display for Cow<'a, B> {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                let v: &B = &**self;
                write!(f, "{}", v)
            }
        }

        impl<'a, B: ?Sized + ToOwned + fmt::Debug> fmt::Debug for Cow<'a, B> {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                let v: &B = &**self;
                fmt::__debug_as(f, v)
            }
        }

        impl<'a> From<&'a str> for Cow<'a, str> {
            fn from(s: &'a str) -> Cow<'a, str> { Cow::Borrowed(s) }
        }
        impl<'a> From<String> for Cow<'a, str> {
            fn from(s: String) -> Cow<'a, str> { Cow::Owned(s) }
        }
        impl<'a> From<&'a String> for Cow<'a, str> {
            fn from(s: &'a String) -> Cow<'a, str> { Cow::Borrowed(s.as_str()) }
        }
        impl<'a, T: Clone> From<Vec<T>> for Cow<'a, [T]> {
            fn from(v: Vec<T>) -> Cow<'a, [T]> { Cow::Owned(v) }
        }
        impl<'a, T: Clone> From<&'a [T]> for Cow<'a, [T]> {
            fn from(s: &'a [T]) -> Cow<'a, [T]> { Cow::Borrowed(s) }
        }
    }
    /// The iterator traits, and the adapters their methods return.
    pub mod iter {
        pub use crate::{DoubleEndedIterator, ExactSizeIterator, Extend, FromIterator, IntoIterator, Iterator, Product, Sum};
        pub use crate::iter::*;
    }
    /// The operator traits, and ranges.
    pub mod ops {
        pub use crate::{Add, AddAssign, Sub, SubAssign, Mul, MulAssign, Div, DivAssign, Rem, RemAssign};
        pub use crate::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign};
        pub use crate::{Shl, ShlAssign, Shr, ShrAssign, Neg, Not, Range, RangeInclusive, RangeFrom, RangeTo, RangeToInclusive, RangeFull, RangeBounds};
        pub use crate::Drop;
        pub use crate::{Deref, DerefMut};
        pub use crate::{Index, IndexMut};
    }
    /// Marker types. (`Copy`, `Send`, `Sync` and `Sized` the compiler
    /// knows by name.)
    pub mod marker {
        /// A type parameter a type uses without holding a value of it
        /// (`MappedRows<'stmt, F, T>` mapping rows to `T`s): no size, and
        /// no drop of its own.
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
        pub struct PhantomData<T: ?Sized>;
        // `Copy` whatever `T` is, as in Rust.
        impl<T: ?Sized> Copy for PhantomData<T> {}
    }
    /// Values' memory: `drop`, `forget`, `swap`, `replace` and `take`.
    pub mod mem {
        pub use crate::drop;
        /// Takes `t` without dropping it: its `drop` never runs.
        pub fn forget<T>(t: T) { crate::__forget(t); }
        /// Swaps the values behind `a` and `b`.
        pub fn swap<T>(a: &mut T, b: &mut T) {
            let pa: usize = crate::__reinterpret::<&mut T, usize>(a);
            let pb: usize = crate::__reinterpret::<&mut T, usize>(b);
            let ta: T = crate::__read(pa);
            let tb: T = crate::__read(pb);
            crate::__write(pa, tb);
            crate::__write(pb, ta);
        }
        /// Puts `src` behind `dest`, and gives back what was there.
        pub fn replace<T>(dest: &mut T, src: T) -> T {
            let at: usize = crate::__reinterpret::<&mut T, usize>(dest);
            let old: T = crate::__read(at);
            crate::__write(at, src);
            old
        }
        /// How many bytes a `T` takes (on wasm32, as Oxeon lays it out).
        pub fn size_of<T>() -> usize { crate::__size_of::<T>() }
        /// The alignment a `T` needs, in bytes.
        pub fn align_of<T>() -> usize { crate::__align_of::<T>() }
        /// How many bytes `value` takes.
        pub fn size_of_val<T: ?Sized>(value: &T) -> usize { crate::__size_of_val::<T>(value) }
        /// The alignment `value` needs.
        pub fn align_of_val<T: ?Sized>(value: &T) -> usize { crate::__align_of_val::<T>(value) }
        /// Takes the value behind `dest`, leaving its default.
        pub fn take<T: crate::Default>(dest: &mut T) -> T {
            replace(dest, T::default())
        }
    }
    /// `drop_in_place`, what a value going out of scope calls.
    /// Hints for the compiler.
    pub mod hint {
        /// `x`, which Rust's optimizer must not see through (benchmarks
        /// use it). Oxeon doesn't optimize across calls, so it's just `x`.
        pub fn black_box<T>(x: T) -> T {
            x
        }
        /// Says the program is waiting in a loop for another thread.
        pub fn spin_loop() {}
    }
    pub mod ptr {
        pub use crate::drop_in_place;
        /// The null pointer.
        pub fn null<T>() -> *const T { crate::__null() }
        /// The null pointer, for a place that may be changed.
        pub fn null_mut<T>() -> *mut T { crate::__null_mut() }
        /// A pointer prints its address, in hexadecimal (`0x1f4a8`), as
        /// Rust's do.
        impl<T: ?Sized> super::fmt::Debug for crate::__ConstPtr<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{:#x}", self.addr())
            }
        }
        impl<T: ?Sized> super::fmt::Debug for crate::__MutPtr<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{:#x}", self.addr())
            }
        }
    }
    /// Text: `FromStr` (what `parse` uses), and bytes checked as UTF-8.
    pub mod str {
        pub use crate::{FromStr, ParseBoolError, Utf8Error};
        pub use crate::text::{Bytes, CharIndices, Chars, Lines, MatchIndices, Matches, Split, SplitN, SplitWhitespace};
        /// `s.split_terminator(p)`.
        pub type SplitTerminator<'a, P> = crate::text::Split<'a, P>;
        /// The bytes as text, if they're UTF-8.
        pub fn from_utf8(v: &[u8]) -> Result<&str, Utf8Error> {
            crate::__str_from_utf8(v)
        }
        /// `Pattern`, what `str`'s searches take.
        pub mod pattern {
            pub use crate::Pattern;
        }
    }
    /// Characters: `char::from_u32` and `char::from_digit` as functions.
    pub mod char {
        /// The character with this code point, if it is one.
        pub fn from_u32(i: u32) -> Option<char> { char::from_u32(i) }
        /// The digit `num` in base `radix`, if it is one.
        pub fn from_digit(num: u32, radix: u32) -> Option<char> { char::from_digit(num, radix) }
        /// The largest code point.
        pub const MAX: char = '\u{10FFFF}';
        pub use crate::text::{ToLowercase, ToUppercase};
    }
    /// Numbers' parsing errors.
    pub mod num {
        pub use crate::{IntErrorKind, ParseFloatError, ParseIntError, TryFromIntError};
    }

    /// Conversions: `From` and `Into` (also in the prelude).
    pub mod convert {
        pub use crate::From;
        pub use crate::Into;
        pub use crate::{TryFrom, TryInto};
        pub use crate::AsRef;
        /// Its argument, unchanged.
        pub fn identity<T>(x: T) -> T { x }
    }

    /// Errors: the `Error` trait, and `Box<dyn Error>`, which holds any
    /// of them (and text), and which `?` converts them into.
    pub mod error {
        use super::fmt::{Debug, Display, Formatter};

        /// An error: something with a message (`Display`) and a `Debug`
        /// form, and perhaps the error that caused it (`source`).
        pub trait Error: Debug + Display {
            /// The error that caused this one, if any.
            fn source(&self) -> Option<&dyn Error> {
                None
            }

            /// Its `Display` text, for printing a `dyn Error`. (Not Rust's:
            /// Oxeon's method tables can't hold its built-in formatting.)
            fn __display(&self) -> crate::String {
                format!("{}", self)
            }

            /// Its `Debug` text, for printing a `dyn Error`.
            fn __debug(&self) -> crate::String {
                format!("{:?}", self)
            }

            /// Its type's `TypeId`, for `downcast_ref` on a `dyn Error`.
            /// (Rust's `type_id` is unstable; this one is hidden.)
            fn __type_id(&self) -> super::any::TypeId {
                super::any::TypeId::of::<Self>()
            }
        }

        impl dyn Error {
            /// Whether the error is a `T`.
            pub fn is<T: Error + 'static>(&self) -> bool {
                self.__type_id() == super::any::TypeId::of::<T>()
            }

            /// The error as a `T`, if it is one.
            pub fn downcast_ref<T: Error + 'static>(&self) -> Option<&T> {
                if self.is::<T>() {
                    Some(crate::__ref(crate::__dyn_data::<dyn Error>(self)))
                } else {
                    None
                }
            }

            /// The error as a `T`, if it is one, to change.
            pub fn downcast_mut<T: Error + 'static>(&mut self) -> Option<&mut T> {
                if self.is::<T>() {
                    Some(crate::__mut(crate::__dyn_data::<dyn Error>(self)))
                } else {
                    None
                }
            }
        }

        impl crate::Box<dyn Error> {
            /// The boxed error as a `Box<T>`, if it is a `T`; else the box
            /// as it was.
            pub fn downcast<T: Error + 'static>(self) -> crate::Result<crate::Box<T>, crate::Box<dyn Error>> {
                if self.is::<T>() {
                    let at = crate::__dyn_data::<dyn Error>(&*self);
                    crate::__forget(self);
                    crate::Ok(crate::__box(at))
                } else {
                    crate::Err(self)
                }
            }
        }

        /// The error `Box<dyn Error>` holds for text: `"bad".into()`.
        struct TextError(crate::String);

        impl Debug for TextError {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                write!(f, "{:?}", self.0)
            }
        }

        impl Display for TextError {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl Error for TextError {}

        impl<E: Error> crate::From<E> for crate::Box<dyn Error> {
            fn from(e: E) -> crate::Box<dyn Error> {
                crate::Box::new(e)
            }
        }

        impl crate::From<&str> for crate::Box<dyn Error> {
            fn from(s: &str) -> crate::Box<dyn Error> {
                crate::Box::new(TextError(crate::String::from(s)))
            }
        }

        impl crate::From<crate::String> for crate::Box<dyn Error> {
            fn from(s: crate::String) -> crate::Box<dyn Error> {
                crate::Box::new(TextError(s))
            }
        }

        impl Display for crate::ParseIntError {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.write_str(match self.kind() {
                    crate::IntErrorKind::Empty => "cannot parse integer from empty string",
                    crate::IntErrorKind::InvalidDigit => "invalid digit found in string",
                    crate::IntErrorKind::PosOverflow => "number too large to fit in target type",
                    crate::IntErrorKind::NegOverflow => "number too small to fit in target type",
                    crate::IntErrorKind::Zero => "number would be zero for non-zero type",
                })
            }
        }
        impl Error for crate::ParseIntError {}

        impl Display for crate::ParseFloatError {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.write_str(if crate::__float_error_empty(self) {
                    "cannot parse float from empty string"
                } else {
                    "invalid float literal"
                })
            }
        }
        impl Error for crate::ParseFloatError {}

        impl Display for crate::ParseBoolError {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.write_str("provided string was not `true` or `false`")
            }
        }
        impl Error for crate::ParseBoolError {}

        impl Display for crate::TryFromIntError {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.write_str("out of range integral type conversion attempted")
            }
        }
        impl Error for crate::TryFromIntError {}

        impl Display for crate::Utf8Error {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                match self.error_len() {
                    Some(n) => write!(
                        f,
                        "invalid utf-8 sequence of {} bytes from index {}",
                        n,
                        self.valid_up_to()
                    ),
                    None => write!(f, "incomplete utf-8 byte sequence from index {}", self.valid_up_to()),
                }
            }
        }
        impl Error for crate::Utf8Error {}

        impl Display for crate::FromUtf8Error {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                write!(f, "{}", self.utf8_error())
            }
        }
        impl Error for crate::FromUtf8Error {}

        impl Display for u128 {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.__pad_number(&self.__u128_digits())
            }
        }
        impl Debug for u128 {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.__pad_number(&self.__u128_digits())
            }
        }
        impl Display for i128 {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.__pad_number(&self.__i128_digits())
            }
        }
        impl Debug for i128 {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.__pad_number(&self.__i128_digits())
            }
        }
        impl u128 {
            /// `{:x}`, `{:X}`, `{:o}` and `{:b}` (`radix` 16, 8 or 2): the
            /// digits, after `0x` (`0o`, `0b`) for `{:#x}`, padded as the
            /// placeholder says.
            pub fn __u128_fmt_radix(&self, f: &mut Formatter, radix: u32, upper: bool) -> super::fmt::Result {
                let bits: u32 = if radix == 16 { 4 } else if radix == 8 { 3 } else { 1 };
                let mask = (radix - 1) as u128;
                let mut digits: Vec<u8> = Vec::with_capacity(128);
                let mut n = *self;
                loop {
                    let d = (n & mask) as u8;
                    digits.push(if d < 10 { b'0' + d } else if upper { b'A' + d - 10 } else { b'a' + d - 10 });
                    n = n >> bits;
                    if n == 0 {
                        break;
                    }
                }
                digits.reverse();
                let prefix = if radix == 16 { "0x" } else if radix == 8 { "0o" } else { "0b" };
                f.__pad_radix(prefix, &String::__from_ascii(digits))
            }
        }
        impl i128 {
            /// As `u128`'s: the two's complement bits, as Rust shows them.
            pub fn __i128_fmt_radix(&self, f: &mut Formatter, radix: u32, upper: bool) -> super::fmt::Result {
                self.__i128_bits().__u128_fmt_radix(f, radix, upper)
            }
        }
        impl Display for super::fmt::Error {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.write_str("an error occurred when formatting an argument")
            }
        }
        impl Error for super::fmt::Error {}
    }

    /// Values of any type: `Any`, what a caught panic's payload is.
    pub mod any {
        /// A type, told apart from every other: `TypeId::of::<T>()`.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub struct TypeId {
            t: u64,
        }

        impl TypeId {
            /// The `TypeId` of `T`.
            pub fn of<T: ?Sized + 'static>() -> TypeId {
                TypeId { t: crate::__type_id::<T>() }
            }
        }

        /// A value of some type, which `dyn Any` can be downcast back to,
        /// as Rust's `Any`: every type has it.
        pub trait Any {
            /// The `TypeId` of `self`'s type.
            fn type_id(&self) -> TypeId;
        }

        impl<T: ?Sized + 'static> Any for T {
            fn type_id(&self) -> TypeId {
                TypeId::of::<T>()
            }
        }

        impl dyn Any {
            /// Whether the value is a `T`.
            pub fn is<T: Any>(&self) -> bool {
                self.type_id() == TypeId::of::<T>()
            }

            /// The value as a `T`, if it is one.
            pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
                if self.is::<T>() {
                    Some(crate::__ref(crate::__dyn_data::<dyn Any>(self)))
                } else {
                    None
                }
            }

            /// The value as a `T`, if it is one, to change.
            pub fn downcast_mut<T: Any>(&mut self) -> Option<&mut T> {
                if self.is::<T>() {
                    Some(crate::__mut(crate::__dyn_data::<dyn Any>(self)))
                } else {
                    None
                }
            }
        }
    }

    /// Panics: `catch_unwind` catches one in the program itself.
    pub mod panic {
        use super::any::Any;

        /// Calls `f`: `Ok` of what it returns, or `Err` if it panicked. As
        /// in Rust, what `f` did before it panicked stays, the panic's
        /// message is still logged, and the functions the panic left drop
        /// what they held. Running out of fuel or memory, or a
        /// stack overflow, isn't a panic: it stops the whole call, as such
        /// failures abort a Rust program.
        ///
        /// The payload is the panic's message, as Rust's: a `&'static str`
        /// for `panic!("text")`, a `String` for a message with arguments.
        pub fn catch_unwind<F: FnOnce() -> R, R>(f: F) -> Result<R, Box<dyn Any + Send>> {
            let mut out = None;
            if crate::__catch(|| out = Some(f())) {
                if let Some(value) = out {
                    return Ok(value);
                }
            }
            // Where the host put the message: its address, length, and
            // whether it had arguments (the top bit).
            let bits = crate::__panic_message();
            let formatted = bits >> 63 == 1;
            let bits = bits & 0x7FFF_FFFF_FFFF_FFFF;
            let payload: Box<dyn Any + Send> = if formatted {
                Box::new(crate::String::from_host_text(bits))
            } else {
                let text: &'static str =
                    crate::__str_from((bits & 0xFFFF_FFFF) as usize, (bits >> 32) as usize);
                Box::new(text)
            };
            Err(payload)
        }

        /// Types that can be used again after a panic was caught. Oxeon
        /// doesn't check it: every type has it (as `AssertUnwindSafe` says
        /// of one in Rust).
        pub trait UnwindSafe {}
        impl<T: ?Sized> UnwindSafe for T {}
        /// Types whose shared references are `UnwindSafe`: every type, as
        /// `UnwindSafe`.
        pub trait RefUnwindSafe {}
        impl<T: ?Sized> RefUnwindSafe for T {}

        /// Says a value may be used after a panic: `catch_unwind(AssertUnwindSafe(|| ..))`.
        /// Oxeon doesn't check `UnwindSafe`, so `AssertUnwindSafe(f)` is
        /// just `f`.
        pub struct AssertUnwindSafe<T>(pub T);

        /// Panics again with a caught panic's payload: its message, if
        /// it's text.
        pub fn resume_unwind(payload: Box<dyn Any + Send>) -> ! {
            if let Some(s) = payload.downcast_ref::<&str>() {
                panic!("{}", s)
            }
            if let Some(s) = payload.downcast_ref::<crate::String>() {
                panic!("{}", s)
            }
            panic!("a caught panic, resumed")
        }

        /// Where a panic happened (Rust's `std::panic::Location`).
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct Location {
            file: crate::String,
            line: u32,
            col: u32,
        }

        impl Location {
            pub fn file(&self) -> &str {
                self.file.as_str()
            }
            pub fn line(&self) -> u32 {
                self.line
            }
            pub fn column(&self) -> u32 {
                self.col
            }
        }

        impl super::fmt::Display for Location {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if self.file.is_empty() {
                    write!(f, "{}:{}", self.line, self.col)
                } else {
                    write!(f, "{}:{}:{}", self.file, self.line, self.col)
                }
            }
        }

        /// What a panic hook is given (Rust's `PanicHookInfo`): the panic's
        /// message and where it happened.
        pub struct PanicHookInfo {
            message: crate::String,
            location: Location,
        }

        /// `PanicHookInfo`'s older name.
        pub type PanicInfo = PanicHookInfo;

        impl PanicHookInfo {
            /// The panic's message, as its payload (here always a `String`,
            /// as Rust's is for a message with arguments).
            pub fn payload(&self) -> &(dyn Any + Send) {
                &self.message
            }
            /// The panic's message.
            pub fn payload_as_str(&self) -> Option<&str> {
                Some(self.message.as_str())
            }
            pub fn location(&self) -> Option<&Location> {
                Some(&self.location)
            }
        }

        impl super::fmt::Display for PanicHookInfo {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "panicked at {}:\n{}", self.location, self.message)
            }
        }

        static mut HOOK: Option<crate::Box<dyn Fn(&PanicHookInfo) + Sync + Send>> = None;

        /// Has `hook` show panics from now on, instead of the host showing
        /// them on standard error. The panic still unwinds as it would, and
        /// a caught one's payload is its message.
        pub fn set_hook(hook: crate::Box<dyn Fn(&PanicHookInfo) + Sync + Send>) {
            unsafe {
                HOOK = Some(hook);
            }
            // (The host calls the hook through `__run_panic_hook`: this has it
            // compiled.)
            let _runner: fn(u64) -> i32 = __run_panic_hook;
        }

        /// The hook `set_hook` set, which no longer runs, or the one that
        /// shows a panic as the host does (on standard error).
        pub fn take_hook() -> crate::Box<dyn Fn(&PanicHookInfo) + Sync + Send> {
            let taken = unsafe { HOOK.take() };
            match taken {
                Some(hook) => hook,
                None => crate::Box::new(|info: &PanicHookInfo| {
                    eprintln!("panicked at {}: {}", info.location, info.message);
                }),
            }
        }

        /// For the host, on a panic: runs the hook, if there's one, with the
        /// panic's message as the host shows it (`panicked at src/main.ox:3:5:
        /// boom`). 1 if a hook ran.
        #[lang = "panic_hook"]
        pub fn __run_panic_hook(text: u64) -> i32 {
            let text = crate::String::from_host_text(text);
            unsafe {
                if let Some(h) = &HOOK {
                    let (location, message) = split_panic(text.as_str());
                    let info = PanicHookInfo { message: message, location: location };
                    h(&info);
                    return 1;
                }
            }
            0
        }

        /// The location and the message of `panicked at LOCATION: MESSAGE`.
        fn split_panic(text: &str) -> (Location, crate::String) {
            let rest = match text.strip_prefix("panicked at ") {
                Some(r) => r,
                None => text,
            };
            // The location ends at the first `: ` after a line and column.
            let mut at = 0;
            while let Some(i) = rest[at..].find(": ") {
                let p = at + i;
                if let Some(location) = parse_location(&rest[..p]) {
                    return (location, crate::String::from(&rest[p + 2..]));
                }
                at = p + 2;
            }
            let nowhere = Location { file: crate::String::new(), line: 0, col: 0 };
            (nowhere, crate::String::from(rest))
        }

        /// `src/main.ox:3:5` (or `3:5`) as a location.
        fn parse_location(s: &str) -> Option<Location> {
            let (head, col) = s.rsplit_once(':')?;
            let col = col.parse::<u32>().ok()?;
            let (file, line) = match head.rsplit_once(':') {
                Some((f, l)) => (f, l),
                None => ("", head),
            };
            let line = line.parse::<u32>().ok()?;
            Some(Location { file: crate::String::from(file), line: line, col: col })
        }
    }

    /// Reading and writing bytes: `Read`, `Write` and `BufRead`, `Cursor`,
    /// and `io::Error`. (The program's own input and output, and files,
    /// come with the operating system's part of `std`.)
    pub mod io {
        use super::fmt::Formatter;

        /// What kind of failure an `io::Error` is.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorKind {
            NotFound,
            PermissionDenied,
            ConnectionRefused,
            ConnectionReset,
            HostUnreachable,
            NetworkUnreachable,
            ConnectionAborted,
            NotConnected,
            AddrInUse,
            AddrNotAvailable,
            BrokenPipe,
            AlreadyExists,
            WouldBlock,
            InvalidInput,
            InvalidData,
            TimedOut,
            WriteZero,
            Interrupted,
            Unsupported,
            UnexpectedEof,
            OutOfMemory,
            Other,
        }

        impl ErrorKind {
            /// What Rust says for this kind of error.
            fn text(&self) -> &'static str {
                match self {
                    ErrorKind::NotFound => "entity not found",
                    ErrorKind::PermissionDenied => "permission denied",
                    ErrorKind::ConnectionRefused => "connection refused",
                    ErrorKind::ConnectionReset => "connection reset",
                    ErrorKind::HostUnreachable => "host unreachable",
                    ErrorKind::NetworkUnreachable => "network unreachable",
                    ErrorKind::ConnectionAborted => "connection aborted",
                    ErrorKind::NotConnected => "not connected",
                    ErrorKind::AddrInUse => "address in use",
                    ErrorKind::AddrNotAvailable => "address not available",
                    ErrorKind::BrokenPipe => "broken pipe",
                    ErrorKind::AlreadyExists => "entity already exists",
                    ErrorKind::WouldBlock => "operation would block",
                    ErrorKind::InvalidInput => "invalid input parameter",
                    ErrorKind::InvalidData => "invalid data",
                    ErrorKind::TimedOut => "timed out",
                    ErrorKind::WriteZero => "write zero",
                    ErrorKind::Interrupted => "operation interrupted",
                    ErrorKind::Unsupported => "unsupported",
                    ErrorKind::UnexpectedEof => "unexpected end of file",
                    ErrorKind::OutOfMemory => "out of memory",
                    ErrorKind::Other => "other error",
                }
            }
        }

        impl super::fmt::Display for ErrorKind {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                f.write_str(self.text())
            }
        }

        /// A failure to read or write: its kind, and perhaps a message.
        #[lang = "io_error"]
        pub struct Error {
            kind: ErrorKind,
            message: Option<crate::String>,
        }

        impl Error {
            /// An error of `kind`, with `message` (anything with `Display`).
            pub fn new<M: super::fmt::Display>(kind: ErrorKind, message: M) -> Error {
                Error { kind: kind, message: Some(format!("{}", message)) }
            }
            /// An `Other` error with `message`.
            pub fn other<M: super::fmt::Display>(message: M) -> Error {
                Error::new(ErrorKind::Other, message)
            }
            pub fn kind(&self) -> ErrorKind {
                self.kind
            }
        }

        impl crate::From<ErrorKind> for Error {
            fn from(kind: ErrorKind) -> Error {
                Error { kind: kind, message: None }
            }
        }

        impl super::fmt::Display for Error {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                match &self.message {
                    Some(m) => f.write_str(m),
                    None => f.write_str(self.kind.text()),
                }
            }
        }

        impl super::fmt::Debug for Error {
            fn fmt(&self, f: &mut Formatter) -> super::fmt::Result {
                match &self.message {
                    Some(m) => write!(f, "Custom {{ kind: {:?}, error: {:?} }}", self.kind, m),
                    None => write!(f, "Kind({:?})", self.kind),
                }
            }
        }

        impl super::error::Error for Error {}

        /// What reading or writing gives: a value, or an `io::Error`.
        pub type Result<T> = crate::Result<T, Error>;

        /// A source of bytes (Rust's `Read`): implement `read`.
        pub trait Read {
            /// Reads into `buf`: how many bytes, 0 at the end.
            fn read(&mut self, buf: &mut [u8]) -> Result<usize>;

            /// Reads every remaining byte onto the end of `buf`: into the
            /// list's own room, in chunks that grow as they fill (to 1 MiB).
            fn read_to_end(&mut self, buf: &mut crate::Vec<u8>) -> Result<usize> {
                let start = buf.len();
                let mut chunk = 8192;
                loop {
                    let len = buf.len();
                    buf.reserve(chunk);
                    let room = crate::__slice_from_mut::<u8>(buf.__addr() + len, chunk);
                    let n = self.read(room)?;
                    if n == 0 {
                        return Ok(len - start);
                    }
                    buf.__set_len(len + n.min(chunk));
                    if n == chunk && chunk < 1 << 20 {
                        chunk *= 2;
                    }
                }
            }

            /// Reads every remaining byte, as text, onto the end of `s`.
            fn read_to_string(&mut self, s: &mut crate::String) -> Result<usize> {
                let mut bytes = crate::Vec::new();
                let n = self.read_to_end(&mut bytes)?;
                match crate::String::from_utf8(bytes) {
                    Ok(text) => {
                        // (Into an empty string, the bytes themselves.)
                        if s.is_empty() {
                            *s = text;
                        } else {
                            s.push_str(&text);
                        }
                        Ok(n)
                    }
                    Err(_) => Err(Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8")),
                }
            }

            /// Fills `buf` exactly, or fails with `UnexpectedEof`.
            fn read_exact(&mut self, buf: &mut [u8]) -> Result<()> {
                let mut one = [0u8; 1];
                let mut i = 0;
                while i < buf.len() {
                    if self.read(&mut one)? == 0 {
                        return Err(Error::new(ErrorKind::UnexpectedEof, "failed to fill whole buffer"));
                    }
                    buf[i] = one[0];
                    i += 1;
                }
                Ok(())
            }
        }

        /// A reader of lines (Rust's `BufRead`).
        pub trait BufRead: Read {
            /// Reads up to and including the next `\n` onto the end of
            /// `buf`: how many bytes, 0 at the end.
            fn read_line(&mut self, buf: &mut crate::String) -> Result<usize> {
                let mut bytes = crate::Vec::new();
                let mut one = [0u8; 1];
                loop {
                    if self.read(&mut one)? == 0 {
                        break;
                    }
                    bytes.push(one[0]);
                    if one[0] == 10 {
                        break;
                    }
                }
                let n = bytes.len();
                match crate::String::from_utf8(bytes) {
                    Ok(text) => {
                        buf.push_str(&text);
                        Ok(n)
                    }
                    Err(_) => Err(Error::new(ErrorKind::InvalidData, "stream did not contain valid UTF-8")),
                }
            }

            /// The lines, without their `\n` (or `\r\n`).
            fn lines(self) -> Lines<Self> {
                Lines { reader: self }
            }
        }

        /// `reader.lines()`.
        pub struct Lines<B> {
            reader: B,
        }

        impl<B: BufRead> crate::Iterator for Lines<B> {
            type Item = Result<crate::String>;
            fn next(&mut self) -> Option<Result<crate::String>> {
                let mut line = crate::String::new();
                match self.reader.read_line(&mut line) {
                    Ok(0) => None,
                    Ok(_) => {
                        if line.ends_with('\n') {
                            line.pop();
                            if line.ends_with('\r') {
                                line.pop();
                            }
                        }
                        Some(Ok(line))
                    }
                    Err(e) => Some(Err(e)),
                }
            }
        }

        /// A place bytes go (Rust's `Write`): implement `write` and `flush`.
        /// `write!(w, ..)` and `writeln!` write to one.
        #[lang = "io_write"]
        pub trait Write {
            /// Writes some of `buf`: how many bytes.
            fn write(&mut self, buf: &[u8]) -> Result<usize>;
            /// Sends on what's been written.
            fn flush(&mut self) -> Result<()>;

            /// Writes all of `buf`.
            fn write_all(&mut self, buf: &[u8]) -> Result<()> {
                let mut done = 0;
                while done < buf.len() {
                    let n = self.write(&buf[done..])?;
                    if n == 0 {
                        return Err(Error::new(ErrorKind::WriteZero, "failed to write whole buffer"));
                    }
                    done += n;
                }
                Ok(())
            }
        }

        impl Write for crate::Vec<u8> {
            fn write(&mut self, buf: &[u8]) -> Result<usize> {
                for b in buf.iter() {
                    self.push(*b);
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> Result<()> {
                Ok(())
            }
        }

        /// What a `Cursor` reads: bytes in memory.
        pub trait CursorBytes {
            fn bytes_of(&self) -> &[u8];
        }

        impl CursorBytes for crate::Vec<u8> {
            fn bytes_of(&self) -> &[u8] {
                self.as_slice()
            }
        }

        impl<'a> CursorBytes for &'a [u8] {
            fn bytes_of(&self) -> &[u8] {
                *self
            }
        }

        impl CursorBytes for crate::String {
            fn bytes_of(&self) -> &[u8] {
                self.as_bytes()
            }
        }

        /// Bytes in memory read (or written) from a position, as a file's
        /// would be (Rust's `Cursor`).
        pub struct Cursor<T> {
            inner: T,
            pos: u64,
        }

        impl<T> Cursor<T> {
            pub fn new(inner: T) -> Cursor<T> {
                Cursor { inner: inner, pos: 0 }
            }
            pub fn into_inner(self) -> T {
                self.inner
            }
            pub fn get_ref(&self) -> &T {
                &self.inner
            }
            pub fn get_mut(&mut self) -> &mut T {
                &mut self.inner
            }
            pub fn position(&self) -> u64 {
                self.pos
            }
            pub fn set_position(&mut self, pos: u64) {
                self.pos = pos;
            }
        }

        impl<T: CursorBytes> Read for Cursor<T> {
            fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
                let bytes = self.inner.bytes_of();
                let start = self.pos as usize;
                let mut n = 0;
                while n < buf.len() && start + n < bytes.len() {
                    buf[n] = bytes[start + n];
                    n += 1;
                }
                self.pos += n as u64;
                Ok(n)
            }
        }

        impl<T: CursorBytes> BufRead for Cursor<T> {}

        /// Reads up to `buf.len()` bytes from the file descriptor `fd`
        /// (WASI): how many.
        pub fn __fd_read(fd: i32, buf: &mut [u8]) -> Result<usize> {
            // The host writes into `buf` itself.
            let iov = crate::__alloc(12, 4);
            crate::__write(iov, buf.__addr() as u32);
            crate::__write(iov + 4, buf.len() as u32);
            let errno = crate::__wasi_fd_read(fd, iov, 1, iov + 8);
            let n: u32 = crate::__read(iov + 8);
            crate::__free(iov, 12, 4);
            if errno != 0 {
                return Err(wasi_error(errno));
            }
            Ok(n as usize)
        }

        /// Writes `buf` to the file descriptor `fd` (WASI): how many bytes.
        pub fn __fd_write(fd: i32, buf: &[u8]) -> Result<usize> {
            // The host reads `buf` itself.
            let iov = crate::__alloc(12, 4);
            crate::__write(iov, buf.__addr() as u32);
            crate::__write(iov + 4, buf.len() as u32);
            let errno = crate::__wasi_fd_write(fd, iov, 1, iov + 8);
            let n: u32 = crate::__read(iov + 8);
            crate::__free(iov, 12, 4);
            if errno != 0 {
                return Err(wasi_error(errno));
            }
            Ok(n as usize)
        }

        /// The `io::Error` for a WASI error number.
        pub fn wasi_error(errno: i32) -> Error {
            // As a Rust program built for Linux says it: the error's
            // number and message there.
            let (kind, code, text) = match errno {
                2 => (ErrorKind::PermissionDenied, 13, "Permission denied"),
                3 => (ErrorKind::AddrInUse, 98, "Address already in use"),
                4 => (ErrorKind::AddrNotAvailable, 99, "Cannot assign requested address"),
                6 => (ErrorKind::WouldBlock, 11, "Resource temporarily unavailable"),
                8 => (ErrorKind::InvalidInput, 9, "Bad file descriptor"),
                13 => (ErrorKind::ConnectionAborted, 103, "Software caused connection abort"),
                14 => (ErrorKind::ConnectionRefused, 111, "Connection refused"),
                15 => (ErrorKind::ConnectionReset, 104, "Connection reset by peer"),
                23 => (ErrorKind::HostUnreachable, 113, "No route to host"),
                40 => (ErrorKind::NetworkUnreachable, 101, "Network is unreachable"),
                53 => (ErrorKind::NotConnected, 107, "Transport endpoint is not connected"),
                64 => (ErrorKind::BrokenPipe, 32, "Broken pipe"),
                73 => (ErrorKind::TimedOut, 110, "Connection timed out"),
                // (Not WASI's: a name the host couldn't look up.)
                1000 => {
                    return Error::new(
                        ErrorKind::Other,
                        "failed to lookup address information: Name or service not known",
                    );
                }
                20 => (ErrorKind::AlreadyExists, 17, "File exists"),
                28 => (ErrorKind::InvalidInput, 22, "Invalid argument"),
                29 => (ErrorKind::Other, 5, "Input/output error"),
                33 => (ErrorKind::Other, 24, "Too many open files"),
                31 => (ErrorKind::Other, 21, "Is a directory"),
                44 => (ErrorKind::NotFound, 2, "No such file or directory"),
                51 => (ErrorKind::Other, 28, "No space left on device"),
                54 => (ErrorKind::Other, 20, "Not a directory"),
                55 => (ErrorKind::Other, 39, "Directory not empty"),
                59 => (ErrorKind::Other, 25, "Inappropriate ioctl for device"),
                63 => (ErrorKind::PermissionDenied, 1, "Operation not permitted"),
                76 => (ErrorKind::PermissionDenied, 13, "Permission denied"),
                _ => {
                    return Error::new(ErrorKind::Other, format!("WASI error {}", errno));
                }
            };
            Error::new(kind, format!("{} (os error {})", text, code))
        }

        /// The program's input (`io::stdin()`). Without the `stdin`
        /// capability it's empty.
        pub struct Stdin {
            unused: u8,
        }

        /// The program's input.
        pub fn stdin() -> Stdin {
            Stdin { unused: 0 }
        }

        impl Stdin {
            /// The input, for `BufRead`'s methods (Rust's `StdinLock`).
            pub fn lock(&self) -> Stdin {
                Stdin { unused: 0 }
            }
        }

        impl Read for Stdin {
            fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
                let read = crate::__alloc(4, 4);
                let errno = crate::__term_read(buf.__addr(), buf.len(), read);
                let n: u32 = crate::__read(read);
                crate::__free(read, 4, 4);
                if errno != 0 {
                    return Err(wasi_error(errno));
                }
                Ok(n as usize)
            }
        }

        impl BufRead for Stdin {}

        /// The program's output (`io::stdout()`), as `print!` writes it.
        pub struct Stdout {
            unused: u8,
        }

        pub fn stdout() -> Stdout {
            Stdout { unused: 0 }
        }

        impl Stdout {
            pub fn lock(&self) -> Stdout {
                Stdout { unused: 0 }
            }
        }

        impl Write for Stdout {
            fn write(&mut self, buf: &[u8]) -> Result<usize> {
                __fd_write(1, buf)
            }
            fn flush(&mut self) -> Result<()> {
                Ok(())
            }
        }

        /// The program's error output (`io::stderr()`).
        pub struct Stderr {
            unused: u8,
        }

        pub fn stderr() -> Stderr {
            Stderr { unused: 0 }
        }

        impl Write for Stderr {
            fn write(&mut self, buf: &[u8]) -> Result<usize> {
                __fd_write(2, buf)
            }
            fn flush(&mut self) -> Result<()> {
                Ok(())
            }
        }

        /// Whether a stream is a terminal (a person typing and watching)
        /// rather than a file or a pipe. Input without the `stdin`
        /// capability isn't one.
        pub trait IsTerminal {
            fn is_terminal(&self) -> bool;
        }

        /// Whether descriptor `fd` is a terminal: WASI says it's a
        /// character device.
        fn __fd_is_terminal(fd: i32) -> bool {
            let stat = crate::__alloc(24, 8);
            let errno = crate::__wasi_fd_fdstat_get(fd, stat);
            let filetype: u8 = crate::__read(stat);
            crate::__free(stat, 24, 8);
            errno == 0 && filetype == 2
        }

        impl IsTerminal for Stdin {
            fn is_terminal(&self) -> bool {
                __fd_is_terminal(0)
            }
        }
        impl IsTerminal for Stdout {
            fn is_terminal(&self) -> bool {
                __fd_is_terminal(1)
            }
        }
        impl IsTerminal for Stderr {
            fn is_terminal(&self) -> bool {
                __fd_is_terminal(2)
            }
        }

        /// A reader of lines over another reader (Rust's `BufReader`):
        /// `BufReader::new(File::open(path)?).lines()`.
        pub struct BufReader<R> {
            inner: R,
        }

        impl<R: Read> BufReader<R> {
            pub fn new(inner: R) -> BufReader<R> {
                BufReader { inner: inner }
            }
            pub fn get_ref(&self) -> &R {
                &self.inner
            }
            pub fn into_inner(self) -> R {
                self.inner
            }
        }

        impl<R: Read> Read for BufReader<R> {
            fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
                self.inner.read(buf)
            }
        }

        impl<R: Read> BufRead for BufReader<R> {}

        /// A `&mut` to a reader reads (`BufReader::new(&mut stream)`), and
        /// one to a writer writes, as in Rust.
        impl<'a, R: Read + ?Sized> Read for &'a mut R {
            fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
                (**self).read(buf)
            }
        }

        impl<'a, W: Write + ?Sized> Write for &'a mut W {
            fn write(&mut self, buf: &[u8]) -> Result<usize> {
                (**self).write(buf)
            }
            fn flush(&mut self) -> Result<()> {
                (**self).flush()
            }
        }

        /// A writer over another writer (Rust's `BufWriter`).
        pub struct BufWriter<W: Write> {
            inner: W,
        }

        impl<W: Write> BufWriter<W> {
            pub fn new(inner: W) -> BufWriter<W> {
                BufWriter { inner: inner }
            }
            pub fn get_ref(&self) -> &W {
                &self.inner
            }
            pub fn into_inner(self) -> crate::Result<W, Error> {
                Ok(self.inner)
            }
        }

        impl<W: Write> Write for BufWriter<W> {
            fn write(&mut self, buf: &[u8]) -> Result<usize> {
                self.inner.write(buf)
            }
            fn flush(&mut self) -> Result<()> {
                self.inner.flush()
            }
        }

        impl Write for Cursor<crate::Vec<u8>> {
            fn write(&mut self, buf: &[u8]) -> Result<usize> {
                for b in buf.iter() {
                    let at = self.pos as usize;
                    if at < self.inner.len() {
                        self.inner[at] = *b;
                    } else {
                        self.inner.push(*b);
                    }
                    self.pos += 1;
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> Result<()> {
                Ok(())
            }
        }
    }

    /// Values changed through a shared reference: `Cell` and `RefCell`.
    pub mod cell {
        use crate::{Deref, DerefMut, Drop};

        /// A value that can be replaced through a shared reference (`get`
        /// and `set`), as Rust's `Cell`.
        #[lang = "cell"]
        pub struct Cell<T> {
            value: T,
        }

        impl<T: crate::Default> crate::Default for Cell<T> {
            /// `Cell::new(T::default())`.
            fn default() -> Cell<T> { Cell::new(T::default()) }
        }

        impl<T: crate::Default> crate::Default for RefCell<T> {
            /// `RefCell::new(T::default())`.
            fn default() -> RefCell<T> { RefCell::new(T::default()) }
        }

        impl<T> crate::From<T> for Cell<T> {
            /// `Cell::new(value)`.
            fn from(value: T) -> Cell<T> { Cell::new(value) }
        }

        impl<T> Cell<T> {
            pub fn new(value: T) -> Cell<T> {
                Cell { value: value }
            }
            /// A copy of the value.
            pub fn get(&self) -> T where T: Copy {
                self.value
            }
            /// Puts `value` in, dropping the old one.
            pub fn set(&self, value: T) {
                let old = self.replace(value);
                crate::drop(old);
            }
            /// Puts `value` in, and gives back the old one.
            pub fn replace(&self, value: T) -> T {
                let at: usize = crate::__reinterpret::<&T, usize>(&self.value);
                let old: T = crate::__read(at);
                crate::__write(at, value);
                old
            }
            /// Takes the value, leaving its default.
            pub fn take(&self) -> T where T: crate::Default {
                self.replace(T::default())
            }
            /// The value, to change, through a unique reference.
            pub fn get_mut(&mut self) -> &mut T {
                &mut self.value
            }
            pub fn into_inner(self) -> T {
                self.value
            }
        }

        impl<T: Copy> Clone for Cell<T> {
            fn clone(&self) -> Cell<T> {
                Cell::new(self.get())
            }
        }

        /// A value borrowed through a shared reference, with the borrow
        /// rules checked as the program runs (Rust's `RefCell`): any number
        /// of `borrow()`s, or one `borrow_mut()`; anything else panics.
        #[lang = "ref_cell"]
        pub struct RefCell<T: ?Sized> {
            /// Shared borrows (more than 0), a unique one (-1), or none.
            borrows: Cell<isize>,
            value: T,
        }

        /// Why `try_borrow` failed: the value is borrowed to change.
        pub struct BorrowError {
            _private: (),
        }

        impl super::fmt::Debug for BorrowError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str("BorrowError")
            }
        }

        impl super::fmt::Display for BorrowError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str("RefCell already mutably borrowed")
            }
        }

        impl super::error::Error for BorrowError {}

        /// Why `try_borrow_mut` failed: the value is borrowed.
        pub struct BorrowMutError {
            _private: (),
        }

        impl super::fmt::Debug for BorrowMutError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str("BorrowMutError")
            }
        }

        impl super::fmt::Display for BorrowMutError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str("RefCell already borrowed")
            }
        }

        impl super::error::Error for BorrowMutError {}

        impl<T> crate::From<T> for RefCell<T> {
            /// `RefCell::new(value)`.
            fn from(value: T) -> RefCell<T> { RefCell::new(value) }
        }

        impl<T> RefCell<T> {
            pub fn new(value: T) -> RefCell<T> {
                RefCell { borrows: Cell::new(0), value: value }
            }
            /// Puts `value` in, and gives back the old one; panics if it's
            /// borrowed.
            #[track_caller]
            pub fn replace(&self, value: T) -> T {
                let mut r = self.borrow_mut();
                let at: usize = crate::__reinterpret::<&mut T, usize>(&mut *r);
                let old: T = crate::__read(at);
                crate::__write(at, value);
                old
            }
            /// Takes the value, leaving its default.
            #[track_caller]
            pub fn take(&self) -> T where T: crate::Default {
                self.replace(T::default())
            }
            pub fn into_inner(self) -> T {
                self.value
            }
        }

        impl<T: ?Sized> RefCell<T> {
            /// The value, to read; panics if it's borrowed to change.
            #[track_caller]
            pub fn borrow(&self) -> Ref<'_, T> {
                match self.try_borrow() {
                    Ok(r) => r,
                    Err(e) => panic!("{}", e),
                }
            }
            /// The value, to change; panics if it's borrowed at all.
            #[track_caller]
            pub fn borrow_mut(&self) -> RefMut<'_, T> {
                match self.try_borrow_mut() {
                    Ok(r) => r,
                    Err(e) => panic!("{}", e),
                }
            }
            /// `borrow()`, or a `BorrowError` where it would panic.
            pub fn try_borrow(&self) -> Result<Ref<'_, T>, BorrowError> {
                let n = self.borrows.get();
                if n < 0 {
                    return Err(BorrowError { _private: () });
                }
                self.borrows.set(n + 1);
                Ok(Ref { cell: self })
            }
            /// `borrow_mut()`, or a `BorrowMutError` where it would panic.
            pub fn try_borrow_mut(&self) -> Result<RefMut<'_, T>, BorrowMutError> {
                if self.borrows.get() != 0 {
                    return Err(BorrowMutError { _private: () });
                }
                self.borrows.set(-1);
                Ok(RefMut { cell: self })
            }
            /// The value, to change, through a unique reference.
            pub fn get_mut(&mut self) -> &mut T {
                &mut self.value
            }
        }

        /// A shared borrow of a `RefCell`'s value.
        pub struct Ref<'b, T: ?Sized> {
            cell: &'b RefCell<T>,
        }

        impl<'b, T: ?Sized> Deref for Ref<'b, T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.cell.value
            }
        }

        impl<'b, T: ?Sized> Drop for Ref<'b, T> {
            fn drop(&mut self) {
                self.cell.borrows.set(self.cell.borrows.get() - 1);
            }
        }

        /// A unique borrow of a `RefCell`'s value, to change it.
        pub struct RefMut<'b, T: ?Sized> {
            cell: &'b RefCell<T>,
        }

        impl<'b, T: ?Sized> Deref for RefMut<'b, T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.cell.value
            }
        }

        impl<'b, T: ?Sized> DerefMut for RefMut<'b, T> {
            fn deref_mut(&mut self) -> &mut T {
                crate::__reinterpret::<&T, &mut T>(&self.cell.value)
            }
        }

        impl<'b, T: ?Sized> Drop for RefMut<'b, T> {
            fn drop(&mut self) {
                self.cell.borrows.set(0);
            }
        }

        impl<'b, T: ?Sized + super::fmt::Debug> super::fmt::Debug for Ref<'b, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                super::fmt::__debug_as(f, v)
            }
        }

        impl<'b, T: ?Sized + super::fmt::Display> super::fmt::Display for Ref<'b, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                write!(f, "{}", v)
            }
        }

        impl<'b, T: ?Sized + super::fmt::Debug> super::fmt::Debug for RefMut<'b, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                super::fmt::__debug_as(f, v)
            }
        }

        impl<'b, T: ?Sized + super::fmt::Display> super::fmt::Display for RefMut<'b, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                write!(f, "{}", v)
            }
        }

        /// The one way to change a value through a shared reference (Rust's
        /// `UnsafeCell`): `get` gives a raw pointer to it, and what's done
        /// through that pointer is the program's to keep sound.
        pub struct UnsafeCell<T> {
            value: T,
        }

        impl<T> UnsafeCell<T> {
            pub const fn new(value: T) -> UnsafeCell<T> {
                UnsafeCell { value: value }
            }
            pub fn into_inner(self) -> T {
                self.value
            }
            /// A pointer to the value, to change it through (as far as
            /// Oxeon's raw pointers go: reading and writing through one
            /// isn't there yet).
            pub const fn get(&self) -> *mut T {
                crate::__MutPtr { __addr: crate::__reinterpret::<&T, usize>(&self.value) }
            }
            /// The value, to change, through a shared reference: what
            /// `get` gives, for the library's cells.
            pub(crate) fn __slot(&self) -> &mut T {
                crate::__mut(crate::__reinterpret::<&T, usize>(&self.value))
            }
            /// The value, to change, through a unique reference.
            pub fn get_mut(&mut self) -> &mut T {
                &mut self.value
            }
            /// A pointer to the value of the cell `this` points to.
            pub const fn raw_get(this: *const UnsafeCell<T>) -> *mut T {
                crate::__MutPtr { __addr: this.addr() }
            }
        }

        impl<T: crate::Default> crate::Default for UnsafeCell<T> {
            fn default() -> UnsafeCell<T> {
                UnsafeCell::new(T::default())
            }
        }

        impl<T> crate::From<T> for UnsafeCell<T> {
            /// `UnsafeCell::new(value)`.
            fn from(value: T) -> UnsafeCell<T> { UnsafeCell::new(value) }
        }

        impl<T> super::fmt::Debug for UnsafeCell<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str("UnsafeCell { .. }")
            }
        }

        /// A value set at most once, through a shared reference (Rust's
        /// `OnceCell`; `OnceLock` is the one threads share).
        pub struct OnceCell<T> {
            inner: UnsafeCell<Option<T>>,
        }

        impl<T> OnceCell<T> {
            pub const fn new() -> OnceCell<T> {
                OnceCell { inner: UnsafeCell::new(None) }
            }
            /// The value, if it's set.
            pub fn get(&self) -> Option<&T> {
                self.inner.__slot().as_ref()
            }
            /// The value, to change, if it's set.
            pub fn get_mut(&mut self) -> Option<&mut T> {
                self.inner.get_mut().as_mut()
            }
            /// Sets the value, if it isn't set; else gives `value` back.
            pub fn set(&self, value: T) -> Result<(), T> {
                if self.get().is_some() {
                    return Err(value);
                }
                *self.inner.__slot() = Some(value);
                Ok(())
            }
            /// The value, set first by `f` if it isn't; `f` setting it
            /// itself panics.
            pub fn get_or_init<F: FnOnce() -> T>(&self, f: F) -> &T {
                if self.get().is_none() {
                    let value = f();
                    if self.get().is_some() {
                        panic!("reentrant init");
                    }
                    *self.inner.__slot() = Some(value);
                }
                self.get().unwrap()
            }
            /// The value, if it's set.
            pub fn into_inner(self) -> Option<T> {
                self.inner.into_inner()
            }
            /// Takes the value out, leaving it unset.
            pub fn take(&mut self) -> Option<T> {
                self.inner.get_mut().take()
            }
        }

        impl<T> crate::Default for OnceCell<T> {
            fn default() -> OnceCell<T> {
                OnceCell::new()
            }
        }

        impl<T> crate::From<T> for OnceCell<T> {
            /// A cell already set to `value`.
            fn from(value: T) -> OnceCell<T> {
                OnceCell { inner: UnsafeCell::new(Some(value)) }
            }
        }

        impl<T: Clone> Clone for OnceCell<T> {
            fn clone(&self) -> OnceCell<T> {
                match self.get() {
                    Some(v) => OnceCell::from(v.clone()),
                    None => OnceCell::new(),
                }
            }
        }

        impl<T: PartialEq> PartialEq for OnceCell<T> {
            fn eq(&self, other: &OnceCell<T>) -> bool {
                self.get() == other.get()
            }
        }

        impl<T: Eq> Eq for OnceCell<T> {}

        impl<T: super::fmt::Debug> super::fmt::Debug for OnceCell<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match self.get() {
                    Some(v) => write!(f, "OnceCell({:?})", v),
                    None => write!(f, "OnceCell(<uninit>)"),
                }
            }
        }

        /// Where a `LazyCell` or `LazyLock` is: its function not called yet,
        /// its value, or poisoned (the function panicked).
        pub(crate) enum LazyState<T, F> {
            Uninit(F),
            Init(T),
            Poisoned,
        }

        /// A value made by its function the first time it's used (Rust's
        /// `LazyCell`; `LazyLock` is the one threads share).
        pub struct LazyCell<T, F = fn() -> T> {
            state: UnsafeCell<LazyState<T, F>>,
        }

        impl<T, F: FnOnce() -> T> LazyCell<T, F> {
            pub const fn new(f: F) -> LazyCell<T, F> {
                LazyCell { state: UnsafeCell::new(LazyState::Uninit(f)) }
            }
            /// The value, made first if it isn't.
            pub fn force(this: &LazyCell<T, F>) -> &T {
                if LazyCell::get(this).is_none() {
                    // Poisoned while `f` runs: using the cell from inside
                    // it panics, as does using it after `f` panicked.
                    let state = this.state.__slot();
                    match crate::std::mem::replace(state, LazyState::Poisoned) {
                        LazyState::Uninit(f) => {
                            let value = f();
                            *this.state.__slot() = LazyState::Init(value);
                        }
                        _ => panic!("LazyCell instance has previously been poisoned"),
                    }
                }
                LazyCell::get(this).unwrap()
            }
            /// The value, to change, made first if it isn't.
            pub fn force_mut(this: &mut LazyCell<T, F>) -> &mut T {
                LazyCell::force(this);
                LazyCell::get_mut(this).unwrap()
            }
            /// The value, if it's made.
            pub fn get(this: &LazyCell<T, F>) -> Option<&T> {
                match &*this.state.__slot() {
                    LazyState::Init(v) => Some(v),
                    _ => None,
                }
            }
            /// The value, to change, if it's made.
            pub fn get_mut(this: &mut LazyCell<T, F>) -> Option<&mut T> {
                match this.state.get_mut() {
                    LazyState::Init(v) => Some(v),
                    _ => None,
                }
            }
        }

        impl<T, F: FnOnce() -> T> Deref for LazyCell<T, F> {
            type Target = T;
            fn deref(&self) -> &T {
                LazyCell::force(self)
            }
        }

        impl<T, F: FnOnce() -> T> DerefMut for LazyCell<T, F> {
            fn deref_mut(&mut self) -> &mut T {
                LazyCell::force_mut(self)
            }
        }

        impl<T: crate::Default> crate::Default for LazyCell<T> {
            fn default() -> LazyCell<T> {
                LazyCell::new(T::default)
            }
        }

        impl<T: super::fmt::Debug, F> super::fmt::Debug for LazyCell<T, F> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match &*self.state.__slot() {
                    LazyState::Init(v) => write!(f, "LazyCell({:?})", v),
                    _ => write!(f, "LazyCell(<uninit>)"),
                }
            }
        }

        impl<T> !Sync for UnsafeCell<T> {}
        impl<T> !Sync for OnceCell<T> {}
        impl<T, F> !Sync for LazyCell<T, F> {}

        impl<T> !Sync for Cell<T> {}
        impl<T: ?Sized> !Sync for RefCell<T> {}
    }

    /// Shared ownership: `Rc` and `Weak`.
    pub mod rc {
        use crate::{Deref, Drop};

        /// What an `Rc` points to: how many `Rc`s and `Weak`s there are,
        /// and the value. As in Rust, the `Rc`s together hold one weak
        /// reference, so the block is freed when the last `Rc` and the
        /// last `Weak` are gone.
        struct RcBox<T: ?Sized> {
            strong: usize,
            weak: usize,
            value: T,
        }

        /// Gives back an `RcBox<T>`'s block when nothing points to it (its
        /// size from its method table, for an `RcBox<dyn Trait>`).
        fn release_weak<T: ?Sized>(r: &RcBox<T>) {
            let b = crate::__reinterpret::<&RcBox<T>, &mut RcBox<T>>(r);
            b.weak -= 1;
            if b.weak == 0 {
                crate::__free(
                    crate::__dyn_data::<RcBox<T>>(r),
                    crate::__size_of_val::<RcBox<T>>(r),
                    crate::__align_of_val::<RcBox<T>>(r),
                );
            }
        }

        /// A value owned by every `Rc` that points to it (`Rc::clone`
        /// makes another), dropped when the last one is (Rust's `Rc`).
        #[lang = "rc"]
        pub struct Rc<T: ?Sized> {
            /// A wide pointer for an `Rc<dyn Trait>`, with the method table.
            ptr: &'static RcBox<T>,
        }

        impl<T: ?Sized> crate::__CoerceUnsized for Rc<T> {}

        impl<T> crate::From<T> for Rc<T> {
            /// `Rc::new(value)`.
            fn from(value: T) -> Rc<T> { Rc::new(value) }
        }

        impl<T> Rc<T> {
            pub fn new(value: T) -> Rc<T> {
                let p = crate::__alloc(crate::__size_of::<RcBox<T>>(), crate::__align_of::<RcBox<T>>());
                crate::__write(p, RcBox { strong: 1, weak: 1, value: value });
                Rc { ptr: crate::__ref::<RcBox<T>>(p) }
            }
            /// The value, if this is the only `Rc` to it; else the `Rc` back.
            pub fn try_unwrap(this: Rc<T>) -> Result<T, Rc<T>> {
                if this.inner().strong != 1 {
                    return Err(this);
                }
                let at: usize = crate::__reinterpret::<&T, usize>(&this.inner().value);
                let value: T = crate::__read(at);
                this.inner().strong = 0;
                let ptr = this.ptr;
                crate::__forget(this);
                release_weak::<T>(ptr);
                Ok(value)
            }
            /// The value, if this is the only `Rc` to it; else `None`, and
            /// this `Rc` is dropped.
            pub fn into_inner(this: Rc<T>) -> Option<T> {
                Rc::try_unwrap(this).ok()
            }
            /// A `Weak` to the value, which doesn't keep it alive.
            pub fn downgrade(this: &Rc<T>) -> Weak<T> {
                this.inner().weak += 1;
                Weak { ptr: crate::__reinterpret::<&RcBox<T>, usize>(this.ptr) }
            }
        }

        impl<T: ?Sized> Rc<T> {
            fn inner(&self) -> &mut RcBox<T> {
                crate::__reinterpret::<&RcBox<T>, &mut RcBox<T>>(self.ptr)
            }
            /// How many `Rc`s point to the value.
            pub fn strong_count(this: &Rc<T>) -> usize {
                this.inner().strong
            }
            /// How many `Weak`s point to the value.
            pub fn weak_count(this: &Rc<T>) -> usize {
                this.inner().weak - 1
            }
            /// Whether two `Rc`s point to the same value.
            pub fn ptr_eq(this: &Rc<T>, other: &Rc<T>) -> bool {
                crate::__dyn_data::<RcBox<T>>(this.ptr) == crate::__dyn_data::<RcBox<T>>(other.ptr)
            }
            /// The value, to change, if this is the only `Rc` to it and no
            /// `Weak` points to it.
            pub fn get_mut(this: &mut Rc<T>) -> Option<&mut T> {
                if this.inner().strong == 1 && this.inner().weak == 1 {
                    Some(&mut this.inner().value)
                } else {
                    None
                }
            }
        }

        impl<T: Clone> Rc<T> {
            /// The value, to change: cloned into a new `Rc` first if
            /// another `Rc` or a `Weak` points to it.
            pub fn make_mut(this: &mut Rc<T>) -> &mut T {
                if this.inner().strong != 1 || this.inner().weak != 1 {
                    let copy = Rc::new(this.inner().value.clone());
                    *this = copy;
                }
                &mut this.inner().value
            }
            /// The value: taken if this is the only `Rc` to it, else cloned.
            pub fn unwrap_or_clone(this: Rc<T>) -> T {
                match Rc::try_unwrap(this) {
                    Ok(value) => value,
                    Err(rc) => rc.inner().value.clone(),
                }
            }
        }

        impl<T: ?Sized> Clone for Rc<T> {
            fn clone(&self) -> Rc<T> {
                self.inner().strong += 1;
                Rc { ptr: self.ptr }
            }
        }

        impl<T: ?Sized> Deref for Rc<T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.inner().value
            }
        }

        impl<T: ?Sized + super::fmt::Debug> super::fmt::Debug for Rc<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                super::fmt::__debug_as(f, v)
            }
        }

        impl<T: ?Sized + super::fmt::Display> super::fmt::Display for Rc<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                write!(f, "{}", v)
            }
        }

        impl<T: ?Sized> Drop for Rc<T> {
            fn drop(&mut self) {
                let b = self.inner();
                b.strong -= 1;
                if b.strong == 0 {
                    crate::drop_in_place(&mut b.value);
                    release_weak::<T>(self.ptr);
                }
            }
        }

        /// A reference to an `Rc`'s value that doesn't keep it alive
        /// (Rust's `Weak`): `upgrade` gives an `Rc` while one is left.
        pub struct Weak<T> {
            /// The `RcBox`, or 0 for `Weak::new()`, which points to nothing.
            ptr: usize,
        }

        impl<T> Weak<T> {
            /// A `Weak` that points to nothing: `upgrade` gives `None`.
            pub fn new() -> Weak<T> {
                Weak { ptr: 0 }
            }
            fn inner(&self) -> &mut RcBox<T> {
                crate::__mut(self.ptr)
            }
            /// An `Rc` to the value, if it hasn't been dropped.
            pub fn upgrade(&self) -> Option<Rc<T>> {
                if self.ptr == 0 || self.inner().strong == 0 {
                    return None;
                }
                self.inner().strong += 1;
                Some(Rc { ptr: crate::__ref::<RcBox<T>>(self.ptr) })
            }
            /// How many `Rc`s point to the value.
            pub fn strong_count(&self) -> usize {
                if self.ptr == 0 { 0 } else { self.inner().strong }
            }
            /// How many `Weak`s point to the value (0 once it's dropped).
            pub fn weak_count(&self) -> usize {
                if self.ptr == 0 || self.inner().strong == 0 { 0 } else { self.inner().weak - 1 }
            }
            /// Whether two `Weak`s point to the same value.
            pub fn ptr_eq(&self, other: &Weak<T>) -> bool {
                self.ptr == other.ptr
            }
        }

        impl<T> Clone for Weak<T> {
            fn clone(&self) -> Weak<T> {
                if self.ptr != 0 {
                    self.inner().weak += 1;
                }
                Weak { ptr: self.ptr }
            }
        }

        impl<T> Default for Weak<T> {
            fn default() -> Weak<T> {
                Weak::new()
            }
        }

        impl<T> super::fmt::Debug for Weak<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "(Weak)")
            }
        }

        impl<T> Drop for Weak<T> {
            fn drop(&mut self) {
                if self.ptr != 0 {
                    release_weak::<T>(crate::__ref::<RcBox<T>>(self.ptr));
                }
            }
        }

        impl<T: ?Sized> !Send for Rc<T> {}
        impl<T: ?Sized> !Sync for Rc<T> {}
        impl<T> !Send for Weak<T> {}
        impl<T> !Sync for Weak<T> {}
    }

    /// Shared ownership across threads: `Arc` and its `Weak` (Rust's
    /// `std::sync`). Their counts aren't atomic yet: programs have one
    /// thread (docs/THREADS.md).
    pub mod sync {
        use crate::{Deref, Drop};

        /// What an `Arc` points to: how many `Arc`s and `Weak`s there are,
        /// and the value. As in Rust, the `Arc`s together hold one weak
        /// reference, so the block is freed when the last `Arc` and the
        /// last `Weak` are gone. The counts change atomically, as threads
        /// share them.
        struct ArcInner<T: ?Sized> {
            strong: usize,
            weak: usize,
            value: T,
        }

        /// The address of an `ArcInner`'s strong count.
        fn strong_at<T: ?Sized>(b: &ArcInner<T>) -> usize {
            crate::__reinterpret::<&usize, usize>(&b.strong)
        }

        /// The address of its weak count.
        fn weak_at<T: ?Sized>(b: &ArcInner<T>) -> usize {
            crate::__reinterpret::<&usize, usize>(&b.weak)
        }

        /// Gives back an `ArcInner<T>`'s block when nothing points to it
        /// (its size from its method table, for an `ArcInner<dyn Trait>`).
        fn release_weak<T: ?Sized>(b: &ArcInner<T>) {
            if crate::__atomic_sub::<usize>(weak_at::<T>(b), 1) == 1 {
                crate::__free(
                    crate::__dyn_data::<ArcInner<T>>(b),
                    crate::__size_of_val::<ArcInner<T>>(b),
                    crate::__align_of_val::<ArcInner<T>>(b),
                );
            }
        }

        /// A value owned by every `Arc` that points to it (`Arc::clone`
        /// makes another), dropped when the last one is (Rust's `Arc`).
        #[lang = "arc"]
        pub struct Arc<T: ?Sized> {
            /// A wide pointer for an `Arc<dyn Trait>`, with the method table.
            ptr: &'static ArcInner<T>,
        }

        impl<T: ?Sized> crate::__CoerceUnsized for Arc<T> {}

        impl<T> crate::From<T> for Arc<T> {
            /// `Arc::new(value)`.
            fn from(value: T) -> Arc<T> { Arc::new(value) }
        }

        impl<T: crate::Default> crate::Default for Arc<T> {
            /// `Arc::new(T::default())`.
            fn default() -> Arc<T> { Arc::new(T::default()) }
        }

        impl<T> Arc<T> {
            pub fn new(value: T) -> Arc<T> {
                let p = crate::__alloc(crate::__size_of::<ArcInner<T>>(), crate::__align_of::<ArcInner<T>>());
                crate::__write(p, ArcInner { strong: 1, weak: 1, value: value });
                Arc { ptr: crate::__ref::<ArcInner<T>>(p) }
            }
            /// A `Weak` to the value, which doesn't keep it alive.
            pub fn downgrade(this: &Arc<T>) -> Weak<T> {
                crate::__atomic_add::<usize>(weak_at::<T>(this.ptr), 1);
                Weak { ptr: Arc::__block(this) }
            }
            /// The address of its block, for `std::thread` (each thread's
            /// `Thread`).
            pub fn __block(this: &Arc<T>) -> usize {
                crate::__reinterpret::<&ArcInner<T>, usize>(this.ptr)
            }
            /// Another `Arc` to the block at `ptr` (from `__block`).
            pub fn __from_block(ptr: usize) -> Arc<T> {
                let b = crate::__ref::<ArcInner<T>>(ptr);
                crate::__atomic_add::<usize>(strong_at::<T>(b), 1);
                Arc { ptr: b }
            }
            /// The value, if this is the only `Arc` to it; else the `Arc` back.
            pub fn try_unwrap(this: Arc<T>) -> Result<T, Arc<T>> {
                if crate::__atomic_cmpxchg::<usize>(strong_at::<T>(this.ptr), 1, 0) != 1 {
                    return Err(this);
                }
                let at: usize = crate::__reinterpret::<&T, usize>(&this.inner().value);
                let value: T = crate::__read(at);
                let ptr = this.ptr;
                crate::__forget(this);
                release_weak::<T>(ptr);
                Ok(value)
            }
            /// The value, if this is the only `Arc` to it; else `None`, and
            /// this `Arc` is dropped.
            pub fn into_inner(this: Arc<T>) -> Option<T> {
                Arc::try_unwrap(this).ok()
            }
        }

        impl<T: ?Sized> Arc<T> {
            fn inner(&self) -> &mut ArcInner<T> {
                crate::__reinterpret::<&ArcInner<T>, &mut ArcInner<T>>(self.ptr)
            }
            /// How many `Arc`s point to the value.
            pub fn strong_count(this: &Arc<T>) -> usize {
                crate::__atomic_load::<usize>(strong_at::<T>(this.ptr))
            }
            /// How many `Weak`s point to the value.
            pub fn weak_count(this: &Arc<T>) -> usize {
                crate::__atomic_load::<usize>(weak_at::<T>(this.ptr)) - 1
            }
            /// Whether two `Arc`s point to the same value.
            pub fn ptr_eq(this: &Arc<T>, other: &Arc<T>) -> bool {
                crate::__dyn_data::<ArcInner<T>>(this.ptr) == crate::__dyn_data::<ArcInner<T>>(other.ptr)
            }
            /// The value, to change, if this is the only `Arc` to it and no
            /// `Weak` points to it.
            pub fn get_mut(this: &mut Arc<T>) -> Option<&mut T> {
                if Arc::strong_count(this) == 1 && Arc::weak_count(this) == 0 {
                    Some(&mut this.inner().value)
                } else {
                    None
                }
            }
        }

        impl<T: Clone> Arc<T> {
            /// The value, to change: cloned into a new `Arc` first if
            /// another `Arc` or a `Weak` points to it.
            pub fn make_mut(this: &mut Arc<T>) -> &mut T {
                if Arc::strong_count(this) != 1 || Arc::weak_count(this) != 0 {
                    let copy = Arc::new(this.inner().value.clone());
                    *this = copy;
                }
                &mut this.inner().value
            }
            /// The value: taken if this is the only `Arc` to it, else cloned.
            pub fn unwrap_or_clone(this: Arc<T>) -> T {
                match Arc::try_unwrap(this) {
                    Ok(value) => value,
                    Err(rc) => rc.inner().value.clone(),
                }
            }
        }

        impl<T: ?Sized> Clone for Arc<T> {
            fn clone(&self) -> Arc<T> {
                crate::__atomic_add::<usize>(strong_at::<T>(self.ptr), 1);
                Arc { ptr: self.ptr }
            }
        }

        impl<T: ?Sized> Deref for Arc<T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.inner().value
            }
        }

        impl<T: ?Sized + super::fmt::Debug> super::fmt::Debug for Arc<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                super::fmt::__debug_as(f, v)
            }
        }

        impl<T: ?Sized + super::fmt::Display> super::fmt::Display for Arc<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                write!(f, "{}", v)
            }
        }

        impl<T: ?Sized> Drop for Arc<T> {
            fn drop(&mut self) {
                if crate::__atomic_sub::<usize>(strong_at::<T>(self.ptr), 1) == 1 {
                    crate::drop_in_place(&mut self.inner().value);
                    release_weak::<T>(self.ptr);
                }
            }
        }

        /// A reference to an `Arc`'s value that doesn't keep it alive
        /// (Rust's `Weak`): `upgrade` gives an `Arc` while one is left.
        #[lang = "sync_weak"]
        pub struct Weak<T> {
            /// The `ArcInner`, or 0 for `Weak::new()`, which points to nothing.
            ptr: usize,
        }

        impl<T> Weak<T> {
            /// A `Weak` that points to nothing: `upgrade` gives `None`.
            pub fn new() -> Weak<T> {
                Weak { ptr: 0 }
            }
            fn block(&self) -> &ArcInner<T> {
                crate::__ref::<ArcInner<T>>(self.ptr)
            }
            /// An `Arc` to the value, if it hasn't been dropped.
            pub fn upgrade(&self) -> Option<Arc<T>> {
                if self.ptr == 0 {
                    return None;
                }
                // One more `Arc`, unless the last one went meanwhile.
                let at = strong_at::<T>(self.block());
                loop {
                    let n = crate::__atomic_load::<usize>(at);
                    if n == 0 {
                        return None;
                    }
                    if crate::__atomic_cmpxchg::<usize>(at, n, n + 1) == n {
                        return Some(Arc { ptr: self.block() });
                    }
                }
            }
            /// How many `Arc`s point to the value.
            pub fn strong_count(&self) -> usize {
                if self.ptr == 0 { 0 } else { crate::__atomic_load::<usize>(strong_at::<T>(self.block())) }
            }
            /// How many `Weak`s point to the value (0 once it's dropped).
            pub fn weak_count(&self) -> usize {
                if self.strong_count() == 0 {
                    0
                } else {
                    crate::__atomic_load::<usize>(weak_at::<T>(self.block())) - 1
                }
            }
            /// Whether two `Weak`s point to the same value.
            pub fn ptr_eq(&self, other: &Weak<T>) -> bool {
                self.ptr == other.ptr
            }
        }

        impl<T> Clone for Weak<T> {
            fn clone(&self) -> Weak<T> {
                if self.ptr != 0 {
                    crate::__atomic_add::<usize>(weak_at::<T>(self.block()), 1);
                }
                Weak { ptr: self.ptr }
            }
        }

        impl<T> Default for Weak<T> {
            fn default() -> Weak<T> {
                Weak::new()
            }
        }

        impl<T> super::fmt::Debug for Weak<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "(Weak)")
            }
        }

        impl<T> Drop for Weak<T> {
            fn drop(&mut self) {
                if self.ptr != 0 {
                    release_weak::<T>(self.block());
                }
            }
        }

        /// A lock's word: 0 free, 1 held, 2 held with threads waiting (a
        /// futex-based lock, as Rust's on Linux).
        fn lock_word(state: &atomic::AtomicU32) {
            if state.compare_exchange(0, 1, atomic::Ordering::Acquire, atomic::Ordering::Relaxed).is_ok() {
                return;
            }
            let at = crate::__reinterpret::<&atomic::AtomicU32, usize>(state);
            // A holder usually gives it back soon: spin a little first, as
            // Rust's does, before sleeping.
            let mut spins = 0;
            while spins < 100 {
                if state.load(atomic::Ordering::Relaxed) == 0
                    && state.compare_exchange(0, 1, atomic::Ordering::Acquire, atomic::Ordering::Relaxed).is_ok()
                {
                    return;
                }
                spins += 1;
            }
            // Marked contended (2), so whoever gives it back wakes a waiter.
            while state.swap(2, atomic::Ordering::Acquire) != 0 {
                crate::__wait(at, 2, -1);
            }
        }

        /// Gives a lock's word back, waking a thread waiting for it.
        fn unlock_word(state: &atomic::AtomicU32) {
            if state.swap(0, atomic::Ordering::Release) == 2 {
                crate::__notify(crate::__reinterpret::<&atomic::AtomicU32, usize>(state), 1);
            }
        }

        /// A lock was poisoned: a thread panicked while it held it. The
        /// guard is still there (`into_inner`), as in Rust.
        pub struct PoisonError<T> {
            guard: T,
        }

        impl<T> PoisonError<T> {
            pub fn new(guard: T) -> PoisonError<T> {
                PoisonError { guard: guard }
            }
            pub fn into_inner(self) -> T {
                self.guard
            }
            pub fn get_ref(&self) -> &T {
                &self.guard
            }
            pub fn get_mut(&mut self) -> &mut T {
                &mut self.guard
            }
        }

        impl<T> super::fmt::Debug for PoisonError<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "PoisonError {{ .. }}")
            }
        }

        impl<T> super::fmt::Display for PoisonError<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "poisoned lock: another task failed inside")
            }
        }

        impl<T> super::error::Error for PoisonError<T> {}

        /// Why `try_lock` failed.
        pub enum TryLockError<T> {
            Poisoned(PoisonError<T>),
            WouldBlock,
        }

        impl<T> super::fmt::Debug for TryLockError<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match self {
                    TryLockError::Poisoned(_) => write!(f, "Poisoned(..)"),
                    TryLockError::WouldBlock => write!(f, "WouldBlock"),
                }
            }
        }

        impl<T> super::fmt::Display for TryLockError<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match self {
                    TryLockError::Poisoned(_) => write!(f, "poisoned lock: another task failed inside"),
                    TryLockError::WouldBlock => write!(f, "try_lock failed because the operation would block"),
                }
            }
        }

        impl<T> super::error::Error for TryLockError<T> {}

        impl<T> crate::From<PoisonError<T>> for TryLockError<T> {
            fn from(e: PoisonError<T>) -> TryLockError<T> {
                TryLockError::Poisoned(e)
            }
        }

        pub type LockResult<T> = crate::Result<T, PoisonError<T>>;
        pub type TryLockResult<T> = crate::Result<T, TryLockError<T>>;

        /// A value one thread at a time may use (Rust's `Mutex`): `lock`
        /// waits until no one else holds it, and gives a guard through
        /// which it's used, which gives the lock back when dropped. A
        /// thread that panics holding it poisons it: later `lock`s give
        /// `Err`, with the guard inside.
        #[lang = "mutex"]
        pub struct Mutex<T: ?Sized> {
            state: atomic::AtomicU32,
            poisoned: atomic::AtomicBool,
            data: T,
        }

        impl<T> crate::From<T> for Mutex<T> {
            /// `Mutex::new(value)`.
            fn from(value: T) -> Mutex<T> { Mutex::new(value) }
        }

        impl<T> Mutex<T> {
            pub const fn new(value: T) -> Mutex<T> {
                Mutex { state: atomic::AtomicU32::new(0), poisoned: atomic::AtomicBool::new(false), data: value }
            }
            /// The value, taken out of the lock.
            pub fn into_inner(self) -> LockResult<T> {
                let poisoned = self.is_poisoned();
                let at: usize = crate::__reinterpret::<&T, usize>(&self.data);
                let value: T = crate::__read(at);
                crate::__forget(self);
                if poisoned { Err(PoisonError::new(value)) } else { Ok(value) }
            }
        }

        impl<T: ?Sized> Mutex<T> {
            fn guard(&self) -> LockResult<MutexGuard<T>> {
                let guard = MutexGuard { lock: self, panicking: super::thread::panicking() };
                if self.poisoned.load(atomic::Ordering::Relaxed) {
                    Err(PoisonError::new(guard))
                } else {
                    Ok(guard)
                }
            }
            /// Waits for the lock, and takes it.
            pub fn lock(&self) -> LockResult<MutexGuard<T>> {
                lock_word(&self.state);
                self.guard()
            }
            /// Takes the lock if no one holds it.
            pub fn try_lock(&self) -> TryLockResult<MutexGuard<T>> {
                if self.state.compare_exchange(0, 1, atomic::Ordering::Acquire, atomic::Ordering::Relaxed).is_err() {
                    return Err(TryLockError::WouldBlock);
                }
                match self.guard() {
                    Ok(g) => Ok(g),
                    Err(e) => Err(TryLockError::Poisoned(e)),
                }
            }
            pub fn is_poisoned(&self) -> bool {
                self.poisoned.load(atomic::Ordering::Relaxed)
            }
            pub fn clear_poison(&self) {
                self.poisoned.store(false, atomic::Ordering::Relaxed);
            }
            /// The value, to change, through a unique reference (no lock needed).
            pub fn get_mut(&mut self) -> LockResult<&mut T> {
                let poisoned = self.is_poisoned();
                let value = &mut self.data;
                if poisoned { Err(PoisonError::new(value)) } else { Ok(value) }
            }
        }

        impl<T: crate::Default> crate::Default for Mutex<T> {
            fn default() -> Mutex<T> {
                Mutex::new(T::default())
            }
        }

        impl<T: ?Sized + super::fmt::Debug> super::fmt::Debug for Mutex<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let poisoned = self.is_poisoned();
                let pretty = f.alternate();
                let data = match self.try_lock() {
                    Ok(g) => {
                        let v: &T = &*g;
                        if pretty { format!("{:#?}", v) } else { format!("{:?}", v) }
                    }
                    Err(TryLockError::Poisoned(e)) => {
                        let v: &T = &**e.get_ref();
                        if pretty { format!("{:#?}", v) } else { format!("{:?}", v) }
                    }
                    // (Rust's `Mutex` quotes it, its `RwLock` doesn't.)
                    Err(TryLockError::WouldBlock) => crate::String::from("\"<locked>\""),
                };
                if pretty {
                    f.write_str("Mutex {\n")?;
                    f.__pretty_entry(&format!("data: {}", data))?;
                    f.__pretty_entry(&format!("poisoned: {}", poisoned))?;
                    return f.write_str("    ..\n}");
                }
                write!(f, "Mutex {{ data: {}, poisoned: {}, .. }}", data, poisoned)
            }
        }

        /// The lock on a `Mutex`, while it's held: the value, through
        /// `Deref` and `DerefMut`. Dropping it gives the lock back.
        pub struct MutexGuard<'a, T: ?Sized> {
            lock: &'a Mutex<T>,
            /// Whether a panic was unwinding when it was taken: a panic
            /// that starts while it's held poisons the lock.
            panicking: bool,
        }

        impl<'a, T: ?Sized> Deref for MutexGuard<'a, T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.lock.data
            }
        }

        impl<'a, T: ?Sized> crate::DerefMut for MutexGuard<'a, T> {
            fn deref_mut(&mut self) -> &mut T {
                crate::__reinterpret::<&T, &mut T>(&self.lock.data)
            }
        }

        impl<'a, T: ?Sized> Drop for MutexGuard<'a, T> {
            fn drop(&mut self) {
                if !self.panicking && super::thread::panicking() {
                    self.lock.poisoned.store(true, atomic::Ordering::Relaxed);
                }
                unlock_word(&self.lock.state);
            }
        }

        impl<'a, T: ?Sized + super::fmt::Debug> super::fmt::Debug for MutexGuard<'a, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                super::fmt::__debug_as(f, v)
            }
        }

        impl<'a, T: ?Sized + super::fmt::Display> super::fmt::Display for MutexGuard<'a, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                write!(f, "{}", v)
            }
        }

        unsafe impl<T: ?Sized + Send> Send for Mutex<T> {}
        unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}
        impl<'a, T: ?Sized> !Send for MutexGuard<'a, T> {}
        unsafe impl<'a, T: ?Sized + Sync> Sync for MutexGuard<'a, T> {}

        /// A wait's time limit in nanoseconds, for `__wait`.
        fn nanos(dur: super::time::Duration) -> i64 {
            if dur.as_secs() >= 9_223_372_036 {
                9_223_372_036_854_775_807i64
            } else {
                (dur.as_secs() * 1_000_000_000 + dur.subsec_nanos() as u64) as i64
            }
        }

        /// The address of a lock's word.
        fn word_at(word: &atomic::AtomicU32) -> usize {
            crate::__reinterpret::<&atomic::AtomicU32, usize>(word)
        }

        /// A value many threads may read at once, or one may write (Rust's
        /// `RwLock`). A writer that panics holding it poisons it.
        #[lang = "rw_lock"]
        pub struct RwLock<T> {
            /// How many read it, or `WRITING`.
            state: atomic::AtomicU32,
            poisoned: atomic::AtomicBool,
            data: T,
        }

        /// A `RwLock`'s state while a writer holds it.
        const WRITING: u32 = 4294967295;

        impl<T> crate::From<T> for RwLock<T> {
            /// `RwLock::new(value)`.
            fn from(value: T) -> RwLock<T> { RwLock::new(value) }
        }

        impl<T> RwLock<T> {
            pub const fn new(value: T) -> RwLock<T> {
                RwLock { state: atomic::AtomicU32::new(0), poisoned: atomic::AtomicBool::new(false), data: value }
            }
            fn try_read_word(&self) -> bool {
                let n = self.state.load(atomic::Ordering::Acquire);
                n != WRITING && self.state.compare_exchange(n, n + 1, atomic::Ordering::Acquire, atomic::Ordering::Relaxed).is_ok()
            }
            /// Waits until no one writes, and reads.
            pub fn read(&self) -> LockResult<RwLockReadGuard<T>> {
                while !self.try_read_word() {
                    let n = self.state.load(atomic::Ordering::Acquire);
                    if n == WRITING {
                        crate::__wait(word_at(&self.state), WRITING, -1);
                    }
                }
                let guard = RwLockReadGuard { lock: self };
                if self.is_poisoned() { Err(PoisonError::new(guard)) } else { Ok(guard) }
            }
            /// Waits until no one reads or writes, and writes.
            pub fn write(&self) -> LockResult<RwLockWriteGuard<T>> {
                loop {
                    let n = self.state.load(atomic::Ordering::Acquire);
                    if n == 0 {
                        if self.state.compare_exchange(0, WRITING, atomic::Ordering::Acquire, atomic::Ordering::Relaxed).is_ok() {
                            break;
                        }
                    } else {
                        crate::__wait(word_at(&self.state), n, -1);
                    }
                }
                self.write_guard()
            }
            fn write_guard(&self) -> LockResult<RwLockWriteGuard<T>> {
                let guard = RwLockWriteGuard { lock: self, panicking: super::thread::panicking() };
                if self.is_poisoned() { Err(PoisonError::new(guard)) } else { Ok(guard) }
            }
            /// Reads if no one writes.
            pub fn try_read(&self) -> TryLockResult<RwLockReadGuard<T>> {
                if !self.try_read_word() {
                    return Err(TryLockError::WouldBlock);
                }
                let guard = RwLockReadGuard { lock: self };
                if self.is_poisoned() { Err(TryLockError::Poisoned(PoisonError::new(guard))) } else { Ok(guard) }
            }
            /// Writes if no one reads or writes.
            pub fn try_write(&self) -> TryLockResult<RwLockWriteGuard<T>> {
                if self.state.compare_exchange(0, WRITING, atomic::Ordering::Acquire, atomic::Ordering::Relaxed).is_err() {
                    return Err(TryLockError::WouldBlock);
                }
                match self.write_guard() {
                    Ok(g) => Ok(g),
                    Err(e) => Err(TryLockError::Poisoned(e)),
                }
            }
            pub fn is_poisoned(&self) -> bool {
                self.poisoned.load(atomic::Ordering::Relaxed)
            }
            pub fn clear_poison(&self) {
                self.poisoned.store(false, atomic::Ordering::Relaxed);
            }
            /// The value, taken out of the lock.
            pub fn into_inner(self) -> LockResult<T> {
                let poisoned = self.is_poisoned();
                let at: usize = crate::__reinterpret::<&T, usize>(&self.data);
                let value: T = crate::__read(at);
                crate::__forget(self);
                if poisoned { Err(PoisonError::new(value)) } else { Ok(value) }
            }
            /// The value, to change, through a unique reference.
            pub fn get_mut(&mut self) -> LockResult<&mut T> {
                let poisoned = self.is_poisoned();
                let value = &mut self.data;
                if poisoned { Err(PoisonError::new(value)) } else { Ok(value) }
            }
        }

        impl<T: crate::Default> crate::Default for RwLock<T> {
            fn default() -> RwLock<T> {
                RwLock::new(T::default())
            }
        }

        impl<T: super::fmt::Debug> super::fmt::Debug for RwLock<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let poisoned = self.is_poisoned();
                let pretty = f.alternate();
                let data = match self.try_read() {
                    Ok(g) => {
                        let v: &T = &*g;
                        if pretty { format!("{:#?}", v) } else { format!("{:?}", v) }
                    }
                    Err(TryLockError::Poisoned(e)) => {
                        let v: &T = &**e.get_ref();
                        if pretty { format!("{:#?}", v) } else { format!("{:?}", v) }
                    }
                    Err(TryLockError::WouldBlock) => crate::String::from("<locked>"),
                };
                if pretty {
                    f.write_str("RwLock {\n")?;
                    f.__pretty_entry(&format!("data: {}", data))?;
                    f.__pretty_entry(&format!("poisoned: {}", poisoned))?;
                    return f.write_str("    ..\n}");
                }
                write!(f, "RwLock {{ data: {}, poisoned: {}, .. }}", data, poisoned)
            }
        }

        /// A read of a `RwLock`, while it lasts.
        pub struct RwLockReadGuard<'a, T> {
            lock: &'a RwLock<T>,
        }

        impl<'a, T> Deref for RwLockReadGuard<'a, T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.lock.data
            }
        }

        impl<'a, T> Drop for RwLockReadGuard<'a, T> {
            fn drop(&mut self) {
                // The last reader wakes a writer.
                if self.lock.state.fetch_sub(1, atomic::Ordering::Release) == 1 {
                    crate::__notify(word_at(&self.lock.state), 4294967295);
                }
            }
        }

        impl<'a, T: super::fmt::Debug> super::fmt::Debug for RwLockReadGuard<'a, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                super::fmt::__debug_as(f, v)
            }
        }

        impl<'a, T: super::fmt::Display> super::fmt::Display for RwLockReadGuard<'a, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                write!(f, "{}", v)
            }
        }

        /// A write of a `RwLock`, while it lasts.
        pub struct RwLockWriteGuard<'a, T> {
            lock: &'a RwLock<T>,
            panicking: bool,
        }

        impl<'a, T> Deref for RwLockWriteGuard<'a, T> {
            type Target = T;
            fn deref(&self) -> &T {
                &self.lock.data
            }
        }

        impl<'a, T> crate::DerefMut for RwLockWriteGuard<'a, T> {
            fn deref_mut(&mut self) -> &mut T {
                let at: usize = crate::__reinterpret::<&T, usize>(&self.lock.data);
                crate::__mut(at)
            }
        }

        impl<'a, T> Drop for RwLockWriteGuard<'a, T> {
            fn drop(&mut self) {
                if !self.panicking && super::thread::panicking() {
                    self.lock.poisoned.store(true, atomic::Ordering::Relaxed);
                }
                self.lock.state.store(0, atomic::Ordering::Release);
                crate::__notify(word_at(&self.lock.state), 4294967295);
            }
        }

        impl<'a, T: super::fmt::Debug> super::fmt::Debug for RwLockWriteGuard<'a, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                super::fmt::__debug_as(f, v)
            }
        }

        impl<'a, T: super::fmt::Display> super::fmt::Display for RwLockWriteGuard<'a, T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let v: &T = &**self;
                write!(f, "{}", v)
            }
        }

        unsafe impl<T: Send> Send for RwLock<T> {}
        unsafe impl<T: Send + Sync> Sync for RwLock<T> {}
        impl<'a, T> !Send for RwLockReadGuard<'a, T> {}
        impl<'a, T> !Send for RwLockWriteGuard<'a, T> {}

        /// Whether a `Condvar`'s wait with a time limit ran out of time.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct WaitTimeoutResult(bool);

        impl WaitTimeoutResult {
            pub fn timed_out(&self) -> bool {
                self.0
            }
        }

        /// Lets threads wait for a change another makes under a `Mutex`
        /// (Rust's `Condvar`): `wait` gives the lock back and waits for a
        /// `notify_one` or `notify_all`, then takes the lock again.
        pub struct Condvar {
            /// Counts notifications: a wait sleeps until it changes.
            seq: atomic::AtomicU32,
            /// How many threads wait: a notification with none asks nothing
            /// of the host.
            waiting: atomic::AtomicU32,
        }

        impl Condvar {
            pub const fn new() -> Condvar {
                Condvar { seq: atomic::AtomicU32::new(0), waiting: atomic::AtomicU32::new(0) }
            }
            /// Gives the lock back, waits to be notified, and takes it again.
            pub fn wait<'a, T>(&self, guard: MutexGuard<'a, T>) -> LockResult<MutexGuard<'a, T>> {
                let seq = self.seq.load(atomic::Ordering::SeqCst);
                self.waiting.fetch_add(1, atomic::Ordering::SeqCst);
                let lock: &'a Mutex<T> = guard.lock;
                crate::drop(guard);
                crate::__wait(word_at(&self.seq), seq, -1);
                self.waiting.fetch_sub(1, atomic::Ordering::SeqCst);
                lock.lock()
            }
            /// Waits while `condition` holds for the value.
            pub fn wait_while<'a, T, F: FnMut(&mut T) -> bool>(&self, guard: MutexGuard<'a, T>, mut condition: F) -> LockResult<MutexGuard<'a, T>> {
                let mut guard = guard;
                loop {
                    if !condition(&mut *guard) {
                        return Ok(guard);
                    }
                    guard = match self.wait(guard) {
                        Ok(g) => g,
                        Err(e) => return Err(e),
                    };
                }
            }
            /// `wait`, for at most `dur`.
            pub fn wait_timeout<'a, T>(&self, guard: MutexGuard<'a, T>, dur: super::time::Duration) -> LockResult<(MutexGuard<'a, T>, WaitTimeoutResult)> {
                let seq = self.seq.load(atomic::Ordering::SeqCst);
                self.waiting.fetch_add(1, atomic::Ordering::SeqCst);
                let lock: &'a Mutex<T> = guard.lock;
                crate::drop(guard);
                let woke = crate::__wait(word_at(&self.seq), seq, nanos(dur));
                self.waiting.fetch_sub(1, atomic::Ordering::SeqCst);
                let timed_out = WaitTimeoutResult(woke == 2);
                match lock.lock() {
                    Ok(g) => Ok((g, timed_out)),
                    Err(e) => Err(PoisonError::new((e.into_inner(), timed_out))),
                }
            }
            /// Wakes one waiting thread.
            pub fn notify_one(&self) {
                self.seq.fetch_add(1, atomic::Ordering::SeqCst);
                if self.waiting.load(atomic::Ordering::SeqCst) > 0 {
                    crate::__notify(word_at(&self.seq), 1);
                }
            }
            /// Wakes every waiting thread.
            pub fn notify_all(&self) {
                self.seq.fetch_add(1, atomic::Ordering::SeqCst);
                if self.waiting.load(atomic::Ordering::SeqCst) > 0 {
                    crate::__notify(word_at(&self.seq), 4294967295);
                }
            }
        }

        impl crate::Default for Condvar {
            fn default() -> Condvar {
                Condvar::new()
            }
        }

        impl super::fmt::Debug for Condvar {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "Condvar {{ .. }}")
            }
        }

        /// Runs a function once (Rust's `Once`): other threads calling
        /// `call_once` meanwhile wait for it to finish.
        pub struct Once {
            /// 0 not run, 1 running, 2 done, 3 poisoned (the function panicked).
            state: atomic::AtomicU32,
        }

        impl Once {
            pub const fn new() -> Once {
                Once { state: atomic::AtomicU32::new(0) }
            }
            /// Calls `f` if no call has yet, and waits for one that's running.
            pub fn call_once<F: FnOnce()>(&self, f: F) {
                loop {
                    match self.state.load(atomic::Ordering::Acquire) {
                        2 => return,
                        3 => panic!("Once instance has previously been poisoned"),
                        0 => {
                            if self.state.compare_exchange(0, 1, atomic::Ordering::Acquire, atomic::Ordering::Relaxed).is_ok() {
                                let ran: Result<(), Box<dyn super::any::Any + Send>> = super::panic::catch_unwind(f);
                                let done = match &ran {
                                    Ok(_) => 2,
                                    Err(_) => 3,
                                };
                                self.state.store(done, atomic::Ordering::Release);
                                crate::__notify(word_at(&self.state), 4294967295);
                                if let Err(payload) = ran {
                                    super::panic::resume_unwind(payload);
                                }
                                return;
                            }
                        }
                        _ => {
                            crate::__wait(word_at(&self.state), 1, -1);
                        }
                    }
                }
            }
            /// Whether a call finished.
            pub fn is_completed(&self) -> bool {
                self.state.load(atomic::Ordering::Acquire) == 2
            }
        }

        impl super::fmt::Debug for Once {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "Once {{ .. }}")
            }
        }

        /// A value set once, by whichever thread comes first (Rust's
        /// `OnceLock`).
        pub struct OnceLock<T> {
            once: Once,
            value: Option<T>,
        }

        impl<T> OnceLock<T> {
            pub const fn new() -> OnceLock<T> {
                OnceLock { once: Once::new(), value: None }
            }
            fn slot(&self) -> &mut Option<T> {
                crate::__mut(crate::__reinterpret::<&Option<T>, usize>(&self.value))
            }
            /// The value, if it's set.
            pub fn get(&self) -> Option<&T> {
                if self.once.is_completed() { self.value.as_ref() } else { None }
            }
            /// The value, to change, if it's set.
            pub fn get_mut(&mut self) -> Option<&mut T> {
                if self.once.is_completed() { self.value.as_mut() } else { None }
            }
            /// Sets the value, if it isn't set; else gives `value` back.
            pub fn set(&self, value: T) -> Result<(), T> {
                let mut given = Some(value);
                let mut slot = self.slot();
                self.once.call_once(|| *slot = given.take());
                match given {
                    Some(v) => Err(v),
                    None => Ok(()),
                }
            }
            /// The value, set first by `f` if it isn't.
            pub fn get_or_init<F: FnOnce() -> T>(&self, f: F) -> &T {
                let mut slot = self.slot();
                self.once.call_once(|| *slot = Some(f()));
                self.value.as_ref().expect("a OnceLock's value, once set")
            }
            /// The value, if it's set.
            pub fn into_inner(self) -> Option<T> {
                let at: usize = crate::__reinterpret::<&Option<T>, usize>(&self.value);
                let value: Option<T> = crate::__read(at);
                crate::__forget(self);
                value
            }
            /// Takes the value out, leaving it unset.
            pub fn take(&mut self) -> Option<T> {
                let value = self.value.take();
                self.once = Once::new();
                value
            }
        }

        impl<T> crate::Default for OnceLock<T> {
            fn default() -> OnceLock<T> {
                OnceLock::new()
            }
        }

        impl<T: super::fmt::Debug> super::fmt::Debug for OnceLock<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match self.get() {
                    Some(v) => write!(f, "OnceLock({:?})", v),
                    None => write!(f, "OnceLock(<uninit>)"),
                }
            }
        }

        unsafe impl<T: Send> Send for OnceLock<T> {}
        unsafe impl<T: Send + Sync> Sync for OnceLock<T> {}

        /// A value made by its function the first time it's used, by
        /// whichever thread comes first (Rust's `LazyLock`): the usual
        /// `static`'s that needs a function to make.
        pub struct LazyLock<T, F = fn() -> T> {
            once: Once,
            state: super::cell::UnsafeCell<super::cell::LazyState<T, F>>,
        }

        impl<T, F: FnOnce() -> T> LazyLock<T, F> {
            pub const fn new(f: F) -> LazyLock<T, F> {
                LazyLock {
                    once: Once::new(),
                    state: super::cell::UnsafeCell::new(super::cell::LazyState::Uninit(f)),
                }
            }
            /// The value, made first if it isn't.
            pub fn force(this: &LazyLock<T, F>) -> &T {
                if this.once.state.load(atomic::Ordering::Acquire) == 3 {
                    panic!("LazyLock instance has previously been poisoned");
                }
                let state = this.state.__slot();
                this.once.call_once(|| {
                    match crate::std::mem::replace(state, super::cell::LazyState::Poisoned) {
                        super::cell::LazyState::Uninit(f) => {
                            let value = f();
                            *state = super::cell::LazyState::Init(value);
                        }
                        _ => panic!("LazyLock instance has previously been poisoned"),
                    }
                });
                LazyLock::get(this).unwrap()
            }
            /// The value, to change, made first if it isn't.
            pub fn force_mut(this: &mut LazyLock<T, F>) -> &mut T {
                LazyLock::force(this);
                LazyLock::get_mut(this).unwrap()
            }
            /// The value, if it's made.
            pub fn get(this: &LazyLock<T, F>) -> Option<&T> {
                if !this.once.is_completed() {
                    return None;
                }
                match &*this.state.__slot() {
                    super::cell::LazyState::Init(v) => Some(v),
                    _ => None,
                }
            }
            /// The value, to change, if it's made.
            pub fn get_mut(this: &mut LazyLock<T, F>) -> Option<&mut T> {
                match this.state.get_mut() {
                    super::cell::LazyState::Init(v) => Some(v),
                    _ => None,
                }
            }
        }

        impl<T, F: FnOnce() -> T> Deref for LazyLock<T, F> {
            type Target = T;
            fn deref(&self) -> &T {
                LazyLock::force(self)
            }
        }

        impl<T, F: FnOnce() -> T> crate::DerefMut for LazyLock<T, F> {
            fn deref_mut(&mut self) -> &mut T {
                LazyLock::force_mut(self)
            }
        }

        impl<T: crate::Default> crate::Default for LazyLock<T> {
            fn default() -> LazyLock<T> {
                LazyLock::new(T::default)
            }
        }

        impl<T: super::fmt::Debug, F> super::fmt::Debug for LazyLock<T, F> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let made = if self.once.is_completed() {
                    match &*self.state.__slot() {
                        super::cell::LazyState::Init(v) => Some(v),
                        _ => None,
                    }
                } else {
                    None
                };
                match made {
                    Some(v) => write!(f, "LazyLock({:?})", v),
                    None => write!(f, "LazyLock(<uninit>)"),
                }
            }
        }

        unsafe impl<T: Sync + Send, F: Send> Sync for LazyLock<T, F> {}

        /// Lets a set number of threads wait for each other (Rust's
        /// `Barrier`): each `wait` returns once that many have called it.
        pub struct Barrier {
            /// How many are waiting, and how many rounds there have been.
            state: Mutex<(usize, usize)>,
            all_here: Condvar,
            count: usize,
        }

        /// Whether this thread's `wait` was the round's leader (the last).
        #[derive(Debug)]
        pub struct BarrierWaitResult(bool);

        impl BarrierWaitResult {
            pub fn is_leader(&self) -> bool {
                self.0
            }
        }

        impl Barrier {
            pub fn new(n: usize) -> Barrier {
                Barrier { state: Mutex::new((0, 0)), all_here: Condvar::new(), count: n }
            }
            /// Waits for the others; one of them is the leader.
            pub fn wait(&self) -> BarrierWaitResult {
                let mut state = self.state.lock().unwrap();
                let round = state.1;
                state.0 += 1;
                if state.0 < self.count {
                    while round == state.1 {
                        state = self.all_here.wait(state).unwrap();
                    }
                    BarrierWaitResult(false)
                } else {
                    state.0 = 0;
                    state.1 += 1;
                    self.all_here.notify_all();
                    BarrierWaitResult(true)
                }
            }
        }

        impl super::fmt::Debug for Barrier {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "Barrier {{ .. }}")
            }
        }

        /// Channels between threads (Rust's `std::sync::mpsc`): any number
        /// of senders, one receiver; a value sent is received once, in the
        /// order sent.
        pub mod mpsc {
            use super::{Arc, Condvar, Mutex};
            use crate::std::collections::VecDeque;

            /// What a channel's ends share.
            struct State<T> {
                queue: VecDeque<T>,
                senders: usize,
                receiving: bool,
                /// A `sync_channel`'s bound.
                bound: Option<usize>,
            }

            struct Chan<T> {
                state: Mutex<State<T>>,
                /// Waited on by the receiver while it's empty.
                filled: Condvar,
                /// Waited on by senders while it's full.
                emptied: Condvar,
            }

            fn chan<T>(bound: Option<usize>) -> Arc<Chan<T>> {
                Arc::new(Chan {
                    state: Mutex::new(State { queue: VecDeque::new(), senders: 1, receiving: true, bound: bound }),
                    filled: Condvar::new(),
                    emptied: Condvar::new(),
                })
            }

            /// A channel without a bound: `send` never waits.
            pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
                let c = chan::<T>(None);
                (Sender { chan: Arc::clone(&c) }, Receiver { chan: c })
            }

            /// A channel that holds at most `bound` values: `send` waits
            /// while it's full. (A bound of 0 holds one, where Rust's hands
            /// each value over directly.)
            pub fn sync_channel<T>(bound: usize) -> (SyncSender<T>, Receiver<T>) {
                let c = chan::<T>(Some(if bound == 0 { 1 } else { bound }));
                (SyncSender { chan: Arc::clone(&c) }, Receiver { chan: c })
            }

            /// The value of a `send` the receiver is gone for.
            pub struct SendError<T>(pub T);

            impl<T> crate::std::fmt::Debug for SendError<T> {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    write!(f, "SendError {{ .. }}")
                }
            }
            impl<T> crate::std::fmt::Display for SendError<T> {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    write!(f, "sending on a closed channel")
                }
            }
            impl<T> crate::std::error::Error for SendError<T> {}

            /// Why `try_send` didn't send: with the value.
            pub enum TrySendError<T> {
                Full(T),
                Disconnected(T),
            }

            impl<T> crate::std::fmt::Debug for TrySendError<T> {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    match self {
                        TrySendError::Full(_) => write!(f, "Full(..)"),
                        TrySendError::Disconnected(_) => write!(f, "Disconnected(..)"),
                    }
                }
            }
            impl<T> crate::std::fmt::Display for TrySendError<T> {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    match self {
                        TrySendError::Full(_) => write!(f, "sending on a full channel"),
                        TrySendError::Disconnected(_) => write!(f, "sending on a closed channel"),
                    }
                }
            }
            impl<T> crate::std::error::Error for TrySendError<T> {}

            /// `recv` on a channel whose senders are all gone.
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct RecvError;

            impl crate::std::fmt::Display for RecvError {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    write!(f, "receiving on a closed channel")
                }
            }
            impl crate::std::error::Error for RecvError {}

            /// Why `try_recv` gave nothing.
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub enum TryRecvError {
                Empty,
                Disconnected,
            }

            impl crate::std::fmt::Display for TryRecvError {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    match self {
                        TryRecvError::Empty => write!(f, "receiving on an empty channel"),
                        TryRecvError::Disconnected => write!(f, "receiving on an empty and disconnected channel"),
                    }
                }
            }
            impl crate::std::error::Error for TryRecvError {}

            /// Why `recv_timeout` gave nothing.
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub enum RecvTimeoutError {
                Timeout,
                Disconnected,
            }

            impl crate::std::fmt::Display for RecvTimeoutError {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    match self {
                        RecvTimeoutError::Timeout => write!(f, "timed out waiting on channel"),
                        RecvTimeoutError::Disconnected => write!(f, "channel is empty and sending half is closed"),
                    }
                }
            }
            impl crate::std::error::Error for RecvTimeoutError {}

            /// Puts `value` in, waiting while a bounded channel is full
            /// (if `wait`): `Err` with it back if it can't.
            fn put<T>(chan: &Chan<T>, value: T, wait: bool) -> Result<(), TrySendError<T>> {
                let mut state = chan.state.lock().unwrap();
                loop {
                    if !state.receiving {
                        return Err(TrySendError::Disconnected(value));
                    }
                    let full = match state.bound {
                        Some(b) => state.queue.len() >= b,
                        None => false,
                    };
                    if !full {
                        break;
                    }
                    if !wait {
                        return Err(TrySendError::Full(value));
                    }
                    state = chan.emptied.wait(state).unwrap();
                }
                state.queue.push_back(value);
                crate::drop(state);
                chan.filled.notify_one();
                Ok(())
            }

            /// Sends values to the channel's `Receiver`; clones send too.
            pub struct Sender<T> {
                chan: Arc<Chan<T>>,
            }

            impl<T> Sender<T> {
                /// Sends `value`; `Err` with it back if the receiver is gone.
                pub fn send(&self, value: T) -> Result<(), SendError<T>> {
                    match put(&self.chan, value, false) {
                        Ok(()) => Ok(()),
                        Err(TrySendError::Disconnected(v)) => Err(SendError(v)),
                        Err(TrySendError::Full(v)) => Err(SendError(v)),
                    }
                }
            }

            impl<T> Clone for Sender<T> {
                fn clone(&self) -> Sender<T> {
                    self.chan.state.lock().unwrap().senders += 1;
                    Sender { chan: Arc::clone(&self.chan) }
                }
            }

            /// The last sender gone wakes the receiver, which then sees
            /// the channel closed.
            fn sender_gone<T>(chan: &Chan<T>) {
                let mut state = chan.state.lock().unwrap();
                state.senders -= 1;
                let last = state.senders == 0;
                crate::drop(state);
                if last {
                    chan.filled.notify_all();
                }
            }

            impl<T> Drop for Sender<T> {
                fn drop(&mut self) {
                    sender_gone(&self.chan);
                }
            }

            impl<T> crate::std::fmt::Debug for Sender<T> {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    write!(f, "Sender {{ .. }}")
                }
            }

            /// Sends to a `sync_channel`, waiting while it's full.
            pub struct SyncSender<T> {
                chan: Arc<Chan<T>>,
            }

            impl<T> SyncSender<T> {
                /// Sends `value`, waiting for room; `Err` with it back if
                /// the receiver is gone.
                pub fn send(&self, value: T) -> Result<(), SendError<T>> {
                    match put(&self.chan, value, true) {
                        Ok(()) => Ok(()),
                        Err(TrySendError::Disconnected(v)) => Err(SendError(v)),
                        Err(TrySendError::Full(v)) => Err(SendError(v)),
                    }
                }
                /// Sends `value` if there's room now.
                pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
                    put(&self.chan, value, false)
                }
            }

            impl<T> Clone for SyncSender<T> {
                fn clone(&self) -> SyncSender<T> {
                    self.chan.state.lock().unwrap().senders += 1;
                    SyncSender { chan: Arc::clone(&self.chan) }
                }
            }

            impl<T> Drop for SyncSender<T> {
                fn drop(&mut self) {
                    sender_gone(&self.chan);
                }
            }

            impl<T> crate::std::fmt::Debug for SyncSender<T> {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    write!(f, "SyncSender {{ .. }}")
                }
            }

            /// Receives what the channel's senders send.
            pub struct Receiver<T> {
                chan: Arc<Chan<T>>,
            }

            impl<T> Receiver<T> {
                /// Waits for a value; `Err` once it's empty and every sender
                /// is gone.
                pub fn recv(&self) -> Result<T, RecvError> {
                    let mut state = self.chan.state.lock().unwrap();
                    loop {
                        if let Some(v) = state.queue.pop_front() {
                            crate::drop(state);
                            self.chan.emptied.notify_one();
                            return Ok(v);
                        }
                        if state.senders == 0 {
                            return Err(RecvError);
                        }
                        state = self.chan.filled.wait(state).unwrap();
                    }
                }
                /// A value if there's one now.
                pub fn try_recv(&self) -> Result<T, TryRecvError> {
                    let mut state = self.chan.state.lock().unwrap();
                    if let Some(v) = state.queue.pop_front() {
                        crate::drop(state);
                        self.chan.emptied.notify_one();
                        return Ok(v);
                    }
                    if state.senders == 0 { Err(TryRecvError::Disconnected) } else { Err(TryRecvError::Empty) }
                }
                /// `recv`, waiting at most `timeout` for each wake.
                pub fn recv_timeout(&self, timeout: crate::std::time::Duration) -> Result<T, RecvTimeoutError> {
                    let mut state = self.chan.state.lock().unwrap();
                    loop {
                        if let Some(v) = state.queue.pop_front() {
                            crate::drop(state);
                            self.chan.emptied.notify_one();
                            return Ok(v);
                        }
                        if state.senders == 0 {
                            return Err(RecvTimeoutError::Disconnected);
                        }
                        let (s, waited) = self.chan.filled.wait_timeout(state, timeout).unwrap();
                        state = s;
                        if waited.timed_out() && state.queue.is_empty() && state.senders > 0 {
                            return Err(RecvTimeoutError::Timeout);
                        }
                    }
                }
                /// Values as they come, until every sender is gone.
                pub fn iter(&self) -> Iter<T> {
                    Iter { rx: self }
                }
                /// The values there now.
                pub fn try_iter(&self) -> TryIter<T> {
                    TryIter { rx: self }
                }
            }

            impl<T> Drop for Receiver<T> {
                fn drop(&mut self) {
                    self.chan.state.lock().unwrap().receiving = false;
                    self.chan.emptied.notify_all();
                }
            }

            impl<T> crate::std::fmt::Debug for Receiver<T> {
                fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
                    write!(f, "Receiver {{ .. }}")
                }
            }

            /// `Receiver::iter`.
            pub struct Iter<'a, T> {
                rx: &'a Receiver<T>,
            }

            impl<'a, T> Iterator for Iter<'a, T> {
                type Item = T;
                fn next(&mut self) -> Option<T> {
                    self.rx.recv().ok()
                }
            }

            /// `Receiver::try_iter`.
            pub struct TryIter<'a, T> {
                rx: &'a Receiver<T>,
            }

            impl<'a, T> Iterator for TryIter<'a, T> {
                type Item = T;
                fn next(&mut self) -> Option<T> {
                    self.rx.try_recv().ok()
                }
            }

            /// A `Receiver` as an iterator, until every sender is gone.
            pub struct IntoIter<T> {
                rx: Receiver<T>,
            }

            impl<T> Iterator for IntoIter<T> {
                type Item = T;
                fn next(&mut self) -> Option<T> {
                    self.rx.recv().ok()
                }
            }

            impl<T> IntoIterator for Receiver<T> {
                type Item = T;
                type IntoIter = IntoIter<T>;
                fn into_iter(self) -> IntoIter<T> {
                    IntoIter { rx: self }
                }
            }

            impl<'a, T> IntoIterator for &'a Receiver<T> {
                type Item = T;
                type IntoIter = Iter<'a, T>;
                fn into_iter(self) -> Iter<'a, T> {
                    self.iter()
                }
            }

            unsafe impl<T: Send> Send for Sender<T> {}
            unsafe impl<T: Send> Sync for Sender<T> {}
            unsafe impl<T: Send> Send for SyncSender<T> {}
            unsafe impl<T: Send> Sync for SyncSender<T> {}
            unsafe impl<T: Send> Send for Receiver<T> {}
            impl<T> !Sync for Receiver<T> {}
        }

        unsafe impl<T: ?Sized + Send + Sync> Send for Arc<T> {}
        unsafe impl<T: ?Sized + Send + Sync> Sync for Arc<T> {}
        unsafe impl<T: Send + Sync> Send for Weak<T> {}
        unsafe impl<T: Send + Sync> Sync for Weak<T> {}

        /// Values threads share and change through `&self`, each operation
        /// at once (Rust's `std::sync::atomic`).
        pub mod atomic {
            pub use crate::sync_atomic::{
                compiler_fence, fence, AtomicBool, AtomicI16, AtomicI32, AtomicI64, AtomicI8,
                AtomicIsize, AtomicU16, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering,
            };
        }
    }

    /// Files and directories (WASI; programs only), in the directories the
    /// program's `fs` grant maps in.
    pub mod fs {
        use super::io::{self, BufRead, Error, ErrorKind, Read, Write};

        use super::path::{Path, PathBuf};
        use crate::AsRef;

        /// `path`'s text.
        fn text<P: AsRef<Path>>(path: &P) -> &str {
            path.as_ref().__text()
        }

        /// What `fs::write` takes: text or bytes.
        pub trait FsBytes {
            fn fs_bytes(&self) -> &[u8];
        }

        impl<'a> FsBytes for &'a str {
            fn fs_bytes(&self) -> &[u8] {
                self.as_bytes()
            }
        }

        impl FsBytes for crate::String {
            fn fs_bytes(&self) -> &[u8] {
                self.as_bytes()
            }
        }

        impl<'a> FsBytes for &'a crate::String {
            fn fs_bytes(&self) -> &[u8] {
                self.as_bytes()
            }
        }

        impl<'a> FsBytes for &'a [u8] {
            fn fs_bytes(&self) -> &[u8] {
                *self
            }
        }

        impl FsBytes for crate::Vec<u8> {
            fn fs_bytes(&self) -> &[u8] {
                self.as_slice()
            }
        }

        impl<'a> FsBytes for &'a crate::Vec<u8> {
            fn fs_bytes(&self) -> &[u8] {
                self.as_slice()
            }
        }

        /// `path` without `./` and with no trailing `/`.
        fn clean(path: &str) -> &str {
            let mut p = path;
            while let Some(rest) = p.strip_prefix("./") {
                p = rest;
            }
            while p.len() > 1 {
                match p.strip_suffix('/') {
                    Some(rest) => p = rest,
                    None => break,
                }
            }
            p
        }

        /// The directories mapped in: each one's handle and name.
        fn preopens() -> crate::Vec<(i32, crate::String)> {
            let mut out = crate::Vec::new();
            let mut fd = 3;
            loop {
                let stat = crate::__alloc(8, 4);
                let errno = crate::__wasi_fd_prestat_get(fd, stat);
                let len: u32 = crate::__read(stat + 4);
                crate::__free(stat, 8, 4);
                if errno != 0 {
                    return out;
                }
                let buf = crate::__alloc(len as usize + 1, 1);
                crate::__wasi_fd_prestat_dir_name(fd, buf, len as usize);
                let name = crate::String::from(clean(crate::__str_from(buf, len as usize)));
                crate::__free(buf, len as usize + 1, 1);
                out.push((fd, name));
                fd += 1;
            }
        }

        /// The mapped directory `path` is in, and the rest of it.
        fn resolve(path: &str) -> io::Result<(i32, crate::String)> {
            let path = clean(path);
            let mut best: Option<(i32, crate::String, usize)> = None;
            for (fd, name) in preopens() {
                let rest = if name == "." {
                    Some(path)
                } else if path == name.as_str() {
                    Some(".")
                } else {
                    match path.strip_prefix(name.as_str()) {
                        Some(after) => after.strip_prefix('/'),
                        None => None,
                    }
                };
                if let Some(rest) = rest {
                    let longer = match &best {
                        Some((_, _, n)) => name.len() > *n,
                        None => true,
                    };
                    if longer {
                        best = Some((fd, crate::String::from(rest), name.len()));
                    }
                }
            }
            match best {
                Some((fd, rest, _)) => Ok((fd, rest)),
                None => Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "permission denied: outside the directories the program may use (grant one with `fs` in `[sandbox]`, or `oxeon run --fs-read` or `--fs-write`)",
                )),
            }
        }

        /// An error number as an `io::Error`, or `()`.
        fn check(errno: i32) -> io::Result<()> {
            if errno == 0 {
                Ok(())
            } else {
                Err(io::wasi_error(errno))
            }
        }

        /// How to open a file (Rust's `OpenOptions`).
        #[derive(Clone, Debug)]
        pub struct OpenOptions {
            read: bool,
            write: bool,
            append: bool,
            truncate: bool,
            create: bool,
            create_new: bool,
        }

        impl OpenOptions {
            pub fn new() -> OpenOptions {
                OpenOptions { read: false, write: false, append: false, truncate: false, create: false, create_new: false }
            }
            pub fn read(&mut self, read: bool) -> &mut OpenOptions {
                self.read = read;
                self
            }
            pub fn write(&mut self, write: bool) -> &mut OpenOptions {
                self.write = write;
                self
            }
            pub fn append(&mut self, append: bool) -> &mut OpenOptions {
                self.append = append;
                self
            }
            pub fn truncate(&mut self, truncate: bool) -> &mut OpenOptions {
                self.truncate = truncate;
                self
            }
            pub fn create(&mut self, create: bool) -> &mut OpenOptions {
                self.create = create;
                self
            }
            pub fn create_new(&mut self, create_new: bool) -> &mut OpenOptions {
                self.create_new = create_new;
                self
            }
            /// Opens `path` as these options say.
            pub fn open<P: AsRef<Path>>(&self, path: P) -> io::Result<File> {
                let (dir, rest) = resolve(text(&path))?;
                let mut oflags: u32 = 0;
                if self.create || self.create_new {
                    oflags |= 1;
                }
                if self.create_new {
                    oflags |= 4;
                }
                if self.truncate {
                    oflags |= 8;
                }
                let mut rights: u64 = 0;
                if self.read {
                    rights |= 2;
                }
                if self.write || self.append {
                    rights |= 64;
                }
                let fdflags: u32 = if self.append { 1 } else { 0 };
                let out = crate::__alloc(4, 4);
                let errno = crate::__wasi_path_open(
                    dir,
                    1,
                    crate::__str_ptr(rest.as_str()),
                    rest.len(),
                    oflags,
                    rights,
                    rights,
                    fdflags,
                    out,
                );
                let fd: i32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(File { fd: fd })
            }
        }

        /// An open file (Rust's `File`): closed when it's dropped.
        pub struct File {
            fd: i32,
        }

        impl File {
            /// Opens `path` to read.
            pub fn open<P: AsRef<Path>>(path: P) -> io::Result<File> {
                OpenOptions::new().read(true).open(path)
            }
            /// Creates `path` (or empties it) to write.
            pub fn create<P: AsRef<Path>>(path: P) -> io::Result<File> {
                OpenOptions::new().write(true).create(true).truncate(true).open(path)
            }
            /// `OpenOptions::new()`.
            pub fn options() -> OpenOptions {
                OpenOptions::new()
            }
        }

        impl Read for File {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                io::__fd_read(self.fd, buf)
            }
        }

        impl BufRead for File {}

        impl Write for File {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                io::__fd_write(self.fd, buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl crate::Drop for File {
            fn drop(&mut self) {
                crate::__wasi_fd_close(self.fd);
            }
        }

        /// The whole file, as text.
        pub fn read_to_string<P: AsRef<Path>>(path: P) -> io::Result<crate::String> {
            let mut s = crate::String::new();
            File::open(path)?.read_to_string(&mut s)?;
            Ok(s)
        }

        /// The whole file, as bytes.
        pub fn read<P: AsRef<Path>>(path: P) -> io::Result<crate::Vec<u8>> {
            let mut v = crate::Vec::new();
            File::open(path)?.read_to_end(&mut v)?;
            Ok(v)
        }

        /// Writes `contents` (text or bytes) to `path`, creating it or
        /// replacing what it held.
        pub fn write<P: AsRef<Path>, C: FsBytes>(path: P, contents: C) -> io::Result<()> {
            File::create(path)?.write_all(contents.fs_bytes())
        }

        /// Makes the directory `path`.
        pub fn create_dir<P: AsRef<Path>>(path: P) -> io::Result<()> {
            let (dir, rest) = resolve(text(&path))?;
            check(crate::__wasi_path_create_directory(dir, crate::__str_ptr(rest.as_str()), rest.len()))
        }

        /// Makes the directory `path`, and those it's in that aren't there.
        pub fn create_dir_all<P: AsRef<Path>>(path: P) -> io::Result<()> {
            let (dir, rest) = resolve(text(&path))?;
            let mut made = crate::String::new();
            for part in rest.split('/') {
                if part.is_empty() || part == "." {
                    continue;
                }
                if !made.is_empty() {
                    made.push('/');
                }
                made.push_str(part);
                let errno = crate::__wasi_path_create_directory(dir, crate::__str_ptr(made.as_str()), made.len());
                // (20: it's there already.)
                if errno != 0 && errno != 20 {
                    return Err(io::wasi_error(errno));
                }
            }
            Ok(())
        }

        /// Removes the file `path`.
        pub fn remove_file<P: AsRef<Path>>(path: P) -> io::Result<()> {
            let (dir, rest) = resolve(text(&path))?;
            check(crate::__wasi_path_unlink_file(dir, crate::__str_ptr(rest.as_str()), rest.len()))
        }

        /// Removes the empty directory `path`.
        pub fn remove_dir<P: AsRef<Path>>(path: P) -> io::Result<()> {
            let (dir, rest) = resolve(text(&path))?;
            check(crate::__wasi_path_remove_directory(dir, crate::__str_ptr(rest.as_str()), rest.len()))
        }

        /// Moves `from` to `to`.
        pub fn rename<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> io::Result<()> {
            let (a, from) = resolve(text(&from))?;
            let (b, to) = resolve(text(&to))?;
            check(crate::__wasi_path_rename(
                a,
                crate::__str_ptr(from.as_str()),
                from.len(),
                b,
                crate::__str_ptr(to.as_str()),
                to.len(),
            ))
        }

        /// What a file is (Rust's `Metadata`).
        #[derive(Clone, Debug)]
        pub struct Metadata {
            kind: u8,
            size: u64,
        }

        impl Metadata {
            pub fn is_file(&self) -> bool {
                self.kind == 4
            }
            pub fn is_dir(&self) -> bool {
                self.kind == 3
            }
            pub fn len(&self) -> u64 {
                self.size
            }
        }

        /// What `path` is: a file or a directory, and its size.
        pub fn metadata<P: AsRef<Path>>(path: P) -> io::Result<Metadata> {
            let (dir, rest) = resolve(text(&path))?;
            let stat = crate::__alloc(64, 8);
            let errno = crate::__wasi_path_filestat_get(dir, 1, crate::__str_ptr(rest.as_str()), rest.len(), stat);
            let kind: u8 = crate::__read(stat + 16);
            let size: u64 = crate::__read(stat + 32);
            crate::__free(stat, 64, 8);
            check(errno)?;
            Ok(Metadata { kind: kind, size: size })
        }

        /// Whether `path` is there (`Ok(false)` if it isn't).
        pub fn exists<P: AsRef<Path>>(path: P) -> io::Result<bool> {
            match metadata(path) {
                Ok(_) => Ok(true),
                Err(e) => {
                    if e.kind() == ErrorKind::NotFound {
                        Ok(false)
                    } else {
                        Err(e)
                    }
                }
            }
        }

        /// What kind of thing a directory entry is (Rust's `FileType`).
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub struct FileType {
            kind: u8,
        }

        impl FileType {
            pub fn is_dir(&self) -> bool {
                self.kind == 3
            }
            pub fn is_file(&self) -> bool {
                self.kind == 4
            }
            pub fn is_symlink(&self) -> bool {
                self.kind == 7
            }
        }

        impl Metadata {
            /// What kind of thing it is.
            pub fn file_type(&self) -> FileType {
                FileType { kind: self.kind }
            }
        }

        /// One entry of a directory (Rust's `DirEntry`).
        #[derive(Debug)]
        pub struct DirEntry {
            path: PathBuf,
            name: crate::String,
            kind: u8,
        }

        impl DirEntry {
            /// The directory's path joined with the entry's name.
            pub fn path(&self) -> PathBuf {
                self.path.clone()
            }
            /// The entry's name, without the directory.
            pub fn file_name(&self) -> super::ffi::OsString {
                super::ffi::OsString::from(self.name.clone())
            }
            pub fn file_type(&self) -> io::Result<FileType> {
                Ok(FileType { kind: self.kind })
            }
            pub fn metadata(&self) -> io::Result<Metadata> {
                metadata(&self.path)
            }
        }

        /// A directory's entries (Rust's `ReadDir`), in the order the system
        /// gives them, without `.` and `..`.
        #[derive(Debug)]
        pub struct ReadDir {
            entries: crate::iter::IntoIter<DirEntry>,
        }

        impl crate::Iterator for ReadDir {
            type Item = io::Result<DirEntry>;
            fn next(&mut self) -> Option<io::Result<DirEntry>> {
                self.entries.next().map(Ok)
            }
        }

        /// The entries of the directory `path`.
        pub fn read_dir<P: AsRef<Path>>(path: P) -> io::Result<ReadDir> {
            let dir_path = path.as_ref().to_path_buf();
            let (dir, rest) = resolve(text(&path))?;
            let out = crate::__alloc(4, 4);
            // O_DIRECTORY; rights: fd_readdir and fd_filestat_get.
            let errno = crate::__wasi_path_open(
                dir,
                1,
                crate::__str_ptr(rest.as_str()),
                rest.len(),
                2,
                (1 << 14) | (1 << 21),
                0,
                0,
                out,
            );
            let fd: i32 = crate::__read(out);
            crate::__free(out, 4, 4);
            check(errno)?;
            let mut entries = crate::Vec::new();
            let mut cookie: u64 = 0;
            let mut size: usize = 4096;
            loop {
                let buf = crate::__alloc(size, 8);
                let used_at = crate::__alloc(4, 4);
                let errno = crate::__wasi_fd_readdir(fd, buf, size, cookie, used_at);
                let used: u32 = crate::__read(used_at);
                crate::__free(used_at, 4, 4);
                if errno != 0 {
                    crate::__free(buf, size, 8);
                    crate::__wasi_fd_close(fd);
                    return Err(io::wasi_error(errno));
                }
                let used = used as usize;
                // Each entry: its next cookie, inode, name length and kind
                // (24 bytes), then its name.
                let mut at = 0;
                let mut whole = 0;
                while at + 24 <= used {
                    let next: u64 = crate::__read(buf + at);
                    let len: u32 = crate::__read(buf + at + 16);
                    let kind: u8 = crate::__read(buf + at + 20);
                    let end = at + 24 + len as usize;
                    if end > used {
                        break;
                    }
                    let name = crate::__str_from(buf + at + 24, len as usize);
                    if name != "." && name != ".." {
                        entries.push(DirEntry {
                            path: dir_path.join(name),
                            name: crate::String::from(name),
                            kind: kind,
                        });
                    }
                    cookie = next;
                    whole += 1;
                    at = end;
                }
                crate::__free(buf, size, 8);
                if used < size {
                    break;
                }
                // A full buffer: more to read, from the last whole entry
                // (and a bigger buffer if not even one fit).
                if whole == 0 {
                    size *= 2;
                }
            }
            crate::__wasi_fd_close(fd);
            Ok(ReadDir { entries: entries.into_iter() })
        }
    }

    /// Text the operating system uses for names (Rust's `OsStr` and
    /// `OsString`). Under WASI it's always UTF-8, so these wrap `str` and
    /// `String`.
    pub mod ffi {
        use crate::AsRef;

        /// Borrowed text the operating system uses (Rust's `OsStr`).
        pub struct OsStr {
            inner: str,
        }

        impl OsStr {
            pub fn new<S: AsRef<OsStr> + ?Sized>(s: &S) -> &OsStr {
                s.as_ref()
            }
            /// `s` as an `OsStr`.
            pub fn __from_str(s: &str) -> &OsStr {
                crate::__reinterpret::<&str, &OsStr>(s)
            }
            /// Its text: always `Some` under WASI.
            pub fn to_str(&self) -> Option<&str> {
                Some(&self.inner)
            }
            /// Its text, as a `String` (Rust gives a `Cow<str>`, whose
            /// `to_string()` and `into_owned()` this has too). Always all of
            /// it under WASI, where names are UTF-8.
            pub fn to_string_lossy(&self) -> crate::String {
                crate::String::from(&self.inner)
            }
            pub fn to_os_string(&self) -> OsString {
                OsString { inner: crate::String::from(&self.inner) }
            }
            pub fn len(&self) -> usize {
                self.inner.len()
            }
            pub fn is_empty(&self) -> bool {
                self.inner.is_empty()
            }
            pub fn __text(&self) -> &str {
                &self.inner
            }
        }

        impl AsRef<OsStr> for OsStr {
            fn as_ref(&self) -> &OsStr {
                self
            }
        }

        impl AsRef<OsStr> for str {
            fn as_ref(&self) -> &OsStr {
                OsStr::__from_str(self)
            }
        }

        impl AsRef<OsStr> for crate::String {
            fn as_ref(&self) -> &OsStr {
                OsStr::__from_str(self.as_str())
            }
        }

        impl PartialEq for OsStr {
            fn eq(&self, other: &OsStr) -> bool {
                self.__text() == other.__text()
            }
        }

        impl PartialEq<str> for OsStr {
            fn eq(&self, other: &str) -> bool {
                self.__text() == other
            }
        }

        impl super::fmt::Debug for OsStr {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{:?}", self.__text())
            }
        }

        /// Owned text the operating system uses (Rust's `OsString`).
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct OsString {
            inner: crate::String,
        }

        impl OsString {
            pub fn new() -> OsString {
                OsString { inner: crate::String::new() }
            }
            /// Its text, as a `String`: always `Ok` under WASI.
            pub fn into_string(self) -> Result<crate::String, OsString> {
                Ok(self.inner)
            }
            pub fn as_os_str(&self) -> &OsStr {
                OsStr::__from_str(self.inner.as_str())
            }
            pub fn push<S: AsRef<OsStr>>(&mut self, s: S) {
                self.inner.push_str(s.as_ref().__text());
            }
        }

        impl crate::Deref for OsString {
            type Target = OsStr;
            fn deref(&self) -> &OsStr {
                self.as_os_str()
            }
        }

        impl AsRef<OsStr> for OsString {
            fn as_ref(&self) -> &OsStr {
                self.as_os_str()
            }
        }

        impl crate::From<crate::String> for OsString {
            fn from(s: crate::String) -> OsString {
                OsString { inner: s }
            }
        }

        impl<'a> crate::From<&'a str> for OsString {
            fn from(s: &'a str) -> OsString {
                OsString { inner: crate::String::from(s) }
            }
        }

        impl PartialEq<str> for OsString {
            fn eq(&self, other: &str) -> bool {
                self.inner.as_str() == other
            }
        }

        impl PartialEq<OsStr> for str {
            fn eq(&self, other: &OsStr) -> bool {
                self == other.__text()
            }
        }

        impl PartialEq<OsString> for str {
            fn eq(&self, other: &OsString) -> bool {
                self == other.inner.as_str()
            }
        }

        impl super::fmt::Debug for OsString {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{:?}", self.inner)
            }
        }
    }

    /// Paths of files and directories (Rust's `std::path`), with `/`
    /// between their parts, as on Unix and in WASI.
    pub mod path {
        use super::ffi::{OsStr, OsString};
        use crate::AsRef;

        /// A borrowed path (Rust's `Path`): `Path::new("data/notes.txt")`.
        pub struct Path {
            inner: str,
        }

        /// `s` without the `/` and `/.` it ends with (`a/b/.` is `a/b`), but
        /// not the root.
        fn trimmed(s: &str) -> &str {
            let mut s = s;
            loop {
                if s.len() > 1 && s.ends_with('/') {
                    s = &s[..s.len() - 1];
                } else if s.ends_with("/.") {
                    s = &s[..s.len() - 2];
                    if s.is_empty() {
                        return "/";
                    }
                } else {
                    return s;
                }
            }
        }

        /// The parts of `s` that `starts_with` compares: the root, and each
        /// name, without `.` after the first.
        fn parts(s: &str) -> crate::Vec<&str> {
            let mut out = crate::Vec::new();
            if s.starts_with('/') {
                out.push("/");
            } else if s == "." || s.starts_with("./") {
                out.push(".");
            }
            for p in s.split('/') {
                if !p.is_empty() && p != "." {
                    out.push(p);
                }
            }
            out
        }

        /// Whether `theirs` are `mine`'s parts from `at` on.
        fn same_parts(mine: &[&str], at: usize, theirs: &[&str]) -> bool {
            if at + theirs.len() > mine.len() {
                return false;
            }
            let mut i = 0;
            while i < theirs.len() {
                if mine[at + i] != theirs[i] {
                    return false;
                }
                i += 1;
            }
            true
        }

        impl Path {
            pub fn new<S: AsRef<OsStr> + ?Sized>(s: &S) -> &Path {
                Path::__from_str(s.as_ref().__text())
            }
            /// `s` as a `Path`.
            pub fn __from_str(s: &str) -> &Path {
                crate::__reinterpret::<&str, &Path>(s)
            }
            pub fn __text(&self) -> &str {
                &self.inner
            }
            /// Its text: always `Some` under WASI.
            pub fn to_str(&self) -> Option<&str> {
                Some(&self.inner)
            }
            /// Its text, as a `String` (Rust gives a `Cow<str>`, whose
            /// `to_string()` and `into_owned()` this has too). Always all of
            /// it under WASI, where names are UTF-8.
            pub fn to_string_lossy(&self) -> crate::String {
                crate::String::from(&self.inner)
            }
            pub fn as_os_str(&self) -> &OsStr {
                OsStr::__from_str(&self.inner)
            }
            pub fn to_path_buf(&self) -> PathBuf {
                PathBuf { inner: crate::String::from(&self.inner) }
            }
            /// Something that prints the path (`{}`).
            pub fn display(&self) -> Display<'_> {
                Display { path: self }
            }
            pub fn is_absolute(&self) -> bool {
                self.inner.starts_with('/')
            }
            pub fn is_relative(&self) -> bool {
                !self.is_absolute()
            }
            pub fn has_root(&self) -> bool {
                self.is_absolute()
            }
            /// The path without its last part: `None` for the root and
            /// the empty path; `""` for a single name.
            pub fn parent(&self) -> Option<&Path> {
                let s = trimmed(&self.inner);
                if s.is_empty() || s == "/" {
                    return None;
                }
                match s.rfind('/') {
                    None => Some(Path::__from_str("")),
                    Some(0) => Some(Path::__from_str("/")),
                    Some(i) => {
                        let mut p = &s[..i];
                        while p.len() > 1 && p.ends_with('/') {
                            p = &p[..p.len() - 1];
                        }
                        Some(Path::__from_str(p))
                    }
                }
            }
            /// The last part, if it's a name (not the root, `.` or `..`).
            pub fn file_name(&self) -> Option<&OsStr> {
                let s = trimmed(&self.inner);
                let name = match s.rfind('/') {
                    Some(i) => &s[i + 1..],
                    None => s,
                };
                if name.is_empty() || name == "." || name == ".." {
                    None
                } else {
                    Some(OsStr::__from_str(name))
                }
            }
            /// The name and what's after its last `.`, but for a name that
            /// starts with its only `.` (`.bashrc`).
            fn split_name(&self) -> Option<(&str, Option<&str>)> {
                let name = self.file_name()?.__text();
                match name.rfind('.') {
                    None | Some(0) => Some((name, None)),
                    Some(i) => Some((&name[..i], Some(&name[i + 1..]))),
                }
            }
            /// The name without its extension.
            pub fn file_stem(&self) -> Option<&OsStr> {
                self.split_name().map(|(stem, _)| OsStr::__from_str(stem))
            }
            /// What's after the name's last `.`.
            pub fn extension(&self) -> Option<&OsStr> {
                let (_, ext) = self.split_name()?;
                ext.map(OsStr::__from_str)
            }
            /// This path with `p` after it; `p` itself if it's absolute.
            pub fn join<P: AsRef<Path>>(&self, p: P) -> PathBuf {
                let mut out = self.to_path_buf();
                out.push(p);
                out
            }
            /// This path with its extension `ext`.
            pub fn with_extension<S: AsRef<OsStr>>(&self, ext: S) -> PathBuf {
                let mut out = self.to_path_buf();
                out.set_extension(ext);
                out
            }
            /// This path with its name `name`.
            pub fn with_file_name<S: AsRef<OsStr>>(&self, name: S) -> PathBuf {
                let mut out = self.to_path_buf();
                out.set_file_name(name);
                out
            }
            /// Whether `base`'s parts are this path's first.
            pub fn starts_with<P: AsRef<Path>>(&self, base: P) -> bool {
                let mine = parts(&self.inner);
                let theirs = parts(base.as_ref().__text());
                same_parts(&mine, 0, &theirs)
            }
            /// Whether `child`'s parts are this path's last.
            pub fn ends_with<P: AsRef<Path>>(&self, child: P) -> bool {
                let mine = parts(&self.inner);
                let theirs = parts(child.as_ref().__text());
                theirs.len() <= mine.len() && same_parts(&mine, mine.len() - theirs.len(), &theirs)
            }
            /// The rest of the path after `base`, if it starts with it.
            pub fn strip_prefix<P: AsRef<Path>>(&self, base: P) -> Result<&Path, StripPrefixError> {
                if !self.starts_with(base.as_ref()) {
                    return Err(StripPrefixError(()));
                }
                let theirs = parts(base.as_ref().__text());
                let s: &str = &self.inner;
                let mut rest = s;
                for part in theirs {
                    if part == "/" {
                        match rest.strip_prefix('/') {
                            Some(r) => rest = r,
                            None => return Err(StripPrefixError(())),
                        }
                    } else {
                        loop {
                            if let Some(r) = rest.strip_prefix('/') {
                                rest = r;
                            } else if let Some(r) = rest.strip_prefix("./") {
                                rest = r;
                            } else {
                                break;
                            }
                        }
                        let name_end = rest.find('/').unwrap_or(rest.len());
                        if &rest[..name_end] != part {
                            if part == "." {
                                continue;
                            }
                            return Err(StripPrefixError(()));
                        }
                        rest = &rest[name_end..];
                    }
                }
                while let Some(r) = rest.strip_prefix('/') {
                    rest = r;
                }
                Ok(Path::__from_str(rest))
            }
            pub fn exists(&self) -> bool {
                super::fs::metadata(self).is_ok()
            }
            pub fn is_file(&self) -> bool {
                super::fs::metadata(self).map(|m| m.is_file()).unwrap_or(false)
            }
            pub fn is_dir(&self) -> bool {
                super::fs::metadata(self).map(|m| m.is_dir()).unwrap_or(false)
            }
            pub fn metadata(&self) -> super::io::Result<super::fs::Metadata> {
                super::fs::metadata(self)
            }
            pub fn read_dir(&self) -> super::io::Result<super::fs::ReadDir> {
                super::fs::read_dir(self)
            }
        }

        /// Why `strip_prefix` failed: the path didn't start with the base.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct StripPrefixError(());

        impl super::fmt::Display for StripPrefixError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str("prefix not found")
            }
        }

        impl super::error::Error for StripPrefixError {}

        /// A path, printed (`path.display()`).
        pub struct Display<'a> {
            path: &'a Path,
        }

        impl<'a> super::fmt::Display for Display<'a> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str(self.path.__text())
            }
        }

        impl<'a> super::fmt::Debug for Display<'a> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{:?}", self.path.__text())
            }
        }

        impl super::fmt::Debug for Path {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{:?}", self.__text())
            }
        }

        impl PartialEq for Path {
            fn eq(&self, other: &Path) -> bool {
                let (a, b) = (parts(self.__text()), parts(other.__text()));
                a.len() == b.len() && same_parts(&a, 0, &b)
            }
        }

        impl AsRef<Path> for Path {
            fn as_ref(&self) -> &Path {
                self
            }
        }

        impl AsRef<Path> for str {
            fn as_ref(&self) -> &Path {
                Path::__from_str(self)
            }
        }

        impl AsRef<Path> for crate::String {
            fn as_ref(&self) -> &Path {
                Path::__from_str(self.as_str())
            }
        }

        impl AsRef<Path> for OsStr {
            fn as_ref(&self) -> &Path {
                Path::__from_str(self.__text())
            }
        }

        impl AsRef<Path> for OsString {
            fn as_ref(&self) -> &Path {
                Path::__from_str(self.as_os_str().__text())
            }
        }

        impl AsRef<OsStr> for Path {
            fn as_ref(&self) -> &OsStr {
                self.as_os_str()
            }
        }

        /// An owned path (Rust's `PathBuf`), which `push` grows.
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct PathBuf {
            inner: crate::String,
        }

        impl PathBuf {
            pub fn new() -> PathBuf {
                PathBuf { inner: crate::String::new() }
            }
            pub fn as_path(&self) -> &Path {
                Path::__from_str(self.inner.as_str())
            }
            /// Adds `p` after the path, with a `/` between; an absolute
            /// `p` replaces it.
            pub fn push<P: AsRef<Path>>(&mut self, p: P) {
                let p = p.as_ref().__text();
                if p.starts_with('/') {
                    self.inner = crate::String::from(p);
                    return;
                }
                if !self.inner.is_empty() && !self.inner.ends_with('/') {
                    self.inner.push('/');
                }
                self.inner.push_str(p);
            }
            /// Takes off the last part: `false` if there's none.
            pub fn pop(&mut self) -> bool {
                let len = match self.as_path().parent() {
                    Some(p) => p.__text().len(),
                    None => return false,
                };
                self.inner.truncate(len);
                true
            }
            /// Sets the name's extension (none if `ext` is empty): `false`
            /// if the path has no name.
            pub fn set_extension<S: AsRef<OsStr>>(&mut self, ext: S) -> bool {
                // Up to the end of the name's stem (dropping a trailing
                // `/`), then the new extension.
                let stem_end = {
                    let path = self.as_path();
                    let stem = match path.file_stem() {
                        Some(stem) => stem.__text().len(),
                        None => return false,
                    };
                    let name = path.file_name().map(|n| n.__text().len()).unwrap_or(0);
                    trimmed(path.__text()).len() - name + stem
                };
                self.inner.truncate(stem_end);
                let ext = ext.as_ref().__text();
                if !ext.is_empty() {
                    self.inner.push('.');
                    self.inner.push_str(ext);
                }
                true
            }
            /// Replaces the name (or adds one).
            pub fn set_file_name<S: AsRef<OsStr>>(&mut self, name: S) {
                if self.as_path().file_name().is_some() {
                    self.pop();
                }
                self.push(name.as_ref().__text());
            }
            pub fn into_os_string(self) -> OsString {
                OsString::from(self.inner)
            }
            pub fn capacity(&self) -> usize {
                self.inner.capacity()
            }
        }

        impl crate::Deref for PathBuf {
            type Target = Path;
            fn deref(&self) -> &Path {
                self.as_path()
            }
        }

        impl AsRef<Path> for PathBuf {
            fn as_ref(&self) -> &Path {
                self.as_path()
            }
        }

        impl AsRef<OsStr> for PathBuf {
            fn as_ref(&self) -> &OsStr {
                self.as_path().as_os_str()
            }
        }

        impl crate::From<crate::String> for PathBuf {
            fn from(s: crate::String) -> PathBuf {
                PathBuf { inner: s }
            }
        }

        impl<'a> crate::From<&'a str> for PathBuf {
            fn from(s: &'a str) -> PathBuf {
                PathBuf { inner: crate::String::from(s) }
            }
        }

        impl<'a> crate::From<&'a Path> for PathBuf {
            fn from(p: &'a Path) -> PathBuf {
                p.to_path_buf()
            }
        }

        impl crate::From<OsString> for PathBuf {
            fn from(s: OsString) -> PathBuf {
                PathBuf { inner: s.into_string().unwrap_or_default() }
            }
        }

        impl super::fmt::Debug for PathBuf {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{:?}", self.inner)
            }
        }
    }

    /// The program's arguments and environment (WASI; programs only).
    pub mod env {
        /// The text of the NUL-terminated bytes at `p`.
        fn c_string(p: usize) -> crate::String {
            let mut n = 0;
            loop {
                let b: u8 = crate::__read(p + n);
                if b == 0 {
                    break;
                }
                n += 1;
            }
            crate::String::from(crate::__str_from(p, n))
        }

        /// The NUL-terminated strings a WASI `*_sizes_get` and `*_get`
        /// pair gives.
        fn strings(argv: bool) -> crate::Vec<crate::String> {
            let sizes = crate::__alloc(8, 4);
            if argv {
                crate::__wasi_args_sizes_get(sizes, sizes + 4);
            } else {
                crate::__wasi_environ_sizes_get(sizes, sizes + 4);
            }
            let count: u32 = crate::__read(sizes);
            let size: u32 = crate::__read(sizes + 4);
            crate::__free(sizes, 8, 4);
            let ptrs = crate::__alloc(count as usize * 4 + 4, 4);
            let buf = crate::__alloc(size as usize + 1, 1);
            if argv {
                crate::__wasi_args_get(ptrs, buf);
            } else {
                crate::__wasi_environ_get(ptrs, buf);
            }
            let mut out = crate::Vec::new();
            let mut i = 0;
            while i < count as usize {
                let p: u32 = crate::__read(ptrs + i * 4);
                out.push(c_string(p as usize));
                i += 1;
            }
            crate::__free(buf, size as usize + 1, 1);
            crate::__free(ptrs, count as usize * 4 + 4, 4);
            out
        }

        /// The program's arguments, its name first (Rust's `Args`).
        pub type Args = crate::iter::IntoIter<crate::String>;

        /// The program's arguments, its name first: `env::args().skip(1)`
        /// for the rest. (`oxeon run file.ox -- a b` gives them.)
        pub fn args() -> Args {
            strings(true).into_iter()
        }

        /// The environment variables the program was given, as
        /// `(name, value)`.
        pub fn vars() -> crate::iter::IntoIter<(crate::String, crate::String)> {
            let mut out = crate::Vec::new();
            for entry in strings(false) {
                match entry.split_once('=') {
                    Some((k, v)) => out.push((crate::String::from(k), crate::String::from(v))),
                    None => out.push((entry.clone(), crate::String::new())),
                }
            }
            out.into_iter()
        }

        /// Why `var` has no value.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum VarError {
            /// The program wasn't given the variable (`env = [..]` in its
            /// `[sandbox]` lists those it gets).
            NotPresent,
            NotUnicode(crate::String),
        }

        impl super::fmt::Display for VarError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match self {
                    VarError::NotPresent => f.write_str("environment variable not found"),
                    VarError::NotUnicode(s) => {
                        write!(f, "environment variable was not valid unicode: {:?}", s)
                    }
                }
            }
        }

        impl super::error::Error for VarError {}

        /// The variable `key`'s value, if the program was given it.
        pub fn var(key: &str) -> crate::Result<crate::String, VarError> {
            for (k, v) in vars() {
                if k == key {
                    return Ok(v);
                }
            }
            Err(VarError::NotPresent)
        }
    }

    /// TCP connections (`std::net`), for a program whose sandbox lists
    /// where it may connect (`net = { connect = ["example.com:80"] }`):
    /// the host connects, and refuses an address the grants don't list with
    /// `PermissionDenied`.
    pub mod net {
        use super::io::{self, Read, Write};
        use super::time::Duration;
        use crate::String;

        /// Which halves of a connection `TcpStream::shutdown` closes.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Shutdown {
            Read,
            Write,
            Both,
        }

        /// An IPv4 address.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Ipv4Addr {
            octets: [u8; 4],
        }

        impl Ipv4Addr {
            pub const LOCALHOST: Ipv4Addr = Ipv4Addr { octets: [127, 0, 0, 1] };
            pub const UNSPECIFIED: Ipv4Addr = Ipv4Addr { octets: [0, 0, 0, 0] };
            pub fn new(a: u8, b: u8, c: u8, d: u8) -> Ipv4Addr {
                Ipv4Addr { octets: [a, b, c, d] }
            }
            pub fn octets(&self) -> [u8; 4] {
                self.octets
            }
            pub fn is_loopback(&self) -> bool {
                self.octets[0] == 127
            }
        }

        impl super::fmt::Display for Ipv4Addr {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "{}.{}.{}.{}", self.octets[0], self.octets[1], self.octets[2], self.octets[3])
            }
        }

        /// An IPv6 address.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Ipv6Addr {
            segments: [u16; 8],
        }

        impl Ipv6Addr {
            pub const LOCALHOST: Ipv6Addr = Ipv6Addr { segments: [0, 0, 0, 0, 0, 0, 0, 1] };
            pub fn segments(&self) -> [u16; 8] {
                self.segments
            }
            pub fn is_loopback(&self) -> bool {
                self.segments == [0, 0, 0, 0, 0, 0, 0, 1]
            }
        }

        impl super::fmt::Display for Ipv6Addr {
            // As Rust writes it (RFC 5952): the longest run of two or more
            // zero groups, the first if two are as long, becomes `::`.
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let s = self.segments;
                let (mut best, mut best_len) = (8, 0);
                let mut i = 0;
                while i < 8 {
                    if s[i] == 0 {
                        let mut j = i;
                        while j < 8 && s[j] == 0 {
                            j += 1;
                        }
                        if j - i > best_len {
                            best = i;
                            best_len = j - i;
                        }
                        i = j;
                    } else {
                        i += 1;
                    }
                }
                if best_len < 2 {
                    best = 8;
                }
                let mut i = 0;
                while i < 8 {
                    if i == best {
                        f.write_str("::")?;
                        i += best_len;
                        continue;
                    }
                    if i > 0 && i != best + best_len {
                        f.write_str(":")?;
                    }
                    write!(f, "{:x}", s[i])?;
                    i += 1;
                }
                Ok(())
            }
        }

        /// An IP address, of either version.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum IpAddr {
            V4(Ipv4Addr),
            V6(Ipv6Addr),
        }

        impl IpAddr {
            pub fn is_loopback(&self) -> bool {
                match self {
                    IpAddr::V4(a) => a.is_loopback(),
                    IpAddr::V6(a) => a.is_loopback(),
                }
            }
            pub fn is_ipv4(&self) -> bool {
                matches!(self, IpAddr::V4(_))
            }
            pub fn is_ipv6(&self) -> bool {
                matches!(self, IpAddr::V6(_))
            }
        }

        impl super::fmt::Display for IpAddr {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match self {
                    IpAddr::V4(a) => write!(f, "{}", a),
                    IpAddr::V6(a) => write!(f, "{}", a),
                }
            }
        }

        /// An IP address and a port.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct SocketAddr {
            ip: IpAddr,
            port: u16,
        }

        impl SocketAddr {
            pub fn new(ip: IpAddr, port: u16) -> SocketAddr {
                SocketAddr { ip: ip, port: port }
            }
            pub fn ip(&self) -> IpAddr {
                self.ip
            }
            pub fn port(&self) -> u16 {
                self.port
            }
            pub fn is_ipv4(&self) -> bool {
                self.ip.is_ipv4()
            }
            pub fn is_ipv6(&self) -> bool {
                self.ip.is_ipv6()
            }
        }

        impl super::fmt::Display for SocketAddr {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                match self.ip {
                    IpAddr::V4(a) => write!(f, "{}:{}", a, self.port),
                    IpAddr::V6(a) => write!(f, "[{}]:{}", a, self.port),
                }
            }
        }

        /// `a.b.c.d`, or `None`.
        fn parse_v4(text: &str) -> Option<Ipv4Addr> {
            let mut octets = [0u8; 4];
            let mut n = 0;
            for part in text.split('.') {
                if n == 4 || part.is_empty() || part.len() > 3 {
                    return None;
                }
                octets[n] = part.parse::<u8>().ok()?;
                n += 1;
            }
            if n == 4 { Some(Ipv4Addr { octets: octets }) } else { None }
        }

        /// Eight groups, or fewer around one `::`, or `None`.
        fn parse_v6(text: &str) -> Option<Ipv6Addr> {
            let mut segments = [0u16; 8];
            let (head, tail) = match text.find("::") {
                Some(at) => (&text[..at], Some(&text[at + 2..])),
                None => (text, None),
            };
            let group = |g: &str| -> Option<u16> {
                if g.is_empty() || g.len() > 4 {
                    return None;
                }
                u16::from_str_radix(g, 16).ok()
            };
            let mut front = 0;
            if !head.is_empty() {
                for g in head.split(':') {
                    if front == 8 {
                        return None;
                    }
                    segments[front] = group(g)?;
                    front += 1;
                }
            }
            match tail {
                None => {
                    if front != 8 {
                        return None;
                    }
                }
                Some(tail) => {
                    let mut back: crate::Vec<u16> = crate::Vec::new();
                    if !tail.is_empty() {
                        for g in tail.split(':') {
                            back.push(group(g)?);
                        }
                    }
                    if front + back.len() > 7 {
                        return None;
                    }
                    let start = 8 - back.len();
                    for (i, g) in back.iter().enumerate() {
                        segments[start + i] = *g;
                    }
                }
            }
            Some(Ipv6Addr { segments: segments })
        }

        /// The error parsing an address gives (`"x".parse::<SocketAddr>()`).
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct AddrParseError {
            what: &'static str,
        }

        impl super::fmt::Display for AddrParseError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "invalid {} syntax", self.what)
            }
        }

        impl super::error::Error for AddrParseError {}

        impl crate::FromStr for Ipv4Addr {
            type Err = AddrParseError;
            fn from_str(s: &str) -> crate::Result<Ipv4Addr, AddrParseError> {
                parse_v4(s).ok_or(AddrParseError { what: "IPv4 address" })
            }
        }

        impl crate::FromStr for Ipv6Addr {
            type Err = AddrParseError;
            fn from_str(s: &str) -> crate::Result<Ipv6Addr, AddrParseError> {
                parse_v6(s).ok_or(AddrParseError { what: "IPv6 address" })
            }
        }

        impl crate::FromStr for IpAddr {
            type Err = AddrParseError;
            fn from_str(s: &str) -> crate::Result<IpAddr, AddrParseError> {
                match parse_v4(s) {
                    Some(a) => Ok(IpAddr::V4(a)),
                    None => match parse_v6(s) {
                        Some(a) => Ok(IpAddr::V6(a)),
                        None => Err(AddrParseError { what: "IP address" }),
                    },
                }
            }
        }

        impl crate::FromStr for SocketAddr {
            type Err = AddrParseError;
            fn from_str(s: &str) -> crate::Result<SocketAddr, AddrParseError> {
                let bad = AddrParseError { what: "socket address" };
                let at = match s.rfind(':') {
                    Some(at) => at,
                    None => return Err(bad),
                };
                let port = match s[at + 1..].parse::<u16>() {
                    Ok(p) => p,
                    Err(_) => return Err(bad),
                };
                let host = &s[..at];
                if host.starts_with('[') && host.ends_with(']') {
                    return match parse_v6(&host[1..host.len() - 1]) {
                        Some(a) => Ok(SocketAddr { ip: IpAddr::V6(a), port: port }),
                        None => Err(bad),
                    };
                }
                match parse_v4(host) {
                    Some(a) => Ok(SocketAddr { ip: IpAddr::V4(a), port: port }),
                    None => Err(bad),
                }
            }
        }

        /// What `TcpStream::connect` takes: `"host:port"`, `("host", port)`
        /// or a `SocketAddr`. The host looks the name up.
        pub trait ToSocketAddrs {
            /// The address as `host:port`, as the host checks it.
            fn __socket_text(&self) -> String;
            /// The address, if it is one already (nothing to look up).
            fn __socket_addr(&self) -> Option<SocketAddr> {
                None
            }
        }

        impl<'a, T: ToSocketAddrs + ?Sized> ToSocketAddrs for &'a T {
            fn __socket_text(&self) -> String {
                (**self).__socket_text()
            }
            fn __socket_addr(&self) -> Option<SocketAddr> {
                (**self).__socket_addr()
            }
        }

        impl ToSocketAddrs for str {
            fn __socket_text(&self) -> String {
                self.to_string()
            }
        }

        impl ToSocketAddrs for String {
            fn __socket_text(&self) -> String {
                self.clone()
            }
        }

        impl ToSocketAddrs for (&str, u16) {
            fn __socket_text(&self) -> String {
                if self.0.contains(':') {
                    format!("[{}]:{}", self.0, self.1)
                } else {
                    format!("{}:{}", self.0, self.1)
                }
            }
        }

        impl ToSocketAddrs for (String, u16) {
            fn __socket_text(&self) -> String {
                (self.0.as_str(), self.1).__socket_text()
            }
        }

        impl ToSocketAddrs for (IpAddr, u16) {
            fn __socket_text(&self) -> String {
                SocketAddr { ip: self.0, port: self.1 }.to_string()
            }
            fn __socket_addr(&self) -> Option<SocketAddr> {
                Some(SocketAddr { ip: self.0, port: self.1 })
            }
        }

        impl ToSocketAddrs for SocketAddr {
            fn __socket_text(&self) -> String {
                self.to_string()
            }
            fn __socket_addr(&self) -> Option<SocketAddr> {
                Some(*self)
            }
        }

        /// Writes `a` at `at` as the host takes it (20 bytes): its version
        /// (4 or 6), a byte of nothing, its port (little-endian) and the
        /// address's bytes.
        fn write_addr_bytes(at: usize, a: SocketAddr) {
            match a.ip {
                IpAddr::V4(ip) => {
                    crate::__write::<u8>(at, 4);
                    for i in 0..4 {
                        crate::__write::<u8>(at + 4 + i, ip.octets[i]);
                    }
                }
                IpAddr::V6(ip) => {
                    crate::__write::<u8>(at, 6);
                    for i in 0..8 {
                        crate::__write::<u8>(at + 4 + 2 * i, (ip.segments[i] >> 8) as u8);
                        crate::__write::<u8>(at + 5 + 2 * i, ip.segments[i] as u8);
                    }
                }
            }
            crate::__write::<u16>(at + 2, a.port);
        }

        /// The address the host wrote at `at`, as `write_addr_bytes` does.
        fn read_addr_bytes(at: usize) -> SocketAddr {
            let family: u8 = crate::__read(at);
            let port: u16 = crate::__read(at + 2);
            let byte = |i: usize| -> u8 { crate::__read(at + 4 + i) };
            let ip = if family == 4 {
                IpAddr::V4(Ipv4Addr { octets: [byte(0), byte(1), byte(2), byte(3)] })
            } else {
                let mut segments = [0u16; 8];
                for i in 0..8 {
                    segments[i] = ((byte(2 * i) as u16) << 8) | byte(2 * i + 1) as u16;
                }
                IpAddr::V6(Ipv6Addr { segments: segments })
            };
            SocketAddr { ip: ip, port: port }
        }

        /// The address the host wrote in `buf`, `len_at` bytes long, if
        /// it gave no error (`buf` and `len_at` are only written then).
        fn host_addr_at(errno: i32, buf: usize, len_at: usize) -> io::Result<SocketAddr> {
            check(errno)?;
            let len: u32 = crate::__read(len_at);
            match crate::__str_from(buf, len as usize).parse::<SocketAddr>() {
                Ok(a) => Ok(a),
                Err(_) => Err(io::Error::new(io::ErrorKind::Other, "an address the host gave")),
            }
        }

        fn check(errno: i32) -> io::Result<()> {
            if errno == 0 { Ok(()) } else { Err(io::wasi_error(errno)) }
        }

        /// A TCP connection: what it reads and writes goes to the other
        /// end. Closed when it's dropped.
        #[derive(Debug)]
        pub struct TcpStream {
            handle: u32,
        }

        impl TcpStream {
            /// Connects to `addr`, if the sandbox lists it.
            pub fn connect<A: ToSocketAddrs>(addr: A) -> io::Result<TcpStream> {
                let text = addr.__socket_text();
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_connect(crate::__str_ptr(text.as_str()), text.len(), out);
                let handle: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(TcpStream { handle: handle })
            }

            /// Closes reading, writing or both.
            pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
                let how = match how {
                    Shutdown::Read => 0,
                    Shutdown::Write => 1,
                    Shutdown::Both => 2,
                };
                check(crate::__net_tcp_shutdown(self.handle, how))
            }

            fn set_timeout(&self, which: i32, dur: Option<Duration>) -> io::Result<()> {
                let nanos = match dur {
                    None => 0,
                    Some(d) if d.is_zero() => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "cannot set a 0 duration timeout",
                        ));
                    }
                    Some(d) => d.as_secs() * 1_000_000_000 + d.subsec_nanos() as u64,
                };
                check(crate::__net_tcp_set_timeout(self.handle, which, nanos))
            }

            /// How long a read waits before it fails (`WouldBlock`); `None`
            /// for as long as it takes.
            pub fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
                self.set_timeout(0, dur)
            }

            pub fn set_write_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
                self.set_timeout(1, dur)
            }

            fn addr(&self, peer: i32) -> io::Result<SocketAddr> {
                let buf = crate::__alloc(64, 1);
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_addr(self.handle, peer, buf, 64, out);
                let addr = host_addr_at(errno, buf, out);
                crate::__free(out, 4, 4);
                crate::__free(buf, 64, 1);
                addr
            }

            /// The address of the other end.
            pub fn peer_addr(&self) -> io::Result<SocketAddr> {
                self.addr(1)
            }

            /// Another handle to the same connection (one thread reads
            /// while another writes); each closes on its own.
            pub fn try_clone(&self) -> io::Result<TcpStream> {
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_clone(self.handle, out);
                let handle: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(TcpStream { handle: handle })
            }

            /// This end's address.
            pub fn local_addr(&self) -> io::Result<SocketAddr> {
                self.addr(0)
            }

            /// The host's handle for it (`native_tls` runs TLS over it).
            pub fn __handle(&self) -> u32 {
                self.handle
            }
        }

        impl Read for TcpStream {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                // The host writes into `buf` itself.
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_read(self.handle, buf.__addr(), buf.len(), out);
                let n: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(n as usize)
            }
        }

        impl io::BufRead for TcpStream {}

        impl Write for TcpStream {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                // The host reads `buf` itself.
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_write(self.handle, buf.__addr(), buf.len(), out);
                let n: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(n as usize)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl crate::Drop for TcpStream {
            fn drop(&mut self) {
                crate::__net_tcp_close(self.handle);
            }
        }

        /// A socket listening for connections, where the sandbox lists
        /// (`net = { listen = ["127.0.0.1:8080"] }`). Closed when it's
        /// dropped.
        #[derive(Debug)]
        pub struct TcpListener {
            handle: u32,
        }

        impl TcpListener {
            /// Listens at `addr` (port 0: one the system picks), if the
            /// sandbox lists it.
            pub fn bind<A: ToSocketAddrs>(addr: A) -> io::Result<TcpListener> {
                let text = addr.__socket_text();
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_listen(crate::__str_ptr(text.as_str()), text.len(), out);
                let handle: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(TcpListener { handle: handle })
            }

            /// Waits for a connection: it, and the address it's from.
            pub fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
                let out = crate::__alloc(8, 4);
                let buf = crate::__alloc(64, 1);
                let errno = crate::__net_tcp_accept(self.handle, out, buf, 64, out + 4);
                let accepted = match host_addr_at(errno, buf, out + 4) {
                    Ok(a) => {
                        let handle: u32 = crate::__read(out);
                        Ok((TcpStream { handle: handle }, a))
                    }
                    Err(e) => Err(e),
                };
                crate::__free(buf, 64, 1);
                crate::__free(out, 8, 4);
                accepted
            }

            /// The connections as they come, forever: `for stream in
            /// listener.incoming()`.
            pub fn incoming(&self) -> Incoming<'_> {
                Incoming { listener: self }
            }

            /// Where it listens (the port the system picked, for port 0).
            pub fn local_addr(&self) -> io::Result<SocketAddr> {
                let buf = crate::__alloc(64, 1);
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_addr(self.handle, 0, buf, 64, out);
                let addr = host_addr_at(errno, buf, out);
                crate::__free(out, 4, 4);
                crate::__free(buf, 64, 1);
                addr
            }
        }

        impl crate::Drop for TcpListener {
            fn drop(&mut self) {
                crate::__net_tcp_close(self.handle);
            }
        }

        /// `TcpListener::incoming`'s iterator: each connection, or the
        /// error accepting it.
        pub struct Incoming<'a> {
            listener: &'a TcpListener,
        }

        impl<'a> Iterator for Incoming<'a> {
            type Item = io::Result<TcpStream>;
            fn next(&mut self) -> Option<io::Result<TcpStream>> {
                Some(self.listener.accept().map(|(s, _)| s))
            }
        }

        /// A duration in nanoseconds, for the host (0 for none); a zero
        /// duration is an error, as in Rust.
        fn timeout_nanos(dur: Option<Duration>) -> io::Result<u64> {
            match dur {
                None => Ok(0),
                Some(d) if d.is_zero() => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "cannot set a 0 duration timeout",
                )),
                Some(d) => Ok(d.as_secs() * 1_000_000_000 + d.subsec_nanos() as u64),
            }
        }

        /// A UDP socket: datagrams to and from any address. Binding it
        /// needs the sandbox's `listen` (anyone may send to it); sending
        /// needs `connect`, except to an address it has received from.
        /// Closed when it's dropped.
        #[derive(Debug)]
        pub struct UdpSocket {
            handle: u32,
        }

        impl UdpSocket {
            /// A socket at `addr` (port 0: one the system picks), if the
            /// sandbox's `listen` lists it.
            pub fn bind<A: ToSocketAddrs>(addr: A) -> io::Result<UdpSocket> {
                let text = addr.__socket_text();
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_udp_bind(crate::__str_ptr(text.as_str()), text.len(), out);
                let handle: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(UdpSocket { handle: handle })
            }

            fn recv_inner(&self, buf: &mut [u8], peek: i32) -> io::Result<(usize, SocketAddr)> {
                // The host writes into `buf` itself, how many at `out` and
                // where from after it.
                let out = crate::__alloc(24, 4);
                let errno = crate::__net_udp_recv(self.handle, buf.__addr(), buf.len(), peek, out, out + 4);
                let got = if errno == 0 {
                    let n: u32 = crate::__read(out);
                    Ok((n as usize, read_addr_bytes(out + 4)))
                } else {
                    Err(io::wasi_error(errno))
                };
                crate::__free(out, 24, 4);
                got
            }

            /// Waits for a datagram: how many of its bytes fit in `buf`
            /// (the rest are lost), and where it came from.
            pub fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                self.recv_inner(buf, 0)
            }

            /// As `recv_from`, but the datagram stays to be received.
            pub fn peek_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
                self.recv_inner(buf, 1)
            }

            /// Receives without asking where from.
            fn recv_only(&self, buf: &mut [u8], peek: i32) -> io::Result<usize> {
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_udp_recv(self.handle, buf.__addr(), buf.len(), peek, out, 0);
                let n: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(n as usize)
            }

            /// `recv_from` on a connected socket: only its peer's datagrams.
            pub fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
                self.recv_only(buf, 0)
            }

            pub fn peek(&self, buf: &mut [u8]) -> io::Result<usize> {
                self.recv_only(buf, 1)
            }

            fn send_inner(&self, buf: &[u8], to: &str) -> io::Result<usize> {
                // The host reads `buf` itself.
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_udp_send(
                    self.handle,
                    buf.__addr(),
                    buf.len(),
                    crate::__str_ptr(to),
                    to.len(),
                    out,
                );
                let n: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(n as usize)
            }

            /// Sends `buf` as one datagram to `addr`: how many bytes went.
            pub fn send_to<A: ToSocketAddrs>(&self, buf: &[u8], addr: A) -> io::Result<usize> {
                match addr.__socket_addr() {
                    Some(a) => {
                        // An address: as bytes, with nothing to look up.
                        let out = crate::__alloc(24, 4);
                        write_addr_bytes(out + 4, a);
                        let errno = crate::__net_udp_send_addr(self.handle, buf.__addr(), buf.len(), out + 4, out);
                        let n: u32 = crate::__read(out);
                        crate::__free(out, 24, 4);
                        check(errno)?;
                        Ok(n as usize)
                    }
                    None => {
                        let text = addr.__socket_text();
                        self.send_inner(buf, text.as_str())
                    }
                }
            }

            /// Sends `buf` to the address it's connected to.
            pub fn send(&self, buf: &[u8]) -> io::Result<usize> {
                self.send_inner(buf, "")
            }

            /// Sends to `addr` by default (`send`) and receives only from
            /// it (`recv`).
            pub fn connect<A: ToSocketAddrs>(&self, addr: A) -> io::Result<()> {
                let text = addr.__socket_text();
                check(crate::__net_udp_connect(self.handle, crate::__str_ptr(text.as_str()), text.len()))
            }

            fn addr(&self, peer: i32) -> io::Result<SocketAddr> {
                let buf = crate::__alloc(64, 1);
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_addr(self.handle, peer, buf, 64, out);
                let addr = host_addr_at(errno, buf, out);
                crate::__free(out, 4, 4);
                crate::__free(buf, 64, 1);
                addr
            }

            /// Where it's bound (the port the system picked, for port 0).
            pub fn local_addr(&self) -> io::Result<SocketAddr> {
                self.addr(0)
            }

            /// The address it's connected to.
            pub fn peer_addr(&self) -> io::Result<SocketAddr> {
                self.addr(1)
            }

            /// Another handle to the same socket; each closes on its own.
            pub fn try_clone(&self) -> io::Result<UdpSocket> {
                let out = crate::__alloc(4, 4);
                let errno = crate::__net_tcp_clone(self.handle, out);
                let handle: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(UdpSocket { handle: handle })
            }

            fn get(&self, which: i32) -> io::Result<u64> {
                let out = crate::__alloc(8, 8);
                let errno = crate::__net_udp_get(self.handle, which, out);
                let value: u64 = crate::__read(out);
                crate::__free(out, 8, 8);
                check(errno)?;
                Ok(value)
            }

            fn get_timeout(&self, which: i32) -> io::Result<Option<Duration>> {
                let nanos = self.get(which)?;
                if nanos == 0 { Ok(None) } else { Ok(Some(Duration::from_nanos(nanos))) }
            }

            /// How long a receive waits before it fails (`WouldBlock`);
            /// `None` for as long as it takes.
            pub fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
                check(crate::__net_udp_set(self.handle, 0, timeout_nanos(dur)?))
            }

            pub fn set_write_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
                check(crate::__net_udp_set(self.handle, 1, timeout_nanos(dur)?))
            }

            pub fn read_timeout(&self) -> io::Result<Option<Duration>> {
                self.get_timeout(0)
            }

            pub fn write_timeout(&self) -> io::Result<Option<Duration>> {
                self.get_timeout(1)
            }

            /// Whether it may send to a broadcast address.
            pub fn set_broadcast(&self, broadcast: bool) -> io::Result<()> {
                check(crate::__net_udp_set(self.handle, 2, if broadcast { 1 } else { 0 }))
            }

            pub fn broadcast(&self) -> io::Result<bool> {
                Ok(self.get(2)? != 0)
            }

            /// The time to live of the datagrams it sends.
            pub fn set_ttl(&self, ttl: u32) -> io::Result<()> {
                check(crate::__net_udp_set(self.handle, 3, ttl as u64))
            }

            pub fn ttl(&self) -> io::Result<u32> {
                Ok(self.get(3)? as u32)
            }

            /// Whether receiving and sending fail (`WouldBlock`) rather
            /// than wait.
            pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
                check(crate::__net_udp_set(self.handle, 4, if nonblocking { 1 } else { 0 }))
            }
        }

        impl crate::Drop for UdpSocket {
            fn drop(&mut self) {
                crate::__net_tcp_close(self.handle);
            }
        }
    }

    /// Spans of time: `Duration`.
    pub mod time {
        /// A span of time, to the nanosecond (Rust's `Duration`).
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct Duration {
            secs: u64,
            nanos: u32,
        }

        impl Duration {
            /// No time.
            pub const ZERO: Duration = Duration { secs: 0, nanos: 0 };
            /// The longest `Duration`.
            pub const MAX: Duration = Duration { secs: u64::MAX, nanos: 999_999_999 };
            /// One second.
            pub const SECOND: Duration = Duration { secs: 1, nanos: 0 };
            /// One millisecond.
            pub const MILLISECOND: Duration = Duration { secs: 0, nanos: 1_000_000 };

            /// `secs` seconds and `nanos` nanoseconds (which may be more than a
            /// second).
            pub fn new(secs: u64, nanos: u32) -> Duration {
                let extra = (nanos / 1_000_000_000) as u64;
                match secs.checked_add(extra) {
                    Some(s) => Duration { secs: s, nanos: nanos % 1_000_000_000 },
                    None => panic!("overflow in Duration::new"),
                }
            }
            pub fn from_secs(secs: u64) -> Duration { Duration { secs: secs, nanos: 0 } }
            pub fn from_millis(millis: u64) -> Duration {
                Duration { secs: millis / 1000, nanos: ((millis % 1000) * 1_000_000) as u32 }
            }
            pub fn from_micros(micros: u64) -> Duration {
                Duration { secs: micros / 1_000_000, nanos: ((micros % 1_000_000) * 1000) as u32 }
            }
            pub fn from_nanos(nanos: u64) -> Duration {
                Duration { secs: nanos / 1_000_000_000, nanos: (nanos % 1_000_000_000) as u32 }
            }
            /// A number of seconds with a fraction; panics if it's negative,
            /// not finite or too large.
            pub fn from_secs_f64(secs: f64) -> Duration {
                if !(secs >= 0.0) || secs >= 18446744073709551616.0 {
                    panic!("cannot convert float seconds to Duration: value is negative or too big")
                }
                let whole = secs.trunc();
                let nanos = ((secs - whole) * 1_000_000_000.0).round();
                Duration::new(whole as u64, nanos as u32)
            }
            pub fn from_secs_f32(secs: f32) -> Duration { Duration::from_secs_f64(secs as f64) }

            pub fn is_zero(&self) -> bool { self.secs == 0 && self.nanos == 0 }
            pub fn as_secs(&self) -> u64 { self.secs }
            pub fn as_secs_f64(&self) -> f64 { self.secs as f64 + self.nanos as f64 / 1_000_000_000.0 }
            pub fn as_secs_f32(&self) -> f32 { self.as_secs_f64() as f32 }
            pub fn as_millis(&self) -> u128 { self.secs as u128 * 1000 + (self.nanos / 1_000_000) as u128 }
            pub fn as_micros(&self) -> u128 { self.secs as u128 * 1_000_000 + (self.nanos / 1000) as u128 }
            pub fn as_nanos(&self) -> u128 { self.secs as u128 * 1_000_000_000 + self.nanos as u128 }
            pub fn subsec_millis(&self) -> u32 { self.nanos / 1_000_000 }
            pub fn subsec_micros(&self) -> u32 { self.nanos / 1000 }
            pub fn subsec_nanos(&self) -> u32 { self.nanos }

            pub fn checked_add(self, other: Duration) -> Option<Duration> {
                let mut nanos = self.nanos + other.nanos;
                let mut carry = 0;
                if nanos >= 1_000_000_000 {
                    nanos -= 1_000_000_000;
                    carry = 1;
                }
                match self.secs.checked_add(other.secs) {
                    Some(s) => match s.checked_add(carry) {
                        Some(s) => Some(Duration { secs: s, nanos: nanos }),
                        None => None,
                    },
                    None => None,
                }
            }
            pub fn checked_sub(self, other: Duration) -> Option<Duration> {
                if self < other {
                    return None;
                }
                if self.nanos >= other.nanos {
                    Some(Duration { secs: self.secs - other.secs, nanos: self.nanos - other.nanos })
                } else {
                    Some(Duration {
                        secs: self.secs - other.secs - 1,
                        nanos: self.nanos + 1_000_000_000 - other.nanos,
                    })
                }
            }
            pub fn saturating_add(self, other: Duration) -> Duration {
                match self.checked_add(other) { Some(d) => d, None => Duration::MAX }
            }
            pub fn saturating_sub(self, other: Duration) -> Duration {
                match self.checked_sub(other) { Some(d) => d, None => Duration::ZERO }
            }
            pub fn mul_f64(self, rhs: f64) -> Duration { Duration::from_secs_f64(self.as_secs_f64() * rhs) }
            pub fn mul_f32(self, rhs: f32) -> Duration { Duration::from_secs_f64(self.as_secs_f64() * rhs as f64) }
            pub fn div_f64(self, rhs: f64) -> Duration { Duration::from_secs_f64(self.as_secs_f64() / rhs) }
            pub fn div_f32(self, rhs: f32) -> Duration { Duration::from_secs_f64(self.as_secs_f64() / rhs as f64) }
        }

        impl crate::Add for Duration {
            type Output = Duration;
            fn add(self, other: Duration) -> Duration {
                match self.checked_add(other) {
                    Some(d) => d,
                    None => panic!("overflow when adding durations"),
                }
            }
        }

        impl crate::Sub for Duration {
            type Output = Duration;
            fn sub(self, other: Duration) -> Duration {
                match self.checked_sub(other) {
                    Some(d) => d,
                    None => panic!("overflow when subtracting durations"),
                }
            }
        }

        impl crate::AddAssign for Duration {
            fn add_assign(&mut self, other: Duration) { *self = *self + other; }
        }

        impl crate::SubAssign for Duration {
            fn sub_assign(&mut self, other: Duration) { *self = *self - other; }
        }

        impl crate::Mul<u32> for Duration {
            type Output = Duration;
            fn mul(self, rhs: u32) -> Duration {
                let total = self.nanos as u64 * rhs as u64;
                match self.secs.checked_mul(rhs as u64) {
                    Some(s) => match s.checked_add(total / 1_000_000_000) {
                        Some(s) => Duration { secs: s, nanos: (total % 1_000_000_000) as u32 },
                        None => panic!("overflow when multiplying duration by scalar"),
                    },
                    None => panic!("overflow when multiplying duration by scalar"),
                }
            }
        }

        impl crate::Div<u32> for Duration {
            type Output = Duration;
            fn div(self, rhs: u32) -> Duration {
                if rhs == 0 {
                    panic!("divide by zero error when dividing duration by scalar")
                }
                let secs = self.secs / rhs as u64;
                let carry = self.secs - secs * rhs as u64;
                let nanos = (carry * 1_000_000_000 + self.nanos as u64) / rhs as u64;
                Duration { secs: secs, nanos: nanos as u32 }
            }
        }

        /// The time on a clock (WASI): 0 the wall clock, 1 the monotonic one.
        fn clock_nanos(id: u32) -> u64 {
            let out = crate::__alloc(8, 8);
            crate::__wasi_clock_time_get(id, 1, out);
            let nanos: u64 = crate::__read(out);
            crate::__free(out, 8, 8);
            nanos
        }

        /// A moment, for measuring how long things take (Rust's `Instant`).
        /// Needs the `clock` capability.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub struct Instant {
            nanos: u64,
        }

        impl Instant {
            pub fn now() -> Instant {
                Instant { nanos: clock_nanos(1) }
            }
            /// How long since this moment.
            pub fn elapsed(&self) -> Duration {
                Instant::now().duration_since(*self)
            }
            /// How long from `earlier` to this moment (zero if `earlier` is
            /// later).
            pub fn duration_since(&self, earlier: Instant) -> Duration {
                if self.nanos > earlier.nanos {
                    Duration::from_nanos(self.nanos - earlier.nanos)
                } else {
                    Duration::ZERO
                }
            }
            pub fn checked_add(&self, d: Duration) -> Option<Instant> {
                Some(Instant { nanos: self.nanos + d.as_secs() * 1_000_000_000 + d.subsec_nanos() as u64 })
            }
            /// The moment `d` before this one, if the clock goes back that far.
            pub fn checked_sub(&self, d: Duration) -> Option<Instant> {
                let back = d.as_secs() * 1_000_000_000 + d.subsec_nanos() as u64;
                if back <= self.nanos { Some(Instant { nanos: self.nanos - back }) } else { None }
            }
            /// How long from `earlier` to this moment, if `earlier` isn't later.
            pub fn checked_duration_since(&self, earlier: Instant) -> Option<Duration> {
                if self.nanos >= earlier.nanos {
                    Some(Duration::from_nanos(self.nanos - earlier.nanos))
                } else {
                    None
                }
            }
            /// How long from `earlier` to this moment, or zero if `earlier` is
            /// later (how long is left until a deadline: `deadline.saturating_duration_since(Instant::now())`).
            pub fn saturating_duration_since(&self, earlier: Instant) -> Duration {
                self.duration_since(earlier)
            }
        }

        impl crate::AddAssign<Duration> for Instant {
            fn add_assign(&mut self, d: Duration) {
                self.nanos = self.nanos + d.as_secs() * 1_000_000_000 + d.subsec_nanos() as u64;
            }
        }

        impl crate::Sub<Duration> for Instant {
            type Output = Instant;
            fn sub(self, d: Duration) -> Instant {
                match self.checked_sub(d) {
                    Some(t) => t,
                    None => panic!("overflow when subtracting duration from instant"),
                }
            }
        }

        impl crate::SubAssign<Duration> for Instant {
            fn sub_assign(&mut self, d: Duration) {
                *self = *self - d;
            }
        }

        impl crate::Add<Duration> for Instant {
            type Output = Instant;
            fn add(self, d: Duration) -> Instant {
                Instant { nanos: self.nanos + d.as_secs() * 1_000_000_000 + d.subsec_nanos() as u64 }
            }
        }

        impl crate::Sub<Instant> for Instant {
            type Output = Duration;
            fn sub(self, earlier: Instant) -> Duration {
                self.duration_since(earlier)
            }
        }

        /// The time of day, as the wall clock gives it (Rust's
        /// `SystemTime`). Needs the `clock` capability.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub struct SystemTime {
            nanos: u64,
        }

        /// 1970-01-01 00:00:00 UTC.
        pub const UNIX_EPOCH: SystemTime = SystemTime { nanos: 0 };

        /// A time before the one asked about, by how much.
        #[derive(Clone, Debug)]
        pub struct SystemTimeError(Duration);

        impl SystemTimeError {
            pub fn duration(&self) -> Duration {
                self.0
            }
        }

        impl super::fmt::Display for SystemTimeError {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                f.write_str("second time provided was later than self")
            }
        }

        impl super::error::Error for SystemTimeError {}

        impl SystemTime {
            pub const UNIX_EPOCH: SystemTime = SystemTime { nanos: 0 };
            pub fn now() -> SystemTime {
                SystemTime { nanos: clock_nanos(0) }
            }
            pub fn duration_since(&self, earlier: SystemTime) -> crate::Result<Duration, SystemTimeError> {
                if self.nanos >= earlier.nanos {
                    Ok(Duration::from_nanos(self.nanos - earlier.nanos))
                } else {
                    Err(SystemTimeError(Duration::from_nanos(earlier.nanos - self.nanos)))
                }
            }
            pub fn elapsed(&self) -> crate::Result<Duration, SystemTimeError> {
                SystemTime::now().duration_since(*self)
            }
        }

        /// `int`, then `frac` (of `digits` digits) without its trailing
        /// zeros, then `unit`: Rust's `Debug` for durations.
        fn decimal(f: &mut super::fmt::Formatter, int: u64, frac: u32, digits: u32, unit: &str) -> super::fmt::Result {
            if frac == 0 {
                return write!(f, "{}{}", int, unit);
            }
            let mut text = format!("{:0w$}", frac, w = digits as usize);
            while text.ends_with('0') {
                text.pop();
            }
            write!(f, "{}.{}{}", int, text, unit)
        }

        impl super::fmt::Debug for Duration {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if self.secs > 0 {
                    decimal(f, self.secs, self.nanos, 9, "s")
                } else if self.nanos >= 1_000_000 {
                    decimal(f, (self.nanos / 1_000_000) as u64, self.nanos % 1_000_000, 6, "ms")
                } else if self.nanos >= 1000 {
                    decimal(f, (self.nanos / 1000) as u64, self.nanos % 1000, 3, "µs")
                } else {
                    write!(f, "{}ns", self.nanos)
                }
            }
        }
    }

    /// The running thread: `sleep`. (Programs have one thread for now:
    /// docs/THREADS.md.)
    pub mod thread {
        use super::any::Any;
        use super::io;
        use super::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        use super::sync::Arc;
        use super::time::Duration;

        /// Waits for `dur` at least, as Rust's `thread::sleep` does
        /// (WASI's `poll_oneoff` on the monotonic clock). Needs the `clock`
        /// capability.
        pub fn sleep(dur: Duration) {
            // Nanoseconds, at most `u64::MAX` (584 years).
            let nanos = if dur.as_secs() >= 18_446_744_073 {
                18_446_744_073_709_551_615u64
            } else {
                dur.as_secs() * 1_000_000_000 + dur.subsec_nanos() as u64
            };
            if nanos == 0 {
                return;
            }
            // One subscription (48 bytes): user data, the tag 0 (a clock),
            // then the clock's id (1, monotonic), the timeout, its
            // precision and flags 0 (relative). Its event takes 32 bytes.
            let sub = crate::__alloc(48, 8);
            crate::__write(sub, 0u64);
            crate::__write(sub + 8, 0u64);
            crate::__write(sub + 16, 1u64);
            crate::__write(sub + 24, nanos);
            crate::__write(sub + 32, 0u64);
            crate::__write(sub + 40, 0u64);
            let event = crate::__alloc(32, 8);
            let count = crate::__alloc(4, 4);
            crate::__wasi_poll_oneoff(sub, event, 1, count);
            crate::__free(count, 4, 4);
            crate::__free(event, 32, 8);
            crate::__free(sub, 48, 8);
        }

        /// Lets other threads run first (WASI's `sched_yield`).
        pub fn yield_now() {
            crate::__wasi_sched_yield();
        }

        /// Whether this thread is unwinding from a panic (in a `drop`).
        pub fn panicking() -> bool {
            crate::__panicking()
        }

        /// A thread's name and id, which its `Thread`s share.
        struct Inner {
            name: Option<String>,
            id: u64,
        }

        /// A handle to a thread: its name and id (`thread::current()`,
        /// `JoinHandle::thread`).
        #[derive(Clone)]
        pub struct Thread {
            inner: Arc<Inner>,
        }

        impl Thread {
            /// Its name: `Some("main")` for the main thread, `None` for a
            /// thread started without one.
            pub fn name(&self) -> Option<&str> {
                match &self.inner.name {
                    Some(n) => Some(n.as_str()),
                    None => None,
                }
            }
            pub fn id(&self) -> ThreadId {
                ThreadId(self.inner.id)
            }
        }

        impl super::fmt::Debug for Thread {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "Thread {{ id: {:?}, name: {:?}, .. }}", self.id(), self.name())
            }
        }

        /// A thread's id, never another's while the program runs: 1 for
        /// the main thread, then in the order they're started.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub struct ThreadId(u64);

        /// The thread that calls it.
        pub fn current() -> Thread {
            let block = crate::__thread_current();
            if block == 0 {
                Thread { inner: Arc::new(Inner { name: Some(String::from("main")), id: 1 }) }
            } else {
                Thread { inner: Arc::__from_block(block) }
            }
        }

        /// What a thread hands back: what its function returned or its
        /// panic, once `done` is 1.
        struct Packet<T> {
            done: AtomicU32,
            result: Option<Result<T, Box<dyn Any + Send>>>,
            /// The `ScopeData` of the scope it was started in, or 0.
            scope: usize,
        }

        impl<T> Drop for Packet<T> {
            fn drop(&mut self) {
                if self.scope != 0 {
                    // A panic nothing joined makes the scope panic.
                    let panicked = match &self.result {
                        Some(Err(_)) => true,
                        _ => false,
                    };
                    let data: &ScopeData = crate::__mut(self.scope);
                    if panicked {
                        data.panicked.store(true, Ordering::SeqCst);
                    }
                    data.running.fetch_sub(1, Ordering::SeqCst);
                    crate::__notify(crate::__reinterpret::<&AtomicU32, usize>(&data.running), 1);
                }
            }
        }

        /// Waits until `word` isn't 0 any more.
        fn wait_set(word: &AtomicU32) {
            let at = crate::__reinterpret::<&AtomicU32, usize>(word);
            while word.load(Ordering::SeqCst) == 0 {
                crate::__wait(at, 0, -1);
            }
        }

        /// A thread's result, once `done`.
        fn take_result<T>(packet: &Arc<Packet<T>>) -> Result<T, Box<dyn Any + Send>> {
            wait_set(&packet.done);
            let p: &mut Packet<T> = crate::__mut(crate::__reinterpret::<&Packet<T>, usize>(&**packet));
            p.result.take().expect("a thread's result, taken once")
        }

        /// Owns a thread started by `spawn`: `join` waits for it to end.
        /// Dropping it lets the thread run on, detached.
        pub struct JoinHandle<T> {
            packet: Arc<Packet<T>>,
            thread: Thread,
        }

        impl<T> JoinHandle<T> {
            /// Waits for the thread to end: what its function returned, or
            /// `Err` with its panic's payload.
            pub fn join(self) -> Result<T, Box<dyn Any + Send>> {
                take_result(&self.packet)
            }
            pub fn thread(&self) -> &Thread {
                &self.thread
            }
            /// Whether its function has returned (or panicked).
            pub fn is_finished(&self) -> bool {
                self.packet.done.load(Ordering::SeqCst) != 0
            }
        }

        impl<T> super::fmt::Debug for JoinHandle<T> {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "JoinHandle {{ .. }}")
            }
        }

        /// The stack a thread gets when its `Builder` doesn't say: 1 MiB,
        /// as the main thread's.
        const DEFAULT_STACK: usize = 1048576;

        /// What a new thread calls: takes the function `start` put at `at`,
        /// and calls it.
        fn run<M: FnOnce()>(at: usize) {
            let main: M = crate::__read(at);
            crate::__free(at, crate::__size_of::<M>(), crate::__align_of::<M>());
            main();
        }

        /// Starts a thread running `main`: 0, or the host's error number.
        fn start<M: FnOnce()>(main: M, stack: usize, thread: usize) -> i32 {
            // On the heap, as this frame may be gone before it runs: the
            // host passes the thread its address.
            let at = crate::__alloc(crate::__size_of::<M>(), crate::__align_of::<M>());
            crate::__write(at, main);
            let f: fn(usize) = run::<M>;
            let errno = crate::__thread_spawn(f, at, stack, thread);
            if errno != 0 {
                let main: M = crate::__read(at);
                crate::__free(at, crate::__size_of::<M>(), crate::__align_of::<M>());
                crate::drop(main);
            }
            errno
        }

        /// Starts a thread calling `f` (in a scope, if `scope` isn't 0).
        fn spawn_in<F: FnOnce() -> T, T>(name: Option<String>, stack: Option<usize>, f: F, scope: usize) -> io::Result<JoinHandle<T>> {
            let thread = Thread { inner: Arc::new(Inner { name: name, id: crate::__thread_next_id() }) };
            let packet = Arc::new(Packet { done: AtomicU32::new(0), result: None, scope: scope });
            let their_thread = thread.clone();
            let their_packet = packet.clone();
            let block = Arc::__block(&their_thread.inner);
            let main = move || {
                let result = super::panic::catch_unwind(f);
                let p: &mut Packet<T> = crate::__mut(crate::__reinterpret::<&Packet<T>, usize>(&*their_packet));
                p.result = Some(result);
                their_packet.done.store(1, Ordering::SeqCst);
                crate::__notify(crate::__reinterpret::<&AtomicU32, usize>(&their_packet.done), 4294967295);
                drop(their_packet);
                drop(their_thread);
            };
            let stack = match stack {
                Some(size) => size,
                None => DEFAULT_STACK,
            };
            let errno = start(main, stack, block);
            if errno != 0 {
                return Err(super::io::wasi_error(errno));
            }
            Ok(JoinHandle { packet: packet, thread: thread })
        }

        /// Starts a thread calling `f`: its `JoinHandle` gives what `f`
        /// returns. Panics if the thread can't start (more threads than
        /// the program's `threads` grant allows at once).
        pub fn spawn<F: FnOnce() -> T + Send + 'static, T: Send + 'static>(f: F) -> JoinHandle<T> {
            Builder::new().spawn(f).expect("failed to spawn thread")
        }

        /// A thread's settings before it starts: its name and stack size.
        #[derive(Debug)]
        pub struct Builder {
            name: Option<String>,
            stack_size: Option<usize>,
        }

        impl Builder {
            pub fn new() -> Builder {
                Builder { name: None, stack_size: None }
            }
            pub fn name(self, name: String) -> Builder {
                Builder { name: Some(name), stack_size: self.stack_size }
            }
            /// Its stack, in bytes (1 MiB if not set).
            pub fn stack_size(self, size: usize) -> Builder {
                Builder { name: self.name, stack_size: Some(size) }
            }
            /// Starts the thread; `Err` if it can't start.
            pub fn spawn<F: FnOnce() -> T + Send + 'static, T: Send + 'static>(self, f: F) -> io::Result<JoinHandle<T>> {
                spawn_in(self.name, self.stack_size, f, 0)
            }
            /// Starts a thread in `scope`.
            pub fn spawn_scoped<'scope, 'env, F: FnOnce() -> T + Send + 'scope, T: Send + 'scope>(self, scope: &'scope Scope<'scope, 'env>, f: F) -> io::Result<ScopedJoinHandle<'scope, T>> {
                scope.start(self.name, self.stack_size, f)
            }
        }

        /// What a scope's threads share: how many are running, and whether
        /// one panicked without being joined.
        struct ScopeData {
            running: AtomicU32,
            panicked: AtomicBool,
        }

        /// Threads that may borrow from the function that made the scope
        /// (`thread::scope`): it waits for all of them before returning.
        pub struct Scope<'scope, 'env> {
            data: Arc<ScopeData>,
        }

        impl<'scope, 'env> Scope<'scope, 'env> {
            fn start<F: FnOnce() -> T, T>(&self, name: Option<String>, stack: Option<usize>, f: F) -> io::Result<ScopedJoinHandle<'scope, T>> {
                self.data.running.fetch_add(1, Ordering::SeqCst);
                let at = crate::__reinterpret::<&ScopeData, usize>(&*self.data);
                match spawn_in(name, stack, f, at) {
                    Ok(handle) => Ok(ScopedJoinHandle { handle: handle }),
                    Err(e) => {
                        self.data.running.fetch_sub(1, Ordering::SeqCst);
                        Err(e)
                    }
                }
            }
            /// Starts a thread in the scope, calling `f`, which may borrow
            /// what lives outside the scope.
            pub fn spawn<F: FnOnce() -> T + Send + 'scope, T: Send + 'scope>(&self, f: F) -> ScopedJoinHandle<'scope, T> {
                self.start(None, None, f).expect("failed to spawn thread")
            }
        }

        /// Owns a thread started in a scope: `join` waits for it.
        pub struct ScopedJoinHandle<'scope, T> {
            handle: JoinHandle<T>,
        }

        impl<'scope, T> ScopedJoinHandle<'scope, T> {
            pub fn join(self) -> Result<T, Box<dyn Any + Send>> {
                take_result(&self.handle.packet)
            }
            pub fn thread(&self) -> &Thread {
                &self.handle.thread
            }
            pub fn is_finished(&self) -> bool {
                self.handle.is_finished()
            }
        }

        /// Calls `f` with a scope for threads that borrow from here, and
        /// waits for every one started in it. Panics if one of them
        /// panicked and wasn't joined.
        pub fn scope<'env, F: FnOnce(&Scope) -> T, T>(f: F) -> T {
            let scope = Scope { data: Arc::new(ScopeData { running: AtomicU32::new(0), panicked: AtomicBool::new(false) }) };
            // By its address: what `f` returns doesn't borrow the scope.
            let at = crate::__reinterpret::<&Scope, usize>(&scope);
            let result = super::panic::catch_unwind(move || {
                let s: &Scope = crate::__mut(at);
                f(s)
            });
            let running = &scope.data.running;
            let at = crate::__reinterpret::<&AtomicU32, usize>(running);
            loop {
                let n = running.load(Ordering::SeqCst);
                if n == 0 {
                    break;
                }
                crate::__wait(at, n, -1);
            }
            match result {
                Err(payload) => super::panic::resume_unwind(payload),
                Ok(value) => {
                    if scope.data.panicked.load(Ordering::SeqCst) {
                        panic!("a scoped thread panicked");
                    }
                    value
                }
            }
        }
    }

    /// The running program: `exit`.
    pub mod process {
        //! Ending the program (`exit`), and running others (`Command`),
        //! those its sandbox lists (`process = ["git"]`). A program it
        //! runs isn't in the sandbox. There's no shell: the arguments go
        //! to the program as they are.

        use super::ffi::OsStr;
        use super::io::{self, Read, Write};
        use super::collections::BTreeMap;
        use super::path::Path;
        use crate::String;

        /// Ends the program now, with `code` as its exit status, as Rust's
        /// does. In a mod, it's a failure: a mod can't end the game.
        pub fn exit(code: i32) -> ! {
            crate::__exit(code);
            loop {}
        }

        /// Ends the program now, abnormally, as Rust's does: no
        /// destructors run, and it ends as `SIGABRT` ends a program (on
        /// Unix; status 3 on Windows). In a mod, it's a failure.
        pub fn abort() -> ! {
            crate::__abort();
            loop {}
        }

        /// The operating system's id for this program's process: its
        /// runner's. It needs no grant (a browser can't give it).
        pub fn id() -> u32 {
            crate::__process_self_id()
        }

        /// What `main` returns to say how the program ended: its status
        /// (`fn main() -> ExitCode`).
        #[derive(Clone, Copy, PartialEq, Eq)]
        #[lang = "exit_code"]
        pub struct ExitCode {
            code: u8,
        }

        impl ExitCode {
            /// Status 0.
            pub const SUCCESS: ExitCode = ExitCode { code: 0 };
            /// Status 1.
            pub const FAILURE: ExitCode = ExitCode { code: 1 };

        }

        /// `main`'s `ExitCode`: ends the program with its status, unless
        /// it's 0.
        #[lang = "exit_code_report"]
        pub fn __report_exit_code(code: ExitCode) {
            if code.code != 0 {
                crate::__exit(code.code as i32);
            }
        }

        impl super::fmt::Debug for ExitCode {
            /// As Rust on Unix shows it.
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "ExitCode(unix_exit_status({}))", self.code)
            }
        }

        impl crate::From<u8> for ExitCode {
            fn from(code: u8) -> ExitCode {
                ExitCode { code: code }
            }
        }

        fn error(errno: i32) -> io::Error {
            match errno {
                1001 => io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the sandbox doesn't let the program run this (its `process` grant lists what it may)",
                ),
                1002 => io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the sandbox doesn't let a program set this variable for what it runs (`PATH`, `LD_*` and others that choose what code it runs)",
                ),
                1003 => io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the sandbox doesn't give the program this directory",
                ),
                48 => io::Error::new(
                    io::ErrorKind::OutOfMemory,
                    "the program's output is more than its memory can hold",
                ),
                _ => io::wasi_error(errno),
            }
        }

        fn check(errno: i32) -> io::Result<()> {
            if errno == 0 { Ok(()) } else { Err(error(errno)) }
        }

        /// `text`'s length (4 bytes, little-endian), then its bytes.
        fn push_text(buf: &mut Vec<u8>, text: &str) {
            buf.extend_from_slice(&(text.len() as u32).to_le_bytes());
            buf.extend_from_slice(text.as_bytes());
        }

        /// How a child's input, output or error is set up: by `code` (0
        /// null, 1 inherited, 2 piped, 3 another child's pipe, `pipe`).
        #[derive(Debug)]
        pub struct Stdio {
            code: i32,
            pipe: u32,
        }

        impl crate::Drop for Stdio {
            fn drop(&mut self) {
                if self.pipe != 0 {
                    crate::__process_close(self.pipe);
                }
            }
        }

        impl Stdio {
            /// Gives the pipe to what it's set up for.
            fn take(self) -> (i32, u32) {
                let parts = (self.code, self.pipe);
                super::mem::forget(self);
                parts
            }
        }

        /// One child's output as another's input (`a | b`): `Stdio::from(
        /// a.stdout.take().unwrap())`.
        impl crate::From<ChildStdout> for Stdio {
            fn from(pipe: ChildStdout) -> Stdio {
                let handle = pipe.handle;
                super::mem::forget(pipe);
                Stdio { code: 3, pipe: handle }
            }
        }

        impl crate::From<ChildStderr> for Stdio {
            fn from(pipe: ChildStderr) -> Stdio {
                let handle = pipe.handle;
                super::mem::forget(pipe);
                Stdio { code: 3, pipe: handle }
            }
        }

        impl crate::From<ChildStdin> for Stdio {
            fn from(pipe: ChildStdin) -> Stdio {
                let handle = pipe.handle;
                super::mem::forget(pipe);
                Stdio { code: 3, pipe: handle }
            }
        }

        impl Stdio {
            /// A pipe the program reads or writes (`child.stdout`).
            pub fn piped() -> Stdio {
                Stdio { code: 2, pipe: 0 }
            }

            /// The program's own (its input only if its sandbox gives it
            /// `stdin`).
            pub fn inherit() -> Stdio {
                Stdio { code: 1, pipe: 0 }
            }

            /// Nothing: no input, and output that goes nowhere.
            pub fn null() -> Stdio {
                Stdio { code: 0, pipe: 0 }
            }
        }

        /// A program to run: what, with which arguments, environment and
        /// folder. Running it needs the sandbox to list it
        /// (`process = ["git"]`).
        pub struct Command {
            program: String,
            args: Vec<String>,
            /// Whether the environment starts empty, and the variables set
            /// (`Some`) or removed (`None`) since, by name, as Rust keeps
            /// them.
            clear: bool,
            vars: BTreeMap<String, Option<String>>,
            dir: Option<String>,
            /// How each is set up, and the pipe it's given (see `Stdio`).
            stdin: Option<(i32, u32)>,
            stdout: Option<(i32, u32)>,
            stderr: Option<(i32, u32)>,
        }

        /// It keeps the pipes it's given (it may start again): closed with it.
        impl crate::Drop for Command {
            fn drop(&mut self) {
                for set in [self.stdin, self.stdout, self.stderr] {
                    if let Some((3, pipe)) = set {
                        crate::__process_close(pipe);
                    }
                }
            }
        }

        impl Command {
            /// `program`, to be run: a name, found on the `PATH`, or a
            /// path.
            pub fn new<S: AsRef<OsStr>>(program: S) -> Command {
                Command {
                    program: String::from(program.as_ref().__text()),
                    args: Vec::new(),
                    clear: false,
                    vars: BTreeMap::new(),
                    dir: None,
                    stdin: None,
                    stdout: None,
                    stderr: None,
                }
            }

            pub fn arg<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Command {
                self.args.push(String::from(arg.as_ref().__text()));
                self
            }

            pub fn args<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(&mut self, args: I) -> &mut Command {
                for arg in args {
                    self.args.push(String::from(arg.as_ref().__text()));
                }
                self
            }

            /// Sets a variable in the program's environment, which is
            /// otherwise this one's host's.
            pub fn env<K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, key: K, val: V) -> &mut Command {
                self.vars.insert(String::from(key.as_ref().__text()), Some(String::from(val.as_ref().__text())));
                self
            }

            pub fn envs<I: IntoIterator<Item = (K, V)>, K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, vars: I) -> &mut Command {
                for (key, val) in vars {
                    self.vars.insert(String::from(key.as_ref().__text()), Some(String::from(val.as_ref().__text())));
                }
                self
            }

            pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) -> &mut Command {
                let key = String::from(key.as_ref().__text());
                if self.clear {
                    self.vars.remove(&key);
                } else {
                    self.vars.insert(key, None);
                }
                self
            }

            /// Starts the program with no variables but those set after.
            pub fn env_clear(&mut self) -> &mut Command {
                self.clear = true;
                self.vars.clear();
                self
            }

            /// Runs it in `dir`, one of the program's directories (`fs`).
            pub fn current_dir<P: AsRef<Path>>(&mut self, dir: P) -> &mut Command {
                self.dir = Some(String::from(dir.as_ref().__text()));
                self
            }

            pub fn stdin<T: crate::Into<Stdio>>(&mut self, cfg: T) -> &mut Command {
                if let Some((3, pipe)) = self.stdin {
                    crate::__process_close(pipe);
                }
                self.stdin = Some(cfg.into().take());
                self
            }

            pub fn stdout<T: crate::Into<Stdio>>(&mut self, cfg: T) -> &mut Command {
                if let Some((3, pipe)) = self.stdout {
                    crate::__process_close(pipe);
                }
                self.stdout = Some(cfg.into().take());
                self
            }

            pub fn stderr<T: crate::Into<Stdio>>(&mut self, cfg: T) -> &mut Command {
                if let Some((3, pipe)) = self.stderr {
                    crate::__process_close(pipe);
                }
                self.stderr = Some(cfg.into().take());
                self
            }

            pub fn get_program(&self) -> &OsStr {
                OsStr::__from_str(self.program.as_str())
            }

            /// Its arguments, without the program.
            pub fn get_args(&self) -> CommandArgs<'_> {
                CommandArgs { args: &self.args, i: 0 }
            }

            /// The variables set (`Some`) or removed (`None`) for it, by
            /// name, not those it otherwise gets from this program's host.
            pub fn get_envs(&self) -> CommandEnvs<'_> {
                CommandEnvs { vars: self.vars.iter() }
            }

            pub fn get_current_dir(&self) -> Option<&Path> {
                match &self.dir {
                    Some(d) => Some(Path::new(d.as_str())),
                    None => None,
                }
            }

            /// Starts it, with what isn't set up (`stdin`, ...) as
            /// `default` (each two bits, as the host takes them).
            fn start(&self, default: i32) -> io::Result<Child> {
                let mut args: Vec<u8> = Vec::new();
                for a in &self.args {
                    push_text(&mut args, a.as_str());
                }
                // The changes, as the host takes them: 0 clears, 1 sets (a
                // name and a value), 2 removes (a name).
                let mut env: Vec<u8> = Vec::new();
                if self.clear {
                    env.push(0);
                }
                for (key, val) in &self.vars {
                    match val {
                        Some(v) => {
                            env.push(1);
                            push_text(&mut env, key.as_str());
                            push_text(&mut env, v.as_str());
                        }
                        None => {
                            env.push(2);
                            push_text(&mut env, key.as_str());
                        }
                    }
                }
                let code = |set: Option<(i32, u32)>, default: i32| match set {
                    Some((code, _)) => code,
                    None => default,
                };
                let pipe = |set: Option<(i32, u32)>| match set {
                    Some((3, pipe)) => pipe,
                    _ => 0,
                };
                let stdio = code(self.stdin, default & 3)
                    | (code(self.stdout, (default >> 2) & 3) << 2)
                    | (code(self.stderr, (default >> 4) & 3) << 4);
                let (dir, dir_len) = match &self.dir {
                    Some(d) => (crate::__str_ptr(d.as_str()), d.len() as i32),
                    None => (0, -1),
                };
                // (The pipes it's given go in at `out`, after the child's
                // handle: the host gives the child a copy, this `Command`
                // keeps them and closes them when dropped.)
                let out = crate::__alloc(16, 4);
                crate::__write(out, 0u32);
                crate::__write(out + 4, pipe(self.stdin));
                crate::__write(out + 8, pipe(self.stdout));
                crate::__write(out + 12, pipe(self.stderr));
                let errno = crate::__process_spawn(
                    crate::__str_ptr(self.program.as_str()),
                    self.program.len(),
                    args.__addr(),
                    args.len(),
                    env.__addr(),
                    env.len(),
                    dir,
                    dir_len,
                    stdio,
                    out,
                );
                let handle: u32 = crate::__read(out);
                let stdin: u32 = crate::__read(out + 4);
                let stdout: u32 = crate::__read(out + 8);
                let stderr: u32 = crate::__read(out + 12);
                crate::__free(out, 16, 4);
                check(errno)?;
                Ok(Child {
                    handle: handle,
                    stdin: if stdin == 0 { None } else { Some(ChildStdin { handle: stdin }) },
                    stdout: if stdout == 0 { None } else { Some(ChildStdout { handle: stdout }) },
                    stderr: if stderr == 0 { None } else { Some(ChildStderr { handle: stderr }) },
                })
            }

            /// Starts it, sharing this program's input, output and error
            /// unless set up otherwise.
            pub fn spawn(&mut self) -> io::Result<Child> {
                self.start(1 | (1 << 2) | (1 << 4))
            }

            /// Runs it to its end, with no input, and gives what it wrote
            /// (unless set up otherwise).
            pub fn output(&mut self) -> io::Result<Output> {
                let child = self.start(0 | (2 << 2) | (2 << 4))?;
                child.wait_with_output()
            }

            /// Runs it to its end, sharing this program's input, output and
            /// error unless set up otherwise.
            pub fn status(&mut self) -> io::Result<ExitStatus> {
                let mut child = self.spawn()?;
                child.wait()
            }
        }

        /// A command's arguments (`Command::get_args`).
        #[derive(Debug)]
        pub struct CommandArgs<'a> {
            args: &'a Vec<String>,
            i: usize,
        }

        impl<'a> Iterator for CommandArgs<'a> {
            type Item = &'a OsStr;
            fn next(&mut self) -> Option<&'a OsStr> {
                let arg = self.args.get(self.i)?;
                self.i += 1;
                Some(OsStr::__from_str(arg.as_str()))
            }
            fn size_hint(&self) -> (usize, Option<usize>) {
                let n = self.args.len() - self.i;
                (n, Some(n))
            }
        }

        impl<'a> ExactSizeIterator for CommandArgs<'a> {
            fn len(&self) -> usize {
                self.args.len() - self.i
            }
        }

        /// The variables a command sets and removes (`Command::get_envs`).
        #[derive(Debug)]
        pub struct CommandEnvs<'a> {
            vars: super::collections::btree_map::Iter<'a, String, Option<String>>,
        }

        impl<'a> Iterator for CommandEnvs<'a> {
            type Item = (&'a OsStr, Option<&'a OsStr>);
            fn next(&mut self) -> Option<(&'a OsStr, Option<&'a OsStr>)> {
                let (key, val) = self.vars.next()?;
                let val = match val {
                    Some(v) => Some(OsStr::__from_str(v.as_str())),
                    None => None,
                };
                Some((OsStr::__from_str(key.as_str()), val))
            }
        }

        impl super::fmt::Debug for Command {
            /// As Rust on Unix shows it: as a shell would run it (`cd`,
            /// `env`, the variables, the program and its arguments).
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if let Some(dir) = &self.dir {
                    write!(f, "cd {:?} && ", dir)?;
                }
                if self.clear {
                    write!(f, "env -i ")?;
                } else {
                    let mut removed = false;
                    for (key, val) in &self.vars {
                        if val.is_none() {
                            if !removed {
                                write!(f, "env ")?;
                                removed = true;
                            }
                            write!(f, "-u {} ", key)?;
                        }
                    }
                }
                for (key, val) in &self.vars {
                    if let Some(v) = val {
                        write!(f, "{}={:?} ", key, v)?;
                    }
                }
                write!(f, "{:?}", self.program)?;
                for a in &self.args {
                    write!(f, " {:?}", a)?;
                }
                Ok(())
            }
        }

        /// A running program (`Command::spawn`). Dropping it doesn't stop
        /// it.
        #[derive(Debug)]
        pub struct Child {
            handle: u32,
            pub stdin: Option<ChildStdin>,
            pub stdout: Option<ChildStdout>,
            pub stderr: Option<ChildStderr>,
        }

        fn status_at(at: usize) -> ExitStatus {
            let kind: u32 = crate::__read(at);
            let value: u32 = crate::__read(at + 4);
            ExitStatus { kind: kind, value: value }
        }

        impl Child {
            /// Its process id.
            pub fn id(&self) -> u32 {
                let out = crate::__alloc(4, 4);
                crate::__process_id(self.handle, out);
                let id: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                id
            }

            /// Stops it (nothing if it has ended).
            pub fn kill(&mut self) -> io::Result<()> {
                check(crate::__process_kill(self.handle))
            }

            /// Waits for it to end, closing its input first.
            pub fn wait(&mut self) -> io::Result<ExitStatus> {
                let _ = self.stdin.take();
                let out = crate::__alloc(8, 4);
                let errno = crate::__process_wait(self.handle, out);
                let status = status_at(out);
                crate::__free(out, 8, 4);
                check(errno)?;
                Ok(status)
            }

            /// How it ended, if it has, without waiting.
            pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
                let out = crate::__alloc(12, 4);
                let errno = crate::__process_try_wait(self.handle, out);
                let done: u32 = crate::__read(out);
                let status = status_at(out + 4);
                crate::__free(out, 12, 4);
                check(errno)?;
                Ok(if done == 1 { Some(status) } else { None })
            }

            /// Waits for it to end, reading what it writes to its piped
            /// output and error meanwhile (both at once, so it can't wait
            /// forever on one), after closing its input.
            pub fn wait_with_output(mut self) -> io::Result<Output> {
                let _ = self.stdin.take();
                let out = match self.stdout.take() {
                    Some(p) => {
                        let h = p.handle;
                        super::mem::forget(p);
                        h
                    }
                    None => 0,
                };
                let err = match self.stderr.take() {
                    Some(p) => {
                        let h = p.handle;
                        super::mem::forget(p);
                        h
                    }
                    None => 0,
                };
                let result = crate::__alloc(16, 4);
                let errno = crate::__process_wait_output(self.handle, out, err, result);
                let status = status_at(result);
                let out_len: u32 = crate::__read(result + 8);
                let err_len: u32 = crate::__read(result + 12);
                crate::__free(result, 16, 4);
                // (On failure the host has closed the pipes.)
                if errno != 0 {
                    return Err(error(errno));
                }
                let stdout = take(out, out_len as usize);
                let stderr = take(err, err_len as usize);
                Ok(Output { status: status, stdout: stdout, stderr: stderr })
            }
        }

        /// What `wait_output` read from the pipe `handle` (0: none).
        fn take(handle: u32, len: usize) -> Vec<u8> {
            let mut bytes: Vec<u8> = Vec::with_capacity(len);
            if handle != 0 {
                crate::__process_take(handle, bytes.__addr());
                bytes.__set_len(len);
            }
            bytes
        }

        impl crate::Drop for Child {
            fn drop(&mut self) {
                crate::__process_close(self.handle);
            }
        }

        /// A child's input, which it reads. Its end when it's dropped.
        #[derive(Debug)]
        pub struct ChildStdin {
            handle: u32,
        }

        impl Write for ChildStdin {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                let out = crate::__alloc(4, 4);
                let errno = crate::__process_write(self.handle, buf.__addr(), buf.len(), out);
                let n: u32 = crate::__read(out);
                crate::__free(out, 4, 4);
                check(errno)?;
                Ok(n as usize)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl crate::Drop for ChildStdin {
            fn drop(&mut self) {
                crate::__process_close(self.handle);
            }
        }

        fn read_pipe(handle: u32, buf: &mut [u8]) -> io::Result<usize> {
            let out = crate::__alloc(4, 4);
            let errno = crate::__process_read(handle, buf.__addr(), buf.len(), out);
            let n: u32 = crate::__read(out);
            crate::__free(out, 4, 4);
            check(errno)?;
            Ok(n as usize)
        }

        /// A child's output, which it writes.
        #[derive(Debug)]
        pub struct ChildStdout {
            handle: u32,
        }

        impl Read for ChildStdout {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                read_pipe(self.handle, buf)
            }
        }

        impl io::BufRead for ChildStdout {}

        impl crate::Drop for ChildStdout {
            fn drop(&mut self) {
                crate::__process_close(self.handle);
            }
        }

        /// A child's error output.
        #[derive(Debug)]
        pub struct ChildStderr {
            handle: u32,
        }

        impl Read for ChildStderr {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                read_pipe(self.handle, buf)
            }
        }

        impl io::BufRead for ChildStderr {}

        impl crate::Drop for ChildStderr {
            fn drop(&mut self) {
                crate::__process_close(self.handle);
            }
        }

        /// How a program ended: its exit code, or (on Unix) the signal
        /// that ended it.
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub struct ExitStatus {
            /// 0: it exited with `value`; 1: signal `value` ended it.
            kind: u32,
            value: u32,
        }

        impl ExitStatus {
            /// Whether it exited with 0.
            pub fn success(&self) -> bool {
                self.kind == 0 && self.value == 0
            }

            /// Its exit code; `None` if a signal ended it.
            pub fn code(&self) -> Option<i32> {
                if self.kind == 0 { Some(self.value as i32) } else { None }
            }
        }

        /// The name Linux gives signal `n`.
        fn signal_name(n: u32) -> &'static str {
            match n {
                1 => "SIGHUP",
                2 => "SIGINT",
                3 => "SIGQUIT",
                4 => "SIGILL",
                5 => "SIGTRAP",
                6 => "SIGABRT",
                7 => "SIGBUS",
                8 => "SIGFPE",
                9 => "SIGKILL",
                10 => "SIGUSR1",
                11 => "SIGSEGV",
                12 => "SIGUSR2",
                13 => "SIGPIPE",
                14 => "SIGALRM",
                15 => "SIGTERM",
                _ => "",
            }
        }

        impl super::fmt::Display for ExitStatus {
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                if self.kind == 0 {
                    write!(f, "exit status: {}", self.value as i32)
                } else if signal_name(self.value).is_empty() {
                    write!(f, "signal: {}", self.value)
                } else {
                    write!(f, "signal: {} ({})", self.value, signal_name(self.value))
                }
            }
        }

        impl super::fmt::Debug for ExitStatus {
            /// As Rust on Linux shows it: the status `wait` gives.
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                let raw = if self.kind == 0 { (self.value & 255) << 8 } else { self.value };
                write!(f, "ExitStatus(unix_wait_status({}))", raw)
            }
        }

        /// What a program that ran to its end wrote, and how it ended
        /// (`Command::output`).
        #[derive(Clone, PartialEq, Eq)]
        pub struct Output {
            pub status: ExitStatus,
            pub stdout: Vec<u8>,
            pub stderr: Vec<u8>,
        }

        impl super::fmt::Debug for Output {
            /// As Rust shows it: the output as text where it's UTF-8.
            fn fmt(&self, f: &mut super::fmt::Formatter) -> super::fmt::Result {
                write!(f, "Output {{ status: {:?}, stdout: ", self.status)?;
                match crate::__str_from_utf8(&self.stdout) {
                    Ok(s) => write!(f, "{:?}", s)?,
                    Err(_) => write!(f, "{:?}", self.stdout)?,
                }
                write!(f, ", stderr: ")?;
                match crate::__str_from_utf8(&self.stderr) {
                    Ok(s) => write!(f, "{:?}", s)?,
                    Err(_) => write!(f, "{:?}", self.stderr)?,
                }
                write!(f, " }}")
            }
        }
    }

    /// Comparing: `Ordering`, what `cmp` and `partial_cmp` return.
    pub mod cmp {
        /// A value that sorts the other way round: `v.sort_by_key(|x|
        /// Reverse(*x))` sorts from largest to smallest.
        #[derive(Debug, Clone, Copy)]
        pub struct Reverse<T>(pub T);

        impl<T: PartialEq> PartialEq for Reverse<T> {
            fn eq(&self, other: &Reverse<T>) -> bool {
                self.0 == other.0
            }
        }

        impl<T: PartialOrd> PartialOrd for Reverse<T> {
            fn partial_cmp(&self, other: &Reverse<T>) -> Option<Ordering> {
                if other.0 < self.0 {
                    Some(Ordering::Less)
                } else if other.0 > self.0 {
                    Some(Ordering::Greater)
                } else if other.0 == self.0 {
                    Some(Ordering::Equal)
                } else {
                    None
                }
            }
        }

        impl<T: Ord> Ord for Reverse<T> {
            fn cmp(&self, other: &Reverse<T>) -> Ordering {
                if other.0 < self.0 {
                    Ordering::Less
                } else if other.0 > self.0 {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            }
        }

        /// Boxes compare as their values. The compiler calls these for a box
        /// in a `#[derive(PartialOrd, Ord)]` type that holds itself
        /// (`Neg(Box<Expr>)`), so it's compared call by call.
        impl<T: PartialOrd> PartialOrd for crate::Box<T> {
            fn partial_cmp(&self, other: &crate::Box<T>) -> Option<Ordering> {
                let (a, b): (&T, &T) = (&**self, &**other);
                if a < b {
                    Some(Ordering::Less)
                } else if a > b {
                    Some(Ordering::Greater)
                } else if a == b {
                    Some(Ordering::Equal)
                } else {
                    None
                }
            }
        }

        impl<T: Ord> Ord for crate::Box<T> {
            fn cmp(&self, other: &crate::Box<T>) -> Ordering {
                let (a, b): (&T, &T) = (&**self, &**other);
                if a < b {
                    Ordering::Less
                } else if a > b {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            }
        }

        /// How one value compares with another.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        #[lang = "ordering"]
        pub enum Ordering {
            Less = -1,
            Equal = 0,
            Greater = 1,
        }

        impl Ordering {
            /// Whether it's `Equal`.
            pub fn is_eq(self) -> bool {
                self == Ordering::Equal
            }
            /// Whether it isn't `Equal`.
            pub fn is_ne(self) -> bool {
                self != Ordering::Equal
            }
            /// Whether it's `Less`.
            pub fn is_lt(self) -> bool {
                self == Ordering::Less
            }
            /// Whether it's `Greater`.
            pub fn is_gt(self) -> bool {
                self == Ordering::Greater
            }
            /// Whether it's `Less` or `Equal`.
            pub fn is_le(self) -> bool {
                self != Ordering::Greater
            }
            /// Whether it's `Greater` or `Equal`.
            pub fn is_ge(self) -> bool {
                self != Ordering::Less
            }
            /// `Less` for `Greater` and the other way round.
            pub fn reverse(self) -> Ordering {
                match self {
                    Ordering::Less => Ordering::Greater,
                    Ordering::Equal => Ordering::Equal,
                    Ordering::Greater => Ordering::Less,
                }
            }
            /// This, or `other` if this is `Equal`: compare by one thing,
            /// then another.
            pub fn then(self, other: Ordering) -> Ordering {
                if self == Ordering::Equal { other } else { self }
            }
            /// This, or what `f` gives if this is `Equal`.
            pub fn then_with<F: FnOnce() -> Ordering>(self, f: F) -> Ordering {
                if self == Ordering::Equal { f() } else { self }
            }
        }

        /// The larger of two values (`b` if they're equal). Also `Ord`'s
        /// `a.max(b)`, which the compiler calls this for.
        #[lang = "cmp_max"]
        pub fn max<T>(a: T, b: T) -> T {
            if b >= a { b } else { a }
        }

        /// The smaller of two values (`a` if they're equal). Also `Ord`'s
        /// `a.min(b)`.
        #[lang = "cmp_min"]
        pub fn min<T>(a: T, b: T) -> T {
            if b < a { b } else { a }
        }

        /// `Ord`'s `v.clamp(min, max)`: `min` if `v` is less, `max` if it's
        /// greater, otherwise `v`. Panics unless `min <= max`, as Rust's.
        #[lang = "cmp_clamp"]
        pub fn __clamp<T>(v: T, min: T, max: T) -> T {
            assert!(min <= max);
            if v < min { min } else if v > max { max } else { v }
        }

        // For the compiler: comparisons, which it computes as -1, 0 or 1,
        // as `Ordering`s and back.

        /// `Less`, `Equal` or `Greater` for -1, 0 or 1.
        #[lang = "ordering_from_sign"]
        pub fn ordering_from_sign(c: i32) -> Ordering {
            if c < 0 {
                Ordering::Less
            } else if c == 0 {
                Ordering::Equal
            } else {
                Ordering::Greater
            }
        }

        /// `Some` ordering for -1, 0 or 1.
        #[lang = "partial_ordering_from_sign"]
        pub fn partial_ordering_from_sign(c: i32) -> Option<Ordering> {
            Some(ordering_from_sign(c))
        }

        /// -1, 0 or 1 for `Less`, `Equal` or `Greater`.
        #[lang = "sign_of_ordering"]
        pub fn sign_of_ordering(o: Ordering) -> i32 {
            match o {
                Ordering::Less => -1,
                Ordering::Equal => 0,
                Ordering::Greater => 1,
            }
        }

        /// -1, 0 or 1 for `Some` ordering; 0 for `None`.
        #[lang = "sign_of_partial_ordering"]
        pub fn sign_of_partial_ordering(o: Option<Ordering>) -> i32 {
            match o {
                Some(o) => sign_of_ordering(o),
                None => 0,
            }
        }

        /// Whether `a op b` holds, from `a.partial_cmp(&b)`: `op` is 0 for
        /// `<`, 1 for `<=`, 2 for `>` and 3 for `>=`. Nothing holds for
        /// values that don't compare (`None`).
        #[lang = "partial_ordering_holds"]
        pub fn partial_ordering_holds(o: Option<Ordering>, op: u32) -> bool {
            match o {
                Some(Ordering::Less) => op <= 1,
                Some(Ordering::Equal) => op == 1 || op == 3,
                Some(Ordering::Greater) => op >= 2,
                None => false,
            }
        }
    }
}

/// Rust's `core` paths: the parts of `std` that don't allocate.
pub mod core {
    pub use crate::std::{any, array, cmp, convert, f32, f64, fmt, iter, num, ops, option, panic, result, str};
}

/// Rust's `alloc` paths: the parts of `std` that allocate.
pub mod alloc {
    pub use crate::std::{borrow, boxed, collections, fmt, string, vec};
}

/// TLS over a `TcpStream`, as the `native-tls` crate gives it: the host
/// does the handshake and the encryption (rustls), and checks the server's
/// certificate against Mozilla's roots and any the program adds. TLS runs
/// over a connection the sandbox's `net` grant allowed, so it needs no
/// grant of its own.
///
/// ```ignore
/// let tcp = std::net::TcpStream::connect("example.com:443")?;
/// let mut tls = native_tls::TlsConnector::new()?.connect("example.com", tcp)?;
/// tls.write_all(b"GET / HTTP/1.1\r\nHost: example.com\r\n\r\n")?;
/// ```
pub mod native_tls {
    use crate::std::fmt;
    use crate::std::io::{self, Read, Write};
    use crate::std::net::TcpStream;

    /// What went wrong setting up TLS, or in a handshake: the host's
    /// message.
    pub struct Error {
        message: crate::String,
    }

    impl fmt::Debug for Error {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "Error({:?})", self.message)
        }
    }

    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str(&self.message)
        }
    }

    impl crate::std::error::Error for Error {}

    /// `native_tls`'s results.
    pub type Result<T> = crate::Result<T, Error>;

    /// A certificate the program trusts (`add_root_certificate`), in PEM
    /// or DER.
    #[derive(Clone, Debug)]
    pub struct Certificate {
        pem: bool,
        bytes: crate::Vec<u8>,
    }

    impl Certificate {
        /// A certificate in PEM (`-----BEGIN CERTIFICATE-----`).
        pub fn from_pem(buf: &[u8]) -> Result<Certificate> {
            let text = crate::String::from_utf8_lossy(buf).to_string();
            if !text.contains("-----BEGIN CERTIFICATE-----") {
                return Err(Error { message: "no certificate in this PEM".to_string() });
            }
            Ok(Certificate { pem: true, bytes: buf.to_vec() })
        }

        /// A certificate in DER (an ASN.1 sequence).
        pub fn from_der(der: &[u8]) -> Result<Certificate> {
            if der.len() < 2 || der[0] != 0x30 {
                return Err(Error { message: "not a certificate in DER".to_string() });
            }
            Ok(Certificate { pem: false, bytes: der.to_vec() })
        }
    }

    /// What a `TlsConnector` checks and trusts: `TlsConnector::builder()`.
    #[derive(Clone, Debug)]
    pub struct TlsConnectorBuilder {
        roots: crate::Vec<Certificate>,
        built_in_roots: bool,
        invalid_certs: bool,
        invalid_hostnames: bool,
    }

    impl TlsConnectorBuilder {
        /// Trusts `cert` too, as a root.
        pub fn add_root_certificate(&mut self, cert: Certificate) -> &mut TlsConnectorBuilder {
            self.roots.push(cert);
            self
        }

        /// Trusts only the roots added, not Mozilla's.
        pub fn disable_built_in_roots(&mut self, disable: bool) -> &mut TlsConnectorBuilder {
            self.built_in_roots = !disable;
            self
        }

        /// Accepts any certificate. Anyone between the program and the
        /// server can then read and change what they send.
        pub fn danger_accept_invalid_certs(&mut self, accept: bool) -> &mut TlsConnectorBuilder {
            self.invalid_certs = accept;
            self
        }

        /// Accepts a trusted certificate for another name.
        pub fn danger_accept_invalid_hostnames(&mut self, accept: bool) -> &mut TlsConnectorBuilder {
            self.invalid_hostnames = accept;
            self
        }

        pub fn build(&self) -> Result<TlsConnector> {
            Ok(TlsConnector {
                roots: self.roots.clone(),
                built_in_roots: self.built_in_roots,
                invalid_certs: self.invalid_certs,
                invalid_hostnames: self.invalid_hostnames,
            })
        }
    }

    /// Starts TLS over connections: `TlsConnector::new()?.connect(domain,
    /// tcp)`.
    #[derive(Clone, Debug)]
    pub struct TlsConnector {
        roots: crate::Vec<Certificate>,
        built_in_roots: bool,
        invalid_certs: bool,
        invalid_hostnames: bool,
    }

    /// What TLS runs over. (`native-tls` takes any `Read + Write`; here the
    /// host does TLS, over a connection it opened: a `TcpStream`.)
    pub trait TlsTransport: Read + Write {
        fn __handle(&self) -> u32;
    }

    impl TlsTransport for TcpStream {
        fn __handle(&self) -> u32 {
            TcpStream::__handle(self)
        }
    }

    impl TlsConnector {
        /// A connector that checks certificates against Mozilla's roots.
        pub fn new() -> Result<TlsConnector> {
            TlsConnector::builder().build()
        }

        pub fn builder() -> TlsConnectorBuilder {
            TlsConnectorBuilder {
                roots: crate::Vec::new(),
                built_in_roots: true,
                invalid_certs: false,
                invalid_hostnames: false,
            }
        }

        /// TLS over `stream` to the server named `domain`, whose certificate
        /// must be for that name: the handshake is done when it returns.
        pub fn connect<S: TlsTransport>(
            &self,
            domain: &str,
            stream: S,
        ) -> crate::Result<TlsStream<S>, HandshakeError<S>> {
            let mut roots: crate::Vec<u8> = crate::Vec::new();
            for cert in &self.roots {
                roots.push(if cert.pem { 1 } else { 0 });
                roots.extend_from_slice(&(cert.bytes.len() as u32).to_le_bytes());
                roots.extend_from_slice(&cert.bytes);
            }
            let mut flags = 0;
            if !self.built_in_roots {
                flags = flags | 1;
            }
            if self.invalid_certs {
                flags = flags | 2;
            }
            if self.invalid_hostnames {
                flags = flags | 4;
            }
            let out = crate::__alloc(4, 4);
            let msg = crate::__alloc(512, 1);
            let msg_len = crate::__alloc(4, 4);
            let errno = crate::__net_tls_connect(
                stream.__handle(),
                crate::__str_ptr(domain),
                domain.len(),
                roots.__addr(),
                roots.len(),
                flags,
                out,
                msg,
                512,
                msg_len,
            );
            let handle: u32 = crate::__read(out);
            let message = if errno == 0 {
                crate::String::new()
            } else {
                let n: u32 = crate::__read(msg_len);
                crate::__str_from(msg, n as usize).to_string()
            };
            crate::__free(out, 4, 4);
            crate::__free(msg, 512, 1);
            crate::__free(msg_len, 4, 4);
            if errno != 0 {
                let message = if message.is_empty() {
                    io::wasi_error(errno).to_string()
                } else {
                    message
                };
                return Err(HandshakeError::Failure(Error { message: message }));
            }
            Ok(TlsStream { handle: handle, stream: stream })
        }
    }

    /// A handshake that failed. (`WouldBlock` is `native-tls`'s for
    /// connections that don't block; Oxeon's can't be resumed, so one that
    /// would block on such a connection is a `Failure` carrying `EAGAIN`'s
    /// message.)
    pub enum HandshakeError<S> {
        Failure(Error),
        WouldBlock(MidHandshakeTlsStream<S>),
    }

    impl<S> fmt::Debug for HandshakeError<S> {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            match self {
                HandshakeError::Failure(e) => write!(f, "Failure({:?})", e),
                HandshakeError::WouldBlock(_) => f.write_str("WouldBlock(..)"),
            }
        }
    }

    impl<S> fmt::Display for HandshakeError<S> {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            match self {
                HandshakeError::Failure(e) => write!(f, "{}", e),
                HandshakeError::WouldBlock(_) => f.write_str("the handshake was interrupted"),
            }
        }
    }

    impl<S> crate::std::error::Error for HandshakeError<S> {}

    impl<S> crate::From<Error> for HandshakeError<S> {
        fn from(e: Error) -> HandshakeError<S> {
            HandshakeError::Failure(e)
        }
    }

    /// A handshake not finished yet (never, here: see `HandshakeError`).
    pub struct MidHandshakeTlsStream<S> {
        stream: S,
    }

    impl<S> MidHandshakeTlsStream<S> {
        pub fn get_ref(&self) -> &S {
            &self.stream
        }
    }

    /// A TLS stream over a connection: what it reads and writes is
    /// decrypted and encrypted by the host. Closed when it's dropped.
    pub struct TlsStream<S> {
        handle: u32,
        stream: S,
    }

    impl<S> TlsStream<S> {
        /// The connection it runs over (for `peer_addr`, timeouts, ...).
        pub fn get_ref(&self) -> &S {
            &self.stream
        }

        pub fn get_mut(&mut self) -> &mut S {
            &mut self.stream
        }

        /// Tells the server it's done (TLS's `close_notify`).
        pub fn shutdown(&mut self) -> io::Result<()> {
            let errno = crate::__net_tcp_shutdown(self.handle, 2);
            if errno == 0 { Ok(()) } else { Err(io::wasi_error(errno)) }
        }
    }

    impl<S: fmt::Debug> fmt::Debug for TlsStream<S> {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "TlsStream {{ stream: {:?} }}", self.stream)
        }
    }

    impl<S> Read for TlsStream<S> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let out = crate::__alloc(4, 4);
            let errno = crate::__net_tcp_read(self.handle, buf.__addr(), buf.len(), out);
            let n: u32 = crate::__read(out);
            crate::__free(out, 4, 4);
            if errno != 0 {
                return Err(io::wasi_error(errno));
            }
            Ok(n as usize)
        }
    }

    impl<S> Write for TlsStream<S> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let out = crate::__alloc(4, 4);
            let errno = crate::__net_tcp_write(self.handle, buf.__addr(), buf.len(), out);
            let n: u32 = crate::__read(out);
            crate::__free(out, 4, 4);
            if errno != 0 {
                return Err(io::wasi_error(errno));
            }
            Ok(n as usize)
        }
        /// Sends what the stream holds, reporting a failure of an
        /// earlier write's sending (`tcp_shutdown`'s `how` 3, on TLS).
        fn flush(&mut self) -> io::Result<()> {
            let errno = crate::__net_tcp_shutdown(self.handle, 3);
            if errno == 0 { Ok(()) } else { Err(io::wasi_error(errno)) }
        }
    }

    impl<S> crate::Drop for TlsStream<S> {
        fn drop(&mut self) {
            crate::__net_tcp_close(self.handle);
        }
    }
}

/// The terminal a program runs in, as Rust's `crossterm` crate names it:
/// raw mode (keys arrive as they're pressed, without echo) and the size.
/// Behind the `terminal` capability; the host leaves raw mode when the
/// program ends, however it ends. Moving the cursor, clearing and colors
/// are text a program prints (ANSI escape codes).
pub mod crossterm {
    pub mod terminal {
        use crate::std::io;

        /// Raw mode on: input isn't line-buffered or echoed, and Ctrl-C is
        /// a key like any other. An error if the input isn't a terminal.
        pub fn enable_raw_mode() -> io::Result<()> {
            match crate::__term_raw(1) {
                0 => Ok(()),
                e => Err(io::wasi_error(e)),
            }
        }

        /// Raw mode off: the terminal as it was.
        pub fn disable_raw_mode() -> io::Result<()> {
            match crate::__term_raw(0) {
                0 => Ok(()),
                e => Err(io::wasi_error(e)),
            }
        }

        /// Whether raw mode is on.
        pub fn is_raw_mode_enabled() -> io::Result<bool> {
            Ok(crate::__term_is_raw() == 1)
        }

        /// The terminal's size: its columns and rows.
        pub fn size() -> io::Result<(u16, u16)> {
            let out = crate::__alloc(4, 2);
            let e = crate::__term_size(out);
            let columns: u16 = crate::__read(out);
            let rows: u16 = crate::__read(out + 2);
            crate::__free(out, 4, 2);
            match e {
                0 => Ok((columns, rows)),
                e => Err(io::wasi_error(e)),
            }
        }
    }
}
