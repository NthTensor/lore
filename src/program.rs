//! Defines bytecode representation used by the interpreter.

use alloc::boxed::Box;

use crate::predicate::Predicate;

/// A compiled logic program.
///
/// Programs are created by [compiling IR](crate::compiler::IrProgram::compile).
/// Once you have a compiled program, use a [`Query`](crate::interpreter::Query)
/// to run it against your [`Model`](crate::model::Model).
#[derive(Debug, Eq, PartialEq)]
pub struct Program<P: Predicate> {
    pub(crate) ops: Box<[Operation<P>]>,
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
    // Ends the program.
    // - call: yeild results.
    // - redo: backtrack.
    End,
}
