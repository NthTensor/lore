//! Contains a compiler that can produce bytecode programs from IR.

use alloc::{boxed::Box, vec::Vec};

use crate::{
    model::Predicate,
    program::{Instruction, Operation, Program},
};

/// The IR (or "Intermediary Representation") of a logic program.
///
/// This can be [compiled](IrProgram::compile) to produce a [bytecode program](crate::program::Program)
/// which can then be run by a [`Query`](crate::interpreter::Query).
///
/// Lore expects you to generate IR programs yourself.
#[derive(Debug)]
pub struct IrProgram<P>
where
    P: Predicate,
{
    /// An IR program is composed of a tree of [`IrNode`] values. This is the
    /// root of that tree.
    pub root: IrNode<P>,
    /// The number of variables to allocate space for when running the program.
    /// Variables are identified by numeric index, and if you use an index above
    /// the allocated number, your program may have errors or crash.
    pub num_vars: usize,
}

impl<P> IrProgram<P>
where
    P: Predicate,
{
    pub fn compile(self) -> Program<P> {
        let mut ops = Vec::new();

        ops.push(Operation {
            backtrack: 0,
            progress: 1,
            instruction: Instruction::Begin,
        });

        self.root.write_to(&mut ops);

        ops.push(Operation {
            backtrack: ops.len() - 1,
            progress: ops.len(),
            instruction: Instruction::End,
        });

        Program {
            ops: ops.into(),
            num_vars: self.num_vars,
        }
    }
}

/// A node in an intermediary representation program. Nodes represent either
/// isolated predicates or logical connectives (and, or, not).
#[derive(Debug)]
pub enum IrNode<P> {
    /// Evaluate a predicate. The program will progress only if the predicate
    /// finds a valid assignment for all it's variables.
    Predicate(P),
    /// Applies logical negation to a block. The program will progress only if the
    /// contained node does not progress.
    Not(Box<IrNode<P>>),
    /// Applies a series of nodes one after the other. This has the effect of
    /// a logical 'and' connective. The program will only progress if all the
    /// contained nodes progress.
    All(Box<[IrNode<P>]>),
    /// Tries one of a series of nodes. The program will progress if any one
    /// of the contained nodes progresses.
    Any(Box<[IrNode<P>]>),
}

impl<P> IrNode<P>
where
    P: Predicate,
{
    fn write_to(self, ops: &mut Vec<Operation<P>>) {
        match self {
            IrNode::Predicate(predicate) => ops.push(Operation {
                backtrack: ops.len() - 1,
                progress: ops.len() + 1,
                instruction: Instruction::Call { predicate },
            }),
            IrNode::Not(node) => {
                let not_op = ops.len();

                ops.push(Operation {
                    backtrack: not_op - 1,
                    progress: not_op, // Placeholder
                    instruction: Instruction::Not,
                });

                node.write_to(ops);

                ops.push(Operation {
                    backtrack: not_op,
                    progress: not_op,
                    instruction: Instruction::Cut,
                });

                ops[not_op].progress = ops.len();
            }
            IrNode::All(nodes) => {
                for node in nodes {
                    node.write_to(ops)
                }
            }
            IrNode::Any(nodes) => {
                let branch_op = ops.len();

                ops.push(Operation {
                    backtrack: branch_op - 1,
                    progress: branch_op, // Placeholder
                    instruction: Instruction::Branch {
                        branches: Box::new([]), // Placeholder
                    },
                });

                let mut branches = Vec::new();
                for node in nodes {
                    let head = ops.len();
                    node.write_to(ops);
                    ops[head].backtrack = branch_op;
                    branches.push((head, ops.len() - 1));
                }

                ops[branch_op].instruction = Instruction::Branch {
                    branches: branches.iter().map(|(i, _)| *i).collect(),
                };

                let merge_op = ops.len();
                ops[branch_op].progress = merge_op;

                ops.push(Operation {
                    backtrack: branch_op,
                    progress: merge_op + 1,
                    instruction: Instruction::Merge,
                });

                for (head, tail) in branches {
                    // Connect up the seperate branches to point to the common branch and merge ops.
                    ops[head].backtrack = branch_op;
                    ops[tail].progress = merge_op;
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use pretty_assertions::assert_eq;

    use crate::{interpreter::Ctx, model::Model};

    use super::*;

    struct TestModel;

    impl Model for TestModel {
        type Predicate = TestPredicate;

        type Storage = ();
    }

    #[derive(Debug, Eq, PartialEq)]
    struct TestPredicate;

    impl Predicate for TestPredicate {
        type Model = TestModel;

        fn apply(
            &self,
            _ctx: &mut Ctx<<Self::Model as Model>::Storage>,
            _model: &Self::Model,
        ) -> bool {
            unimplemented!()
        }
    }

    #[test]
    fn test_compile_predicate() {
        let ir_program = IrProgram {
            root: IrNode::Predicate(TestPredicate),
            num_vars: 0,
        };

        let correct_program = Program {
            ops: Box::new([
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 2,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 0,
        };

        assert_eq!(ir_program.compile(), correct_program);
    }

    #[test]
    fn test_compile_all_three() {
        let ir_program = IrProgram {
            root: IrNode::All(Box::new([
                IrNode::Predicate(TestPredicate),
                IrNode::Predicate(TestPredicate),
                IrNode::Predicate(TestPredicate),
            ])),
            num_vars: 0,
        };

        let correct_program = Program {
            ops: Box::new([
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 3,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 2,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 3,
                    progress: 4,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 0,
        };

        assert_eq!(ir_program.compile(), correct_program);
    }

    #[test]
    fn test_compile_not() {
        let ir_program = IrProgram {
            root: IrNode::All(Box::new([
                IrNode::Predicate(TestPredicate),
                IrNode::Not(Box::new(IrNode::Predicate(TestPredicate))),
            ])),
            num_vars: 0,
        };

        let correct_program = Program {
            ops: Box::new([
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                Operation {
                    backtrack: 0,
                    progress: 2,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 5,
                    instruction: Instruction::Not,
                },
                Operation {
                    backtrack: 2,
                    progress: 4,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 2,
                    progress: 2,
                    instruction: Instruction::Cut,
                },
                Operation {
                    backtrack: 4,
                    progress: 5,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 0,
        };

        assert_eq!(ir_program.compile(), correct_program);
    }

    #[test]
    fn test_compile_any_one() {
        let ir_program = IrProgram {
            root: IrNode::All(Box::new([IrNode::Any(Box::new([IrNode::Predicate(
                TestPredicate,
            )]))])),
            num_vars: 0,
        };

        let correct_program = Program {
            ops: Box::new([
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                Operation {
                    backtrack: 0,
                    progress: 3,
                    instruction: Instruction::Branch {
                        branches: Box::new([2]),
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 3,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 4,
                    instruction: Instruction::Merge,
                },
                Operation {
                    backtrack: 3,
                    progress: 4,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 0,
        };

        assert_eq!(ir_program.compile(), correct_program);
    }

    #[test]
    fn test_compile_any_multiple() {
        let ir_program = IrProgram {
            root: IrNode::All(Box::new([IrNode::Any(Box::new([
                IrNode::Predicate(TestPredicate),
                IrNode::Predicate(TestPredicate),
                IrNode::Predicate(TestPredicate),
            ]))])),
            num_vars: 0,
        };

        let correct_program = Program {
            ops: Box::new([
                Operation {
                    backtrack: 0,
                    progress: 1,
                    instruction: Instruction::Begin,
                },
                Operation {
                    backtrack: 0,
                    progress: 5,
                    instruction: Instruction::Branch {
                        branches: Box::new([2, 3, 4]),
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 5,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 5,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 5,
                    instruction: Instruction::Call {
                        predicate: TestPredicate,
                    },
                },
                Operation {
                    backtrack: 1,
                    progress: 6,
                    instruction: Instruction::Merge,
                },
                Operation {
                    backtrack: 5,
                    progress: 6,
                    instruction: Instruction::End,
                },
            ]),
            num_vars: 0,
        };

        assert_eq!(ir_program.compile(), correct_program);
    }
}
