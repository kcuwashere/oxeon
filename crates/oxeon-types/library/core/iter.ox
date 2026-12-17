/// What `for` loops over and what `extend`, `zip` and `chain` take, as
/// Rust's `IntoIterator`: iterators, and collections that give one.
pub trait IntoIterator {
    type Item;
    type IntoIter: Iterator<Item = Self::Item>;
    fn into_iter(self) -> Self::IntoIter;
}

/// `&mut it` is an iterator too: what it takes comes out of `it`, which
/// keeps the rest (`for x in &mut it`, `f(&mut it)`, `it.by_ref()`).
impl<'a, I: Iterator> Iterator for &'a mut I {
    type Item = I::Item;
    fn next(&mut self) -> Option<I::Item> { (**self).next() }
}

/// A boxed iterator (`Box<dyn Iterator<Item = T>>`) is an iterator.
impl<I: Iterator + ?Sized> Iterator for Box<I> {
    type Item = I::Item;
    fn next(&mut self) -> Option<I::Item> { (**self).next() }
}

impl<I: Iterator> IntoIterator for I {
    type Item = I::Item;
    type IntoIter = I;
    fn into_iter(self) -> I { self }
}

/// A sequence of values, one at a time, as Rust's `Iterator`. Implement
/// `next`; the other methods come with it. `for x in iterator` loops over
/// any of them.
#[lang = "iterator"]
pub trait Iterator {
    /// The type of the values.
    type Item;
    /// The next value, or `None` when there are no more.
    fn next(&mut self) -> Option<Self::Item>;
    /// The iterator itself, borrowed: `it.by_ref().take(3)` takes three
    /// and leaves the rest in `it`.
    fn by_ref(&mut self) -> &mut Self { self }

    /// The iterator itself (as Rust's `IntoIterator` gives it).
    fn into_iter(self) -> Self { self }

    // ---- Adapters: iterators made from this one ----

    /// Each value transformed by `f`.
    fn map<B, F: FnMut(Self::Item) -> B>(self, f: F) -> iter::Map<Self, F, B> {
        iter::Map { iter: self, f: f }
    }
    /// Copies of the values, for an iterator of references to `Copy`
    /// values: `v.iter().copied()`.
    fn copied<'a, T: 'a + Copy>(self) -> iter::Copied<Self>
    where
        Self: Iterator<Item = &'a T>,
    {
        iter::Copied { iter: self }
    }
    /// Clones of the values, for an iterator of references:
    /// `names.iter().cloned()`.
    fn cloned<'a, T: 'a + Clone>(self) -> iter::Cloned<Self>
    where
        Self: Iterator<Item = &'a T>,
    {
        iter::Cloned { iter: self }
    }
    /// The values `f` keeps.
    fn filter<F: FnMut(&Self::Item) -> bool>(self, f: F) -> iter::Filter<Self, F> {
        iter::Filter { iter: self, f: f }
    }
    /// The values `f` returns `Some` for, unwrapped.
    fn filter_map<B, F: FnMut(Self::Item) -> Option<B>>(self, f: F) -> iter::FilterMap<Self, F, B> {
        iter::FilterMap { iter: self, f: f }
    }
    /// `(index, value)` pairs, counting from 0.
    fn enumerate(self) -> iter::Enumerate<Self> {
        iter::Enumerate { iter: self, next: 0 }
    }
    /// At most the first `n` values.
    fn take(self, n: usize) -> iter::Take<Self> {
        iter::Take { iter: self, left: n }
    }
    /// The values after the first `n`.
    fn skip(self, n: usize) -> iter::Skip<Self> {
        iter::Skip { iter: self, left: n }
    }
    /// Every `step`th value, starting with the first. `step` must not be 0.
    fn step_by(self, step: usize) -> iter::StepBy<Self> {
        if step == 0 {
            panic!("step_by: the step is 0");
        }
        iter::StepBy { iter: self, step: step, first: true }
    }
    /// Values from this iterator and `other` in pairs, until either ends.
    fn zip<U: IntoIterator>(self, other: U) -> iter::Zip<Self, U::IntoIter> {
        iter::Zip { a: self, b: other.into_iter() }
    }
    /// This iterator's values, then `other`'s.
    fn chain<U: IntoIterator<Item = Self::Item>>(self, other: U) -> iter::Chain<Self, U::IntoIter> {
        iter::Chain { a: self, b: other.into_iter(), first: true }
    }
    /// The values while `f` returns `true`.
    fn take_while<F: FnMut(&Self::Item) -> bool>(self, f: F) -> iter::TakeWhile<Self, F> {
        iter::TakeWhile { iter: self, f: f, done: false }
    }
    /// The values from the first one `f` returns `false` for.
    fn skip_while<F: FnMut(&Self::Item) -> bool>(self, f: F) -> iter::SkipWhile<Self, F> {
        iter::SkipWhile { iter: self, f: f, skipping: true }
    }
    /// The same values, calling `f` with each on the way.
    fn inspect<F: FnMut(&Self::Item)>(self, f: F) -> iter::Inspect<Self, F> {
        iter::Inspect { iter: self, f: f }
    }
    /// The values from the end back to the start, for an iterator that
    /// gives them from both ends (a `DoubleEndedIterator`).
    fn rev(self) -> iter::Rev<Self> where Self: DoubleEndedIterator {
        iter::Rev { iter: self }
    }
    /// An iterator that can look at its next value with `peek`.
    /// The values of the iterators `f` gives for each value, one after
    /// another: `(1..4).flat_map(|n| 0..n)`.
    fn flat_map<U: IntoIterator, F: FnMut(Self::Item) -> U>(self, f: F) -> iter::FlatMap<Self, F, U, U::IntoIter> {
        iter::FlatMap { iter: self, f, current: None, back: None }
    }
    /// The values of the iterators this one gives, one after another.
    fn flatten(self) -> iter::Flatten<Self, <Self::Item as IntoIterator>::IntoIter> where Self::Item: IntoIterator {
        iter::Flatten { iter: self, current: None, back: None }
    }
    /// A running state: `f(&mut state, value)` gives each value, until it
    /// gives `None`.
    fn scan<St, B, F: FnMut(&mut St, Self::Item) -> Option<B>>(self, initial: St, f: F) -> iter::Scan<Self, St, F, B> {
        iter::Scan { iter: self, state: initial, f, done: false }
    }
    /// `f(value)` while it's `Some`: stops at the first `None`.
    fn map_while<B, F: FnMut(Self::Item) -> Option<B>>(self, f: F) -> iter::MapWhile<Self, F, B> {
        iter::MapWhile { iter: self, f, done: false }
    }
    /// After the first `None`, always `None`.
    fn fuse(self) -> iter::Fuse<Self> {
        iter::Fuse { iter: self, done: false }
    }
    fn peekable(self) -> iter::Peekable<Self> {
        iter::Peekable { iter: self, peeked: None }
    }

    // ---- Consumers: they use up the iterator ----

    /// How many values are left.
    fn count(mut self) -> usize {
        let mut n = 0;
        while let Some(_) = self.next() {
            n += 1;
        }
        n
    }
    /// The last value.
    fn last(mut self) -> Option<Self::Item> {
        let mut last = None;
        while let Some(x) = self.next() {
            last = Some(x);
        }
        last
    }
    /// The value `n` places ahead (`nth(0)` is the next one).
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        let mut left = n;
        while let Some(x) = self.next() {
            if left == 0 {
                return Some(x);
            }
            left -= 1;
        }
        None
    }
    /// Combines the values into one, starting from `init`: `fold(0, |a, x| a + x)`.
    fn fold<B, F: FnMut(B, Self::Item) -> B>(mut self, init: B, mut f: F) -> B {
        let mut acc = init;
        while let Some(x) = self.next() {
            acc = f(acc, x);
        }
        acc
    }
    /// `fold`, stopping at the first `None` (or `Err`) `f` gives, which
    /// it returns: `(1..=25u64).try_fold(1u64, |a, n| a.checked_mul(n))`.
    fn try_fold<B, F: FnMut(B, Self::Item) -> R, R: __Try<Output = B>>(&mut self, init: B, mut f: F) -> R {
        let mut acc = init;
        while let Some(x) = self.next() {
            match f(acc, x).__branch() {
                Ok(v) => acc = v,
                Err(stop) => return stop,
            }
        }
        R::__from_output(acc)
    }
    /// Calls `f` with each value, stopping at the first `None` (or `Err`),
    /// which it returns.
    fn try_for_each<F: FnMut(Self::Item) -> R, R: __Try<Output = ()>>(&mut self, mut f: F) -> R {
        while let Some(x) = self.next() {
            if let Err(stop) = f(x).__branch() {
                return stop;
            }
        }
        R::__from_output(())
    }
    /// Calls `f` with each value.
    fn for_each<F: FnMut(Self::Item)>(mut self, mut f: F) {
        while let Some(x) = self.next() {
            f(x);
        }
    }
    /// Whether `f` returns `true` for any value (it stops at the first).
    fn any<F: FnMut(Self::Item) -> bool>(&mut self, mut f: F) -> bool {
        while let Some(x) = self.next() {
            if f(x) {
                return true;
            }
        }
        false
    }
    /// Whether `f` returns `true` for every value (it stops at the first that isn't).
    fn all<F: FnMut(Self::Item) -> bool>(&mut self, mut f: F) -> bool {
        while let Some(x) = self.next() {
            if !f(x) {
                return false;
            }
        }
        true
    }
    /// The first value `f` returns `true` for.
    fn find<F: FnMut(&Self::Item) -> bool>(&mut self, mut f: F) -> Option<Self::Item> {
        while let Some(x) = self.next() {
            if f(&x) {
                return Some(x);
            }
        }
        None
    }
    /// The index of the first value `f` returns `true` for.
    fn position<F: FnMut(Self::Item) -> bool>(&mut self, mut f: F) -> Option<usize> {
        let mut i = 0;
        while let Some(x) = self.next() {
            if f(x) {
                return Some(i);
            }
            i += 1;
        }
        None
    }
    /// The smallest value (the first, if several are).
    fn min(mut self) -> Option<Self::Item> {
        let mut best = self.next();
        while let Some(x) = self.next() {
            let smaller = match &best {
                Some(b) => x < *b,
                None => true,
            };
            if smaller {
                best = Some(x);
            }
        }
        best
    }
    /// The largest value (the last, if several are).
    fn max(mut self) -> Option<Self::Item> {
        let mut best = self.next();
        while let Some(x) = self.next() {
            let larger = match &best {
                Some(b) => x >= *b,
                None => true,
            };
            if larger {
                best = Some(x);
            }
        }
        best
    }
    /// The largest value as `compare` orders them (the last, if several are).
    fn max_by<F: FnMut(&Self::Item, &Self::Item) -> std::cmp::Ordering>(mut self, mut compare: F) -> Option<Self::Item> {
        let mut best = self.next();
        while let Some(x) = self.next() {
            let larger = match &best {
                Some(b) => compare(&x, b) != std::cmp::Ordering::Less,
                None => true,
            };
            if larger {
                best = Some(x);
            }
        }
        best
    }
    /// The smallest value as `compare` orders them (the first, if several
    /// are).
    fn min_by<F: FnMut(&Self::Item, &Self::Item) -> std::cmp::Ordering>(mut self, mut compare: F) -> Option<Self::Item> {
        let mut best = self.next();
        while let Some(x) = self.next() {
            let smaller = match &best {
                Some(b) => compare(&x, b) == std::cmp::Ordering::Less,
                None => true,
            };
            if smaller {
                best = Some(x);
            }
        }
        best
    }
    /// The value with the largest key `f` gives (the last, if several are).
    fn max_by_key<B: Ord, F: FnMut(&Self::Item) -> B>(mut self, mut f: F) -> Option<Self::Item> {
        let mut best = self.next();
        let mut best_key = match &best {
            Some(b) => Some(f(b)),
            None => None,
        };
        while let Some(x) = self.next() {
            let k = f(&x);
            let larger = match &best_key {
                Some(bk) => k >= *bk,
                None => true,
            };
            if larger {
                best = Some(x);
                best_key = Some(k);
            }
        }
        best
    }
    /// The value with the smallest key `f` gives (the first, if several
    /// are).
    fn min_by_key<B: Ord, F: FnMut(&Self::Item) -> B>(mut self, mut f: F) -> Option<Self::Item> {
        let mut best = self.next();
        let mut best_key = match &best {
            Some(b) => Some(f(b)),
            None => None,
        };
        while let Some(x) = self.next() {
            let k = f(&x);
            let smaller = match &best_key {
                Some(bk) => k < *bk,
                None => true,
            };
            if smaller {
                best = Some(x);
                best_key = Some(k);
            }
        }
        best
    }
    /// The values combined with `f`, from the first: `None` if there are
    /// none.
    fn reduce<F: FnMut(Self::Item, Self::Item) -> Self::Item>(mut self, mut f: F) -> Option<Self::Item> {
        let mut acc = match self.next() {
            Some(first) => first,
            None => return None,
        };
        while let Some(x) = self.next() {
            acc = f(acc, x);
        }
        Some(acc)
    }
    /// The first `Some` that `f` gives.
    fn find_map<B, F: FnMut(Self::Item) -> Option<B>>(&mut self, mut f: F) -> Option<B> {
        while let Some(x) = self.next() {
            if let Some(y) = f(x) {
                return Some(y);
            }
        }
        None
    }
    /// The values `f` holds for, and the others, each gathered into a
    /// collection: `let (even, odd): (Vec<_>, Vec<_>) = it.partition(|x| x % 2 == 0);`.
    fn partition<B: Default + Extend<Self::Item>, F: FnMut(&Self::Item) -> bool>(mut self, mut f: F) -> (B, B) {
        let mut yes = B::default();
        let mut no = B::default();
        while let Some(x) = self.next() {
            if f(&x) {
                yes.extend(Some(x));
            } else {
                no.extend(Some(x));
            }
        }
        (yes, no)
    }
    /// The values, over and over: `(1..4).cycle()` is 1, 2, 3, 1, 2, ...
    /// (Nothing, if there are none.)
    fn cycle(self) -> iter::Cycle<Self> where Self: Clone {
        iter::Cycle { orig: self.clone(), iter: self }
    }
    /// Whether this gives the same values as `other`, in the same order.
    fn eq<I: Iterator<Item = Self::Item>>(self, other: I) -> bool {
        iter::iter_eq::<Self::Item, Self, I>(self, other)
    }
    /// Whether this gives different values from `other`.
    fn ne<I: Iterator<Item = Self::Item>>(self, other: I) -> bool {
        !self.eq(other)
    }
    /// Where the last value `f` holds for is, counted from the front.
    /// (Unlike Rust's, it asks `f` from the front, about every value.)
    fn rposition<F: FnMut(Self::Item) -> bool>(&mut self, mut f: F) -> Option<usize>
    where
        Self: DoubleEndedIterator + ExactSizeIterator,
    {
        let mut i = 0;
        let mut found = None;
        while let Some(x) = self.next() {
            if f(x) {
                found = Some(i);
            }
            i += 1;
        }
        found
    }
    /// Pairs taken apart into two collections: `let (a, b): (Vec<i32>,
    /// Vec<char>) = pairs.into_iter().unzip();`.
    fn unzip<A, B, FromA: FromIterator<A>, FromB: FromIterator<B>>(self) -> (FromA, FromB)
    where
        Self: Iterator<Item = (A, B)>,
    {
        iter::unzip_into::<A, B, Self, FromA, FromB>(self)
    }
    /// Whether each value is at most the next.
    fn is_sorted(mut self) -> bool {
        let mut last = match self.next() {
            Some(x) => x,
            None => return true,
        };
        while let Some(x) = self.next() {
            // (Values that don't compare, a NaN, aren't in order.)
            if !(last <= x) {
                return false;
            }
            last = x;
        }
        true
    }
    /// The values added up: `let total: i32 = it.sum();` or `it.sum::<i32>()`.
    fn sum<S: Sum<Self::Item>>(self) -> S {
        S::sum(self)
    }
    /// The values multiplied together.
    fn product<S: Product<Self::Item>>(self) -> S {
        S::product(self)
    }
    /// The values gathered into a collection (any `FromIterator`): a
    /// `Vec`, a `String` from `char`s or text, a `HashMap` from pairs, a
    /// `HashSet`. `let v: Vec<i32> = it.collect();` or
    /// `it.collect::<String>()`.
    fn collect<B: FromIterator<Self::Item>>(self) -> B {
        B::from_iter(self)
    }
}

/// What `try_fold` and `try_for_each` stop on (Rust's `Try`): a `None`,
/// or a `Result`'s `Err`.
pub trait __Try {
    type Output;
    /// The value to go on with, or `self` to stop with.
    fn __branch(self) -> Result<Self::Output, Self>;
    /// Going on all the way: `Some(o)`, `Ok(o)`.
    fn __from_output(o: Self::Output) -> Self;
}
impl<T> __Try for Option<T> {
    type Output = T;
    fn __branch(self) -> Result<T, Option<T>> {
        match self {
            Some(v) => Ok(v),
            None => Err(None),
        }
    }
    fn __from_output(o: T) -> Option<T> { Some(o) }
}
impl<T, E> __Try for Result<T, E> {
    type Output = T;
    fn __branch(self) -> Result<T, Result<T, E>> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(Err(e)),
        }
    }
    fn __from_output(o: T) -> Result<T, E> { Ok(o) }
}

/// A collection `Iterator::collect` can build from values of `A`.
pub trait FromIterator<A> {
    fn from_iter<I: IntoIterator<Item = A>>(iter: I) -> Self;
}

impl<T> FromIterator<T> for Vec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Vec<T> {
        let mut iter = iter.into_iter();
        let mut out = Vec::new();
        while let Some(x) = iter.next() {
            out.push(x);
        }
        out
    }
}

/// `Some` of all the values, or `None` at the first `None`:
/// `let v: Option<Vec<i32>> = it.collect();`.
impl<A, V: FromIterator<A>> FromIterator<Option<A>> for Option<V> {
    fn from_iter<I: IntoIterator<Item = Option<A>>>(iter: I) -> Option<V> {
        let mut iter = iter.into_iter();
        let mut items = Vec::new();
        while let Some(x) = iter.next() {
            match x {
                Some(a) => items.push(a),
                None => return None,
            }
        }
        Some(V::from_iter(items.into_iter()))
    }
}

/// `Ok` of all the values, or the first `Err`:
/// `let v: Result<Vec<i32>, String> = it.collect();`.
impl<A, E, V: FromIterator<A>> FromIterator<Result<A, E>> for Result<V, E> {
    fn from_iter<I: IntoIterator<Item = Result<A, E>>>(iter: I) -> Result<V, E> {
        let mut iter = iter.into_iter();
        let mut items = Vec::new();
        // (The error goes through a list: returning it straight from
        // `iter.next()` looks to the borrow checker, which doesn't use
        // lifetimes yet, like returning a reference into `iter`.)
        let mut failed = Vec::new();
        while let Some(x) = iter.next() {
            match x {
                Ok(a) => items.push(a),
                Err(e) => {
                    failed.push(e);
                    break;
                }
            }
        }
        match failed.into_iter().last() {
            Some(e) => Err(e),
            None => Ok(V::from_iter(items.into_iter())),
        }
    }
}

/// The `Ok` values before the first `Err` (`items`), and that error, if
/// any: what `Result`'s `Sum` and `Product` add up or give.
fn __oks<U, E, I: Iterator<Item = Result<U, E>>>(mut iter: I) -> (Vec<U>, Option<E>) {
    let mut items = Vec::new();
    // (Through a list, as `FromIterator` above does.)
    let mut failed = Vec::new();
    while let Some(x) = iter.next() {
        match x {
            Ok(u) => items.push(u),
            Err(e) => {
                failed.push(e);
                break;
            }
        }
    }
    (items, failed.into_iter().last())
}

/// `iter.sum()` of `Result`s: the `Ok` values added up, or the first `Err`.
impl<T: Sum<U>, U, E> Sum<Result<U, E>> for Result<T, E> {
    fn sum<I: Iterator<Item = Result<U, E>>>(iter: I) -> Result<T, E> {
        match __oks(iter) {
            (_, Some(e)) => Err(e),
            (items, None) => Ok(T::sum(items.into_iter())),
        }
    }
}
/// `iter.product()` of `Result`s: the `Ok` values multiplied, or the first
/// `Err`.
impl<T: Product<U>, U, E> Product<Result<U, E>> for Result<T, E> {
    fn product<I: Iterator<Item = Result<U, E>>>(iter: I) -> Result<T, E> {
        match __oks(iter) {
            (_, Some(e)) => Err(e),
            (items, None) => Ok(T::product(items.into_iter())),
        }
    }
}
/// `iter.sum()` of `Option`s: the values added up, or `None` if one is.
impl<T: Sum<U>, U> Sum<Option<U>> for Option<T> {
    fn sum<I: Iterator<Item = Option<U>>>(iter: I) -> Option<T> {
        match __oks(iter.map(|o: Option<U>| o.ok_or(()))) {
            (_, Some(_)) => None,
            (items, None) => Some(T::sum(items.into_iter())),
        }
    }
}
/// `iter.product()` of `Option`s: the values multiplied, or `None`.
impl<T: Product<U>, U> Product<Option<U>> for Option<T> {
    fn product<I: Iterator<Item = Option<U>>>(iter: I) -> Option<T> {
        match __oks(iter.map(|o: Option<U>| o.ok_or(()))) {
            (_, Some(_)) => None,
            (items, None) => Some(T::product(items.into_iter())),
        }
    }
}

/// An iterator that also gives its values from the end, as Rust's
/// `DoubleEndedIterator`: `rev()` needs one.
pub trait DoubleEndedIterator: Iterator {
    type Item;
    /// The last value, or `None` when there are no more (from either end).
    fn next_back(&mut self) -> Option<Self::Item>;
}

/// An iterator that knows how many values it has left, as Rust's
/// `ExactSizeIterator`: `v.iter().len()`. `rev()` on `enumerate`, `zip`,
/// `take` and `skip` needs one.
pub trait ExactSizeIterator: Iterator {
    /// How many values are left.
    fn len(&self) -> usize;
}

impl<T: Step> Range<T> {
    /// Whether `item` is in the range.
    pub fn contains(&self, item: &T) -> bool { !item.before(&self.start) && item.before(&self.end) }
    /// Whether the range has no values.
    pub fn is_empty(&self) -> bool { !self.start.before(&self.end) }
}

impl<T: Step> RangeInclusive<T> {
    /// The first value.
    pub fn start(&self) -> &T { &self.start }
    /// The last value.
    pub fn end(&self) -> &T { &self.end }
    /// Whether `item` is in the range.
    pub fn contains(&self, item: &T) -> bool { !item.before(&self.start) && !self.end.before(item) }
    /// Whether the range has no values.
    pub fn is_empty(&self) -> bool { self.exhausted || self.end.before(&self.start) }
}

impl<T: Step> ExactSizeIterator for Range<T> {
    fn len(&self) -> usize { self.start.steps_to(&self.end) }
}
impl<T: Step> ExactSizeIterator for RangeInclusive<T> {
    fn len(&self) -> usize {
        if self.exhausted || self.end.before(&self.start) { 0 } else { self.start.steps_to(&self.end) + 1 }
    }
}

/// A type that values of `A` add up to (`Iterator::sum`): each number
/// type, from numbers or references to them.
pub trait Sum<A> {
    fn sum<I: Iterator<Item = A>>(iter: I) -> Self;
}

/// A type that values of `A` multiply to (`Iterator::product`).
pub trait Product<A> {
    fn product<I: Iterator<Item = A>>(iter: I) -> Self;
}

/// Integers a range can count through.
pub trait Step {
    /// This value, and then this one becomes the next.
    fn step(&mut self) -> Self;
    /// This one becomes the previous, and is returned.
    fn step_back(&mut self) -> Self;
    /// This value, and then this one becomes the previous.
    fn take_back(&mut self) -> Self;
    /// Whether this is before `end`.
    fn before(&self, end: &Self) -> bool;
    /// How many steps from `self` up to `end` (0 when `end` isn't after it).
    fn steps_to(&self, end: &Self) -> usize;
}

/// `'a'..='z'`: characters in order, past the surrogates (U+D800 to
/// U+DFFF), as Rust's `char` ranges are.
impl Step for char {
    fn step(&mut self) -> char { let v = *self; *self = __char_after(v); v }
    fn step_back(&mut self) -> char { *self = __char_before(*self); *self }
    fn take_back(&mut self) -> char { let v = *self; *self = __char_before(v); v }
    fn before(&self, end: &char) -> bool { *self < *end }
    fn steps_to(&self, end: &char) -> usize {
        let (a, b) = (*self as u32, *end as u32);
        if a >= b {
            return 0;
        }
        let gap = if a < 0xD800 && b > 0xDFFF { 0x800 } else { 0 };
        (b - a - gap) as usize
    }
}

/// The character after `c` (`c` itself after the last).
fn __char_after(c: char) -> char {
    let n = c as u32 + 1;
    char::from_u32(if n == 0xD800 { 0xE000 } else { n }).unwrap_or(c)
}

/// The character before `c` (`c` itself before the first).
fn __char_before(c: char) -> char {
    let n = c as u32;
    if n == 0 {
        return c;
    }
    char::from_u32(if n == 0xE000 { 0xD7FF } else { n - 1 }).unwrap_or(c)
}

/// `start..end`: from `start`, up to but not including `end`.
#[lang = "range"]
pub struct Range<Idx> { pub start: Idx, pub end: Idx }

/// `start..=end`: from `start` to `end`, both included.
#[lang = "range_inclusive"]
pub struct RangeInclusive<Idx> { pub start: Idx, pub end: Idx, pub exhausted: bool }

/// `start..`: from `start` on.
#[lang = "range_from"]
pub struct RangeFrom<Idx> { pub start: Idx }

/// `..end`: up to but not including `end`.
#[lang = "range_to"]
pub struct RangeTo<Idx> { pub end: Idx }

/// `..=end`: up to `end`, included.
#[lang = "range_to_inclusive"]
pub struct RangeToInclusive<Idx> { pub end: Idx }

/// `..`: everything.
#[lang = "range_full"]
pub struct RangeFull;

/// A range of positions in a list of `len` elements, as `drain` and the
/// other methods that take one use it: the first position and the one
/// after the last, checked as Rust checks a slice's range.
pub trait RangeBounds<T> {
    /// The positions the range covers in a list of `len` elements: the
    /// first, and the one after the last. Panics as slicing does when
    /// they're out of order or past the end.
    fn positions_in(&self, len: usize) -> (usize, usize);
    /// The same, or `None` where `positions_in` panics (for `get`).
    fn checked_positions_in(&self, len: usize) -> Option<(usize, usize)>;
}

fn checked_range(start: usize, end: usize, len: usize) -> Option<(usize, usize)> {
    if start > end || end > len { None } else { Some((start, end)) }
}

// Rust's `slice::range`: the end first (as written, `..=end` too), then
// the start against it.
#[track_caller]
fn range_end_fail(end: usize, len: usize) -> ! {
    panic!("range end index {} out of range for slice of length {}", end, len)
}
#[track_caller]
fn check_range_positions(start: usize, end: usize, len: usize) -> (usize, usize) {
    if end > len { range_end_fail(end, len); }
    check_range_start(start, end, len)
}
#[track_caller]
fn check_range_start(start: usize, end: usize, len: usize) -> (usize, usize) {
    if start > end {
        if start > len { panic!("range start index {} out of range for slice of length {}", start, len); }
        panic!("slice index starts at {} but ends at {}", start, end);
    }
    (start, end)
}

impl RangeBounds<usize> for Range<usize> {
    #[track_caller]
    fn positions_in(&self, len: usize) -> (usize, usize) { check_range_positions(self.start, self.end, len) }
    fn checked_positions_in(&self, len: usize) -> Option<(usize, usize)> { checked_range(self.start, self.end, len) }
}
impl RangeBounds<usize> for RangeInclusive<usize> {
    #[track_caller]
    fn positions_in(&self, len: usize) -> (usize, usize) {
        if self.end >= len { range_end_fail(self.end, len); }
        check_range_start(self.start, self.end + 1, len)
    }
    fn checked_positions_in(&self, len: usize) -> Option<(usize, usize)> {
        if self.end == usize::MAX { None } else { checked_range(self.start, self.end + 1, len) }
    }
}
impl RangeBounds<usize> for RangeFrom<usize> {
    #[track_caller]
    fn positions_in(&self, len: usize) -> (usize, usize) { check_range_start(self.start, len, len) }
    fn checked_positions_in(&self, len: usize) -> Option<(usize, usize)> { checked_range(self.start, len, len) }
}
impl RangeBounds<usize> for RangeTo<usize> {
    #[track_caller]
    fn positions_in(&self, len: usize) -> (usize, usize) { check_range_positions(0, self.end, len) }
    fn checked_positions_in(&self, len: usize) -> Option<(usize, usize)> { checked_range(0, self.end, len) }
}
impl RangeBounds<usize> for RangeToInclusive<usize> {
    #[track_caller]
    fn positions_in(&self, len: usize) -> (usize, usize) {
        if self.end >= len { range_end_fail(self.end, len); }
        (0, self.end + 1)
    }
    fn checked_positions_in(&self, len: usize) -> Option<(usize, usize)> {
        if self.end == usize::MAX { None } else { checked_range(0, self.end + 1, len) }
    }
}
impl RangeBounds<usize> for RangeFull {
    fn positions_in(&self, len: usize) -> (usize, usize) { (0, len) }
    fn checked_positions_in(&self, len: usize) -> Option<(usize, usize)> { Some((0, len)) }
}

impl<T: Step> Iterator for Range<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        if self.start.before(&self.end) { Some(self.start.step()) } else { None }
    }
}

/// `start..`: every value from `start` on, as long as it's taken.
impl<T: Step> Iterator for RangeFrom<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> { Some(self.start.step()) }
}

impl<T: Step> DoubleEndedIterator for Range<T> {
    type Item = T;
    fn next_back(&mut self) -> Option<T> {
        if self.start.before(&self.end) { Some(self.end.step_back()) } else { None }
    }
}

impl<T: Step> DoubleEndedIterator for RangeInclusive<T> {
    type Item = T;
    fn next_back(&mut self) -> Option<T> {
        if self.exhausted { return None; }
        if self.start.before(&self.end) {
            return Some(self.end.take_back());
        }
        self.exhausted = true;
        if self.end.before(&self.start) { None } else { Some(self.end.take_back()) }
    }
}

impl<T: Step> Iterator for RangeInclusive<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        if self.exhausted { return None; }
        if self.start.before(&self.end) { return Some(self.start.step()); }
        self.exhausted = true;
        if self.end.before(&self.start) { None } else { Some(self.start.step()) }
    }
}

/// The adapters `Iterator`'s methods return.
pub mod iter {
    use super::*;

    /// `a.eq(b)`, with the items' type named.
    pub fn iter_eq<T: PartialEq, A: Iterator<Item = T>, B: Iterator<Item = T>>(mut a: A, mut b: B) -> bool {
        loop {
            let y = b.next();
            match a.next() {
                Some(x) => match y {
                    Some(y) => {
                        if x != y {
                            return false;
                        }
                    }
                    None => return false,
                },
                None => return y.is_none(),
            }
        }
    }

    /// `it.unzip()`, with the pairs' types named.
    pub fn unzip_into<A, B, I: Iterator<Item = (A, B)>, FA: FromIterator<A>, FB: FromIterator<B>>(it: I) -> (FA, FB) {
        let mut a = Vec::new();
        let mut b = Vec::new();
        for (x, y) in it {
            a.push(x);
            b.push(y);
        }
        (FA::from_iter(a.into_iter()), FB::from_iter(b.into_iter()))
    }

    /// `it.cycle()`.
    pub struct Cycle<I> { pub orig: I, pub iter: I }
    impl<I: Iterator + Clone> Iterator for Cycle<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            match self.iter.next() {
                Some(x) => Some(x),
                None => {
                    self.iter = self.orig.clone();
                    self.iter.next()
                }
            }
        }
    }

    /// `it.flat_map(f)`.
    /// `u.into_iter()`, as the iterator type `J` it is.
    pub fn into_iter_as<U: IntoIterator<IntoIter = J>, J>(u: U) -> J { u.into_iter() }

    pub struct FlatMap<I, F, U, J> { pub iter: I, pub f: F, pub current: Option<J>, pub back: Option<J> }
    impl<I: Iterator, U: IntoIterator<IntoIter = J>, J: Iterator, F: FnMut(I::Item) -> U> Iterator for FlatMap<I, F, U, J> {
        type Item = J::Item;
        fn next(&mut self) -> Option<J::Item> {
            loop {
                if let Some(inner) = &mut self.current {
                    if let Some(x) = inner.next() {
                        return Some(x);
                    }
                }
                match self.iter.next() {
                    Some(v) => self.current = Some(into_iter_as((self.f)(v))),
                    None => {
                        return match &mut self.back {
                            Some(inner) => inner.next(),
                            None => None,
                        }
                    }
                }
            }
        }
    }
    impl<I: DoubleEndedIterator, U: IntoIterator<IntoIter = J>, J: DoubleEndedIterator, F: FnMut(I::Item) -> U> DoubleEndedIterator for FlatMap<I, F, U, J> {
        type Item = J::Item;
        fn next_back(&mut self) -> Option<J::Item> {
            loop {
                if let Some(inner) = &mut self.back {
                    if let Some(x) = inner.next_back() {
                        return Some(x);
                    }
                }
                match self.iter.next_back() {
                    Some(v) => self.back = Some(into_iter_as((self.f)(v))),
                    None => {
                        return match &mut self.current {
                            Some(inner) => inner.next_back(),
                            None => None,
                        }
                    }
                }
            }
        }
    }
    /// `it.flatten()`.
    pub struct Flatten<I, J> { pub iter: I, pub current: Option<J>, pub back: Option<J> }
    impl<I: Iterator, J: Iterator> Iterator for Flatten<I, J> where I::Item: IntoIterator<IntoIter = J> {
        type Item = J::Item;
        fn next(&mut self) -> Option<J::Item> {
            loop {
                if let Some(inner) = &mut self.current {
                    if let Some(x) = inner.next() {
                        return Some(x);
                    }
                }
                match self.iter.next() {
                    Some(v) => self.current = Some(into_iter_as(v)),
                    None => {
                        return match &mut self.back {
                            Some(inner) => inner.next(),
                            None => None,
                        }
                    }
                }
            }
        }
    }
    impl<I: DoubleEndedIterator, J: DoubleEndedIterator> DoubleEndedIterator for Flatten<I, J> where I::Item: IntoIterator<IntoIter = J> {
        type Item = J::Item;
        fn next_back(&mut self) -> Option<J::Item> {
            loop {
                if let Some(inner) = &mut self.back {
                    if let Some(x) = inner.next_back() {
                        return Some(x);
                    }
                }
                match self.iter.next_back() {
                    Some(v) => self.back = Some(into_iter_as(v)),
                    None => {
                        return match &mut self.current {
                            Some(inner) => inner.next_back(),
                            None => None,
                        }
                    }
                }
            }
        }
    }
    /// `it.scan(state, f)`.
    pub struct Scan<I, St, F, B> { pub iter: I, pub state: St, pub f: F, pub done: bool }
    impl<I: Iterator, St, B, F: FnMut(&mut St, I::Item) -> Option<B>> Iterator for Scan<I, St, F, B> {
        type Item = B;
        fn next(&mut self) -> Option<B> {
            if self.done {
                return None;
            }
            match self.iter.next() {
                Some(x) => {
                    let out = (self.f)(&mut self.state, x);
                    if out.is_none() {
                        self.done = true;
                    }
                    out
                }
                None => None,
            }
        }
    }
    /// `it.map_while(f)`.
    pub struct MapWhile<I, F, B> { pub iter: I, pub f: F, pub done: bool }
    impl<I: Iterator, B, F: FnMut(I::Item) -> Option<B>> Iterator for MapWhile<I, F, B> {
        type Item = B;
        fn next(&mut self) -> Option<B> {
            if self.done {
                return None;
            }
            match self.iter.next() {
                Some(x) => {
                    let out = (self.f)(x);
                    if out.is_none() {
                        self.done = true;
                    }
                    out
                }
                None => None,
            }
        }
    }
    /// `it.fuse()`.
    pub struct Fuse<I> { pub iter: I, pub done: bool }
    impl<I: Iterator> Iterator for Fuse<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            if self.done {
                return None;
            }
            let out = self.iter.next();
            if out.is_none() {
                self.done = true;
            }
            out
        }
    }

    /// One value: `iter::once(x)`.
    pub type Once<T> = OptionIter<T>;
    /// No values: `iter::empty()`.
    pub type Empty<T> = OptionIter<T>;
    /// An iterator over `value` alone.
    pub fn once<T>(value: T) -> Once<T> { OptionIter { item: Some(value) } }
    /// An iterator over nothing.
    pub fn empty<T>() -> Empty<T> { OptionIter { item: None } }
    /// `value`, again and again: `iter::repeat(0).take(3)`.
    pub struct Repeat<T> { pub value: T }
    impl<T: Clone> Iterator for Repeat<T> {
        type Item = T;
        fn next(&mut self) -> Option<T> { Some(self.value.clone()) }
    }
    /// An iterator over clones of `value`, forever.
    pub fn repeat<T: Clone>(value: T) -> Repeat<T> { Repeat { value } }
    /// `f()`, again and again.
    pub struct RepeatWith<F, T> { pub f: F }
    impl<T, F: FnMut() -> T> Iterator for RepeatWith<F, T> {
        type Item = T;
        fn next(&mut self) -> Option<T> { Some((self.f)()) }
    }
    /// An iterator over `f()`, forever.
    pub fn repeat_with<T, F: FnMut() -> T>(f: F) -> RepeatWith<F, T> { RepeatWith { f } }
    /// What `f()` gives, until `None`.
    pub struct FromFn<F, T> { pub f: F }
    impl<T, F: FnMut() -> Option<T>> Iterator for FromFn<F, T> {
        type Item = T;
        fn next(&mut self) -> Option<T> { (self.f)() }
    }
    /// An iterator whose `next` is `f`.
    pub fn from_fn<T, F: FnMut() -> Option<T>>(f: F) -> FromFn<F, T> { FromFn { f } }
    /// `first`, then each value from the one before, until `None`.
    pub struct Successors<T, F> { pub next: Option<T>, pub f: F }
    impl<T, F: FnMut(&T) -> Option<T>> Iterator for Successors<T, F> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            let current = self.next.take();
            if let Some(v) = &current {
                self.next = (self.f)(v);
            }
            current
        }
    }
    /// `first`, then `succ(&previous)` while it's `Some`.
    pub fn successors<T, F: FnMut(&T) -> Option<T>>(first: Option<T>, succ: F) -> Successors<T, F> {
        Successors { next: first, f: succ }
    }

    /// The value of an `Option` (or a `Result`'s `Ok`) as an iterator: none
    /// or one (`opt.iter()`, `opt.into_iter()`).
    pub struct OptionIter<T> { pub item: Option<T> }
    impl<T> Iterator for OptionIter<T> {
        type Item = T;
        fn next(&mut self) -> Option<T> { self.item.take() }
    }
    impl<T> DoubleEndedIterator for OptionIter<T> {
        type Item = T;
        fn next_back(&mut self) -> Option<T> { self.item.take() }
    }
    impl<T> ExactSizeIterator for OptionIter<T> {
        fn len(&self) -> usize { if self.item.is_some() { 1 } else { 0 } }
    }

    /// Copies of the values an iterator of references gives:
    /// `v.iter().copied()`. (`T` is what they refer to.)
    pub struct Copied<I> { pub iter: I }
    impl<'a, I: Iterator<Item = &'a T>, T: 'a + Copy> Iterator for Copied<I> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            match self.iter.next() {
                Some(x) => Some(*x),
                None => None,
            }
        }
    }
    /// Clones of the values an iterator of references gives:
    /// `v.iter().cloned()`.
    pub struct Cloned<I> { pub iter: I }
    impl<'a, I: Iterator<Item = &'a T>, T: 'a + Clone> Iterator for Cloned<I> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            match self.iter.next() {
                Some(x) => Some(x.clone()),
                None => None,
            }
        }
    }
    pub struct Map<I, F, B> { pub iter: I, pub f: F }
    impl<I: Iterator, F: FnMut(I::Item) -> B, B> Iterator for Map<I, F, B> {
        type Item = B;
        fn next(&mut self) -> Option<B> {
            match self.iter.next() {
                Some(x) => Some((self.f)(x)),
                None => None,
            }
        }
    }
    impl<I: DoubleEndedIterator, F: FnMut(I::Item) -> B, B> DoubleEndedIterator for Map<I, F, B> {
        type Item = B;
        fn next_back(&mut self) -> Option<B> {
            match self.iter.next_back() {
                Some(x) => Some((self.f)(x)),
                None => None,
            }
        }
    }

    /// The values from the end back to the start: `it.rev()`.
    pub struct Rev<I> { pub iter: I }
    impl<I: DoubleEndedIterator> Iterator for Rev<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            self.iter.next_back()
        }
    }

    pub struct Filter<I, F> { pub iter: I, pub f: F }
    impl<I: Iterator, F: FnMut(&I::Item) -> bool> Iterator for Filter<I, F> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            while let Some(x) = self.iter.next() {
                if (self.f)(&x) {
                    return Some(x);
                }
            }
            None
        }
    }

    pub struct FilterMap<I, F, B> { pub iter: I, pub f: F }
    impl<I: Iterator, F: FnMut(I::Item) -> Option<B>, B> Iterator for FilterMap<I, F, B> {
        type Item = B;
        fn next(&mut self) -> Option<B> {
            while let Some(x) = self.iter.next() {
                if let Some(y) = (self.f)(x) {
                    return Some(y);
                }
            }
            None
        }
    }

    pub struct Enumerate<I> { pub iter: I, pub next: usize }
    impl<I: Iterator> Iterator for Enumerate<I> {
        type Item = (usize, I::Item);
        fn next(&mut self) -> Option<(usize, I::Item)> {
            match self.iter.next() {
                Some(x) => {
                    let n = self.next;
                    self.next += 1;
                    Some((n, x))
                }
                None => None,
            }
        }
    }

    pub struct Take<I> { pub iter: I, pub left: usize }
    impl<I: Iterator> Iterator for Take<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            if self.left == 0 {
                return None;
            }
            self.left -= 1;
            self.iter.next()
        }
    }

    pub struct Skip<I> { pub iter: I, pub left: usize }
    impl<I: Iterator> Iterator for Skip<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            while self.left > 0 {
                self.left -= 1;
                if self.iter.next().is_none() {
                    return None;
                }
            }
            self.iter.next()
        }
    }

    pub struct StepBy<I> { pub iter: I, pub step: usize, pub first: bool }
    impl<I: Iterator> Iterator for StepBy<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            if self.first {
                self.first = false;
                return self.iter.next();
            }
            let mut left = self.step - 1;
            while left > 0 {
                if self.iter.next().is_none() {
                    return None;
                }
                left -= 1;
            }
            self.iter.next()
        }
    }

    pub struct Zip<A, B> { pub a: A, pub b: B }
    impl<A: Iterator, B: Iterator> Iterator for Zip<A, B> {
        type Item = (A::Item, B::Item);
        fn next(&mut self) -> Option<(A::Item, B::Item)> {
            match self.a.next() {
                Some(x) => match self.b.next() {
                    Some(y) => Some((x, y)),
                    None => None,
                },
                None => None,
            }
        }
    }

    pub struct Chain<A, B> { pub a: A, pub b: B, pub first: bool }
    impl<A: Iterator, B: Iterator<Item = A::Item>> Iterator for Chain<A, B> {
        type Item = A::Item;
        fn next(&mut self) -> Option<A::Item> {
            if self.first {
                match self.a.next() {
                    Some(x) => return Some(x),
                    None => self.first = false,
                }
            }
            self.b.next()
        }
    }

    pub struct TakeWhile<I, F> { pub iter: I, pub f: F, pub done: bool }
    impl<I: Iterator, F: FnMut(&I::Item) -> bool> Iterator for TakeWhile<I, F> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            if self.done {
                return None;
            }
            match self.iter.next() {
                Some(x) => {
                    if (self.f)(&x) {
                        Some(x)
                    } else {
                        self.done = true;
                        None
                    }
                }
                None => None,
            }
        }
    }

    pub struct SkipWhile<I, F> { pub iter: I, pub f: F, pub skipping: bool }
    impl<I: Iterator, F: FnMut(&I::Item) -> bool> Iterator for SkipWhile<I, F> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            while let Some(x) = self.iter.next() {
                if self.skipping && (self.f)(&x) {
                    continue;
                }
                self.skipping = false;
                return Some(x);
            }
            None
        }
    }

    pub struct Inspect<I, F> { pub iter: I, pub f: F }
    impl<I: Iterator, F: FnMut(&I::Item)> Iterator for Inspect<I, F> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            match self.iter.next() {
                Some(x) => {
                    (self.f)(&x);
                    Some(x)
                }
                None => None,
            }
        }
    }

    /// `(0..10).step_by(3).rev()`: from the last value a step lands on.
    impl<I: DoubleEndedIterator + ExactSizeIterator> DoubleEndedIterator for StepBy<I> {
        type Item = I::Item;
        fn next_back(&mut self) -> Option<I::Item> {
            let n = self.iter.len();
            // Where the steps land, from the front: 0, step, 2 * step, ..
            // before the first `next`, and step - 1, 2 * step - 1, .. after.
            let base = if self.first { 0 } else { self.step - 1 };
            if n <= base {
                return None;
            }
            let mut skip = (n - 1 - base) % self.step;
            while skip > 0 {
                self.iter.next_back();
                skip -= 1;
            }
            self.iter.next_back()
        }
    }

    /// An iterator whose next value can be looked at without taking it:
    /// `it.peekable()`.
    pub struct Peekable<I: Iterator> { pub iter: I, pub peeked: Option<Option<I::Item>> }
    /// From the back; a value peeked at the front comes last.
    impl<I: DoubleEndedIterator> DoubleEndedIterator for Peekable<I> {
        type Item = I::Item;
        fn next_back(&mut self) -> Option<I::Item> {
            match &self.peeked {
                Some(None) => None,
                Some(Some(_)) => match self.iter.next_back() {
                    Some(v) => Some(v),
                    None => match self.peeked.take() {
                        Some(v) => v,
                        None => None,
                    },
                },
                None => self.iter.next_back(),
            }
        }
    }
    impl<I: Iterator> Iterator for Peekable<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            match self.peeked.take() {
                Some(v) => v,
                None => self.iter.next(),
            }
        }
    }
    impl<I: Iterator> Peekable<I> {
        /// The next value, without taking it.
        pub fn peek(&mut self) -> Option<&I::Item> {
            if self.peeked.is_none() {
                self.peeked = Some(self.iter.next());
            }
            match &self.peeked {
                Some(Some(v)) => Some(v),
                _ => None,
            }
        }
        /// The next value, without taking it, to change.
        pub fn peek_mut(&mut self) -> Option<&mut I::Item> {
            if self.peeked.is_none() {
                self.peeked = Some(self.iter.next());
            }
            match &mut self.peeked {
                Some(Some(v)) => Some(v),
                _ => None,
            }
        }
        /// The next value, taken only if `f` says so.
        pub fn next_if<F: FnOnce(&I::Item) -> bool>(&mut self, f: F) -> Option<I::Item> {
            let next = match self.peeked.take() {
                Some(v) => v,
                None => self.iter.next(),
            };
            match next {
                Some(v) => {
                    if f(&v) {
                        Some(v)
                    } else {
                        self.peeked = Some(Some(v));
                        None
                    }
                }
                None => {
                    self.peeked = Some(None);
                    None
                }
            }
        }
        /// The next value, taken only if it's `expected`.
        pub fn next_if_eq(&mut self, expected: &I::Item) -> Option<I::Item>
        where
            I::Item: PartialEq,
        {
            self.next_if(|next| next == expected)
        }
    }

    /// `v.iter()`: references to a list's elements.
    /// Runs of elements in a row: `v.windows(2)`.
    pub struct Windows<'a, T> { pub ptr: usize, pub len: usize, pub size: usize, pub i: usize }
    impl<'a, T> Iterator for Windows<'a, T> {
        type Item = &'a [T];
        fn next(&mut self) -> Option<&'a [T]> {
            if self.i + self.size > self.len {
                return None;
            }
            let s = __slice_from(self.ptr + self.i * __size_of::<T>(), self.size);
            self.i += 1;
            Some(s)
        }
    }
    /// Pieces of a list: `v.chunks(2)`.
    pub struct Chunks<'a, T> { pub ptr: usize, pub len: usize, pub size: usize, pub i: usize }
    impl<'a, T> Iterator for Chunks<'a, T> {
        type Item = &'a [T];
        fn next(&mut self) -> Option<&'a [T]> {
            if self.i >= self.len {
                return None;
            }
            let n = if self.len - self.i < self.size { self.len - self.i } else { self.size };
            let s = __slice_from(self.ptr + self.i * __size_of::<T>(), n);
            self.i += n;
            Some(s)
        }
    }
    impl<'a, T> DoubleEndedIterator for Chunks<'a, T> {
        type Item = &'a [T];
        fn next_back(&mut self) -> Option<&'a [T]> {
            if self.i >= self.len {
                return None;
            }
            let rem = (self.len - self.i) % self.size;
            let n = if rem == 0 { self.size } else { rem };
            self.len -= n;
            Some(__slice_from(self.ptr + self.len * __size_of::<T>(), n))
        }
    }
    impl<'a, T> ExactSizeIterator for Chunks<'a, T> {
        fn len(&self) -> usize { (self.len - self.i + self.size - 1) / self.size }
    }
    /// Pieces of a list to change: `v.chunks_mut(2)`.
    pub struct ChunksMut<'a, T> { pub ptr: usize, pub len: usize, pub size: usize, pub i: usize }
    impl<'a, T> Iterator for ChunksMut<'a, T> {
        type Item = &'a mut [T];
        fn next(&mut self) -> Option<&'a mut [T]> {
            if self.i >= self.len {
                return None;
            }
            let n = if self.len - self.i < self.size { self.len - self.i } else { self.size };
            let s = __slice_from_mut(self.ptr + self.i * __size_of::<T>(), n);
            self.i += n;
            Some(s)
        }
    }
    impl<'a, T> DoubleEndedIterator for ChunksMut<'a, T> {
        type Item = &'a mut [T];
        fn next_back(&mut self) -> Option<&'a mut [T]> {
            if self.i >= self.len {
                return None;
            }
            let rem = (self.len - self.i) % self.size;
            let n = if rem == 0 { self.size } else { rem };
            self.len -= n;
            Some(__slice_from_mut(self.ptr + self.len * __size_of::<T>(), n))
        }
    }
    impl<'a, T> ExactSizeIterator for ChunksMut<'a, T> {
        fn len(&self) -> usize { (self.len - self.i + self.size - 1) / self.size }
    }
    /// `v.chunks_exact(n)`: pieces of exactly `n` elements; what's left
    /// over is `remainder()`.
    pub struct ChunksExact<'a, T> { pub ptr: usize, pub len: usize, pub size: usize, pub i: usize, pub rem: usize }
    impl<'a, T> Iterator for ChunksExact<'a, T> {
        type Item = &'a [T];
        fn next(&mut self) -> Option<&'a [T]> {
            if self.i >= self.len {
                return None;
            }
            let s = __slice_from(self.ptr + self.i * __size_of::<T>(), self.size);
            self.i += self.size;
            Some(s)
        }
    }
    impl<'a, T> ChunksExact<'a, T> {
        /// The elements after the last whole piece (fewer than `n`).
        pub fn remainder(&self) -> &'a [T] {
            __slice_from(self.ptr + self.len * __size_of::<T>(), self.rem)
        }
    }
    /// `v.rchunks(n)`: pieces of `n` elements from the end.
    pub struct RChunks<'a, T> { pub ptr: usize, pub end: usize, pub size: usize }
    impl<'a, T> Iterator for RChunks<'a, T> {
        type Item = &'a [T];
        fn next(&mut self) -> Option<&'a [T]> {
            if self.end == 0 {
                return None;
            }
            let n = if self.end < self.size { self.end } else { self.size };
            self.end -= n;
            Some(__slice_from(self.ptr + self.end * __size_of::<T>(), n))
        }
    }
    /// `v.chunk_by(f)`: runs of neighbours `f` says belong together.
    pub struct ChunkBy<'a, T, F> { pub ptr: usize, pub len: usize, pub i: usize, pub same: F }
    impl<'a, T, F: FnMut(&T, &T) -> bool> Iterator for ChunkBy<'a, T, F> {
        type Item = &'a [T];
        fn next(&mut self) -> Option<&'a [T]> {
            if self.i >= self.len {
                return None;
            }
            let size = __size_of::<T>();
            let start = self.i;
            let mut end = start + 1;
            while end < self.len && (self.same)(__ref(self.ptr + (end - 1) * size), __ref(self.ptr + end * size)) {
                end += 1;
            }
            self.i = end;
            Some(__slice_from(self.ptr + start * size, end - start))
        }
    }
    /// `v.split(f)`: the pieces between the elements `f` matches.
    pub struct SliceSplit<'a, T, F> { pub ptr: usize, pub len: usize, pub i: usize, pub pred: F, pub done: bool }
    impl<'a, T, F: FnMut(&T) -> bool> Iterator for SliceSplit<'a, T, F> {
        type Item = &'a [T];
        fn next(&mut self) -> Option<&'a [T]> {
            if self.done {
                return None;
            }
            let size = __size_of::<T>();
            let start = self.i;
            let mut j = start;
            while j < self.len {
                if (self.pred)(__ref(self.ptr + j * size)) {
                    self.i = j + 1;
                    return Some(__slice_from(self.ptr + start * size, j - start));
                }
                j += 1;
            }
            self.done = true;
            Some(__slice_from(self.ptr + start * size, self.len - start))
        }
    }
    /// `v.iter()`: references to a list's elements, from `i` up to (not
    /// including) `end`.
    /// (The elements' address, not the list: a slice's list is a view made
    /// where `iter()` is called, which an iterator returned from there
    /// outlives. The borrow is the signature's: `fn iter(&self) -> Iter<T>`.)
    pub struct Iter<'a, T> { pub ptr: usize, pub i: usize, pub end: usize }
    impl<'a, T> Iterator for Iter<'a, T> {
        type Item = &'a T;
        fn next(&mut self) -> Option<&'a T> {
            if self.i >= self.end {
                return None;
            }
            let at = self.ptr + self.i * __size_of::<T>();
            self.i += 1;
            Some(__ref(at))
        }
    }
    impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
        type Item = &'a T;
        fn next_back(&mut self) -> Option<&'a T> {
            if self.i >= self.end {
                return None;
            }
            self.end -= 1;
            Some(__ref(self.ptr + self.end * __size_of::<T>()))
        }
    }

    /// `v.iter_mut()`: mutable references to a list's elements, from `i` up
    /// to (not including) `end`. (It holds the list's borrow, so the list
    /// can't change while it's iterated.)
    pub struct IterMut<'a, T> { pub ptr: usize, pub i: usize, pub end: usize }
    impl<'a, T> Iterator for IterMut<'a, T> {
        type Item = &'a mut T;
        fn next(&mut self) -> Option<&'a mut T> {
            if self.i >= self.end {
                return None;
            }
            let at = self.ptr + self.i * __size_of::<T>();
            self.i += 1;
            Some(__mut(at))
        }
    }
    impl<'a, T> DoubleEndedIterator for IterMut<'a, T> {
        type Item = &'a mut T;
        fn next_back(&mut self) -> Option<&'a mut T> {
            if self.i >= self.end {
                return None;
            }
            self.end -= 1;
            Some(__mut(self.ptr + self.end * __size_of::<T>()))
        }
    }
    impl<'a, T> ExactSizeIterator for IterMut<'a, T> {
        fn len(&self) -> usize { self.end - self.i }
    }

    /// `v.into_iter()`: a list's elements, moved out of it.
    pub struct IntoIter<T> { pub v: Vec<T>, pub i: usize, pub end: usize }
    /// What wasn't taken is dropped, then the list's buffer given back.
    impl<T> Drop for IntoIter<T> {
        fn drop(&mut self) {
            let (i, end) = (self.i, self.end);
            self.v.__drop_range(i, end);
            self.v.len = 0;
        }
    }
    impl<T> Iterator for IntoIter<T> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            if self.i < self.end {
                let item = self.v.read_at(self.i);
                self.i += 1;
                Some(item)
            } else {
                None
            }
        }
    }
    impl<T> DoubleEndedIterator for IntoIter<T> {
        type Item = T;
        fn next_back(&mut self) -> Option<T> {
            if self.i < self.end {
                self.end -= 1;
                Some(self.v.read_at(self.end))
            } else {
                None
            }
        }
    }

    // Giving values from the back (`rev()`), and how many are left
    // (`len()`), for the adapters that can.

    impl<'a, I: DoubleEndedIterator<Item = &'a T>, T: 'a + Copy> DoubleEndedIterator for Copied<I> {
        type Item = T;
        fn next_back(&mut self) -> Option<T> {
            match self.iter.next_back() {
                Some(x) => Some(*x),
                None => None,
            }
        }
    }
    impl<'a, I: DoubleEndedIterator<Item = &'a T>, T: 'a + Clone> DoubleEndedIterator for Cloned<I> {
        type Item = T;
        fn next_back(&mut self) -> Option<T> {
            match self.iter.next_back() {
                Some(x) => Some(x.clone()),
                None => None,
            }
        }
    }
    impl<I: DoubleEndedIterator, F: FnMut(&I::Item) -> bool> DoubleEndedIterator for Filter<I, F> {
        type Item = I::Item;
        fn next_back(&mut self) -> Option<I::Item> {
            while let Some(x) = self.iter.next_back() {
                if (self.f)(&x) {
                    return Some(x);
                }
            }
            None
        }
    }
    impl<I: DoubleEndedIterator, F: FnMut(I::Item) -> Option<B>, B> DoubleEndedIterator for FilterMap<I, F, B> {
        type Item = B;
        fn next_back(&mut self) -> Option<B> {
            while let Some(x) = self.iter.next_back() {
                if let Some(y) = (self.f)(x) {
                    return Some(y);
                }
            }
            None
        }
    }
    impl<I: DoubleEndedIterator, F: FnMut(&I::Item)> DoubleEndedIterator for Inspect<I, F> {
        type Item = I::Item;
        fn next_back(&mut self) -> Option<I::Item> {
            match self.iter.next_back() {
                Some(x) => {
                    (self.f)(&x);
                    Some(x)
                }
                None => None,
            }
        }
    }
    impl<A: DoubleEndedIterator, B: DoubleEndedIterator<Item = A::Item>> DoubleEndedIterator for Chain<A, B> {
        type Item = A::Item;
        fn next_back(&mut self) -> Option<A::Item> {
            match self.b.next_back() {
                Some(x) => Some(x),
                None => self.a.next_back(),
            }
        }
    }
    impl<I: Iterator + DoubleEndedIterator> DoubleEndedIterator for Rev<I> {
        type Item = I::Item;
        fn next_back(&mut self) -> Option<I::Item> {
            self.iter.next()
        }
    }
    impl<I: DoubleEndedIterator + ExactSizeIterator> DoubleEndedIterator for Enumerate<I> {
        type Item = (usize, I::Item);
        fn next_back(&mut self) -> Option<(usize, I::Item)> {
            let len = self.iter.len();
            match self.iter.next_back() {
                Some(x) => Some((self.next + len - 1, x)),
                None => None,
            }
        }
    }
    impl<A: DoubleEndedIterator + ExactSizeIterator, B: DoubleEndedIterator + ExactSizeIterator> DoubleEndedIterator for Zip<A, B> {
        type Item = (A::Item, B::Item);
        fn next_back(&mut self) -> Option<(A::Item, B::Item)> {
            // Drop what the longer one has beyond the shorter one's end.
            while self.a.len() > self.b.len() {
                self.a.next_back();
            }
            while self.b.len() > self.a.len() {
                self.b.next_back();
            }
            match self.a.next_back() {
                Some(x) => match self.b.next_back() {
                    Some(y) => Some((x, y)),
                    None => None,
                },
                None => None,
            }
        }
    }
    impl<I: DoubleEndedIterator + ExactSizeIterator> DoubleEndedIterator for Take<I> {
        type Item = I::Item;
        fn next_back(&mut self) -> Option<I::Item> {
            if self.left == 0 {
                return None;
            }
            while self.iter.len() > self.left {
                self.iter.next_back();
            }
            self.left -= 1;
            self.iter.next_back()
        }
    }
    impl<I: DoubleEndedIterator + ExactSizeIterator> DoubleEndedIterator for Skip<I> {
        type Item = I::Item;
        fn next_back(&mut self) -> Option<I::Item> {
            if self.iter.len() > self.left { self.iter.next_back() } else { None }
        }
    }

    impl<'a, T> ExactSizeIterator for Iter<'a, T> {
        fn len(&self) -> usize { self.end - self.i }
    }
    impl<T> ExactSizeIterator for IntoIter<T> {
        fn len(&self) -> usize { self.end - self.i }
    }
    impl<I: ExactSizeIterator, F, B> ExactSizeIterator for Map<I, F, B> {
        fn len(&self) -> usize { self.iter.len() }
    }
    impl<I: ExactSizeIterator> ExactSizeIterator for Copied<I> {
        fn len(&self) -> usize { self.iter.len() }
    }
    impl<I: ExactSizeIterator> ExactSizeIterator for Cloned<I> {
        fn len(&self) -> usize { self.iter.len() }
    }
    impl<I: ExactSizeIterator, F> ExactSizeIterator for Inspect<I, F> {
        fn len(&self) -> usize { self.iter.len() }
    }
    impl<I: ExactSizeIterator> ExactSizeIterator for Rev<I> {
        fn len(&self) -> usize { self.iter.len() }
    }
    impl<I: ExactSizeIterator> ExactSizeIterator for Enumerate<I> {
        fn len(&self) -> usize { self.iter.len() }
    }
    impl<A: ExactSizeIterator, B: ExactSizeIterator> ExactSizeIterator for Zip<A, B> {
        fn len(&self) -> usize {
            let (a, b) = (self.a.len(), self.b.len());
            if a < b { a } else { b }
        }
    }
    impl<I: ExactSizeIterator> ExactSizeIterator for Take<I> {
        fn len(&self) -> usize {
            let n = self.iter.len();
            if n < self.left { n } else { self.left }
        }
    }
    impl<I: ExactSizeIterator> ExactSizeIterator for Skip<I> {
        fn len(&self) -> usize {
            let n = self.iter.len();
            if n > self.left { n - self.left } else { 0 }
        }
    }
}
