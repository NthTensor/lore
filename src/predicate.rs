//! Defines the core runtime primitives: Models, Predicates and Values.

use crate::interpreter::Ctx;

/// A logical predicate that can be matched against a model.
pub trait Predicate {
    /// The model which this predicate runs queries against.
    type Model;

    /// The storage format for variables.
    type Memory;

    const INDICIES: usize;

    /// Applies a predicate to a model. Predicates can access variables and state using the
    /// [`Ctx`].
    ///
    /// A predicate should work like this:
    /// + Read and bind variables using [`Ctx::var`](crate::interpreter::Ctx::var).
    /// + Try to find values for the unbound variables that are consistent with the bound ones.
    /// + If there is only one valid assignment, return true unless [`Ctx::retry`] is true.
    /// + If there are multiple valid assignments, return one, but don't return the same one twice.
    /// + Use [`Ctx::state`] to store an index into the candidate pool if needed.
    fn apply(&self, ctx: &mut Ctx<Self::Memory>, model: &Self::Model) -> bool;
}
