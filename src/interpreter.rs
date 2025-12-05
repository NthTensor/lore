//! Contains a bytecode interpreter that executes queries.

use core::{cell::Cell, mem::MaybeUninit};

use alloc::{boxed::Box, vec};

use crate::{
    model::{Model, Predicate, Value},
    program::{Instruction, Operation, Program},
};

/// Executes a [`Program`] against a [`Model`].
pub struct Query<'i, M>
where
    M: Model,
{
    complete: bool,
    model: &'i M,
    program: &'i Program<M::Predicate>,
    ctx: Ctx<M::Storage>,
}

impl<'i, M> Query<'i, M>
where
    M::Storage: Copy,
    M: Model,
{
    /// Creats a new query. This takes the model and program by reference so
    /// that multiple copies of the same program can be run at once without
    /// cloning.
    pub fn new(model: &'i M, program: &'i Program<M::Predicate>) -> Self {
        Self {
            model,
            program,
            complete: false,
            ctx: Ctx {
                new_bindings: Cell::new(0),
                bound: program.ops.iter().map(|_| 0).collect(),
                var_storage: vec![Cell::new(MaybeUninit::uninit()); program.num_vars].into(),
                cur_op: 0,
                prev_op: 0,
                retry: false,
                op_state: program.ops.iter().map(|_| 0).collect(),
                signal: false,
            },
        }
    }

    /// Evaluates the query. If this returns `true`, the run was succesful and
    /// you can read variables using [`Query::read_var`]. You can also call this
    /// function again, to get a new solution.
    ///
    /// When this returns `false, the query is complete. Running it again will
    /// do nothing, and [`Query::read_var`] will always return `None`.
    pub fn run(&mut self) -> bool {
        if self.complete {
            return false;
        }
        let success = run(self.model, &self.program.ops, &mut self.ctx);
        self.ctx.retry = true; // the next time we run this, it will backtrack
        if !success {
            self.complete = true;
        }
        success
    }

    /// Reads a variable from the query. This returns `None` if the variable is
    /// not bound.
    pub fn read_var<V>(&self, var: usize) -> Option<V>
    where
        M::Storage: Copy,
        V: Value<Storage = M::Storage>,
    {
        if self.ctx.bound[self.ctx.cur_op] & (1 << var) != 0 {
            let storage = unsafe { self.ctx.var_storage[var].get().assume_init() };
            let value = V::from_storage(storage);
            Some(value)
        } else {
            None
        }
    }
}

/// Query context, which can only be accessed inside predicates.
pub struct Ctx<S> {
    // Tracks which variables were bound by the current operation
    new_bindings: Cell<u64>,
    // A sequence of bit-sets, one for each operation, tracking which variables
    // are bound at which op.
    bound: Box<[u64]>,
    // A buffer storing variable values.
    var_storage: Box<[Cell<MaybeUninit<S>>]>,
    // Index of the current operation.
    cur_op: usize,
    // Index of the previous operation.
    prev_op: usize,
    // Set to true when backtracking
    retry: bool,
    // Each operation is allowed exactly one usize worth of state. Surprisingly,
    // this is sufficent for very complex behavior.
    op_state: Box<[usize]>,
    // Used to implement negations. This is set by a `Not` op and unset either
    // by that same `Not` op or by a subsiquent `Cut` op.
    signal: bool,
}

impl<S> Ctx<S> {
    /// Access a variable. If the variable has been bound to a value, this
    /// returns [`Var::Bound`] with that value. Otherwise this returns
    /// [`Var::Unbound`] with a [`Bind`] reference that will allow you to bind
    /// the variable.
    ///
    /// This can safely be called multiple times, although only the first
    /// attempt to bind a variable will succeed.
    pub fn var<V>(&self, var: usize) -> Var<V>
    where
        S: Copy,
        V: Value<Storage = S>,
    {
        let var_binding = 1 << var;
        if self.bound[self.cur_op] & var_binding != 0 {
            let storage = unsafe { self.var_storage[var].get().assume_init() };
            let value = V::from_storage(storage);
            Var::Bound(value)
        } else {
            let bind = Bind {
                var_binding,
                new_bindings: &self.new_bindings,
                storage: &self.var_storage[var],
            };
            Var::Unbound(bind)
        }
    }

    /// Returns true if the predicate is being retried.
    pub fn retry(&self) -> bool {
        self.retry
    }

    /// Gets the state for the current predicate. Each predicate is allowed
    /// exactly one usize of state.
    pub fn state(&mut self) -> &mut usize {
        &mut self.op_state[self.cur_op]
    }
}

fn run<M>(model: &M, ops: &[Operation<M::Predicate>], ctx: &mut Ctx<M::Storage>) -> bool
where
    M: Model,
{
    loop {
        let op = &ops[ctx.cur_op];
        let next_op = match op.instruction {
            // At the start of the program, we just progress forward.
            Instruction::Begin if !ctx.retry => 1,
            // If we backtrack to the start, we return failure.
            Instruction::Begin => return false,
            // Evaluate a predicate. Progress on success, backtrack on failure.
            Instruction::Call { ref predicate } => {
                let success = predicate.apply(ctx, model);
                if success { op.progress } else { op.backtrack }
            }
            // Jumps to diverging ops.
            Instruction::Branch { ref branches } => {
                let branch = &mut ctx.op_state[ctx.cur_op];
                if !ctx.retry {
                    // On the first call, choose the first branch.
                    *branch = 0;
                } else {
                    // When backtracking, choose the next branch.
                    *branch += 1;
                }
                // If the branch exists, jump to it. Otherwise backtrack.
                if let Some(anchor) = branches.get(*branch) {
                    *anchor
                } else {
                    op.backtrack
                }
            }
            // Merges multiple branches back together.
            Instruction::Merge => {
                if !ctx.retry {
                    // When first called, track the previous op and progress.
                    ctx.op_state[ctx.cur_op] = ctx.prev_op;
                    op.progress
                } else {
                    // When backtracking, return to the `prev_op` we saved previously.
                    ctx.op_state[ctx.cur_op]
                }
            }
            // Progresses only if the a block fails.
            Instruction::Not => {
                if !ctx.retry {
                    // On the first call, jump into the block.
                    ctx.op_state[ctx.cur_op] = ctx.signal as usize;
                    ctx.signal = true;
                    ctx.cur_op + 1
                } else if ctx.signal {
                    // If `signal` is true, then we the block backtracked before
                    // reaching the cut op, or in other words: the block failed.
                    //
                    // That means we should progress.
                    ctx.signal = ctx.op_state[ctx.cur_op] > 0;
                    op.progress
                } else {
                    // If `signal` is false, either we reached `Cut` in the
                    // sub-block, or we already progressed and backtracked.
                    // Either way, we should backtrack normally.
                    ctx.signal = ctx.op_state[ctx.cur_op] > 0;
                    op.backtrack
                }
            }
            // Terminates `Not` block with falure.
            Instruction::Cut => {
                // Jump back to the `Not` op and inform it that the block
                // completed succesfully.
                if !ctx.retry() {
                    ctx.signal = false;
                    op.progress
                } else {
                    op.backtrack
                }
            }
            // At the end of the program, return success.
            Instruction::End if !ctx.retry => return true,
            Instruction::End => op.backtrack,
        };

        ctx.retry = next_op < ctx.cur_op;

        if !ctx.retry {
            ctx.bound[next_op] = ctx.bound[ctx.cur_op] | ctx.new_bindings.get();
        }
        ctx.new_bindings.set(0);

        ctx.prev_op = ctx.cur_op;
        ctx.cur_op = next_op;
    }
}

/// Represents an unbound variable argument, which can be used to create a binding.
///
/// You can access a binding via [`Ctx::var`].
pub struct Bind<'v, V>
where
    V: Value,
{
    var_binding: u64,
    new_bindings: &'v Cell<u64>,
    storage: &'v Cell<MaybeUninit<V::Storage>>,
}

impl<'v, V> Bind<'v, V>
where
    V: Value,
{
    /// Binds the variable to the provided value. This consumes itself, to
    /// prevent rebinding.
    pub fn bind(self, value: V) {
        // Only bind the variable if it's not already bound
        if self.new_bindings.get() & self.var_binding == 0 {
            let storage = V::into_storage(value);
            self.storage.set(MaybeUninit::new(storage));
            self.new_bindings
                .update(|new_bindings| new_bindings | self.var_binding);
        }
    }
}

/// A lore variable, taken from the [`Ctx`].
pub enum Var<'v, V>
where
    V: Value,
{
    /// This variant indicates the variable has been bound to a value. Once
    /// bound, it cannot be unbound except when lore backtracks.
    Bound(V),
    /// This variant indicates the variable has not yet been bound to a value.
    /// You can use the provided `Bind` value to create a binding.
    Unbound(Bind<'v, V>),
}

#[cfg(test)]
mod test {
    use alloc::collections::btree_map::BTreeMap;

    use crate::model::Predicate;

    use super::*;

    type Str = &'static str;

    struct FriendFoodModel {
        // Which people like which people
        best_friend: BTreeMap<Str, Str>,
        // Which people like which food
        favorate_food: BTreeMap<Str, Str>,
    }

    impl Model for FriendFoodModel {
        type Predicate = FriendFoodPredicate;

        type Storage = Str;
    }

    impl Value for &'static str {
        type Storage = &'static str;

        fn into_storage(self) -> Self::Storage {
            self
        }

        fn from_storage(storage: Self::Storage) -> Self {
            storage
        }
    }

    enum Term {
        Var(usize),
        Literal(Str),
    }

    enum PredicateKind {
        BestFriend,
        FavorateFood,
    }

    struct FriendFoodPredicate {
        arg_1: Term,
        arg_2: Term,
        kind: PredicateKind,
    }

    impl Predicate for FriendFoodPredicate {
        type Model = FriendFoodModel;

        fn apply(
            &self,
            ctx: &mut Ctx<<Self::Model as Model>::Storage>,
            model: &Self::Model,
        ) -> bool {
            if ctx.retry() {
                *ctx.state() += 1;
            } else {
                *ctx.state() = 0;
            }
            let offset = *ctx.state();

            let dict = match self.kind {
                PredicateKind::BestFriend => &model.best_friend,
                PredicateKind::FavorateFood => &model.favorate_food,
            };

            let var_1 = match self.arg_1 {
                Term::Var(var) => ctx.var(var),
                Term::Literal(value) => Var::Bound(value),
            };

            let var_2 = match self.arg_2 {
                Term::Var(var) => ctx.var(var),
                Term::Literal(value) => Var::Bound(value),
            };

            match (var_1, var_2) {
                (Var::Bound(var_1), Var::Bound(var_2)) => {
                    if ctx.retry() {
                        false
                    } else {
                        dict.get(var_1) == Some(&var_2)
                    }
                }
                (Var::Bound(var_1), Var::Unbound(var_2)) => {
                    if ctx.retry() {
                        false
                    } else if let Some(best_friend) = dict.get(var_1) {
                        var_2.bind(best_friend);
                        true
                    } else {
                        false
                    }
                }
                (Var::Unbound(var_1), Var::Bound(var_2)) => {
                    let person = dict
                        .iter()
                        .filter(|(_, best_friend)| **best_friend == var_2)
                        .nth(offset)
                        .map(|(person, _)| person);
                    if let Some(person) = person {
                        var_1.bind(person);
                        true
                    } else {
                        false
                    }
                }
                (Var::Unbound(var_1), Var::Unbound(var_2)) => {
                    if let Some((person, best_friend)) = dict.iter().nth(offset) {
                        var_1.bind(person);
                        var_2.bind(best_friend);
                        true
                    } else {
                        false
                    }
                }
            }
        }
    }

    fn get_test_model() -> FriendFoodModel {
        let best_friend = BTreeMap::from([
            ("agitha", "barbra"),
            ("barbra", "agitha"),
            ("charlotte", "dorathy"),
            ("dorathy", "esmerelda"),
            ("esmerelda", "charlotte"),
            ("fanny", "gloria"),
            ("gloria", "fanny"),
            ("hildigard", "esmerelda"),
        ]);

        let favorate_food = BTreeMap::from([
            ("agitha", "apples"),
            ("barbra", "beans"),
            ("charlotte", "chestnuts"),
            ("dorathy", "donuts"),
            ("esmerelda", "escargot"),
            ("fanny", "falafel"),
            ("gloria", "falafel"),
        ]);

        FriendFoodModel {
            best_friend,
            favorate_food,
        }
    }

    #[test]
    fn test_run_empty() {
        let model = get_test_model();
        // A program that does nothing.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 0,
        };
        let mut query = Query::new(&model, &program);
        assert_eq!(query.run(), true);
        assert_eq!(query.run(), false);
    }

    #[test]
    fn test_call_one() {
        let model = get_test_model();
        // A program that simply lists all best friend relationships.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Var(1),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 2
                Operation {
                    backtrack: 1,
                    progress: 2,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 2,
        };
        let mut query = Query::new(&model, &program);

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("agitha"));
        assert_eq!(query.read_var(1), Some("barbra"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("barbra"));
        assert_eq!(query.read_var(1), Some("agitha"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("fanny"));
        assert_eq!(query.read_var(1), Some("gloria"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("gloria"));
        assert_eq!(query.read_var(1), Some("fanny"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("hildigard"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(), false);
    }

    #[test]
    fn test_run_call_two() {
        let model = get_test_model();

        // A program that finds all pairs of mutual best-friends.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Var(1),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 2
                Operation {
                    backtrack: 1,
                    progress: 3,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(1),
                            arg_2: Term::Var(0),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 3
                Operation {
                    backtrack: 2,
                    progress: 3,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 2,
        };
        let mut query = Query::new(&model, &program);

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("agitha"));
        assert_eq!(query.read_var(1), Some("barbra"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("barbra"));
        assert_eq!(query.read_var(1), Some("agitha"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("fanny"));
        assert_eq!(query.read_var(1), Some("gloria"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("gloria"));
        assert_eq!(query.read_var(1), Some("fanny"));

        assert_eq!(query.run(), false);
    }

    #[test]
    fn test_run_call_three() {
        let model = get_test_model();

        // A program that finds a cycle of three best friends.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Var(1),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 2
                Operation {
                    backtrack: 1,
                    progress: 3,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(1),
                            arg_2: Term::Var(2),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 3
                Operation {
                    backtrack: 2,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(2),
                            arg_2: Term::Var(0),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 4
                Operation {
                    backtrack: 3,
                    progress: 4,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 3,
        };
        let mut query = Query::new(&model, &program);

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));
        assert_eq!(query.read_var(2), Some("esmerelda"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));
        assert_eq!(query.read_var(2), Some("charlotte"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));
        assert_eq!(query.read_var(2), Some("dorathy"));

        assert_eq!(query.run(), false);
    }

    #[test]
    fn test_run_call_not() {
        let model = get_test_model();

        // A program that finds asymetric best-friend pairings.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Var(1),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 2
                Operation {
                    backtrack: 1,
                    progress: 5,
                    instruction: Instruction::Not,
                },
                // 3
                Operation {
                    backtrack: 2,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(1),
                            arg_2: Term::Var(0),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 4
                Operation {
                    backtrack: 2,
                    progress: 2,
                    instruction: Instruction::Cut,
                },
                // 5
                Operation {
                    backtrack: 2,
                    progress: 5,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 2,
        };
        let mut query = Query::new(&model, &program);

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("hildigard"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(), false);
    }

    #[test]
    fn test_run_call_and() {
        let model = get_test_model();

        // A program that finds asymetric best-friend pairings.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Var(1),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 2
                Operation {
                    backtrack: 1,
                    progress: 5,
                    instruction: Instruction::Not,
                },
                // 3
                Operation {
                    backtrack: 2,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(1),
                            arg_2: Term::Var(0),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 4
                Operation {
                    backtrack: 2,
                    progress: 2,
                    instruction: Instruction::Cut,
                },
                // 5
                Operation {
                    backtrack: 2,
                    progress: 5,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 2,
        };
        let mut query = Query::new(&model, &program);

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("hildigard"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(), false);
    }

    #[test]
    fn test_run_complex_predicate() {
        let model = get_test_model();

        // Find someone who has the same favorate food as their best friend.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Var(1),
                            kind: PredicateKind::BestFriend,
                        },
                    },
                },
                // 2
                Operation {
                    backtrack: 1,
                    progress: 3,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Var(2),
                            kind: PredicateKind::FavorateFood,
                        },
                    },
                },
                // 3
                Operation {
                    backtrack: 2,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(1),
                            arg_2: Term::Var(2),
                            kind: PredicateKind::FavorateFood,
                        },
                    },
                },
                // 4
                Operation {
                    backtrack: 3,
                    progress: 4,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 3,
        };
        let mut query = Query::new(&model, &program);

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("fanny"));
        assert_eq!(query.read_var(1), Some("gloria"));
        assert_eq!(query.read_var(2), Some("falafel"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("gloria"));
        assert_eq!(query.read_var(1), Some("fanny"));
        assert_eq!(query.read_var(2), Some("falafel"));

        assert_eq!(query.run(), false);
    }

    #[test]
    fn test_run_branch() {
        let model = get_test_model();

        // Find people who's favorate foods are apples or chestnuts.
        let program = Program {
            ops: Box::new([
                // 0
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                // 1
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Branch {
                        branches: Box::new([2, 3]),
                    },
                },
                // 2
                Operation {
                    backtrack: 1,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Literal("apples"),
                            kind: PredicateKind::FavorateFood,
                        },
                    },
                },
                // 3
                Operation {
                    backtrack: 1,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: FriendFoodPredicate {
                            arg_1: Term::Var(0),
                            arg_2: Term::Literal("chestnuts"),
                            kind: PredicateKind::FavorateFood,
                        },
                    },
                },
                // 4
                Operation {
                    backtrack: 1,
                    progress: 5,
                    instruction: Instruction::Merge,
                },
                // 5
                Operation {
                    backtrack: 4,
                    progress: 5,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 3,
        };
        let mut query = Query::new(&model, &program);

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("agitha"));

        assert_eq!(query.run(), true);
        assert_eq!(query.read_var(0), Some("charlotte"));

        assert_eq!(query.run(), false);
    }
}
