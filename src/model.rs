//! Defines the core runtime primitives: Models, Predicates and Values.

use crate::interpreter::Ctx;

/// Model that queries can run against.
pub trait Model {
    /// The predicates that can be evaluated against the model.
    type Predicate: Predicate<Model = Self>;

    /// The storage format for variables.
    type Storage;
}

/// A logical predicate that can be matched against a model.
pub trait Predicate {
    /// The model which this predicate runs queries against.
    type Model: Model<Predicate = Self>;

    /// Applies a predicate to a model. Predicates can access variables and state using the
    /// [`Ctx`].
    ///
    /// A predicate should work like this:
    /// + Read and bind variables using [`Ctx::var`](crate::interpreter::Ctx::var).
    /// + Try to find values for the unbound variables that are consistent with the bound ones.
    /// + If there is only one valid assignment, return true unless [`Ctx::retry`] is true.
    /// + If there are multiple valid assignments, return one, but don't return the same one twice.
    /// + Use [`Ctx::state`] to store an index into the candidate pool if needed.
    fn apply(&self, ctx: &mut Ctx<<Self::Model as Model>::Storage>, model: &Self::Model) -> bool;
}

/// A value that can be written into or read from type-errased storage.
pub trait Value {
    /// The backing type that can store all variable types.
    type Storage: Copy;

    /// Converts a variable value into the variable storage type.
    fn into_storage(self) -> Self::Storage;

    /// Reads a variable value out of storage.
    fn from_storage(storage: Self::Storage) -> Self;
}
