//! Mid-level IR: a control-flow graph of basic blocks, used for borrow
//! checking (non-lexical lifetimes), drop elaboration and optimization
//! before WebAssembly codegen.
//!
//! Pipeline position: **typed HIR → MIR**. See `docs/ROADMAP.md`, milestone M2.
