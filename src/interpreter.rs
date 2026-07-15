//! Contains a bytecode interpreter that executes queries.

use alloc::{boxed::Box, sync::Arc, vec};

use crate::{
    predicate::Predicate,
    program::{Instruction, Operation, Program},
};

/// Executes a [`Program`] against a [`Model`].
#[derive(Debug)]
pub struct Query<P>
where
    P: Predicate,
{
    complete: bool,
    program: Arc<Program<P>>,
    ctx: Ctx<P::Memory>,
}

impl<P> Query<P>
where
    P: Predicate,
{
    /// Creats a new query. This takes the model and program by reference so
    /// that multiple copies of the same program can be run at once without
    /// cloning.
    pub fn new(program: Arc<Program<P>>, memory: P::Memory) -> Self {
        let num_ops = program.ops.len();
        Self {
            program,
            complete: false,
            ctx: Ctx {
                memory,
                cur_op: 0,
                prev_op: 0,
                retry: false,
                indicies: vec![0; num_ops * P::INDICIES].into(),
                indicies_per_op: P::INDICIES,
            },
        }
    }

    /// Evaluates the query. If this returns `true`, the run was succesful and
    /// you can read variables using [`Query::read_var`]. You can also call this
    /// function again, to get a new solution.
    ///
    /// When this returns `false, the query is complete. Running it again will
    /// do nothing, and [`Query::read_var`] will always return `None`.
    pub fn run(&mut self, model: &P::Model) -> bool {
        if self.complete {
            return false;
        }
        let success = run(model, &self.program.ops, &mut self.ctx);
        self.ctx.retry = true; // the next time we run this, it will backtrack
        if !success {
            self.complete = true;
        }
        success
    }

    /// Reads a variable from the query. This returns `None` if the variable is
    /// not bound.
    pub fn memory(&self) -> &P::Memory {
        &self.ctx.memory
    }
}

/// Query context, which can only be accessed inside predicates.
#[derive(Debug)]
pub struct Ctx<M> {
    // A buffer storing variable values.
    memory: M,
    // Index of the current operation.
    cur_op: usize,
    // Index of the previous operation.
    prev_op: usize,
    // Set to true when backtracking
    retry: bool,
    // A list of search indicies. Each operation is allocated three values,
    // which they can use for state.
    indicies: Box<[usize]>,
    // Number of indicies per op
    indicies_per_op: usize,
}

impl<M> Ctx<M> {
    pub fn memory(&mut self) -> &mut M {
        &mut self.memory
    }

    /// Returns true if the predicate is being retried.
    pub fn retry(&self) -> bool {
        self.retry
    }

    /// Returns a set of three mutable indicies for the current predicat. These
    /// can be used by predicates to iplement iteration over collections.
    pub fn indicies(&mut self) -> &mut [usize] {
        let start = self.cur_op * self.indicies_per_op;
        let end = (self.cur_op + 1) * self.indicies_per_op;
        let slice = &mut self.indicies[start..end];
        slice.try_into().unwrap()
    }
}

fn run<P>(model: &P::Model, ops: &[Operation<P>], ctx: &mut Ctx<P::Memory>) -> bool
where
    P: Predicate,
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
                if success {
                    op.progress
                } else {
                    op.backtrack
                }
            }
            // Jumps to diverging ops.
            Instruction::Branch { ref branches } => {
                let retry = ctx.retry;
                let branch = &mut ctx.indicies()[0];
                if !retry {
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
                    ctx.indicies()[0] = ctx.prev_op;
                    op.progress
                } else {
                    // When backtracking, return to the `prev_op` we saved previously.
                    ctx.indicies()[0]
                }
            }
            // At the end of the program, return success.
            Instruction::End if !ctx.retry => return true,
            Instruction::End => op.backtrack,
        };

        ctx.retry = next_op < ctx.cur_op;
        ctx.prev_op = ctx.cur_op;
        ctx.cur_op = next_op;
    }
}

#[cfg(test)]
mod test {

    #[cfg(test)]
    extern crate std;

    use alloc::collections::btree_map::BTreeMap;

    use crate::predicate::Predicate;

    use super::*;

    type Str = &'static str;

    #[derive(Debug)]
    struct FriendFoodModel {
        // Which people like which people
        best_friend: BTreeMap<Str, Str>,
        // Which people like which food
        favorate_food: BTreeMap<Str, Str>,
    }

    #[derive(Debug)]
    enum Term {
        Var(usize),
        Literal(Str),
    }

    #[derive(Debug)]
    enum PredicateKind {
        BestFriend,
        FavorateFood,
    }

    #[derive(Debug)]
    struct FriendFoodPredicate {
        arg_1: Term,
        arg_2: Term,
        kind: PredicateKind,
    }

    impl Predicate for FriendFoodPredicate {
        type Model = FriendFoodModel;

        type Storage = Str;

        fn apply(&self, ctx: &mut Ctx<Str>, model: &Self::Model) -> bool {
            if !ctx.retry() {
                ctx.indicies()[0] = 0;
            }
            let i = ctx.indicies()[0];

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
                        var_2.bind(*best_friend);
                        true
                    } else {
                        false
                    }
                }
                (Var::Unbound(var_1), Var::Bound(var_2)) => {
                    let person = dict
                        .iter()
                        .filter(|(_, best_friend)| **best_friend == var_2)
                        .nth(i)
                        .map(|(person, _)| person);
                    let outcome = if let Some(person) = person {
                        var_1.bind(*person);
                        true
                    } else {
                        false
                    };
                    ctx.indicies()[0] = i + 1;
                    outcome
                }
                (Var::Unbound(var_1), Var::Unbound(var_2)) => {
                    let outcome = if let Some((person, best_friend)) = dict.iter().nth(i) {
                        var_1.bind(person);
                        var_2.bind(best_friend);
                        true
                    } else {
                        false
                    };
                    ctx.indicies()[0] = i + 1;
                    outcome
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
        let program: Arc<Program<FriendFoodPredicate>> = Arc::new(Program {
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
        });

        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.run(&model), false);
    }

    #[test]
    fn test_call_one() {
        let model = get_test_model();

        // A program that simply lists all best friend relationships.
        let program = Arc::new(Program {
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
        });

        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("agitha"));
        assert_eq!(query.read_var(1), Some("barbra"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("barbra"));
        assert_eq!(query.read_var(1), Some("agitha"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("fanny"));
        assert_eq!(query.read_var(1), Some("gloria"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("gloria"));
        assert_eq!(query.read_var(1), Some("fanny"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("hildigard"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(&model), false);
    }

    #[test]
    fn test_run_call_two() {
        let model = get_test_model();

        // A program that finds all pairs of mutual best-friends.
        let program = Arc::new(Program {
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
        });

        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("agitha"));
        assert_eq!(query.read_var(1), Some("barbra"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("barbra"));
        assert_eq!(query.read_var(1), Some("agitha"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("fanny"));
        assert_eq!(query.read_var(1), Some("gloria"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("gloria"));
        assert_eq!(query.read_var(1), Some("fanny"));

        assert_eq!(query.run(&model), false);
    }

    #[test]
    fn test_run_call_three() {
        let model = get_test_model();

        // A program that finds a cycle of three best friends.
        let program = Arc::new(Program {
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
        });

        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));
        assert_eq!(query.read_var(2), Some("esmerelda"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));
        assert_eq!(query.read_var(2), Some("charlotte"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));
        assert_eq!(query.read_var(2), Some("dorathy"));

        assert_eq!(query.run(&model), false);
    }

    #[test]
    fn test_run_call_not() {
        let model = get_test_model();

        // A program that finds asymetric best-friend pairings.
        let program = Arc::new(Program {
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
        });

        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("hildigard"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(&model), false);
    }

    #[test]
    fn test_run_call_and() {
        let model = get_test_model();

        // A program that finds asymetric best-friend pairings.
        let program = Arc::new(Program {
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
        });

        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("charlotte"));
        assert_eq!(query.read_var(1), Some("dorathy"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("dorathy"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("esmerelda"));
        assert_eq!(query.read_var(1), Some("charlotte"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("hildigard"));
        assert_eq!(query.read_var(1), Some("esmerelda"));

        assert_eq!(query.run(&model), false);
    }

    #[test]
    fn test_run_complex_predicate() {
        let model = get_test_model();

        // Find someone who has the same favorate food as their best friend.
        let program = Arc::new(Program {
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
        });
        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("fanny"));
        assert_eq!(query.read_var(1), Some("gloria"));
        assert_eq!(query.read_var(2), Some("falafel"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("gloria"));
        assert_eq!(query.read_var(1), Some("fanny"));
        assert_eq!(query.read_var(2), Some("falafel"));

        assert_eq!(query.run(&model), false);
    }

    #[test]
    fn test_run_branch() {
        let model = get_test_model();

        // Find people who's favorate foods are apples or chestnuts.
        let program = Arc::new(Program {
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
        });
        let mut query = Query::new(program, vec![]);

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("agitha"));

        assert_eq!(query.run(&model), true);
        assert_eq!(query.read_var(0), Some("charlotte"));

        assert_eq!(query.run(&model), false);
    }
}
