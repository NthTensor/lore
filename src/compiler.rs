//! Contains a compiler that can produce bytecode programs from IR.

use alloc::{boxed::Box, sync::Arc, vec::Vec};

use crate::{
    predicate::Predicate,
    program::{Instruction, Operation, Program},
};

/// A node in an intermediary representation program. Nodes represent either
/// isolated predicates or logical connectives (and, or, not).
#[derive(Debug)]
pub enum IrNode<P> {
    /// Evaluate a predicate. The program will progress only if the predicate
    /// finds a valid assignment for all it's variables.
    Predicate(P),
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
    pub fn compile(self) -> Arc<Program<P>> {
        let mut ops = Vec::new();

        ops.push(Operation {
            backtrack: 0,
            progress: 1,
            instruction: Instruction::Begin,
        });

        self.write_to(&mut ops);

        ops.push(Operation {
            backtrack: ops.len() - 1,
            progress: ops.len(),
            instruction: Instruction::End,
        });

        Arc::new(Program { ops: ops.into() })
    }

    fn write_to(self, ops: &mut Vec<Operation<P>>) {
        match self {
            IrNode::Predicate(predicate) => ops.push(Operation {
                backtrack: ops.len() - 1,
                progress: ops.len() + 1,
                instruction: Instruction::Call { predicate },
            }),
            IrNode::All(nodes) if nodes.len() > 0 => {
                for node in nodes {
                    node.write_to(ops)
                }
            }
            IrNode::Any(nodes) if nodes.len() > 0 => {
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
            _ => {}
        }
    }
}

#[cfg(test)]
mod test {
    use pretty_assertions::assert_eq;

    use crate::{interpreter::Ctx, predicate::Predicate};

    use super::*;

    struct TestModel;

    #[derive(Debug, Eq, PartialEq)]
    struct TestPredicate;

    impl Predicate for TestPredicate {
        type Model = TestModel;

        type Storage = ();

        fn apply(&self, _ctx: &mut Ctx<()>, _model: &Self::Model) -> bool {
            unimplemented!()
        }
    }

    #[test]
    fn test_compile_predicate() {
        let ir_program = IrProgram {
            root: IrNode::Predicate(TestPredicate),
            num_vars: 0,
        };

        let correct_program = Arc::new(Program {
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
        });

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

        let correct_program = Arc::new(Program {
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
        });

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

        let correct_program = Arc::new(Program {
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
        });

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

        let correct_program = Arc::new(Program {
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
        });

        assert_eq!(ir_program.compile(), correct_program);
    }
}
