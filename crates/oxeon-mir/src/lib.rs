//! Mid-level IR: each function body as a control-flow graph of basic blocks.
//!
//! Pipeline position: **typed AST → MIR → WebAssembly**. The MIR is where
//! control flow is explicit, so it's what borrow checking (non-lexical
//! lifetimes), drop elaboration and optimizations will work on. Code
//! generation reads it and rebuilds WebAssembly's structured control flow.
//!
//! The shape follows rustc's MIR:
//! - a body has numbered locals: `_0` is the return place, then the
//!   parameters, then variables and temporaries;
//! - a block is a list of statements (`place = rvalue`) ending in one
//!   [`Terminator`] (`goto`, `switchInt`, `call`, `return`, ...);
//! - a [`Place`] is a local plus projections (`(*_1).x`).
//!
//! Lowering ([`build`]) covers the language that code generation supports.
//! For anything else it returns the reason, which code generation reports
//! as "isn't compiled to WebAssembly yet: it ...".

pub mod build;
mod pretty;

pub use build::{build, build_fn, collect_consts};

use oxeon_syntax::ast::{BinaryOp, UnaryOp};
use oxeon_types::{DefId, Ty};

/// A local variable or temporary. `Local(0)` is the return place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Local(pub u32);

impl Local {
    pub const RETURN: Local = Local(0);
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A basic block. `BasicBlock(0)` is the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BasicBlock(pub u32);

impl BasicBlock {
    pub const ENTRY: BasicBlock = BasicBlock(0);
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One function body.
#[derive(Debug, Clone)]
pub struct Body {
    /// `_0` is the return place; `_1..=arg_count` are the parameters.
    pub locals: Vec<LocalDecl>,
    pub arg_count: usize,
    pub blocks: Vec<BlockData>,
}

#[derive(Debug, Clone)]
pub struct LocalDecl {
    pub ty: Ty,
    /// The variable's name; `None` for temporaries.
    pub name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BlockData {
    pub statements: Vec<Statement>,
    pub terminator: Terminator,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    Assign(Place, Rvalue),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub local: Local,
    pub projection: Vec<Projection>,
}

impl Place {
    pub fn local(local: Local) -> Place {
        Place {
            local,
            projection: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Projection {
    /// `*place`
    Deref,
    /// `place.name`, where `name` is the field name or tuple index, and `ty`
    /// the field's type.
    Field { name: String, ty: Ty },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    Copy(Place),
    Const(Constant),
}

impl Operand {
    pub fn unit() -> Operand {
        Operand::Const(Constant {
            ty: Ty::Unit,
            value: ConstValue::Unit,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Constant {
    pub ty: Ty,
    pub value: ConstValue,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConstValue {
    /// Integers, `bool` (0 or 1) and `char` (its code point).
    Int(u128),
    Float(f64),
    Unit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Rvalue {
    Use(Operand),
    /// Arithmetic, bitwise and comparison operators (never `&&` or `||`,
    /// which become control flow).
    Binary(BinaryOp, Operand, Operand),
    /// `-x` or `!x`.
    Unary(UnaryOp, Operand),
    /// `operand as ty`
    Cast(Operand, Ty),
    /// `&place` or `&mut place`
    Ref(bool, Place),
    /// The number of items a Bevy query parameter matched.
    QueryLen(Local),
    /// A reference to component `item` of the query's row `index`.
    QueryItem {
        query: Local,
        index: Operand,
        item: usize,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Terminator {
    Goto(BasicBlock),
    /// Jumps to the target whose value equals `discr`, or to `otherwise`.
    /// `if` is `switchInt(cond) [0: else] otherwise: then`.
    SwitchInt {
        discr: Operand,
        targets: Vec<(u128, BasicBlock)>,
        otherwise: BasicBlock,
    },
    /// Calls a function of this file, stores the result in `dest`, then
    /// continues at `target`. `None` for functions that never return.
    Call {
        func: DefId,
        args: Vec<Operand>,
        dest: Place,
        target: Option<BasicBlock>,
    },
    /// Returns the value in `_0`.
    Return,
    Unreachable,
}

impl Terminator {
    pub fn successors(&self) -> Vec<BasicBlock> {
        match self {
            Terminator::Goto(t) => vec![*t],
            Terminator::SwitchInt {
                targets, otherwise, ..
            } => targets
                .iter()
                .map(|(_, t)| *t)
                .chain(std::iter::once(*otherwise))
                .collect(),
            Terminator::Call { target, .. } => target.iter().copied().collect(),
            Terminator::Return | Terminator::Unreachable => Vec::new(),
        }
    }
}

impl Body {
    pub fn local_ty(&self, local: Local) -> &Ty {
        &self.locals[local.index()].ty
    }

    /// The type of a place, following its projections.
    pub fn place_ty(&self, place: &Place) -> Ty {
        let mut ty = self.local_ty(place.local).clone();
        for p in &place.projection {
            ty = match p {
                Projection::Deref => match ty {
                    Ty::Ref(_, inner) => *inner,
                    _ => Ty::Unknown,
                },
                Projection::Field { ty, .. } => ty.clone(),
            };
        }
        ty
    }

    pub fn operand_ty(&self, op: &Operand) -> Ty {
        match op {
            Operand::Copy(place) => self.place_ty(place),
            Operand::Const(c) => c.ty.clone(),
        }
    }

    /// The parameters, as locals.
    pub fn args(&self) -> impl Iterator<Item = Local> {
        (1..=self.arg_count as u32).map(Local)
    }
}

#[cfg(test)]
mod tests;
