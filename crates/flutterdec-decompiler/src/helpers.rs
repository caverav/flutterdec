use super::{Comparison, ComparisonKind, LiftState, RuntimeStubEffect};
use flutterdec_ir::{BasicBlock, FunctionIr, IROp, LlirInstr};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

include!("helpers/registers.rs");
include!("helpers/expr.rs");
include!("helpers/instruction_parse.rs");
include!("helpers/naming.rs");
include!("helpers/state_and_flow.rs");
include!("helpers/dispatch_table.rs");
// Last, because `call_intent/extract.rs` ends with a `#[cfg(test)]` module and
// clippy::items_after_test_module rejects items after one.
include!("helpers/call_intent.rs");

mod register_arguments;
pub(super) use register_arguments::{callee, register_arguments};
mod stack_arguments;
pub(super) use stack_arguments::{stack_arguments, StackParameter, StackUse};
