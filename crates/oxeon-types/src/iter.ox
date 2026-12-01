/// A sequence of values, one at a time, as Rust's `Iterator`. Implement
/// `next`; the other methods come with it. `for x in iterator` loops over
/// any of them.
pub trait Iterator {
    /// The type of the values.
    type Item;
    /// The next value, or `None` when there are no more.
    fn next(&mut self) -> Option<Self::Item>;

    /// The iterator itself (as Rust's `IntoIterator` gives it).
    fn into_iter(self) -> Self { self }

    // ---- Adapters: iterators made from this one ----

    /// Each value transformed by `f`.
    fn map<B, F: FnMut(Self::Item) -> B>(self, f: F) -> iter::Map<Self, F, B> {
        iter::Map { iter: self, f: f }
    }
    /// Copies of the values, for an iterator of references to `Copy`
    /// values: `v.iter().copied()`.
    fn copied<T: Copy>(self) -> iter::Copied<Self, T> {
        iter::Copied { iter: self }
    }
    /// Clones of the values, for an iterator of references:
    /// `names.iter().cloned()`.
    fn cloned<T: Clone>(self) -> iter::Cloned<Self, T> {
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
    fn zip<U: Iterator>(self, other: U) -> iter::Zip<Self, U> {
        iter::Zip { a: self, b: other }
    }
    /// This iterator's values, then `other`'s.
    fn chain<U: Iterator<Item = Self::Item>>(self, other: U) -> iter::Chain<Self, U> {
        iter::Chain { a: self, b: other, first: true }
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
    fn peekable(self) -> iter::Peekable<Self, Self::Item> {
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

/// A collection `Iterator::collect` can build from values of `A`.
pub trait FromIterator<A> {
    fn from_iter<I: Iterator<Item = A>>(iter: I) -> Self;
}

impl<T> FromIterator<T> for Vec<T> {
    fn from_iter<I: Iterator<Item = T>>(mut iter: I) -> Vec<T> {
        let mut out = Vec::new();
        while let Some(x) = iter.next() {
            out.push(x);
        }
        out
    }
}

/// An iterator that also gives its values from the end, as Rust's
/// `DoubleEndedIterator`: `rev()` needs one.
pub trait DoubleEndedIterator {
    type Item;
    /// The last value, or `None` when there are no more (from either end).
    fn next_back(&mut self) -> Option<Self::Item>;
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
}

/// `start..end`: from `start`, up to but not including `end`.
pub struct Range<Idx> { pub start: Idx, pub end: Idx }

/// `start..=end`: from `start` to `end`, both included.
pub struct RangeInclusive<Idx> { pub start: Idx, pub end: Idx, pub exhausted: bool }

impl<T: Step> Iterator for Range<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        if self.start.before(&self.end) { Some(self.start.step()) } else { None }
    }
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

impl<T: Step> Range<T> {
    /// The values from the end to the start.
    pub fn rev(self) -> iter::RevRange<T> {
        iter::RevRange { start: self.start, end: self.end }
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

impl<T: Step> RangeInclusive<T> {
    /// The values from the end to the start.
    pub fn rev(self) -> iter::RevRangeInclusive<T> {
        iter::RevRangeInclusive { start: self.start, end: self.end, exhausted: self.exhausted }
    }
}

/// The adapters `Iterator`'s methods return.
pub mod iter {
    use super::*;

    /// Copies of the values an iterator of references gives:
    /// `v.iter().copied()`. (`T` is what they refer to.)
    pub struct Copied<I, T> { pub iter: I }
    impl<'a, I: Iterator<Item = &'a T>, T: Copy> Iterator for Copied<I, T> {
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
    pub struct Cloned<I, T> { pub iter: I }
    impl<'a, I: Iterator<Item = &'a T>, T: Clone> Iterator for Cloned<I, T> {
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

    pub struct Peekable<I, T> { pub iter: I, pub peeked: Option<Option<T>> }
    impl<I: Iterator<Item = T>, T> Iterator for Peekable<I, T> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            match self.peeked.take() {
                Some(v) => v,
                None => self.iter.next(),
            }
        }
    }
    impl<I: Iterator<Item = T>, T> Peekable<I, T> {
        /// The next value, without taking it.
        pub fn peek(&mut self) -> Option<&T> {
            if self.peeked.is_none() {
                self.peeked = Some(self.iter.next());
            }
            match &self.peeked {
                Some(Some(v)) => Some(v),
                _ => None,
            }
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
    /// `v.iter()`: references to a list's elements, from `i` up to (not
    /// including) `end`.
    pub struct Iter<'a, T> { pub v: &'a Vec<T>, pub i: usize, pub end: usize }
    impl<'a, T> Iterator for Iter<'a, T> {
        type Item = &'a T;
        fn next(&mut self) -> Option<&'a T> {
            if self.i >= self.end {
                return None;
            }
            let item = self.v.get(self.i);
            self.i += 1;
            item
        }
    }
    impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
        type Item = &'a T;
        fn next_back(&mut self) -> Option<&'a T> {
            if self.i >= self.end {
                return None;
            }
            self.end -= 1;
            self.v.get(self.end)
        }
    }

    /// `v.into_iter()`: a list's elements, moved out of it.
    pub struct IntoIter<T> { pub v: Vec<T>, pub i: usize, pub end: usize }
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

    pub struct RevRange<T> { pub start: T, pub end: T }
    impl<T: Step> Iterator for RevRange<T> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            if self.start.before(&self.end) { Some(self.end.step_back()) } else { None }
        }
    }

    pub struct RevRangeInclusive<T> { pub start: T, pub end: T, pub exhausted: bool }
    impl<T: Step> Iterator for RevRangeInclusive<T> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            if self.exhausted { return None; }
            if self.start.before(&self.end) {
                return Some(self.end.take_back());
            }
            self.exhausted = true;
            if self.end.before(&self.start) { None } else { Some(self.end.take_back()) }
        }
    }
}
