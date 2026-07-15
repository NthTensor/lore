//! Lore is a flexible model-backed logic programming engine.
//!
//! # Usage
//!
//! Lore is designed to be maximally flexible; at the cost of being slightly
//! involved to set up. To start using lore, you will need to define:
//! 1. A [`Model`](crate::model::Model), which stores the data you want to reason about or query.
//! 3. One or more [`Value`](crate::model::Value) types, which can be assigned to variables by a query.
//! 2. A [`Predicate`](crate::model::Predicate), which queries the model to create variable assignments.
//!
//! To actually do anything useful with lore, you will have to create a
//! [`Program`](crate::program::Program) and run it against your model using a
//! [`Query`](crate::interpreter::Query).

#![no_std]

extern crate alloc;

pub mod compiler;
pub mod interpreter;
pub mod predicate;
pub mod program;
