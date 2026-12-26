// Renders a function by walking its region structure, emitting every reachable
// basic block exactly once.
//
// The emit-once invariant is checked rather than assumed: reaching a block that
// has already been emitted, and that is neither the enclosing loop's header nor
// its exit, is a structural failure. The whole function then falls back to the
// flat listing, so this pass can only improve output, never truncate it.

/// Quality counters, saved and restored around a structuring attempt.
#[derive(Clone, Copy)]
pub(super) struct Counters {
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

/// The emitter as it was before a rendering that may be given up.
pub(super) struct Attempt {
    lines: Vec<String>,
    state: LiftState,
    counters: Counters,
    call_index: usize,
}

/// What a block's terminator does, once its body has been emitted.
enum Flow {
    /// Control leaves the function.
    Ends,
    /// Straight-line continuation.
    Goto(usize),
    /// Two-way branch with a rendered condition.
    Branch {
        condition: String,
        taken: Option<usize>,
        not_taken: Option<usize>,
        raw_target: String,
    },
}

fn is_identifier(token: &str) -> bool {
    let mut bytes = token.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// An identifier followed by at least one `.field`. The base is an identifier
/// too, so an indexed or parenthesised base - `local_m8.f12[0x107]`,
/// `((arg0.f24 + 1)).f24` - is not a field access.
fn is_field_access(value: &str) -> bool {
    let mut segments = value.split('.');
    let Some(base) = segments.next() else {
        return false;
    };
    if !is_identifier(base) {
        return false;
    }
    let mut fields = 0usize;
    for segment in segments {
        if !is_identifier(segment) {
            return false;
        }
        fields += 1;
    }
    fields > 0
}

/// Every identifier in the lines' code. One inside a string or a comment is not code.
fn live_identifier_tokens(body: &[String]) -> HashSet<String> {
    let mut live = HashSet::new();
    for line in body {
        let bytes = line.as_bytes();
        let mut index = 0usize;
        while index < bytes.len() {
            if let Some(len) = FuncEmitter::recovered_text_len(bytes, index) {
                index += len;
                continue;
            }
            if !(bytes[index].is_ascii_alphabetic() || bytes[index] == b'_') {
                index += 1;
                continue;
            }
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            live.insert(line[start..index].to_string());
        }
    }
    live
}

/// Every name an integer register of unknown value is printed by.
static REGISTER_NAMES: LazyLock<HashSet<String>> = LazyLock::new(|| {
    (0..=30)
        .flat_map(|n| unrecovered_value_spellings(&format!("x{n}")))
        .collect()
});

/// Whether `token` is a `tN`, which only the arm that declares it can name.
fn is_temporary(token: &str) -> bool {
    token
        .strip_prefix('t')
        .is_some_and(|n| n.parse::<u32>().is_ok())
}

fn contains_identifier_token(line: &str, needle: &str) -> bool {
    line.contains(needle)
        && FuncEmitter::code_identifiers(line).any(|(start, end)| &line[start..end] == needle)
}

/// Whether `value` reads an integer or a floating-point register by name.
fn names_a_register(value: &str) -> bool {
    FuncEmitter::code_identifiers(value).any(|(start, end)| {
        let token = &value[start..end];
        REGISTER_NAMES.contains(token)
            || token
                .strip_prefix(['b', 'h', 's', 'd', 'q', 'v'])
                .is_some_and(|number| number.parse::<u8>().is_ok_and(|number| number < 32))
    })
}

/// The x15 and x29 offsets from a loop header's entry address at one point in
/// the loop, as far as the loop's own offset arithmetic follows them.
#[derive(Clone, Copy, PartialEq, Eq)]
struct StackPointerOffsets {
    /// x15's offset. This is the one the loop's decision reads.
    pointer: Option<i64>,
    /// x29's offset from the same address. Nothing is decided on it: it is
    /// carried because a native call is reached by saving x15 to the frame
    /// pointer and restoring it afterwards, and that pair only cancels when both
    /// ends of the save are followed.
    frame: Option<i64>,
}

impl StackPointerOffsets {
    /// Offsets no path describes.
    const UNKNOWN: StackPointerOffsets = StackPointerOffsets {
        pointer: None,
        frame: None,
    };

    /// The offset `reg` holds, when the loop follows it.
    fn followed(&self, reg: &str) -> Option<i64> {
        match reg {
            "x15" => self.pointer,
            "x29" => self.frame,
            _ => None,
        }
    }
}

impl<'a> FuncEmitter<'a> {
    /// Emit the whole function from its region structure. Returns false when the
    /// function has no regions (see `Regions::build`) or the walk would have to
    /// emit a block twice, in which case nothing has been appended and the caller
    /// should render the flat listing instead.
    pub(super) fn try_emit_structured(&mut self) -> bool {
        let Some(regions) = Regions::build(self.ir) else {
            return false;
        };

        let start = self.start_attempt();
        let reachable = regions.reachable_count();
        self.merges = self.merge_variable_candidates(self.structured_merge_graph(&regions));
        self.regions = Some(regions);
        loop {
            self.start_merge_round();
            let body_start = self.lines.len();
            self.assign_merge_variables(FUNCTION_ENTRY, 0, 1);
            let complete = self.render_sequence(0, None, 1, 0)
                && self.structured_emitted.len() == reachable;
            if complete && self.settle_merge_variables(body_start) {
                return true;
            }

            self.undo_attempt(&start);
            self.structured_emitted.clear();
            self.loop_stack.clear();
            self.stack_pointer_at_end.clear();
            if !complete {
                self.regions = None;
                self.merges = MergeVariables::default();
                return false;
            }
        }
    }

    pub(super) fn start_attempt(&self) -> Attempt {
        Attempt {
            lines: self.lines.clone(),
            state: self.state.clone(),
            counters: self.counter_snapshot(),
            call_index: self.call_index,
        }
    }

    pub(super) fn undo_attempt(&mut self, start: &Attempt) {
        self.lines.clone_from(&start.lines);
        self.state.clone_from(&start.state);
        self.restore_counters(start.counters);
        self.call_index = start.call_index;
    }

    /// Counters saved before a structuring attempt, so a rollback to the flat
    /// listing does not double count. Named rather than positional: the first
    /// version was an array, and inserting three fields silently rotated four of
    /// them onto each other's values.
    pub(super) fn counter_snapshot(&self) -> Counters {
        Counters {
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

    pub(super) fn restore_counters(&mut self, c: Counters) {
        let Counters {
            placeholder_ifs,
            unresolved_cf,
            raw_register_calls,
            total_calls,
            indirect_calls,
            semantic_direct_calls,
            semantic_indirect_calls,
            dispatch_selector_calls,
            dispatch_table_calls,
            repeated_blocks,
            unlifted_instructions,
            target_va_symbol_calls,
        } = c;
        self.placeholder_ifs = placeholder_ifs;
        self.unresolved_cf = unresolved_cf;
        self.raw_register_calls = raw_register_calls;
        self.total_calls = total_calls;
        self.indirect_calls = indirect_calls;
        self.semantic_direct_calls = semantic_direct_calls;
        self.semantic_indirect_calls = semantic_indirect_calls;
        self.dispatch_selector_calls = dispatch_selector_calls;
        self.dispatch_table_calls = dispatch_table_calls;
        self.repeated_blocks = repeated_blocks;
        self.unlifted_instructions = unlifted_instructions;
        self.target_va_symbol_calls = target_va_symbol_calls;
    }

    /// Emit blocks from `start` up to but excluding `follow`, which is the
    /// enclosing region's continuation.
    fn render_sequence(
        &mut self,
        start: usize,
        follow: Option<usize>,
        indent: usize,
        depth: usize,
    ) -> bool {
        if depth > 64 {
            return false;
        }
        let mut cursor = Some(start);

        while let Some(id) = cursor {
            if Some(id) == follow {
                return true;
            }
            if let Some(&(_, loop_follow)) = self.loop_stack.last() {
                if Some(id) == loop_follow {
                    self.push_line(indent, "break;");
                    return true;
                }
            }
            if self.structured_emitted.contains(&id) {
                // A back edge to the innermost enclosing loop. An outer loop
                // would need a labelled `continue`, which is declined for now.
                if self.loop_stack.last().map(|(h, _)| *h) == Some(id) {
                    self.push_line(indent, "continue;");
                    return true;
                }
                if !self.is_repeatable_region(id, follow) {
                    // Neither a back edge nor a small shared region, so the
                    // region tree does not describe this edge.
                    return false;
                }
                self.repeated_blocks += 1;
            }

            let regions = self.regions.as_ref().expect("regions");
            if !regions.is_reachable(id) {
                return false;
            }
            if regions.is_loop_header(id) && !self.loop_stack.iter().any(|(h, _)| *h == id) {
                match self.render_loop(id, indent, depth) {
                    Some(next) => {
                        cursor = next;
                        continue;
                    }
                    None => return false,
                }
            }

            let is_join = regions.is_join(id) && !self.returns_its_own_value(id);
            let is_loop_header = regions.is_loop_header(id);
            self.structured_emitted.insert(id);
            if is_join {
                // Emitted once, so no single incoming path describes this
                // block's register state. Anything a predecessor could have
                // redefined is dropped; the rest still holds its entry value.
                let preds = regions.predecessors(id).to_vec();
                let written = self.registers_written_between(&preds, Some(id));
                let stored = self.places_stored_between(&preds, Some(id));
                self.merge_state_at_join(&written, &stored);
                // `render_loop` resolved a loop header before this merge, from the state
                // its entries agree on and with the frame offset read there. Asking again
                // would read a state the loop's own writes have replaced, and could answer
                // differently.
                if !is_loop_header {
                    self.resolve_join_stack_pointer(&preds);
                }
            }
            self.bind_merge_variables(id);
            let flow = self.render_block_body(id, indent);
            let stack_pointer = self.state.reg_values.get("x15").cloned();
            self.stack_pointer_at_end.insert(id, stack_pointer);

            match flow {
                Flow::Ends => return true,
                Flow::Goto(next) => {
                    self.assign_merge_variables(id, next, indent);
                    cursor = Some(next);
                }
                Flow::Branch {
                    condition,
                    taken,
                    not_taken,
                    raw_target,
                } => {
                    let regions = self.regions.as_ref().expect("regions");
                    let mut region_follow = regions.follow_of(id);
                    // A follow node outside the enclosing loop is that loop's
                    // exit, which its own `break` check handles.
                    if let Some(&(header, _)) = self.loop_stack.last() {
                        if region_follow.is_some_and(|f| !regions.in_loop(header, f)) {
                            region_follow = None;
                        }
                    }
                    if region_follow == Some(id) {
                        region_follow = None;
                    }
                    let join = region_follow;
                    // No single name covers the result past arms that set it
                    // differently, so each arm gets the `return` instead.
                    let arms: Vec<usize> = [taken, not_taken].into_iter().flatten().collect();
                    let arms_return = join.is_some_and(|join| {
                        self.only_returns(join)
                            && self.registers_written_between(&arms, Some(join))
                                .contains(self.result_register)
                    });
                    if arms_return {
                        region_follow = None;
                    }

                    // Each arm starts from the state at the branch, and neither
                    // arm's bindings escape it. Without this a value defined in
                    // an arm that returns is still referenced afterwards. The
                    // depth-first emitter this replaced avoided the problem by
                    // duplicating the continuation per path instead of merging.
                    let state_at_branch = self.state.clone();
                    let mut arm_ends = Vec::with_capacity(2);

                    // Arms are rendered into buffers so emptiness is decided on
                    // what they actually emit, which includes merge assignments.
                    let buffer_start = self.lines.len();
                    if let Some(taken) = taken {
                        self.assign_merge_variables(id, taken, indent + 1);
                    }
                    match taken {
                        Some(t) if Some(t) != region_follow => {
                            if !self.render_sequence(t, region_follow, indent + 1, depth + 1) {
                                return false;
                            }
                        }
                        Some(_) => {}
                        None => {
                            if raw_target.starts_with("0x") {
                                self.push_line(indent + 1, "/* external branch */");
                            } else {
                                self.unresolved_cf += 1;
                                self.push_line(indent + 1, "// unresolved branch target");
                            }
                        }
                    }
                    let taken_state = self.state.clone();
                    let taken_lines: Vec<String> = self.lines.split_off(buffer_start);
                    if let Some(arm) = taken {
                        arm_ends.push((arm, taken_state));
                    }

                    self.state = state_at_branch.clone();
                    if let Some(f) = not_taken {
                        self.assign_merge_variables(id, f, indent + 1);
                        if Some(f) != region_follow
                            && !self.render_sequence(f, region_follow, indent + 1, depth + 1)
                        {
                            return false;
                        }
                    }
                    let else_state = self.state.clone();
                    let else_lines: Vec<String> = self.lines.split_off(buffer_start);
                    if let Some(arm) = not_taken {
                        arm_ends.push((arm, else_state));
                    }

                    // An arm can also be empty because the lifter does not model
                    // its instructions. Eliding then deletes real computation, so
                    // an arm carrying unmodelled work and nothing else says so.
                    let mut taken_lines = taken_lines;
                    let mut else_lines = else_lines;
                    for (lines, arm) in [(&mut taken_lines, taken), (&mut else_lines, not_taken)] {
                        if lines.iter().map(|line| line.trim()).any(|line| {
                            line != NO_SUCCESSOR && !(arms_return && line.starts_with("return "))
                        }) {
                            continue;
                        }
                        let unlifted = self.unlifted_on_arm(arm, join);
                        if unlifted > 0 {
                            self.unlifted_instructions += unlifted;
                            let note = format!(
                                "{}// {} instructions not lifted",
                                "  ".repeat(indent + 1),
                                unlifted
                            );
                            lines.insert(0, note);
                        }
                    }

                    match (taken_lines.is_empty(), else_lines.is_empty()) {
                        // Both arms only reach the join, so the test decides
                        // nothing that the output records.
                        (true, true) => {}
                        // Only the other arm has content: state it directly
                        // rather than as an empty `if` with an `else`.
                        (true, false) => {
                            self.push_line(indent, &format!("if (!({})) {{", condition));
                            self.lines.extend(else_lines);
                            self.push_line(indent, "}");
                        }
                        (false, true) => {
                            self.push_line(indent, &format!("if ({}) {{", condition));
                            self.lines.extend(taken_lines);
                            self.push_line(indent, "}");
                        }
                        (false, false) if else_lines.is_empty() => {
                            self.push_line(indent, &format!("if ({}) {{", condition));
                            self.lines.extend(taken_lines);
                            self.push_line(indent, "}");
                        }
                        (false, false) => {
                            self.push_line(indent, &format!("if ({}) {{", condition));
                            self.lines.extend(taken_lines);
                            self.push_line(indent, "}");
                            self.push_line(indent, "else {");
                            self.lines.extend(else_lines);
                            self.push_line(indent, "}");
                        }
                    }

                    cursor = region_follow;
                    self.state = state_at_branch;
                    if let Some(join) = cursor {
                        // Reached from both arms, so a binding survives only if
                        // neither arm redefined it.
                        let arms = arm_ends.iter().map(|(arm, _)| *arm).collect::<Vec<_>>();
                        let written = self.registers_written_between(&arms, Some(join));
                        let stored = self.places_stored_between(&arms, Some(join));
                        self.merge_state_at_join(&written, &stored);
                    }
                }
            }
        }

        true
    }

    /// Emit a natural loop as `while (true) { ... }`. Returns where control
    /// continues afterwards, or `None` if the body could not be structured.
    fn render_loop(&mut self, header: usize, indent: usize, depth: usize) -> Option<Option<usize>> {
        let loop_follow = self.regions.as_ref().expect("regions").loop_follow_of(header);
        self.push_line(indent, "while (true) {");
        self.loop_stack.push((header, loop_follow));
        // The header is re-entered by the back edge, so only bindings the loop
        // body never writes survive into it, and the same holds after the loop.
        let written = self.registers_written_between(&[header], None);
        let stored = self.places_stored_between(&[header], None);
        let entry_preds = self
            .regions
            .as_ref()
            .filter(|regions| regions.is_join(header))
            .map(|regions| regions.predecessors(header).to_vec());
        if let Some(preds) = entry_preds {
            self.resolve_join_stack_pointer(&preds);
        }
        // Measured from the x15 the entries agreed on above, not the branch
        // point's, and before the merge below drops x29. Both decisions on this
        // loop take this one answer.
        let header_frame = self.header_frame_offset();
        // The header also runs after every back edge, whose end state is not
        // recorded yet: the entry address holds only if the loop brings x15 back.
        if !self.loop_preserves_stack_pointer(header, header_frame) {
            self.state.reg_values.remove("x15");
        }
        let state_before = self.state.clone();
        self.merge_state_at_join(&written, &stored);
        let ok = self.render_sequence(header, loop_follow, indent + 1, depth + 1);
        self.loop_stack.pop();
        self.push_line(indent, "}");
        if !ok {
            return None;
        }
        self.state = state_before;
        self.merge_state_at_join(&written, &stored);
        // The loop may leave after any iteration, so the entry address holds past
        // it only on the paths that bring x15 back to it.
        if !self.loop_preserves_stack_pointer(header, header_frame) {
            self.state.reg_values.remove("x15");
        }
        Some(loop_follow)
    }

    /// Emit a block's non-terminator instructions and classify its terminator.
    fn render_block_body(&mut self, id: usize, indent: usize) -> Flow {
        let Some(block) = self.block_by_id.get(&id).copied() else {
            return Flow::Ends;
        };

        for (at, ins) in block.instrs.iter().enumerate() {
            match ins.op {
                IROp::Call => self.emit_call(block, at, indent),
                IROp::LoadPool => self.lift_pool_load(ins),
                IROp::RuntimeCheck | IROp::Trap => {}
                IROp::Other => self.apply_other_lift(block, at, indent),
                IROp::Return => {
                    // An untracked result is unknown, not null: print the register
                    // like every other read, and show a pool constant's value.
                    let ret = self.lookup_reg(self.result_register);
                    self.push_line(indent, &format!("return {};", ret));
                    return Flow::Ends;
                }
                IROp::Jump => {
                    let target = self.branch_target_block(&ins.target);
                    return match target {
                        Some(t) => Flow::Goto(t),
                        None => {
                            self.emit_jump_out(&ins.target, indent);
                            Flow::Ends
                        }
                    };
                }
                IROp::Branch => {
                    let taken = self.branch_target_block(&ins.target);
                    if let Some(next) = taken.filter(|t| self.va_to_id.get(&(ins.va + 4)) == Some(t)) {
                        return Flow::Goto(next);
                    }
                    let (mnemonic, ops) = split_instruction(&ins.src);
                    let condition = match self.branch_condition(&mnemonic, &ops) {
                        Some(c) => Self::clean_expr(c),
                        None => {
                            self.placeholder_ifs += 1;
                            "/* cond */".to_string()
                        }
                    };
                    let not_taken = self
                        .regions
                        .as_ref()
                        .expect("regions")
                        .successors(id)
                        .iter()
                        .copied()
                        .find(|s| Some(*s) != taken);
                    return Flow::Branch {
                        condition,
                        taken,
                        not_taken,
                        raw_target: normalize_target(&ins.target),
                    };
                }
            }
        }

        // No terminator: falls through to the single successor.
        match self.regions.as_ref().expect("regions").successors(id) {
            [next] => Flow::Goto(*next),
            // What is printed next, after the enclosing `if` or back at the top
            // of the loop, is not reached from here, and nesting says it is. Any
            // other last instruction means the function was cut short: its code
            // goes on past what was decoded.
            [] if block
                .instrs
                .last()
                .is_some_and(|ins| matches!(ins.op, IROp::Call | IROp::Trap)) =>
            {
                self.push_line(indent, NO_SUCCESSOR);
                Flow::Ends
            }
            _ => Flow::Ends,
        }
    }

    /// Whether the path at hand returns through `id` with a result only it describes.
    ///
    /// A `return` is repeated in each arm that reaches it, so the state here is that arm's own and
    /// still knows what the result register holds.
    fn returns_its_own_value(&self, id: usize) -> bool {
        self.only_returns(id) && self.state.reg_values.contains_key(self.result_register)
    }

    /// Whether a block takes the frame down and returns, and does nothing else.
    fn only_returns(&self, id: usize) -> bool {
        let Some((last, rest)) = self.block_by_id.get(&id).and_then(|b| b.instrs.split_last())
        else {
            return false;
        };
        last.op == IROp::Return
            && rest.iter().all(|ins| {
                let written = Self::instruction_writes(&ins.op, &ins.src);
                ins.op == IROp::Other
                    && !written.is_empty()
                    && written.iter().all(|reg| matches!(reg.as_str(), "x15" | "x29" | "x30"))
            })
    }

    /// Whether a block already emitted may be emitted again, bounding how much
    /// is duplicated.
    ///
    /// Dart has no `goto`, so a shared continuation that is not the follow node
    /// of the branch being structured cannot be named at all: the only choices
    /// are to repeat it or to give up on restructuring the whole function.
    /// Giving up costs the nesting this function's other regions have, so
    /// repeating a small region is the smaller cost.
    ///
    /// The commonest instance is Dart's shared non-returning slow path for null,
    /// bounds and type checks: a few instructions ending in a throw or deopt
    /// stub, many predecessors, no successors. It post-dominates nothing, so it
    /// is never a follow node, and it alone accounted for 84% of the fallbacks.
    ///
    /// A repeated region may end at the innermost enclosing loop header, which
    /// renders as `continue;`. Any other loop header is still rejected: entering
    /// one would duplicate a nested loop body or target the wrong `continue`.
    ///
    /// The 16-block, 96-instruction budget bounds the remaining duplication and
    /// stays below the fourfold alternative's pathological tail.
    fn is_repeatable_region(&self, id: usize, follow: Option<usize>) -> bool {
        const MAX_REPEATED_BLOCKS: usize = 16;
        const MAX_REPEATED_INSTRUCTIONS: usize = 96;
        let Some(regions) = self.regions.as_ref() else {
            return false;
        };

        let mut seen: HashSet<usize> = HashSet::new();
        let mut instructions = 0usize;
        let enclosing_loop = self.loop_stack.last().map(|(header, _)| *header);
        let mut stack = vec![id];
        while let Some(block) = stack.pop() {
            if Some(block) == follow
                || Some(block) == enclosing_loop
                || !seen.insert(block)
            {
                continue;
            }
            if regions.is_loop_header(block) || seen.len() > MAX_REPEATED_BLOCKS {
                return false;
            }
            instructions += self.block_by_id.get(&block).map_or(0, |b| b.instrs.len());
            if instructions > MAX_REPEATED_INSTRUCTIONS {
                return false;
            }
            stack.extend(regions.successors(block).iter().copied());
        }
        true
    }

    /// How many instructions on an arm the lifter does not model.
    ///
    /// An arm that emits nothing may simply have no effect, or may be full of
    /// work the lifter cannot express. Treating the two alike would delete real
    /// computation, so the count decides, and it is reported at the site rather
    /// than only in aggregate.
    fn unlifted_on_arm(&self, arm: Option<usize>, stop: Option<usize>) -> usize {
        let Some(arm) = arm else { return 0 };
        if Some(arm) == stop {
            return 0;
        }
        let Some(regions) = self.regions.as_ref() else {
            // The caller adds this to a counter and prints it, so a sentinel
            // would overflow and render as a nonsense instruction count.
            return 0;
        };
        let mut unmodelled = 0usize;
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack = vec![arm];
        while let Some(id) = stack.pop() {
            if Some(id) == stop || !seen.insert(id) {
                continue;
            }
            if let Some(block) = self.block_by_id.get(&id) {
                for ins in &block.instrs {
                    if !matches!(ins.op, IROp::Other) {
                        continue;
                    }
                    let (mnemonic, _) = split_instruction(&ins.src);
                    if !Self::lifts_mnemonic(&mnemonic) {
                        unmodelled += 1;
                    }
                }
            }
            stack.extend(regions.successors(id).iter().copied());
        }
        unmodelled
    }

    /// Registers one IR instruction overwrites, for both emitters' merge rules.
    ///
    /// A pool load's `src` is its operand list alone (`x5, [x27, #0x10]`), so its
    /// destination is read from there; parsed as an instruction, the register is
    /// taken for the mnemonic and the write is lost. A call clobbers the volatile
    /// set (`(0..18)` swept in SPREG, which a call preserves, and omitted x18, which
    /// it does not), and so does `br`: it leaves the function for a callee that
    /// may write any of them.
    fn instruction_writes(op: &IROp, src: &str) -> Vec<String> {
        if matches!(op, IROp::LoadPool) {
            return split_operands(src)
                .first()
                .and_then(|o| canonical_reg(o))
                .into_iter()
                .collect();
        }
        let (mnemonic, ops) = split_instruction(src);
        let mut written = written_registers(&mnemonic, &ops);
        if matches!(op, IROp::Call) || mnemonic == "br" {
            written.extend(CALL_CLOBBERED_REGISTERS.iter().map(|r| (*r).to_string()));
            written.extend((0..32).map(|n| format!("d{n}")));
        }
        written
    }

    /// Registers a block leaves with a value it did not start with.
    ///
    /// What a spill saves is excluded between its push and its pop. The slow path of
    /// an allocation saves every live register around its call, so counting those
    /// writes would make every merge after an allocation forget the registers.
    ///
    /// Neither does a stub that saves the registers write them.
    fn block_writes(&self, instrs: &[LlirInstr]) -> Vec<String> {
        let spills = register_spills(instrs);
        instrs
            .iter()
            .enumerate()
            .flat_map(|(at, ins)| {
                let mut written = Self::instruction_writes(&ins.op, &ins.src);
                let stub = (ins.op == IROp::Call)
                    .then(|| self.called_stub(&instrs[..at], &ins.target))
                    .flatten()
                    .filter(|stub| stub.preserves_registers);
                if let Some(stub) = stub {
                    written.retain(|reg| {
                        STUB_SCRATCH_REGISTERS.contains(&reg.as_str())
                            || (stub.writes_result && reg == "x0")
                    });
                }
                written.retain(|reg| {
                    !spills
                        .iter()
                        .any(|s| s.push < at && at <= s.pop && s.registers.contains(reg))
                });
                written
            })
            .collect()
    }

    /// Places one store writes, without the base a path-independent answer cannot
    /// name: any `.fN` may be the field another path reached through its own base.
    fn stored_places(src: &str) -> Vec<String> {
        let (mnemonic, ops) = split_instruction(src);
        let (mem, second) = match mnemonic.as_str() {
            "stur" | "str" | "strb" | "sturb" | "strh" | "sturh" if ops.len() >= 2 => {
                (&ops[1], None)
            }
            "stp" if ops.len() >= 3 && !is_frame_record_push(&ops) => {
                (&ops[2], Some(pair_stride(&ops[0])))
            }
            _ => return Vec::new(),
        };
        if parse_indexed_operand(mem).is_some() {
            return vec!["[".to_string()];
        }
        let Some((base, off)) = parse_mem_operand(mem) else {
            return Vec::new();
        };
        let place = |off: i64| match base.as_str() {
            "x29" => local_name(off),
            "x15" => "sp[".to_string(),
            _ => Self::field_expr("", off),
        };
        std::iter::once(place(off))
            .chain(second.map(|stride| place(off + stride)))
            .collect()
    }

    /// Registers written by any block reachable from `roots` before `stop`.
    ///
    /// A binding survives a merge only if no path into it redefines the
    /// register, which is exactly this set's complement.
    pub(crate) fn registers_written_between(&self, roots: &[usize], stop: Option<usize>) -> HashSet<String> {
        // The same rule `emit_flat` applies, so the two cannot disagree:
        // `block_writes` counts a call's clobbers, which the lifter drops, as a
        // write.
        self.blocks_between(roots, stop)
            .into_iter()
            .flat_map(|block| self.block_writes(&block.instrs))
            .collect()
    }

    /// Places stored to by any block reachable from `roots` before `stop`, in the
    /// form `mentions_place` matches against a register's value.
    fn places_stored_between(&self, roots: &[usize], stop: Option<usize>) -> HashSet<String> {
        self.blocks_between(roots, stop)
            .into_iter()
            .flat_map(|block| &block.instrs)
            .filter(|ins| matches!(ins.op, IROp::Other))
            .flat_map(|ins| Self::stored_places(&ins.src))
            .collect()
    }

    fn blocks_between(&self, roots: &[usize], stop: Option<usize>) -> Vec<&'a BasicBlock> {
        let mut found = Vec::new();
        let Some(regions) = self.regions.as_ref() else {
            return found;
        };
        let mut seen: HashSet<usize> = HashSet::new();
        let mut stack: Vec<usize> = roots.iter().copied().filter(|r| Some(*r) != stop).collect();

        while let Some(id) = stack.pop() {
            if Some(id) == stop || !seen.insert(id) {
                continue;
            }
            if let Some(block) = self.block_by_id.get(&id).copied() {
                found.push(block);
            }
            stack.extend(regions.successors(id).iter().copied());
        }
        found
    }

    /// Whether the natural loop headed by `header` leaves x15 at the header's
    /// entry address on every path back to the header and on every path out of
    /// it; true for a block that heads no loop.
    ///
    /// The header renders once, from its entry paths, but also runs after every
    /// back edge, whose end state is never recorded before the header renders.
    /// The entry address describes the header only if the body brings x15 back
    /// there: a frame push balanced by its pop, not a push alone. The same holds
    /// for a path that leaves the loop, which runs after whichever iteration it
    /// exits from. The displacement from the entry address is tracked over the
    /// loop's blocks in an order where every in-loop predecessor that is not a
    /// back edge comes first, following offset arithmetic only (`add`/`sub` of
    /// an immediate on x15 or x29 from either, a `mov` between them, and a
    /// writeback whose base is x15). Any other x15 write ends that path's offset
    /// as unknown, which also keeps no name. An inner loop's header is entered
    /// from its forward edges the same way, so its back edges, like this
    /// header's, must arrive at the offset it was entered with.
    ///
    /// x29 is carried rather than decided on: a native call aligns x15 with an
    /// `and` the offset arithmetic cannot follow, and the frame pointer is what
    /// brings the address back, so following x15 across a call means following
    /// the save into x29 too. `header_frame` is x29's offset at the header's
    /// entry, read there by the caller because the loop's own write to x29 does
    /// not describe that entry.
    fn loop_preserves_stack_pointer(&self, header: usize, header_frame: Option<i64>) -> bool {
        let Some(regions) = self.regions.as_ref() else {
            return true;
        };
        if !regions.is_loop_header(header) {
            return true;
        }
        let order = self.loop_blocks_after_their_entries(header, regions);
        let position: HashMap<usize, usize> =
            order.iter().enumerate().map(|(index, block)| (*block, index)).collect();
        let returns = |frame: Option<i64>| {
            let offsets = self.loop_stack_pointer_offsets(header, &order, regions, frame);
            // A block with no successor constrains nothing: it returns, or it
            // ends at a `brk` or at a call that does not return.
            order.iter().enumerate().all(|(index, block)| {
                let exit = offsets[block].1;
                regions.successors(*block).iter().all(|next| match position.get(next) {
                    // Out of the loop: the follow is given the entry address.
                    None => exit.pointer == Some(0),
                    // A back edge, to this header or to an inner loop's: its
                    // target's entry came from forward edges alone, so the edge
                    // must bring x15 back to them, and x29 too where one is
                    // known.
                    Some(&target) if target <= index => {
                        let entry = offsets[next].0;
                        exit.pointer.is_some()
                            && exit.pointer == entry.pointer
                            && (entry.frame.is_none() || exit.frame == entry.frame)
                    }
                    // A forward edge, already part of its target's agreement.
                    Some(_) => true,
                })
            })
        };
        // A frame offset read at the entry that the back edges do not restore
        // holds on the first iteration only; a save inside the body does not
        // need it.
        returns(header_frame) || (header_frame.is_some() && returns(None))
    }

    /// The blocks of the natural loop headed by `header`, in an order where a
    /// block follows every in-loop predecessor that is not a back edge: reverse
    /// postorder from the header over the loop's own edges.
    fn loop_blocks_after_their_entries(&self, header: usize, regions: &Regions) -> Vec<usize> {
        let mut postorder = Vec::new();
        let mut seen: HashSet<usize> = HashSet::from([header]);
        let mut stack = vec![(header, 0usize)];
        while let Some((block, index)) = stack.pop() {
            let Some(&next) = regions.successors(block).get(index) else {
                postorder.push(block);
                continue;
            };
            stack.push((block, index + 1));
            if regions.in_loop(header, next) && seen.insert(next) {
                stack.push((next, 0));
            }
        }
        postorder.reverse();
        postorder
    }

    /// The x15 and x29 offsets from the header's entry address at the entry and
    /// at the end of each loop block, listed in `order`; `None` per register
    /// where no single offset describes it.
    fn loop_stack_pointer_offsets(
        &self,
        header: usize,
        order: &[usize],
        regions: &Regions,
        header_frame: Option<i64>,
    ) -> HashMap<usize, (StackPointerOffsets, StackPointerOffsets)> {
        let mut offsets: HashMap<usize, (StackPointerOffsets, StackPointerOffsets)> =
            HashMap::with_capacity(order.len());
        for &block in order {
            let entry = if block == header {
                StackPointerOffsets {
                    pointer: Some(0),
                    frame: header_frame,
                }
            } else {
                // A predecessor already in the map is a forward edge. One that
                // is not is a back edge, to this header or to an inner loop's,
                // which `loop_preserves_stack_pointer` checks against this
                // entry.
                let entries: Vec<StackPointerOffsets> = regions
                    .predecessors(block)
                    .iter()
                    .filter(|pred| regions.in_loop(header, **pred))
                    .filter_map(|pred| offsets.get(pred).map(|&(_, exit)| exit))
                    .collect();
                // The two registers agree independently, so predecessors that
                // disagree about x29 alone leave x15 known.
                StackPointerOffsets {
                    pointer: Self::agreed_offset(entries.iter().map(|entry| entry.pointer)),
                    frame: Self::agreed_offset(entries.iter().map(|entry| entry.frame)),
                }
            };
            let exit = self.stack_pointer_after_block(block, entry);
            offsets.insert(block, (entry, exit));
        }
        offsets
    }

    /// The offset all of `offsets` share, or `None` where one of them is unknown
    /// or any two disagree. A block with no entry in the list is entered from no
    /// block of this loop, so nothing is known about it.
    fn agreed_offset(offsets: impl Iterator<Item = Option<i64>>) -> Option<i64> {
        let offsets: Vec<Option<i64>> = offsets.collect();
        let first = (*offsets.first()?)?;
        offsets.iter().all(|offset| *offset == Some(first)).then_some(first)
    }

    /// The x15 and x29 offsets at the end of `block`, given the offsets at its
    /// entry, with `None` for each once a write the offset arithmetic cannot
    /// follow reaches it.
    fn stack_pointer_after_block(
        &self,
        block: usize,
        entry: StackPointerOffsets,
    ) -> StackPointerOffsets {
        let Some(block) = self.block_by_id.get(&block) else {
            return StackPointerOffsets::UNKNOWN;
        };
        let mut offsets = entry;
        for ins in block.instrs.iter() {
            offsets = Self::stack_pointer_after(offsets, &ins.op, &ins.src);
        }
        offsets
    }

    /// The x15 and x29 offsets after one instruction.
    ///
    /// `add`/`sub` of an immediate on one of the two from either of them, a
    /// `mov` between them and a writeback whose base is x15 are the forms that
    /// carry an offset over. Any other write leaves an address the offset does
    /// not describe, and carrying the offset past it would name a slot from a
    /// value that no longer holds. A call writes neither register: the clobbered
    /// set is R0 to R14, R16 to R18 and LR, and a Dart call preserves the stack
    /// and frame pointers.
    fn stack_pointer_after(
        offsets: StackPointerOffsets,
        op: &IROp,
        src: &str,
    ) -> StackPointerOffsets {
        let (mnemonic, ops) = split_instruction(src);
        let written = Self::instruction_writes(op, src);
        StackPointerOffsets {
            pointer: Self::offset_after(offsets, "x15", &mnemonic, &ops, &written),
            frame: Self::offset_after(offsets, "x29", &mnemonic, &ops, &written),
        }
    }

    /// The offset `reg` holds after one instruction, given the offsets before it.
    fn offset_after(
        offsets: StackPointerOffsets,
        reg: &str,
        mnemonic: &str,
        ops: &[String],
        written: &[String],
    ) -> Option<i64> {
        if let Some((base, Some(displacement))) = index_writeback(ops) {
            if base == "x15" && reg == "x15" {
                return offsets.followed(reg)?.checked_add(displacement);
            }
        }
        if mnemonic == "mov"
            && ops.len() == 2
            && ops[0] == reg
            && (ops[1] == "x15" || ops[1] == "x29")
        {
            return offsets.followed(&ops[1]);
        }
        if matches!(mnemonic, "add" | "sub") && ops.len() == 3 && ops[0] == reg {
            if let (Some(base), Some(immediate)) = (offsets.followed(&ops[1]), parse_int(&ops[2]))
            {
                let immediate = if mnemonic == "sub" { -immediate } else { immediate };
                return base.checked_add(immediate);
            }
        }
        if written.iter().any(|write| write == reg) {
            return None;
        }
        offsets.followed(reg)
    }

    /// The x29 offset at the loop header's entry, relative to the x15 the header
    /// holds there, when the state binds both to addresses from one stack base.
    ///
    /// The header's entry address is its x15 binding, so x29 is only usable to
    /// the extent that it stands in a known relation to that address. Where the
    /// state says nothing about x29, or binds it to another base, the loop starts
    /// with no frame offset and the save into x29 is not followed. Read at the
    /// header's entry: once the loop body has run, the state describes the exit
    /// rather than the entry, and the merge that drops x29 hides it entirely.
    fn header_frame_offset(&self) -> Option<i64> {
        let pointer = self
            .state
            .reg_values
            .get("x15")
            .and_then(|value| parse_stack_base_offset(value))?;
        let frame = self
            .state
            .reg_values
            .get("x29")
            .and_then(|value| parse_stack_base_offset(value))?;
        if !same_stack_address(&pointer.0, &frame.0) {
            return None;
        }
        Some(frame.1 - pointer.1)
    }

    /// Name the stack pointer at a join from the predecessors that reach it.
    ///
    /// `merge_state_at_join` keeps x15 whatever a predecessor did, because a
    /// frame push is balanced and the value at the join is normally the same on
    /// every path. That value is the branch point's, though, and the branch
    /// point is neither arm's address once an arm pushes: keeping it names a
    /// slot no path reaches, and dropping it whenever an arm pushed reads
    /// `reg15` at a join every path leaves at one address. The flat emitter
    /// takes the address from the predecessors, and this is the same rule. Where
    /// they disagree no single path describes the slot, and a name taken from one
    /// of them is a wrong address rather than a missing one, so it is dropped.
    fn resolve_join_stack_pointer(&mut self, preds: &[usize]) {
        let mut ends = preds
            .iter()
            .filter_map(|pred| self.stack_pointer_at_end.get(pred));
        let Some(first) = ends.next().cloned() else {
            // No predecessor is rendered yet, so nothing about the incoming paths is
            // known and the merge's binding stands.
            return;
        };
        // One that left x15 unbound is an unknown address and cannot agree with
        // anything.
        let agreed = first.filter(|sp| {
            ends.all(|end| end.as_deref().is_some_and(|end| same_stack_address(end, sp)))
        });
        match agreed {
            Some(sp) => {
                self.state.reg_values.insert("x15".to_string(), sp);
            }
            None => {
                self.state.reg_values.remove("x15");
            }
        }
    }

    /// Drop register bindings that a merge cannot attribute to one path. A
    /// register no path in the merged region writes still holds whatever it held
    /// on entry, and a reserved register holds the same value everywhere.
    ///
    /// SPREG is exempt for a different reason, and the distinction matters. It
    /// is not pinned, because the prologue's `sub x15, x15, #N` genuinely
    /// changes it and the frame offset has to be tracked or slot addresses come
    /// out wrong. But frames are balanced, so in the common case every path into
    /// a join leaves the same stack pointer: the write that changes it is in the
    /// prologue, which dominates. The caller drops x15 after this merge where
    /// the predecessors disagree, which happens when one arm pushed call
    /// arguments and another did not. Dropping it here instead costs 11,717
    /// stack slot references, which degrade to `reg15` for no correctness gain.
    ///
    /// The join site then takes x15 from the predecessors' recorded end states,
    /// by `resolve_join_stack_pointer`, and drops it where they disagree or
    /// where one of them left it unbound. A loop header drops it separately, in
    /// `render_loop`, where the loop does not bring the stack pointer back to
    /// its entry address.
    ///
    /// A binding also goes when a path stored to the place its text names: the
    /// register was not written, but the text no longer reads what it holds. The same
    /// goes for a text that names a written register.
    fn merge_state_at_join(&mut self, written: &HashSet<String>, stored: &HashSet<String>) {
        let outdated = |value: &str| {
            stored.iter().any(|place| mentions_place(value, place))
                || FuncEmitter::code_identifiers(value).any(|(start, end)| {
                    canonical_reg(&value[start..end]).is_some_and(|reg| written.contains(&reg))
                })
        };
        self.state.reg_values.retain(|reg, value| {
            pinned_value(reg).is_some()
                || reg == "x15"
                || !(written.contains(reg) || outdated(value))
        });
        self.state.last_cmp = None;
        self.state.selector_hints.clear();
        self.state.outgoing.clear();
    }
}
