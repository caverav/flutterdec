use flutterdec_disasm_arm64::parallel::{default_workers, parallel_map};
use flutterdec_ir::{BasicBlock, FunctionIr, IROp, LlirInstr};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize)]
pub struct PseudocodeArtifact {
    pub function_id: u64,
    pub function_name: String,
    pub source: String,
    pub placeholder_ifs: usize,
    pub unresolved_cf: usize,
    pub raw_register_calls: usize,
    pub total_calls: usize,
    pub indirect_calls: usize,
    pub semantic_direct_calls: usize,
    pub semantic_indirect_calls: usize,
    pub dispatch_selector_calls: usize,
    /// Calls named from a recovered dispatch-table selector offset, as opposed to
    /// from pool metadata. Provable from the instruction stream alone.
    pub dispatch_table_calls: usize,
    /// Blocks emitted more than once: a shared continuation the structurer could
    /// not name, which a budget bounds, and code the exception handlers share
    /// with a structured body, which is listed once more.
    pub repeated_blocks: usize,
    /// Instructions on a branch arm that the lifter does not model, counted where
    /// that would otherwise have let the branch be elided as having no effect.
    pub unlifted_instructions: usize,
    pub target_va_symbol_calls: usize,
}

#[derive(Debug, Clone, Default)]
pub struct PoolSemanticHint {
    pub selector: Option<String>,
    pub owner_class: Option<String>,
    pub library_uri: Option<String>,
    pub target_va: Option<u64>,
    /// The name of the field a `Field` pool entry holds. Printed as an annotation on
    /// the pool reference and read nowhere else.
    pub field: Option<String>,
    /// The integer an `Immediate` pool entry holds, formatted for display. Printed as
    /// an annotation, because the model does not say whether the slot holds an integer
    /// or the bits of a double or a mask. A load into a `d` register does say it.
    pub immediate: Option<String>,
}

impl PoolSemanticHint {
    /// The double whose bits `immediate` holds. Only a load into a `d` register says
    /// that they are one.
    pub fn immediate_as_double(&self) -> Option<String> {
        let bits: i128 = self.immediate.as_deref()?.split(' ').next()?.parse().ok()?;
        Some(fmt_double(f64::from_bits(bits as u64)))
    }
}

#[derive(Debug, Default, Clone)]
struct LiftState {
    reg_values: HashMap<String, String>,
    selector_hints: HashMap<String, String>,
    last_cmp: Option<Comparison>,
    /// `tN` names holding what a field held before a store to it, so a jump
    /// through one is still a jump through a field.
    saved_fields: HashSet<String>,
    /// What each register of an open spill held at the push.
    spilled: HashMap<String, String>,
    /// What each slot of the outgoing argument area holds, by offset from `x15`. A value
    /// whose text would now name something else is dropped, and the slot stays readable.
    outgoing: BTreeMap<i64, String>,
}

#[derive(Debug, Clone)]
struct Comparison {
    lhs: String,
    rhs: String,
    kind: ComparisonKind,
}

#[derive(Debug, Clone, Copy)]
enum ComparisonKind {
    Integers,
    Floats,
    /// The flags of an addition or a mask test, whose result is compared with zero.
    ResultWithZero,
}

struct FuncEmitter<'a> {
    ir: &'a FunctionIr,
    symbol_names: &'a HashMap<u64, String>,
    pool_value_hints: Cow<'a, HashMap<u64, String>>,
    pool_semantic_hints: Cow<'a, HashMap<u64, PoolSemanticHint>>,
    /// Per-target facts for calls into known runtime stubs; empty when the SDK
    /// table did not apply, in which case every call is modelled as a Dart call.
    runtime_stubs: Cow<'a, HashMap<u64, RuntimeStubEffect>>,
    /// By entry address, the function being emitted included.
    register_arguments: Cow<'a, HashMap<u64, RegisterSet>>,
    stack_use: Cow<'a, StackUse>,
    /// The line of the last store to each outgoing slot, in this block since the last call.
    argument_stores: BTreeMap<i64, usize>,
    locals: BTreeMap<i64, String>,
    block_by_id: HashMap<usize, &'a BasicBlock>,
    va_to_id: HashMap<u64, usize>,
    dispatch_calls: HashMap<u64, DispatchCall>,
    result_register: &'static str,
    regions: Option<Regions>,
    merges: MergeVariables,
    /// Merge variables of everything rendered so far.
    merge_variable_names: Vec<String>,
    /// Monotonic across the whole function. Kept off `LiftState` so restoring a
    /// saved state cannot re-issue a name that already denotes another value.
    call_index: usize,
    structured_emitted: HashSet<usize>,
    loop_stack: Vec<(usize, Option<usize>)>,
    /// What x15 held at the end of each block rendered so far, `None` where nothing
    /// told. A join is rendered after its predecessors and takes its x15 from them.
    stack_pointer_at_end: HashMap<usize, Option<String>>,
    lines: Vec<String>,
    state: LiftState,
    placeholder_ifs: usize,
    unresolved_cf: usize,
    raw_register_calls: usize,
    total_calls: usize,
    indirect_calls: usize,
    semantic_direct_calls: usize,
    semantic_indirect_calls: usize,
    dispatch_selector_calls: usize,
    dispatch_table_calls: usize,
    repeated_blocks: usize,
    unlifted_instructions: usize,
    target_va_symbol_calls: usize,
}

#[derive(Debug, Default, Clone)]
struct IdentStats {
    field_access: usize,
    arith_ops: usize,
    pool_assign: usize,
    call_assign: usize,
}

mod control_flow;
mod helpers;
mod passes;

use control_flow::{MergeVariables, Regions};
use helpers::*;

pub use helpers::escape_pool_string_text;

impl<'a> FuncEmitter<'a> {
    fn new(ir: &'a FunctionIr, symbol_names: &'a HashMap<u64, String>) -> Self {
        let offsets = collect_stack_offsets(ir);
        let mut locals = BTreeMap::new();
        for off in offsets {
            locals.insert(off, local_name(off));
        }

        let mut block_by_id = HashMap::new();
        let mut va_to_id = HashMap::new();
        for b in &ir.blocks {
            block_by_id.insert(b.id, b);
            va_to_id.insert(b.start_va, b.id);
        }

        Self {
            ir,
            symbol_names,
            pool_value_hints: Cow::Owned(HashMap::new()),
            pool_semantic_hints: Cow::Owned(HashMap::new()),
            runtime_stubs: Cow::Owned(HashMap::new()),
            register_arguments: Cow::Owned(HashMap::new()),
            stack_use: Cow::Owned(StackUse::default()),
            argument_stores: BTreeMap::new(),
            locals,
            block_by_id,
            va_to_id,
            dispatch_calls: HashMap::new(),
            result_register: result_register(ir),
            regions: None,
            merges: MergeVariables::default(),
            merge_variable_names: Vec::new(),
            call_index: 0,
            structured_emitted: HashSet::new(),
            loop_stack: Vec::new(),
            stack_pointer_at_end: HashMap::new(),
            lines: Vec::new(),
            state: entry_state(RegisterSet::NONE),
            placeholder_ifs: 0,
            unresolved_cf: 0,
            raw_register_calls: 0,
            total_calls: 0,
            indirect_calls: 0,
            semantic_direct_calls: 0,
            semantic_indirect_calls: 0,
            dispatch_selector_calls: 0,
            dispatch_table_calls: 0,
            repeated_blocks: 0,
            unlifted_instructions: 0,
            target_va_symbol_calls: 0,
        }
    }

    fn emit(mut self) -> PseudocodeArtifact {
        let fn_name = sanitize_name(&self.ir.name);
        self.state = entry_state(self.arguments_of(self.ir.entry_va));
        self.dispatch_calls = dispatch_table_calls(self.ir, |before, target| {
            let stub = self.called_stub(before, target);
            stub.is_some_and(|stub| stub.preserves_registers)
        });

        let stack_use = &self.stack_use;
        self.locals
            .retain(|off, _| stack_use.parameter_in_frame(*off).is_none());

        self.lines.push(format!("dynamic {fn_name}() {{"));
        for name in self.locals.values() {
            self.lines.push(format!("  var {};", name));
        }
        if !self.locals.is_empty() {
            self.lines.push(String::new());
        }

        // Structured emission first: it emits every reachable block exactly
        // once. It declines on irreducible control flow, and verifies the
        // emit-once invariant rather than assuming it, so a failure rolls back
        // and the flat listing runs instead. `emit_flat` emits the header line
        // unconditionally, so a function with a non-empty IR can never come out
        // with an empty body and need no second fallback.
        if self.try_emit_structured() {
            // `compact_lines` reads nesting: retry-flag loops, `while (true)`
            // wrappers and `continue` guards. A flat listing has none of those
            // shapes, so the rules would match nothing at best and the wrong
            // `goto` at worst. The handlers are one, so they come after it.
            self.lines.push("}".to_string());
            self.compact_lines();
            self.lines.pop();
            self.emit_handlers();
        } else {
            self.emit_flat();
        }
        self.lines.push("}".to_string());
        for line in &mut self.lines {
            *line = Self::clean_expr(line.clone());
        }
        self.apply_name_and_type_hints(&fn_name);

        PseudocodeArtifact {
            function_id: self.ir.function_id,
            function_name: fn_name,
            source: self.lines.join("\n"),
            placeholder_ifs: self.placeholder_ifs,
            unresolved_cf: self.unresolved_cf,
            raw_register_calls: self.raw_register_calls,
            total_calls: self.total_calls,
            indirect_calls: self.indirect_calls,
            semantic_direct_calls: self.semantic_direct_calls,
            semantic_indirect_calls: self.semantic_indirect_calls,
            dispatch_selector_calls: self.dispatch_selector_calls,
            dispatch_table_calls: self.dispatch_table_calls,
            repeated_blocks: self.repeated_blocks,
            unlifted_instructions: self.unlifted_instructions,
            target_va_symbol_calls: self.target_va_symbol_calls,
        }
    }

    /// The registers the function at `va` takes its arguments in, none when nothing
    /// says.
    fn arguments_of(&self, va: u64) -> RegisterSet {
        self.register_arguments
            .get(&va)
            .copied()
            .unwrap_or_default()
    }

    fn push_line(&mut self, indent: usize, line: &str) {
        self.lines.push(format!("{}{}", "  ".repeat(indent), line));
    }
}

/// What a call to a known runtime stub does, read from the SDK per stub slot.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeStubEffect {
    /// The stub defines a value in `SharedSlowPathStubABI::kResultReg` (`R0`).
    /// When false, binding the call's result claims a value that does not exist.
    pub writes_result: bool,
    /// The stub saves and restores every non-reserved register around its
    /// runtime call, so it clobbers none of the registers a normal call would.
    pub preserves_registers: bool,
}

pub fn emit_pseudocode(ir: &FunctionIr, symbol_names: &HashMap<u64, String>) -> PseudocodeArtifact {
    emit_pseudocode_with_pool_hints(ir, symbol_names, &HashMap::new())
}

pub fn emit_pseudocode_with_pool_hints(
    ir: &FunctionIr,
    symbol_names: &HashMap<u64, String>,
    pool_value_hints: &HashMap<u64, String>,
) -> PseudocodeArtifact {
    let empty = HashMap::new();
    emit_pseudocode_with_pool_context(ir, symbol_names, pool_value_hints, &empty)
}

pub fn emit_pseudocode_with_pool_context(
    ir: &FunctionIr,
    symbol_names: &HashMap<u64, String>,
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
) -> PseudocodeArtifact {
    let alone = std::slice::from_ref(ir);
    emit_program_with_pool_context(alone, symbol_names, pool_value_hints, pool_semantic_hints)
        .remove(0)
}

pub fn emit_program(
    ir: &[FunctionIr],
    symbol_names: &HashMap<u64, String>,
) -> Vec<PseudocodeArtifact> {
    let empty = HashMap::new();
    emit_program_with_pool_hints(ir, symbol_names, &empty)
}

pub fn emit_program_with_pool_hints(
    ir: &[FunctionIr],
    symbol_names: &HashMap<u64, String>,
    pool_value_hints: &HashMap<u64, String>,
) -> Vec<PseudocodeArtifact> {
    let empty = HashMap::new();
    emit_program_with_pool_context(ir, symbol_names, pool_value_hints, &empty)
}

pub fn emit_program_with_pool_context(
    ir: &[FunctionIr],
    symbol_names: &HashMap<u64, String>,
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
) -> Vec<PseudocodeArtifact> {
    let empty = HashMap::new();
    emit_program_with_runtime_stubs(
        ir,
        symbol_names,
        pool_value_hints,
        pool_semantic_hints,
        &empty,
    )
}

/// As `emit_program_with_pool_context`, plus what the SDK says a call to each
/// known runtime stub does. Without the table every call is modelled as a normal
/// Dart call: result bound, caller-saved registers dropped. Both are wrong for a
/// shared stub, and those are the commonest calls in the binary.
pub fn emit_program_with_runtime_stubs(
    ir: &[FunctionIr],
    symbol_names: &HashMap<u64, String>,
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
    runtime_stubs: &HashMap<u64, RuntimeStubEffect>,
) -> Vec<PseudocodeArtifact> {
    emit_program_with_callees(
        ir,
        &[],
        symbol_names,
        pool_value_hints,
        pool_semantic_hints,
        runtime_stubs,
    )
}

/// As `emit_program_with_runtime_stubs`, plus functions that are not emitted and only
/// show which arguments they take.
pub fn emit_program_with_callees(
    ir: &[FunctionIr],
    callees: &[FunctionIr],
    symbol_names: &HashMap<u64, String>,
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
    runtime_stubs: &HashMap<u64, RuntimeStubEffect>,
) -> Vec<PseudocodeArtifact> {
    emit_program_with_workers(
        ir,
        callees,
        symbol_names,
        pool_value_hints,
        pool_semantic_hints,
        runtime_stubs,
        default_workers(),
    )
}

/// As `emit_program_with_callees`, with the worker count passed in so the
/// parallel path can be exercised at more than one width. Emitting a function
/// touches nothing another function reads, and `parallel_map` keeps IR order, so
/// the returned list does not depend on scheduling.
fn emit_program_with_workers(
    ir: &[FunctionIr],
    callees: &[FunctionIr],
    symbol_names: &HashMap<u64, String>,
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
    runtime_stubs: &HashMap<u64, RuntimeStubEffect>,
    workers: usize,
) -> Vec<PseudocodeArtifact> {
    let functions: Vec<&FunctionIr> = ir.iter().chain(callees).collect();
    let register_arguments =
        register_arguments(&functions, pool_semantic_hints, runtime_stubs, workers);
    let stack_arguments = stack_arguments(&functions, pool_semantic_hints, runtime_stubs, workers);
    // Every function reads the same tables, so they are borrowed rather than
    // deep-copied into each emitter.
    parallel_map(
        ir,
        workers,
        || (),
        |_, f| {
            let mut emitter = FuncEmitter::new(f, symbol_names);
            emitter.pool_value_hints = Cow::Borrowed(pool_value_hints);
            emitter.pool_semantic_hints = Cow::Borrowed(pool_semantic_hints);
            emitter.runtime_stubs = Cow::Borrowed(runtime_stubs);
            emitter.register_arguments = Cow::Borrowed(&register_arguments);
            emitter.stack_use = Cow::Borrowed(&stack_arguments[&f.entry_va]);
            emitter.emit()
        },
    )
}

#[cfg(test)]
mod tests;
