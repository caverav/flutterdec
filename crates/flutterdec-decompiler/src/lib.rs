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
    /// Per register, the value the most recent call dropped from it, and the
    /// snapshot that value was read out of.
    ///
    /// This lives on `LiftState` rather than beside it because the emitter
    /// clones and restores path state around branch arms and loop bodies. A
    /// side table would keep an arm's clobber after the arm was rolled back and
    /// annotate the fall-through path with a value that path never held.
    call_clobbers: HashMap<String, CallClobber>,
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

/// What one call took from one register.
#[derive(Debug, Clone)]
struct CallClobber {
    /// Address of the clobbering instruction, which is this site's key.
    call_va: u64,
    /// The value held immediately before the call, never after it.
    value: String,
    snapshot_id: String,
}

#[derive(Debug, Clone)]
struct JoinCandidates {
    /// The rendered list: the candidate values deduplicated by first occurrence
    /// over `provenance`'s canonical order.
    values: Vec<String>,
    /// Every actual predecessor contributed a usable candidate, so the rendered
    /// list is an exhaustive claim rather than evidence. Rendered arity does not
    /// decide this: dedup can collapse three covered predecessors to one value.
    complete: bool,
    /// One attribution per emitted candidate, in ascending predecessor id, with
    /// duplicates retained - two predecessors carrying the same value are one
    /// rendered value and two attributions. This is audit data; output only reads
    /// `values`.
    provenance: Vec<control_flow::JoinCandidateProvenance>,
}

/// The register state a block ended with, kept until the annotation pass can
/// record the snapshot its candidates cite. Its index in `block_snapshots` is its
/// identity, which is what the audit's `snapshot_id` is built from.
///
/// Every snapshot is retained rather than one per block: a block emitted twice
/// would otherwise overwrite the state a recorded candidate was read from, and
/// the audit would cite a snapshot whose contents no longer exist.
#[derive(Debug, Clone)]
struct BlockSnapshot {
    block: usize,
    reg_values: HashMap<String, String>,
}

/// A rendered join body and the candidate key it owns. This Vec follows the
/// structured render order; it is never derived by iterating the lookup HashMap.
#[derive(Debug, Clone)]
struct JoinAnnotationAnchor {
    join: usize,
    /// Canonical registers with recorded candidates, sorted before output.
    candidate_regs: Vec<String>,
    /// Render-time lines. Later passes only modify or add surrounding lines;
    /// final insertion finds surviving body lines in their render order.
    lines: Vec<String>,
}

/// One unresolved read of a register an ordinary call clobbered.
///
/// Captured when the line is rendered, because that is the only moment the
/// register is known to be both unbound and unbound *by this call*. The site key
/// the audit reports is read straight off this anchor, so a record cannot claim
/// a site other than the one that produced its annotation.
#[derive(Debug, Clone)]
struct CallAnnotationAnchor {
    call_va: u64,
    /// Canonical name, e.g. `x9`.
    register: String,
    value: String,
    snapshot_id: String,
    /// Index of the line carrying the read, in the body as it was rendered. The
    /// finished line is found by aligning that body against the finished one,
    /// never by searching the finished text for something that looks like it.
    line_index: usize,
}

struct FuncEmitter<'a> {
    ir: &'a FunctionIr,
    symbol_names: &'a HashMap<u64, String>,
    pool_value_hints: Cow<'a, HashMap<u64, String>>,
    pool_semantic_hints: Cow<'a, HashMap<u64, PoolSemanticHint>>,
    /// Per-target facts for calls into known runtime stubs; empty when the SDK
    /// table did not apply, in which case every call is modelled as a Dart call.
    runtime_stubs: Cow<'a, HashMap<u64, RuntimeStubEffect>>,
    /// The argument registers each direct callee takes; empty when the function is
    /// emitted on its own, with no callee or other caller to tell from.
    register_arguments: Cow<'a, HashMap<u64, RegisterSet>>,
    locals: BTreeMap<i64, String>,
    block_by_id: HashMap<usize, &'a BasicBlock>,
    va_to_id: HashMap<u64, usize>,
    dispatch_calls: HashMap<u64, DispatchCall>,
    result_register: &'static str,
    regions: Option<Regions>,
    merges: MergeVariables,
    merge_round_limit: usize,
    /// Merge variables of everything rendered so far.
    merge_variable_names: Vec<String>,
    /// Monotonic across the whole function. Kept off `LiftState` so restoring a
    /// saved state cannot re-issue a name that already denotes another value.
    call_index: usize,
    structured_emitted: HashSet<usize>,
    loop_stack: Vec<(usize, Option<usize>)>,
    /// Arm-end values for a structured branch's follow block. This stays
    /// outside `LiftState`: restoring path state and merging registers must not
    /// erase an annotation that describes the values just discarded.
    join_candidates: HashMap<(usize, String), JoinCandidates>,
    /// Candidate keys captured with a branch, sorted before its join renders.
    /// This keeps the lookup table out of every output-affecting iteration.
    join_candidate_regs: HashMap<usize, Vec<String>>,
    /// Join bodies in deterministic render order. Final insertion uses their
    /// pre-sorted candidate keys to avoid any side-table iteration.
    join_annotation_anchors: Vec<JoinAnnotationAnchor>,
    /// One per unresolved read of a call-clobbered register, in render order.
    /// The rendering anchor is the only source of this site's key, so the
    /// audit cannot name a site the annotation was not emitted at.
    call_annotation_anchors: Vec<CallAnnotationAnchor>,
    /// The body exactly as it was rendered, kept so a call anchor's line can be
    /// followed through the rewrites that come after. Taken once, when emission
    /// ends.
    render_lines: Vec<String>,
    /// Monotonic within the function; names one pre-call snapshot.
    snapshot_index: usize,
    /// Set while a call statement is being rendered, so its own line is not
    /// annotated with an earlier call's value under the words "this call".
    rendering_call: bool,
    call_provenance: FunctionProvenance,
    /// End states of blocks that precede an annotatable join, in capture order.
    /// A join is emitted after its predecessors, and the merge there drops the
    /// bindings, so the state has to be kept rather than recomputed.
    block_snapshots: Vec<BlockSnapshot>,
    /// Audit rows the join annotations owe, kept per loss site so each site's
    /// records stay in their own output order. Empty unless the run asked for an
    /// audit.
    join_provenance: FunctionProvenance,
    /// Loop headers whose candidates were captured as a loop-entry site.
    ///
    /// Recorded at capture, not re-derived when the annotation is inserted: a
    /// loop header with several predecessors is also a join, so the site is not a
    /// property of the block id alone, and one classification with two readers
    /// cannot disagree with itself the way two derivations can.
    loop_annotation_sites: HashSet<usize>,
    /// Audit rows the loop-entry annotations owe. Its own stream, because
    /// `write_function_provenance` walks a stream in output order and a
    /// concatenation of two sites' rows is not in output order.
    loop_provenance: FunctionProvenance,
    lines: Vec<String>,
    /// Identifier renames the naming pass applied to the body.
    ///
    /// Annotation candidates are captured while a line is rendered, which is
    /// *before* `apply_name_and_type_hints` runs, so a captured value spells its
    /// locals `argN` / `local_mN` / `local_pN` - names that no longer exist by the
    /// time the annotation is inserted. Replaying this map onto the candidate is
    /// what keeps an annotation referring to an identifier the reader can find.
    identifier_renames: HashMap<String, String>,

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

use control_flow::{MergeVariables, Regions, MAX_MERGE_ROUNDS};
use control_flow::{JOIN_LOSS_SITE, LOOP_LOSS_SITE};
use helpers::*;

pub use helpers::{
    escape_pool_string_text, AnnotationLiteral, ANNOTATION_LITERALS, EXHAUSTIVE_JOIN_ANNOTATION,
    LOOP_ENTRY_ANNOTATION, NON_EXHAUSTIVE_JOIN_ANNOTATION, PRE_CALL_ANNOTATION,
};

/// Remove every value annotation from a source line, whichever loss site
/// emitted it. Other emitter comments remain observable to preserve the
/// historical quality ruler.
pub fn strip_join_annotation_span(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(line.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            let mut end = index + 1;
            while end < bytes.len() {
                match bytes[end] {
                    b'\\' => end += 2,
                    b'"' => {
                        end += 1;
                        break;
                    }
                    _ => end += 1,
                }
            }
            out.extend_from_slice(&bytes[index..end.min(bytes.len())]);
            index = end.min(bytes.len());
            continue;
        }
        let Some(literal) = annotation_at(&bytes[index..]) else {
            out.push(bytes[index]);
            index += 1;
            continue;
        };
        let Some(span) = literal.span_len(&bytes[index..]) else {
            out.extend_from_slice(&bytes[index..]);
            break;
        };
        index += span;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Return the code span before a value annotation, whichever loss site emitted
/// it. Analyses use this borrowed prefix; rewrites deliberately keep operating
/// on complete lines.
pub(crate) fn code_before_annotation(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'"' {
            index += 1;
            while index < bytes.len() {
                match bytes[index] {
                    b'\\' => index += 2,
                    b'"' => {
                        index += 1;
                        break;
                    }
                    _ => index += 1,
                }
            }
            continue;
        }
        if annotation_at(&bytes[index..]).is_some() {
            return &line[..index];
        }
        index += 1;
    }
    line
}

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
            locals,
            block_by_id,
            va_to_id,
            dispatch_calls: HashMap::new(),
            result_register: result_register(ir),
            regions: None,
            merges: MergeVariables::default(),
            merge_round_limit: MAX_MERGE_ROUNDS,
            merge_variable_names: Vec::new(),
            call_index: 0,
            structured_emitted: HashSet::new(),
            loop_stack: Vec::new(),
            join_candidates: HashMap::new(),
            join_candidate_regs: HashMap::new(),
            join_annotation_anchors: Vec::new(),
            call_annotation_anchors: Vec::new(),
            render_lines: Vec::new(),
            snapshot_index: 0,
            rendering_call: false,
            call_provenance: FunctionProvenance {
                function_id: ir.function_id,
                loss_site: CALL_LOSS_SITE,
                ..FunctionProvenance::default()
            },
            block_snapshots: Vec::new(),
            join_provenance: FunctionProvenance {
                function_id: ir.function_id,
                loss_site: JOIN_LOSS_SITE,
                ..FunctionProvenance::default()
            },
            loop_annotation_sites: HashSet::new(),
            loop_provenance: FunctionProvenance {
                function_id: ir.function_id,
                loss_site: LOOP_LOSS_SITE,
                ..FunctionProvenance::default()
            },
            lines: Vec::new(),
            identifier_renames: HashMap::new(),
            state: init_state(),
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

    fn emit(self) -> PseudocodeArtifact {
        self.emit_with_provenance().0
    }

    /// The artifact plus the audit rows its annotations owe, one set per loss
    /// site.
    ///
    /// The rows leave here without an output coordinate: it is derived from the
    /// finished artifact by finding the annotation span itself.
    ///
    /// One set per site rather than one merged list, because that search is
    /// monotonic: it resumes where the previous record was found, so identical
    /// spans are told apart by order. Two sites' records interleave in the
    /// output, so merging them into one list would leave the second site's rows
    /// searching from a cursor already past their own annotations.
    fn emit_with_provenance(mut self) -> (PseudocodeArtifact, Vec<FunctionProvenance>) {
        let fn_name = sanitize_name(&self.ir.name);
        self.dispatch_calls = dispatch_table_calls(self.ir, |before, target| {
            let stub = self.called_stub(before, target);
            stub.is_some_and(|stub| stub.preserves_registers)
        });

        // One parameter per register the Dart convention passes an argument in.
        // A lower bound, not a signature: arguments past the sixth are
        // stack-passed and not modelled.
        let params = (0..DART_ARGUMENT_REGISTERS.len())
            .map(|i| format!("dynamic arg{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        self.lines.push(format!("dynamic {fn_name}({params}) {{"));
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
        let structured = self.try_emit_structured();
        if !structured {
            self.emit_flat();
        }

        // The rendered body, before a single rewrite touches it. Every call
        // anchor indexes into this.
        self.render_lines = self.lines.clone();

        if structured {
            // `compact_lines` reads nesting: retry-flag loops, `while (true)`
            // wrappers and `continue` guards. A flat listing has none of those
            // shapes, so the rules would match nothing at best and the wrong
            // `goto` at worst. The handlers are one, so they come after it.
            self.lines.push("}".to_string());
            self.compact_lines();
            self.lines.pop();
            self.emit_handlers();
        }
        self.lines.push("}".to_string());
        for line in &mut self.lines {
            *line = Self::clean_expr(line.clone());
        }
        self.apply_name_and_type_hints(&fn_name);
        // Before the appenders: they replay the renames onto candidates, and the
        // audit's snapshot rule compares a candidate against the snapshot it cites,
        // so both sides have to be in the same namespace.
        self.normalize_provenance_namespace();
        self.append_annotations();

        let artifact = PseudocodeArtifact {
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
        };
        (
            artifact,
            vec![
                self.call_provenance,
                self.join_provenance,
                self.loop_provenance,
            ],
        )
    }

    /// Append the values lost at joins and calls beside the reads that miss them.
    ///
    /// All of them belong to the body, and a join finds its line by the registers
    /// it reads, so the handlers after a structured body stay out of the search.
    fn append_annotations(&mut self) {
        let body_end = self
            .lines
            .iter()
            .position(|line| line.trim() == HANDLERS_HEADER)
            .unwrap_or(self.lines.len());
        let handlers = self.lines.split_off(body_end);
        self.append_join_annotations();
        self.append_call_annotations();
        self.lines.extend(handlers);
    }

    fn push_line(&mut self, indent: usize, line: &str) {
        let line = format!("{}{}", "  ".repeat(indent), line);
        // Before the line is owned by `lines`, because the anchor needs the
        // register state as it stood when the read was rendered: after the push
        // the emitter may bind, drop or restore any of it.
        self.record_call_annotation_anchors(&line);
        self.lines.push(line);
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
    FuncEmitter::new(ir, symbol_names).emit()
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
    let mut emitter = FuncEmitter::new(ir, symbol_names);
    emitter.pool_value_hints = Cow::Borrowed(pool_value_hints);
    emitter.pool_semantic_hints = Cow::Borrowed(pool_semantic_hints);
    emitter.emit()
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
/// show which argument registers they take.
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
/// the returned list and the audit stream written from it do not depend on
/// scheduling.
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
    // Every function reads the same tables, so they are borrowed rather than
    // deep-copied into each emitter.
    let emit = |f: &FunctionIr| {
        let mut emitter = FuncEmitter::new(f, symbol_names);
        emitter.pool_value_hints = Cow::Borrowed(pool_value_hints);
        emitter.pool_semantic_hints = Cow::Borrowed(pool_semantic_hints);
        emitter.runtime_stubs = Cow::Borrowed(runtime_stubs);
        emitter.register_arguments = Cow::Borrowed(&register_arguments);
        emitter.emit_with_provenance()
    };
    let (artifacts, provenance): (Vec<_>, Vec<_>) =
        parallel_map(ir, workers, || (), |_, f| emit(f))
            .into_iter()
            .unzip();
    if audit_enabled() {
        for (artifact, provenance) in artifacts.iter().zip(&provenance) {
            for site in provenance {
                write_function_provenance(&artifact.source, site);
            }
        }
    }
    artifacts
}

#[cfg(test)]
mod tests;
