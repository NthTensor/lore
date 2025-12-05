//! Defines bytecode representation used by the interpreter.

use alloc::boxed::Box;

use crate::model::Predicate;

/// A compiled logic program.
///
/// Programs are created by [compiling IR](crate::compiler::IrProgram::compile).
/// Once you have a compiled program, use a [`Query`](crate::interpreter::Query)
/// to run it against your [`Model`](crate::model::Model).
#[derive(Debug, Eq, PartialEq)]
pub struct Program<P: Predicate> {
    pub(crate) ops: Box<[Operation<P>]>,
    pub(crate) num_vars: usize,
}

/// An operation run durring a query.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Operation<P> {
    // Previous op
    pub backtrack: usize,
    // Next op
    pub progress: usize,
    // Applies the operation
    pub instruction: Instruction<P>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Instruction<P> {
    // Begins the program.
    // - call: progress.
    // - redo: terminate the program.
    Begin,
    // Evaluates a predicate.
    // - call: progress if the predicate succeeds, backtrack if it fails.
    // - redo: progress if the predicate succeeds, backtrack if it fails.
    Call { predicate: P },
    // Splits the search across disjoint branches.
    // - call: jump to the first branch
    // - redo: jump to the next avalible branch, or backtrack.
    //
    // By convention, `progress` points to the matching `Merge` op.
    Branch { branches: Box<[usize]> },
    // Merges multiple branches back together.
    // - call: track the previous op and progress
    // - redo: backtrack to stored previous op
    //
    // By convention, `backtrack` points to the matching `Branch` op.
    Merge,
    // Progresses if the following block is false.
    // - call: set negation flag and jump to subsiquent op.
    // - redo: progress if negation flag is set, backtrack otherwise.
    //
    // Expected Layout:
    //     n    [Not]  { next: m+1 }
    //     ...    <not block>
    //     m    [Cut]  { next: n   }
    //     m+1  <any>  { prev: n   }
    Not,
    // Terminates a not block.
    // - call: unset the negation flag and jump back to the not op.
    // - redo: error, this should never be called.
    Cut,
    // Ends the program.
    // - call: yeild results.
    // - redo: backtrack.
    End,
}
