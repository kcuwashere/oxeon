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
//! Locals the function's cleanup reads (what a panic drops) keep slots of
//! their own: a panic can happen anywhere.

use oxeon_types::fast::HashSet;

use oxeon_mir::{Body, Local, Operand, Place, Projection, Rvalue, Statement, Terminator};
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
}

/// The places of `body`'s locals that may share: `sizes` gives, for each
/// local held in memory in the frame, its size and alignment (`None` for
/// the others: values in WebAssembly locals, parameters, the result);
/// `cleanup` the blocks of the function's cleanup.
pub(crate) fn share(
    body: &Body,
    lcx: &LayoutCx,
    sizes: &[Option<(u32, u32)>],
    cleanup: &[usize],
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
    // What the cleanup reads stays where it is.
    let mut pinned = Bits::new(n);
    for &b in cleanup {
        let block = &body.blocks[b];
        for Statement::Assign(dest, rvalue) in &block.statements {
            pinned.insert(dest.local.index());
            for l in rvalue_locals(rvalue) {
                pinned.insert(l);
            }
        }
        for l in terminator_locals(&block.terminator) {
            pinned.insert(l);
        }
    }
    let candidates: Vec<usize> = (0..n)
        .filter(|&i| sizes[i].is_some_and(|(size, _)| size >= SHARED_MIN) && !pinned.contains(i))
        .collect();
    if candidates.len() < 2 {
        return Shared::default();
    }
    let holds: Vec<bool> = body
        .locals
        .iter()
        .map(|d| holds_addresses(lcx, &d.ty, 0))
        .collect();
    let reach = reach(body, &holds);
    let live = liveness(body);
    // For each local, the candidates that are alive when it is: itself,
    // and those whose memory its value may reach.
    let mut is_candidate = Bits::new(n);
    for &c in &candidates {
        is_candidate.insert(c);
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
    let started = initialized(body);
    for (b, block) in body.blocks.iter().enumerate() {
        // Before each statement, and before the terminator: what's started.
        let mut before = Vec::with_capacity(block.statements.len() + 1);
        let mut now = started[b].clone();
        for Statement::Assign(dest, rvalue) in &block.statements {
            before.push(now.clone());
            now.insert(dest.local.index());
            for l in rvalue_locals(rvalue) {
                now.insert(l);
            }
        }
        before.push(now.clone());
        let mut after_terminator = now;
        if let Some(dest) = block.terminator.dest() {
            after_terminator.insert(dest.local.index());
        }
        for l in terminator_locals(&block.terminator) {
            after_terminator.insert(l);
        }
        let both = |alive: &Bits, started: &Bits| {
            let mut out = alive.clone();
            for (a, s) in out.0.iter_mut().zip(&started.0) {
                *a &= *s;
            }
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
        note(&kept(&both(&alive, &after_terminator)), Some(&written));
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
                    keeps(l, &mut written);
                }
            }
            note(&kept(&both(&alive, &before[k + 1])), Some(&written));
            if dest.projection.is_empty() {
                alive.remove(dest.local.index());
            } else {
                alive.insert(dest.local.index());
            }
            for l in rvalue_locals(rvalue) {
                alive.insert(l);
            }
        }
        note(&kept(&both(&alive, &before[0])), None);
    }
    // Largest first, each at the lowest offset clear of those it's alive
    // with that are placed already.
    let mut order = candidates.clone();
    order.sort_by_key(|&c| std::cmp::Reverse(sizes[c].map_or(0, |(s, _)| s)));
    let mut placed: Vec<(usize, u32, u32)> = Vec::new();
    let mut align = 1;
    for c in order {
        let (size, a) = sizes[c].expect("a candidate has a size");
        align = align.max(a);
        let mut clashes: Vec<(u32, u32)> = placed
            .iter()
            .filter(|(o, ..)| together[c].contains(*o))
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
                .filter(|(o, ..)| together[c].contains(*o))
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
    }
    Shared {
        offsets: placed.iter().map(|&(c, at, _)| (c, at)).collect(),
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
            let targets: Vec<usize> = bits.iter().filter(|&t| holds[t]).collect();
            for t in targets {
                changed |= reach[t].union(&bits);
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

/// For each block, the locals alive after its terminator: those a block
/// that can follow it reads before writing.
fn liveness(body: &Body) -> Vec<Bits> {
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
            let mut alive = out.clone();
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
            live_out[b] = out;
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
