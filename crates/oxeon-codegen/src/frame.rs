//! Frame slots shared by values that aren't alive at the same time.
//!
//! Each local held in memory (a struct, an array, a tuple) has a slot in
//! its function's frame on the 1 MiB stack. Without this, every one has a
//! slot of its own, so a function that builds a large value in a temporary
//! and moves it into a variable needs the room twice. Here, locals of
//! [`SHARED_MIN`] bytes or more that are never alive together get slots
//! that overlap, as rustc's stack slots do.
//!
//! A local is alive where its value may still be read: from a write to a
//! read that can follow it (liveness over the control flow graph). Its
//! address makes that wider: a reference to it, a value holding one (a
//! slice, an iterator, a closure), or one stored where another value can
//! reach it, keeps it alive as long as that holder is. Holders are found
//! through every statement and call that moves values around (a call may
//! put anything it's given wherever else it's given access), so the result
//! is cautious: two locals share only when nothing can reach one while the
//! other is in use.
//!
//! What the function's cleanup drops (a panic can happen almost anywhere:
//! a trap unwinds too) is alive wherever its drop flag may be set, from
//! where it's given its value to where it's moved or dropped, whatever
//! reads it on the way: only then may the cleanup read it. Other locals the
//! cleanup reads keep slots of their own.
//!
//! A value is also built where it goes: a temporary whose one use is to be
//! copied into a struct's field (`S { a: [0; N], .. }`), a place's field
//! (`s.a = t`) or the function's result (`_0`, the caller's memory) gets
//! the memory it's copied to, when nothing alive with it overlaps that
//! memory, and the copy becomes nothing ([`Shared::offsets`] and
//! [`Shared::in_result`]). A large array then takes its size of the stack
//! once, not twice.

use oxeon_types::fast::HashSet;

use oxeon_mir::{
    AggregateKind, Body, ConstValue, Local, Operand, Place, Projection, Rvalue, Statement,
    Terminator,
};
use oxeon_types::{IntTy, Ty};

use crate::layout::LayoutCx;

/// Locals smaller than this keep slots of their own: sharing them saves
/// little.
const SHARED_MIN: u32 = 64;

/// A set of locals, as bits.
#[derive(Clone, PartialEq, Eq)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }
    fn insert(&mut self, i: usize) -> bool {
        let (w, b) = (i / 64, 1u64 << (i % 64));
        let new = self.0[w] & b == 0;
        self.0[w] |= b;
        new
    }
    fn remove(&mut self, i: usize) {
        self.0[i / 64] &= !(1u64 << (i % 64));
    }
    fn contains(&self, i: usize) -> bool {
        self.0[i / 64] & (1u64 << (i % 64)) != 0
    }
    /// Adds `other`'s; whether anything was new.
    fn union(&mut self, other: &Bits) -> bool {
        let mut changed = false;
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            let n = *a | *b;
            changed |= n != *a;
            *a = n;
        }
        changed
    }
    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(w, &bits)| {
            (0..64)
                .filter(move |b| bits & (1u64 << b) != 0)
                .map(move |b| w * 64 + b)
        })
    }
}

/// Where the shared locals go: each one's offset in a region of the frame,
/// and the region's size and alignment. Empty when nothing shares.
#[derive(Default)]
pub(crate) struct Shared {
    pub offsets: Vec<(usize, u32)>,
    /// Locals built in the function's result, the caller's memory: their
    /// offsets in it.
    pub in_result: Vec<(usize, u32)>,
    pub size: u32,
    pub align: u32,
}

impl Shared {
    pub fn offset(&self, local: usize) -> Option<u32> {
        self.offsets
            .iter()
            .find(|(l, _)| *l == local)
            .map(|(_, at)| *at)
    }

    pub fn offset_in_result(&self, local: usize) -> Option<u32> {
        self.in_result
            .iter()
            .find(|(l, _)| *l == local)
            .map(|(_, at)| *at)
    }
}

/// `dest = Agg { .., f: t, .. }`, `dest = t` or `dest.f = t`: a value `t`
/// copied into memory of another local, `d`, at `offset` in it.
struct IntoPlace {
    t: usize,
    d: usize,
    offset: u32,
    /// Where: the block and the statement.
    at: (usize, usize),
    /// Whether it's a field of an aggregate (whose other fields are written
    /// while `t` is read).
    aggregate: bool,
}

/// The copies a value could be built in place of: of a whole local that
/// `eligible` allows, copied to one place only, into a local `dest_ok`
/// allows, through fields (not a reference).
fn into_place(
    body: &Body,
    lcx: &LayoutCx,
    eligible: impl Fn(usize) -> bool,
    dest_ok: impl Fn(usize) -> bool,
) -> Vec<IntoPlace> {
    let mut found = Vec::new();
    for (b, block) in body.blocks.iter().enumerate() {
        for (k, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate() {
            if !dest_ok(dest.local.index()) {
                continue;
            }
            let Some(base) = field_offset(body, lcx, dest) else {
                continue;
            };
            let d = dest.local.index();
            let whole = |op: &Operand| match op {
                Operand::Copy(p) if p.projection.is_empty() && p.local.index() != d => {
                    Some(p.local.index()).filter(|&t| eligible(t))
                }
                _ => None,
            };
            match rvalue {
                Rvalue::Use(op) => {
                    if let Some(t) = whole(op) {
                        found.push(IntoPlace {
                            t,
                            d,
                            offset: base,
                            at: (b, k),
                            aggregate: false,
                        });
                    }
                }
                Rvalue::Aggregate(kind, fields) => {
                    let Ok(layout) = lcx.layout(&body.place_ty(dest)) else {
                        continue;
                    };
                    let variant = match kind {
                        AggregateKind::Variant(_, index) => Some(*index),
                        _ => None,
                    };
                    for (name, op) in fields {
                        if let Some(t) = whole(op)
                            && let Some((at, _)) = layout.field_at(variant, name)
                        {
                            found.push(IntoPlace {
                                t,
                                d,
                                offset: base + at,
                                at: (b, k),
                                aggregate: true,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // A value copied to two places is built in neither.
    let mut count = vec![0u32; body.locals.len()];
    for f in &found {
        count[f.t] += 1;
    }
    found.retain(|f| count[f.t] == 1);
    found
}

/// Where `place` is in its local, through fields: `None` through a
/// reference or a variant.
fn field_offset(body: &Body, lcx: &LayoutCx, place: &Place) -> Option<u32> {
    let mut ty = body.locals[place.local.index()].ty.clone();
    let mut offset = 0;
    for p in &place.projection {
        let Projection::Field { name, ty: field_ty } = p else {
            return None;
        };
        let (at, _) = lcx.layout(&ty).ok()?.field_at(None, name)?;
        offset += at;
        ty = field_ty.clone();
    }
    Some(offset)
}

/// The places of `body`'s locals that may share: `sizes` gives, for each
/// local held in memory in the frame, its size and alignment (`None` for
/// the others: values in WebAssembly locals, parameters, the result);
/// `cleanup` the blocks of the function's cleanup; `result` the size of
/// the function's result if it's in the caller's memory.
pub(crate) fn share(
    body: &Body,
    lcx: &LayoutCx,
    sizes: &[Option<(u32, u32)>],
    cleanup: &[usize],
    result: Option<u32>,
) -> Shared {
    if std::env::var_os("OXEON_NO_FRAME_SHARING").is_some() {
        return Shared::default();
    }
    let n = body.locals.len();
    // (What's alive together is worked out for every pair of locals: past
    // this many, it's not worth the time.)
    if n > 3000 {
        return Shared::default();
    }
    // What the cleanup reads stays where it is, but for what it drops
    // when a flag says it's there: that is alive wherever the flag may be
    // set (`held`, below). Drop elaboration makes each such drop a block
    // the flag's switch goes to unless it's clear (0). (A flag is a
    // `bool`: a switch on a variant's index, `0` for the first, isn't one.)
    let mut pinned = Bits::new(n);
    let mut guard_of: Vec<Option<usize>> = vec![None; body.blocks.len()];
    for &b in cleanup {
        if let Terminator::SwitchInt {
            discr: Operand::Copy(flag),
            targets,
            otherwise,
        } = &body.blocks[b].terminator
            && flag.projection.is_empty()
            && body.locals[flag.local.index()].ty == Ty::Bool
            && matches!(targets.as_slice(), [(0, _)])
        {
            guard_of[otherwise.index()] = Some(flag.local.index());
        }
    }
    // Each value dropped so, and its flag.
    let mut guarded: Vec<(usize, usize)> = Vec::new();
    for &b in cleanup {
        let block = &body.blocks[b];
        for Statement::Assign(dest, rvalue) in &block.statements {
            pinned.insert(dest.local.index());
            match (rvalue, guard_of[b]) {
                (Rvalue::Ref(_, place), Some(flag))
                    if !place.projection.contains(&Projection::Deref) =>
                {
                    guarded.push((place.local.index(), flag));
                }
                _ => {
                    for l in rvalue_locals(rvalue) {
                        pinned.insert(l);
                    }
                }
            }
        }
        for l in terminator_locals(&block.terminator) {
            pinned.insert(l);
        }
    }
    guarded.retain(|(x, _)| !pinned.contains(*x));
    let (flags_in, runs) = flags_set(body, &guarded);
    // The guarded values whose flag may be set, for the flags in `set`.
    let held = |set: &Bits| {
        let mut out = Bits::new(n);
        for &(x, flag) in &guarded {
            if set.contains(flag) {
                out.insert(x);
            }
        }
        out
    };
    let candidates: Vec<usize> = (0..n)
        .filter(|&i| sizes[i].is_some_and(|(size, _)| size >= SHARED_MIN) && !pinned.contains(i))
        .collect();
    if candidates.is_empty() {
        return Shared::default();
    }
    let holds: Vec<bool> = body
        .locals
        .iter()
        .map(|d| holds_addresses(lcx, &d.ty, 0))
        .collect();
    let reach = reach(body, &holds);
    // (After the cleanup's locals are known: `runs` needs them.)
    // For each local, the candidates that are alive when it is: itself,
    // and those whose memory its value may reach.
    let mut is_candidate = Bits::new(n);
    for &c in &candidates {
        is_candidate.insert(c);
    }
    // Values that may be built where they're copied to: of plain data (no
    // addresses: what they reach needn't be followed into their new
    // place), into a candidate or the result.
    let in_result = result.is_some() && !pinned.contains(Local::RETURN.index());
    let copies = into_place(
        body,
        lcx,
        |t| is_candidate.contains(t) && !holds[t],
        |d| is_candidate.contains(d) || (d == Local::RETURN.index() && in_result),
    );
    // An aggregate built of such a value writes its other fields while it
    // reads that one: they don't share, but for where it's built in place
    // (its own field), which is worked out below.
    let skip: HashSet<(usize, usize, usize)> = copies
        .iter()
        .filter(|c| c.aggregate)
        .map(|c| (c.at.0, c.at.1, c.t))
        .collect();
    // (The result, if a value may be built there, takes part as the
    // candidates do.)
    if in_result && copies.iter().any(|c| c.d == Local::RETURN.index()) {
        is_candidate.insert(Local::RETURN.index());
    }
    let keeps = |x: usize, out: &mut Bits| {
        if is_candidate.contains(x) {
            out.insert(x);
        }
        for c in reach[x].iter() {
            if is_candidate.contains(c) {
                out.insert(c);
            }
        }
    };
    // Pairs alive together: at each point between statements, and each
    // write against what's alive after it.
    let mut together: Vec<Bits> = vec![Bits::new(n); n];
    let mut note = |alive: &Bits, also: Option<&Bits>| {
        let mut set = alive.clone();
        if let Some(also) = also {
            set.union(also);
        }
        let members: Vec<usize> = set.iter().collect();
        for &a in &members {
            for &b in &members {
                if a != b {
                    together[a].insert(b);
                }
            }
        }
    };
    let kept = |alive: &Bits| {
        let mut out = Bits::new(n);
        for x in alive.iter() {
            keeps(x, &mut out);
        }
        out
    };
    // A local is alive only once it may hold a value: some way from the
    // function's start passes a use of it (one filled in place, through
    // references, is never written whole, so its liveness alone reaches
    // back to the start).
    let live = liveness(body, &runs);
    let started = initialized(body);
    let in_cleanup: HashSet<usize> = cleanup.iter().copied().collect();
    for (b, block) in body.blocks.iter().enumerate() {
        // (What the cleanup reads is alive where it may run: `held`. Its
        // own blocks drop one value after another, all of them.)
        if in_cleanup.contains(&b) || !runs[b] {
            continue;
        }
        // Before each statement, and before the terminator: what's started,
        // and what the cleanup may drop.
        let mut before = Vec::with_capacity(block.statements.len() + 1);
        let mut holding = Vec::with_capacity(block.statements.len() + 1);
        let mut flags = flags_in[b].clone();
        let mut now = started[b].clone();
        for Statement::Assign(dest, rvalue) in &block.statements {
            holding.push(held(&flags));
            set_flags(&mut flags, dest, rvalue);
            before.push(now.clone());
            now.insert(dest.local.index());
            for l in rvalue_locals(rvalue) {
                now.insert(l);
            }
        }
        before.push(now.clone());
        holding.push(held(&flags));
        let mut after_terminator = now;
        if let Some(dest) = block.terminator.dest() {
            after_terminator.insert(dest.local.index());
        }
        for l in terminator_locals(&block.terminator) {
            after_terminator.insert(l);
        }
        // What's alive and started, and what the cleanup may drop there.
        let both = |alive: &Bits, started: &Bits, held: &Bits| {
            let mut out = alive.clone();
            for (a, s) in out.0.iter_mut().zip(&started.0) {
                *a &= *s;
            }
            out.union(held);
            out
        };
        // From the end of the block back: at each step, what's written is
        // alive with what's alive after it, then what's read is alive
        // before.
        let mut alive = live[b].clone();
        // A call writes its result while it still reads its arguments: it
        // doesn't share with them.
        let mut written = Bits::new(n);
        if let Some(dest) = block.terminator.dest() {
            keeps(dest.local.index(), &mut written);
            for l in terminator_locals(&block.terminator) {
                keeps(l, &mut written);
            }
        }
        let last = block.statements.len();
        note(
            &kept(&both(&alive, &after_terminator, &holding[last])),
            Some(&written),
        );
        if let Some(dest) = block.terminator.dest()
            && dest.projection.is_empty()
        {
            alive.remove(dest.local.index());
        }
        for l in terminator_locals(&block.terminator) {
            alive.insert(l);
        }
        for (k, Statement::Assign(dest, rvalue)) in block.statements.iter().enumerate().rev() {
            // What's written doesn't share with what the statement reads
            // either (a struct's fields are written one by one), but for a
            // copy of one whole value, which is right however they overlap.
            let mut written = Bits::new(n);
            keeps(dest.local.index(), &mut written);
            let whole_copy = matches!(rvalue, Rvalue::Use(Operand::Copy(_)) | Rvalue::Duplicate(_));
            if !whole_copy {
                for l in rvalue_locals(rvalue) {
                    if !skip.contains(&(b, k, l)) {
                        keeps(l, &mut written);
                    }
                }
            }
            note(
                &kept(&both(&alive, &before[k + 1], &holding[k + 1])),
                Some(&written),
            );
            if dest.projection.is_empty() {
                alive.remove(dest.local.index());
            } else {
                alive.insert(dest.local.index());
            }
            for l in rvalue_locals(rvalue) {
                alive.insert(l);
            }
        }
        note(&kept(&both(&alive, &before[0], &holding[0])), None);
    }
    // Each value built in place joins the group of the local it's copied
    // into, at its offset there, if no two locals of the two groups that
    // are alive together overlap.
    let size_of = |x: usize| match sizes[x] {
        Some((size, _)) => size,
        None => result.unwrap_or(0),
    };
    let mut root: Vec<(usize, u32)> = (0..n).map(|i| (i, 0)).collect();
    let mut members: Vec<Vec<(usize, u32)>> = (0..n).map(|i| vec![(i, 0)]).collect();
    let mut built: Vec<(usize, usize)> = Vec::new();
    for c in &copies {
        let (d_root, d_at) = root[c.d];
        let fits = root[c.t].0 == c.t
            && d_root != c.t
            && members[c.t].iter().all(|&(m, m_at)| {
                let start = d_at + c.offset + m_at;
                members[d_root].iter().all(|&(k, k_at)| {
                    !together[m].contains(k)
                        || start + size_of(m) <= k_at
                        || k_at + size_of(k) <= start
                })
            });
        if fits {
            let moved = std::mem::take(&mut members[c.t]);
            for (m, m_at) in moved {
                root[m] = (d_root, d_at + c.offset + m_at);
                members[d_root].push((m, root[m].1));
            }
            built.push((c.t, c.d));
        } else if c.aggregate {
            // Not built in place: it's written alongside the others after
            // all.
            let (b, k) = c.at;
            let Statement::Assign(dest, rvalue) = &body.blocks[b].statements[k];
            let mut others = Bits::new(n);
            keeps(dest.local.index(), &mut others);
            for l in rvalue_locals(rvalue) {
                keeps(l, &mut others);
            }
            for x in others.iter().filter(|&x| x != c.t) {
                together[c.t].insert(x);
                together[x].insert(c.t);
            }
        }
    }
    // The groups take part as their roots: alive with whatever any of
    // their members is alive with.
    let roots: Vec<usize> = candidates
        .iter()
        .copied()
        .filter(|&c| root[c].0 == c)
        .collect();
    let mut alive_with: Vec<Bits> = vec![Bits::new(n); n];
    for &r in &roots {
        for &(m, _) in &members[r] {
            for x in together[m].iter() {
                let xr = root[x].0;
                if xr != r {
                    alive_with[r].insert(xr);
                }
            }
        }
    }
    // Largest first, each at the lowest offset clear of those it's alive
    // with that are placed already.
    let mut order = roots;
    order.sort_by_key(|&c| std::cmp::Reverse(sizes[c].map_or(0, |(s, _)| s)));
    let mut placed: Vec<(usize, u32, u32)> = Vec::new();
    let mut align = 1;
    for c in order {
        let (size, a) = sizes[c].expect("a candidate has a size");
        align = align.max(a);
        let mut clashes: Vec<(u32, u32)> = placed
            .iter()
            .filter(|(o, ..)| alive_with[c].contains(*o))
            .map(|&(_, at, s)| (at, at + s))
            .collect();
        clashes.sort();
        let mut at = 0u32;
        for (start, end) in clashes {
            if at + size <= start {
                break;
            }
            if end > at {
                at = crate::align_to(end, a.max(1));
            }
        }
        placed.push((c, at, size));
    }
    let size = placed.iter().map(|&(_, at, s)| at + s).max().unwrap_or(0);
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("OXEON_DEBUG_FRAMES").is_some() {
        let total: u32 = placed.iter().map(|&(_, _, s)| s).sum();
        eprintln!("frame: {} locals of {total} bytes in {size}", placed.len());
        for &(c, at, sz) in &placed {
            let with: Vec<usize> = placed
                .iter()
                .filter(|(o, ..)| alive_with[c].contains(*o))
                .map(|(o, ..)| *o)
                .collect();
            let carriers: Vec<String> = (0..n)
                .filter(|&x| x != c && reach[x].contains(c))
                .map(|x| format!("_{x}: {}", body.locals[x].ty.display(lcx.res)))
                .collect();
            eprintln!("  _{c}: {sz} at {at}, alive with {with:?}, reached from {carriers:?}");
        }
        let pinned_big: Vec<usize> = (0..n)
            .filter(|&i| sizes[i].is_some_and(|(s, _)| s >= SHARED_MIN) && pinned.contains(i))
            .collect();
        eprintln!("  pinned by the cleanup: {pinned_big:?}");
        for &(t, d) in &built {
            let (r, at) = root[t];
            eprintln!("  _{t} built in _{d} (at {at} in _{r})");
        }
    }
    let at_of = |r: usize| placed.iter().find(|p| p.0 == r).map(|p| p.1);
    Shared {
        offsets: (0..n)
            .filter_map(|i| Some((i, at_of(root[i].0)? + root[i].1)))
            .collect(),
        in_result: (0..n)
            .filter(|&i| i != Local::RETURN.index() && root[i].0 == Local::RETURN.index())
            .map(|i| (i, root[i].1))
            .collect(),
        size,
        align,
    }
}

/// For each local, the locals whose memory its value may reach: through a
/// reference to them, a value holding one, or memory reached that way
/// holding more. Cautious: a call may store what it's given in whatever
/// else it's given.
fn reach(body: &Body, holds: &[bool]) -> Vec<Bits> {
    let n = body.locals.len();
    let mut reach = vec![Bits::new(n); n];
    // What a value read from `place` may reach.
    let read = |reach: &[Bits], place: &Place| reach[place.local.index()].clone();
    // What `&place` reaches: the local itself if the place is in it (no
    // dereference), and what its value reaches either way.
    let address = |reach: &[Bits], place: &Place| {
        let mut out = reach[place.local.index()].clone();
        if !place.projection.contains(&Projection::Deref) {
            out.insert(place.local.index());
        }
        out
    };
    // `bits` stored into `dest`: the local, or what it points into.
    let store = |reach: &mut Vec<Bits>, dest: &Place, bits: &Bits| -> bool {
        if bits.0.iter().all(|w| *w == 0) {
            return false;
        }
        if dest.projection.contains(&Projection::Deref) {
            let targets: Vec<usize> = reach[dest.local.index()].iter().collect();
            let mut changed = false;
            for t in targets.into_iter().filter(|&t| holds[t]) {
                changed |= reach[t].union(bits);
            }
            changed
        } else if holds[dest.local.index()] {
            reach[dest.local.index()].union(bits)
        } else {
            false
        }
    };
    let operand = |reach: &[Bits], op: &Operand, out: &mut Bits| {
        if let Operand::Copy(p) = op {
            out.union(&read(reach, p));
        }
    };
    let mut changed = true;
    while changed {
        changed = false;
        for block in &body.blocks {
            for Statement::Assign(dest, rvalue) in &block.statements {
                let mut bits = Bits::new(n);
                match rvalue {
                    Rvalue::Ref(_, place) => bits = address(&reach, place),
                    Rvalue::Duplicate(place) => bits = read(&reach, place),
                    Rvalue::Use(op)
                    | Rvalue::Unary(_, op)
                    | Rvalue::Cast(op, _)
                    | Rvalue::MakeDyn { value: op, .. } => operand(&reach, op, &mut bits),
                    Rvalue::Binary(_, a, b) => {
                        operand(&reach, a, &mut bits);
                        operand(&reach, b, &mut bits);
                    }
                    Rvalue::Aggregate(_, fields) => {
                        for (_, op) in fields {
                            operand(&reach, op, &mut bits);
                        }
                    }
                    Rvalue::QueryItem { index, .. } => operand(&reach, index, &mut bits),
                    Rvalue::QueryLen(_)
                    | Rvalue::Discriminant(_)
                    | Rvalue::StrLit(_)
                    | Rvalue::BytesLit(_)
                    | Rvalue::FnPointer(_) => {}
                }
                changed |= store(&mut reach, dest, &bits);
            }
            // A call: everything it's given, into its result and into
            // whatever it's given access to.
            let args = terminator_args(&block.terminator);
            if args.is_empty() && block.terminator.dest().is_none() {
                continue;
            }
            let mut bits = Bits::new(n);
            for op in args {
                operand(&reach, op, &mut bits);
            }
            if let Some(dest) = block.terminator.dest() {
                changed |= store(&mut reach, dest, &bits);
            }
            // (But not a value's own address into it: a callee can't make
            // what it's given point at itself, as Rust's borrows can't, so
            // `drop_in_place(&mut x)` or `x.f()` doesn't make `x`, and
            // what it's moved into, reach `x`.)
            let targets: Vec<usize> = bits.iter().filter(|&t| holds[t]).collect();
            for t in targets {
                let mut into = bits.clone();
                into.remove(t);
                changed |= reach[t].union(&into);
            }
        }
        // Reaching a local reaches what it reaches.
        for x in 0..n {
            let through: Vec<usize> = reach[x].iter().collect();
            for y in through {
                if y != x {
                    let more = reach[y].clone();
                    changed |= reach[x].union(&more);
                }
            }
        }
    }
    reach
}

/// For each block, the locals some way from the function's start to it
/// uses (writes, reads or borrows) before it starts.
fn initialized(body: &Body) -> Vec<Bits> {
    let n = body.locals.len();
    let blocks = body.blocks.len();
    // Each block's own uses.
    let uses: Vec<Bits> = body
        .blocks
        .iter()
        .map(|block| {
            let mut u = Bits::new(n);
            for Statement::Assign(dest, rvalue) in &block.statements {
                u.insert(dest.local.index());
                for l in rvalue_locals(rvalue) {
                    u.insert(l);
                }
            }
            if let Some(dest) = block.terminator.dest() {
                u.insert(dest.local.index());
            }
            for l in terminator_locals(&block.terminator) {
                u.insert(l);
            }
            u
        })
        .collect();
    let mut start = vec![Bits::new(n); blocks];
    // The parameters (and the result) hold theirs from the start.
    for i in 0..=body.arg_count.min(n.saturating_sub(1)) {
        start[0].insert(i);
    }
    let mut changed = true;
    while changed {
        changed = false;
        for b in 0..blocks {
            let mut out = start[b].clone();
            out.union(&uses[b]);
            for s in body.blocks[b].terminator.successors() {
                changed |= start[s.index()].union(&out);
            }
        }
    }
    start
}

/// For each block, the drop flags (of `guarded`'s) that may be set when
/// it starts: set by an assignment of anything but a constant 0 (a
/// clear), on some way from the function's start. And whether the block
/// can run at all: a drop's block can't where its flag is clear (a drop
/// of what was moved out).
fn flags_set(body: &Body, guarded: &[(usize, usize)]) -> (Vec<Bits>, Vec<bool>) {
    let n = body.locals.len();
    let blocks = body.blocks.len();
    let mut start = vec![Bits::new(n); blocks];
    let mut runs = vec![true; blocks];
    if guarded.is_empty() {
        return (start, runs);
    }
    let mut is_flag = Bits::new(n);
    for &(_, flag) in guarded {
        is_flag.insert(flag);
    }
    runs.fill(false);
    runs[0] = true;
    let mut changed = true;
    while changed {
        changed = false;
        for b in 0..blocks {
            if !runs[b] {
                continue;
            }
            let block = &body.blocks[b];
            let mut flags = start[b].clone();
            for Statement::Assign(dest, rvalue) in &block.statements {
                set_flags(&mut flags, dest, rvalue);
            }
            if let Some(dest) = block.terminator.dest() {
                flags.insert(dest.local.index());
            }
            // A switch on a flag goes to its `0` target only when it's clear
            // (a drop's test: the block that drops is the other).
            if let Terminator::SwitchInt {
                discr: Operand::Copy(p),
                targets,
                otherwise,
            } = &block.terminator
                && p.projection.is_empty()
            {
                for (v, t) in targets {
                    let mut on = flags.clone();
                    if *v == 0 {
                        on.remove(p.local.index());
                    }
                    changed |= start[t.index()].union(&on);
                    changed |= !std::mem::replace(&mut runs[t.index()], true);
                }
                if !is_flag.contains(p.local.index()) || flags.contains(p.local.index()) {
                    changed |= start[otherwise.index()].union(&flags);
                    changed |= !std::mem::replace(&mut runs[otherwise.index()], true);
                }
                continue;
            }
            for s in block.terminator.successors() {
                changed |= start[s.index()].union(&flags);
                changed |= !std::mem::replace(&mut runs[s.index()], true);
            }
        }
    }
    (start, runs)
}

/// `dest = rvalue` on the set of flags that may be set: a constant 0
/// clears `dest`, anything else may set it.
fn set_flags(flags: &mut Bits, dest: &Place, rvalue: &Rvalue) {
    if !dest.projection.is_empty() {
        return;
    }
    match rvalue {
        Rvalue::Use(Operand::Const(c)) if matches!(c.value, ConstValue::Int(0)) => {
            flags.remove(dest.local.index());
        }
        _ => {
            flags.insert(dest.local.index());
        }
    }
}

/// For each block, the locals alive after its terminator: those a block
/// that can follow it reads before writing. A block that can't run
/// (`runs`) reads nothing.
fn liveness(body: &Body, runs: &[bool]) -> Vec<Bits> {
    let n = body.locals.len();
    let blocks = body.blocks.len();
    let mut live_in = vec![Bits::new(n); blocks];
    let mut live_out = vec![Bits::new(n); blocks];
    let succs: Vec<Vec<usize>> = body
        .blocks
        .iter()
        .map(|b| {
            b.terminator
                .successors()
                .iter()
                .map(|s| s.index())
                .collect()
        })
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..blocks).rev() {
            let mut out = Bits::new(n);
            for &s in &succs[b] {
                out.union(&live_in[s]);
            }
            live_out[b] = out.clone();
            if !runs[b] {
                continue;
            }
            let mut alive = out;
            let block = &body.blocks[b];
            if let Some(dest) = block.terminator.dest()
                && dest.projection.is_empty()
            {
                alive.remove(dest.local.index());
            }
            for l in terminator_locals(&block.terminator) {
                alive.insert(l);
            }
            for Statement::Assign(dest, rvalue) in block.statements.iter().rev() {
                if dest.projection.is_empty() {
                    alive.remove(dest.local.index());
                } else {
                    alive.insert(dest.local.index());
                }
                for l in rvalue_locals(rvalue) {
                    alive.insert(l);
                }
            }
            if alive != live_in[b] {
                live_in[b] = alive;
                changed = true;
            }
        }
    }
    live_out
}

/// Whether a value of `ty` can hold an address: a reference, a box, a
/// closure, a pointer-sized integer (the library keeps addresses in
/// `usize`s: a `Vec` viewing an array holds the array's), or something
/// holding one. A `[u32; N]` can't: nothing stored in it reaches a local.
fn holds_addresses(lcx: &LayoutCx, ty: &Ty, depth: u32) -> bool {
    if depth > 8 {
        return true;
    }
    let holds = |t: &Ty| holds_addresses(lcx, t, depth + 1);
    match ty {
        Ty::Int(IntTy::Usize | IntTy::Isize) => true,
        Ty::Int(_)
        | Ty::Float(_)
        | Ty::Bool
        | Ty::Char
        | Ty::Unit
        | Ty::Never
        | Ty::Str
        | Ty::FnDef(..) => false,
        Ty::Array(t, _) | Ty::Slice(t) | Ty::Range(t) => holds(t),
        Ty::Tuple(ts) => ts.iter().any(holds),
        Ty::Adt(d, args) => match lcx.adts.enums.get(d) {
            Some(variants) => variants.iter().any(|(v, _)| {
                lcx.adts
                    .fields_in(*v, args)
                    .is_none_or(|fs| fs.iter().any(|(_, t)| holds(t)))
            }),
            None => lcx
                .adts
                .fields_in(*d, args)
                .is_none_or(|fs| fs.iter().any(|(_, t)| holds(t))),
        },
        _ => true,
    }
}

/// The locals an rvalue reads (or takes the address of).
fn rvalue_locals(rvalue: &Rvalue) -> Vec<usize> {
    let op = |o: &Operand| match o {
        Operand::Copy(p) => Some(p.local.index()),
        Operand::Const(_) => None,
    };
    match rvalue {
        Rvalue::Use(o) | Rvalue::Unary(_, o) | Rvalue::Cast(o, _) => op(o).into_iter().collect(),
        Rvalue::MakeDyn { value, .. } => op(value).into_iter().collect(),
        Rvalue::Binary(_, a, b) => op(a).into_iter().chain(op(b)).collect(),
        Rvalue::Ref(_, p) | Rvalue::Discriminant(p) | Rvalue::Duplicate(p) => {
            vec![p.local.index()]
        }
        Rvalue::QueryLen(l) => vec![l.index()],
        Rvalue::QueryItem { query, index, .. } => {
            std::iter::once(query.index()).chain(op(index)).collect()
        }
        Rvalue::Aggregate(_, fields) => fields.iter().filter_map(|(_, o)| op(o)).collect(),
        Rvalue::StrLit(_) | Rvalue::BytesLit(_) | Rvalue::FnPointer(_) => Vec::new(),
    }
}

/// What a terminator passes on: a call's arguments.
fn terminator_args(t: &Terminator) -> Vec<&Operand> {
    match t {
        Terminator::Call { args, .. }
        | Terminator::CallDyn { args, .. }
        | Terminator::Intrinsic { args, .. }
        | Terminator::CallClosure { args, .. }
        | Terminator::HostCall { args, .. } => args.iter().collect(),
        Terminator::CallPointer { func, args, .. } => std::iter::once(func).chain(args).collect(),
        Terminator::SwitchInt { discr, .. } => vec![discr],
        Terminator::Goto(_)
        | Terminator::Drop { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Resume => Vec::new(),
    }
}

/// The locals a terminator reads: its arguments, what it drops, and a
/// destination written in part (through a projection).
fn terminator_locals(t: &Terminator) -> Vec<usize> {
    let mut out: Vec<usize> = terminator_args(t)
        .into_iter()
        .filter_map(|o| match o {
            Operand::Copy(p) => Some(p.local.index()),
            Operand::Const(_) => None,
        })
        .collect();
    if let Terminator::Drop { place, .. } = t {
        out.push(place.local.index());
    }
    if let Some(dest) = t.dest()
        && !dest.projection.is_empty()
    {
        out.push(dest.local.index());
    }
    // `Return` reads the result.
    if let Terminator::Return = t {
        out.push(Local::RETURN.index());
    }
    let mut seen = HashSet::default();
    out.retain(|l| seen.insert(*l));
    out
}
