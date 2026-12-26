/// The blocks to list and what their edges say about each.
struct Listing<'b> {
    entry: Option<usize>,
    handlers: &'b [usize],
    order: Vec<usize>,
    /// Blocks a `goto` names.
    labels: HashSet<usize>,
    /// Blocks outside the listing that jump into it included.
    predecessors: HashMap<usize, Vec<usize>>,
    written_by_block: HashMap<usize, Vec<String>>,
}

impl Listing<'_> {
    fn merge_graph(&self, ir: &FunctionIr) -> MergeGraph {
        let position: HashMap<usize, usize> = self
            .order
            .iter()
            .enumerate()
            .map(|(at, id)| (*id, at))
            .collect();
        let mut merges = BTreeSet::new();
        let mut entered_with: HashMap<usize, &'static [&'static str]> = HashMap::new();
        for id in &self.order {
            if self.handlers.contains(id) {
                entered_with.insert(*id, &["x0", "x1"]);
            } else if Some(*id) != self.entry {
                let predecessors = self.predecessors.get(id).map_or(&[][..], Vec::as_slice);
                if !matches!(predecessors, [only] if position.get(only) < position.get(id)) {
                    merges.insert(*id);
                }
                if predecessors.iter().any(|p| !position.contains_key(p)) {
                    entered_with.insert(*id, &[]);
                }
            }
        }
        MergeGraph {
            successors: ir
                .blocks
                .iter()
                .filter(|block| position.contains_key(&block.id))
                .map(|block| (block.id, block.succs.clone()))
                .collect(),
            predecessors: self.predecessors.clone(),
            merges,
            entered_with,
            kind: Rendering::Listing,
        }
    }
}

impl<'a> FuncEmitter<'a> {
    pub(super) fn branch_condition(&self, mnemonic: &str, ops: &[String]) -> Option<String> {
        if mnemonic.starts_with("b.") {
            if let Some(cmp) = &self.state.last_cmp {
                if let Some(condition) = cond_from_cmp(mnemonic, cmp) {
                    return Some(condition);
                }
                // `cond_from_cmp` only maps codes that relate the two operands. `vs`, `vc`,
                // `mi` and `pl` test V or N alone (after `fcmp`, `vs` is the unordered
                // check), so a relation built from the compare's operands would state a
                // test the branch never made. The flag it reads is named instead.
            }
            return Some(format!("flags.{}", mnemonic.replace('.', "_")));
        }

        if mnemonic == "cbz" && !ops.is_empty() {
            let v = self.operand_expr(&ops[0]);
            return Some(format!("{} == 0", v));
        }
        if mnemonic == "cbnz" && !ops.is_empty() {
            let v = self.operand_expr(&ops[0]);
            return Some(format!("{} != 0", v));
        }
        if mnemonic == "tbz" && ops.len() >= 2 {
            let v = self.operand_expr(&ops[0]);
            let bit = self.lookup_reg(&ops[1]);
            return Some(format!("(({} >> {}) & 1) == 0", v, bit));
        }
        if mnemonic == "tbnz" && ops.len() >= 2 {
            let v = self.operand_expr(&ops[0]);
            let bit = self.lookup_reg(&ops[1]);
            return Some(format!("(({} >> {}) & 1) != 0", v, bit));
        }

        None
    }

    pub(super) fn branch_target_block(&self, target: &str) -> Option<usize> {
        let normalized = normalize_target(target);
        let va = normalized.strip_prefix("0x")?;
        let parsed = u64::from_str_radix(va, 16).ok()?;
        self.va_to_id.get(&parsed).copied()
    }

    /// Blocks control can reach from `roots`, the roots included.
    fn reachable_from(&self, roots: &[usize]) -> HashSet<usize> {
        let mut reachable: HashSet<usize> = HashSet::new();
        let mut pending = roots.to_vec();
        while let Some(id) = pending.pop() {
            if !reachable.insert(id) {
                continue;
            }
            if let Some(block) = self.block_by_id.get(&id) {
                pending.extend(block.succs.iter().copied());
            }
        }
        reachable
    }

    /// The blocks that start an exception handler of this function, in address
    /// order. `body` is every block the entry reaches.
    ///
    /// No edge leads to a handler: the runtime jumps to it with the frame pointer
    /// of the frame that catches, so it starts by setting the stack pointer from
    /// that, `sub x15, x29, #N`, with at most two instructions scheduled before
    /// it. On LocalSend 1.17.0 and Gyawun every block with that shape and no
    /// predecessor is in the snapshot's `ExceptionHandlers` tables, and every
    /// table entry decoded with its function has it: 414 and 444 handlers.
    ///
    /// Code merged in from a neighbouring function has handlers too. One belongs
    /// here only when the closest frame push before it is code the entry reaches.
    fn handler_blocks(&self, body: &HashSet<usize>) -> Vec<usize> {
        let targets: HashSet<usize> = self
            .ir
            .blocks
            .iter()
            .flat_map(|b| b.succs.iter().copied())
            .collect();
        let mut own_frame = false;
        let mut handlers = Vec::new();
        for block in &self.ir.blocks {
            let resets_stack_pointer = block.instrs.iter().take(3).any(|ins| {
                let (mnemonic, ops) = split_instruction(&ins.src);
                mnemonic == "sub" && ops.len() == 3 && ops[0] == "x15" && ops[1] == "x29"
            });
            if own_frame
                && resets_stack_pointer
                && !body.contains(&block.id)
                && !targets.contains(&block.id)
            {
                handlers.push(block.id);
            }
            if block.instrs.iter().any(|ins| {
                let (mnemonic, ops) = split_instruction(&ins.src);
                mnemonic == "stp" && is_frame_record_push(&ops)
            }) {
                own_frame = body.contains(&block.id);
            }
        }
        handlers
    }

    /// What is known where a handler starts: the reserved registers, the
    /// exception and its stack trace, and the frame pointer, which holds what the
    /// first prologue set. A frame pushed later is one around a native call, and
    /// is gone: `N` is the size of the first frame in every handler measured.
    fn handler_state(&self) -> LiftState {
        let mut state = pinned_state();
        state
            .reg_values
            .insert("x0".to_string(), HANDLER_EXCEPTION.to_string());
        state
            .reg_values
            .insert("x1".to_string(), HANDLER_STACK_TRACE.to_string());
        let mut offsets = StackPointerOffsets {
            pointer: Some(0),
            frame: None,
        };
        let frame = self.ir.blocks.first().and_then(|entry| {
            entry.instrs.iter().find_map(|ins| {
                offsets = Self::stack_pointer_after(offsets, &ins.op, &ins.src);
                offsets.frame
            })
        });
        if let Some(depth) = frame.and_then(i64::checked_neg) {
            let value = simplify_bin_expr("sp".to_string(), "-", fmt_int(depth));
            state.reg_values.insert("x29".to_string(), value);
        }
        state
    }

    /// List the exception handlers after a structured body.
    ///
    /// No region holds a handler, and the body has no labels for one to go back
    /// to, so code a handler shares with the body is listed again here, once for
    /// all of the function's handlers.
    pub(super) fn emit_handlers(&mut self) {
        let Some(entry) = self.ir.blocks.first().map(|b| b.id) else {
            return;
        };
        let body = self.reachable_from(&[entry]);
        let handlers = self.handler_blocks(&body);
        if handlers.is_empty() {
            return;
        }
        let anchors = self.call_annotation_anchors.len();
        self.push_line(1, HANDLERS_HEADER);
        self.list_blocks(None, &handlers, &body);
        // An anchor is an index into `render_lines`, which holds the body alone.
        self.call_annotation_anchors.truncate(anchors);
    }

    /// Emit every reachable block exactly once, in address order, with `L<n>:`
    /// labels and `goto`s, exception handlers included.
    ///
    /// This is the fallback for control flow the structurer declines: it is
    /// linear, it is complete, and it claims nothing the CFG does not say. Dart
    /// has no `goto`, so the listing is not source - but a back edge rendered as
    /// `goto L<header>;` is a true statement about the IR, where a loop summary
    /// comment and a `_block_N` helper that renders as `return null;` are not.
    ///
    /// The cost is register state. Blocks are rendered in address order rather
    /// than along paths, so a block's single predecessor is only the state to
    /// start from when that predecessor was emitted earlier; at a block with
    /// several predecessors, or whose one predecessor is a later back edge, no
    /// single path describes the block, and every binding some path in could
    /// have redefined is dropped.
    pub(super) fn emit_flat(&mut self) {
        let Some(entry) = self.ir.blocks.first().map(|b| b.id) else {
            return;
        };
        let handlers = self.handler_blocks(&self.reachable_from(&[entry]));
        self.list_blocks(Some(entry), &handlers, &HashSet::new());
    }

    /// List the blocks `entry` and `handlers` reach. `rendered` holds the blocks
    /// a structured body already shows, if there is one.
    fn list_blocks(&mut self, entry: Option<usize>, handlers: &[usize], rendered: &HashSet<usize>) {
        let roots: Vec<usize> = entry.into_iter().chain(handlers.iter().copied()).collect();
        let reachable = self.reachable_from(&roots);
        // IR order is address order, so filtering it is the listing order and
        // needs no second sort.
        let order: Vec<usize> = self
            .ir
            .blocks
            .iter()
            .map(|b| b.id)
            .filter(|id| reachable.contains(id))
            .collect();

        self.repeated_blocks += order.iter().filter(|id| rendered.contains(id)).count();

        // Predecessors, and which blocks a `goto` names. A block that control
        // only ever reaches by falling through from the block before it needs no
        // label; every other one does.
        let mut predecessors: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut labels: HashSet<usize> = HashSet::new();
        for (pos, id) in order.iter().enumerate() {
            let Some(block) = self.block_by_id.get(id) else {
                continue;
            };
            let fallthrough = order.get(pos + 1).copied();
            // One edge per distinct predecessor: a branch whose two targets are
            // the same block has one predecessor, not two.
            for succ in &block.succs {
                let entry = predecessors.entry(*succ).or_default();
                if !entry.contains(id) {
                    entry.push(*id);
                }
            }
            match block.instrs.last().map(|i| (&i.op, &i.target)) {
                Some((IROp::Branch, target)) => {
                    let taken = self.branch_target_block(target);
                    labels.extend(taken);
                    let not_taken = block.succs.iter().copied().find(|s| Some(*s) != taken);
                    labels.extend(not_taken.filter(|f| Some(*f) != fallthrough));
                }
                Some((IROp::Jump, target)) => {
                    labels.extend(
                        self.branch_target_block(target)
                            .filter(|t| Some(*t) != fallthrough),
                    );
                }
                Some((IROp::Return, _)) => {}
                _ => {
                    if let [only] = block.succs[..] {
                        if Some(only) != fallthrough {
                            labels.insert(only);
                        }
                    }
                }
            }
        }

        // One write set per block, parsed once. The reset arm walks
        // predecessors backward for every merge in the function, and parsing
        // each ancestor's instructions again there made that walk the expensive
        // part of the listing.
        let mut written_by_block: HashMap<usize, Vec<String>> = HashMap::new();
        for id in &order {
            let written = self
                .block_by_id
                .get(id)
                .map(|block| self.block_writes(&block.instrs))
                .unwrap_or_default();
            written_by_block.insert(*id, written);
        }
        let every_register = || init_state().reg_values.into_keys().collect::<Vec<_>>();
        // A throw can come from anywhere in the `try`, so a handler starts with
        // none of the registers the function was entered with.
        for id in handlers {
            written_by_block.insert(*id, every_register());
        }
        // Code no root reaches, such as a switch case, can still jump into the
        // listing. Nothing is known about the registers it arrives with, so it
        // counts as a predecessor that wrote all of them. The label is the only
        // trace of that jump in the listing. A structured body jumps in as well,
        // but what is listed after it is the handlers' path through that code.
        for block in &self.ir.blocks {
            if reachable.contains(&block.id) || rendered.contains(&block.id) {
                continue;
            }
            for succ in block.succs.iter().filter(|s| reachable.contains(s)) {
                labels.insert(*succ);
                predecessors.entry(*succ).or_default().push(block.id);
                written_by_block
                    .entry(block.id)
                    .or_insert_with(every_register);
            }
        }

        let listing = Listing {
            entry,
            handlers,
            order,
            labels,
            predecessors,
            written_by_block,
        };
        let start = self.start_attempt();
        self.merges = self.merge_variable_candidates(listing.merge_graph(self.ir));
        loop {
            self.start_merge_round();
            if entry.is_some() {
                self.push_line(1, "// unstructured control flow: blocks in address order");
            }
            let body_start = self.lines.len();
            self.render_listing(&listing);
            if self.settle_merge_variables(body_start) {
                return;
            }
            self.undo_attempt(&start);
        }
    }

    fn render_listing(&mut self, listing: &Listing<'_>) {
        let Listing {
            entry,
            handlers,
            order,
            labels,
            predecessors,
            written_by_block,
        } = listing;
        let mut end_states: HashMap<usize, LiftState> = HashMap::new();
        for (pos, id) in order.iter().enumerate() {
            let fallthrough = order.get(pos + 1).copied();
            let block_predecessors = predecessors.get(id).cloned().unwrap_or_default();
            if handlers.contains(id) {
                self.state = self.handler_state();
            } else if Some(*id) != *entry {
                match block_predecessors.as_slice() {
                    [only] if end_states.contains_key(only) => {
                        self.state = end_states[only].clone();
                    }
                    _ => {
                        // `merge_state_at_join`'s rule, with the written set
                        // computed backward from this block instead of forward
                        // from its predecessors. A register no path into the
                        // block writes still holds its entry value - an argument
                        // is the common case - so its binding is kept; a
                        // register some path writes is dropped, since which
                        // write reaches here is exactly what no single path
                        // answers. Only a reserved register, which holds the same
                        // value everywhere, survives that test. The stack pointer
                        // is decided below. Losing the pre-call values and
                        // comparison flags is deliberate - each describes one
                        // path in. The entry block is never a branch
                        // target in Dart AOT, so it keeps init state.
                        let entry_state = init_state();
                        let written = Self::registers_written_before(
                            written_by_block,
                            predecessors,
                            &block_predecessors,
                        );
                        // The stack pointer is kept only where every known
                        // predecessor holds it at the same address, and a
                        // predecessor that left it unbound counts against that:
                        // its address is unknown, so no address can be shown to
                        // be the one every path holds. Picking one
                        // predecessor's value is a claim no path supports when
                        // they differ: an arm that pushed call arguments leaves
                        // x15 a frame lower, and naming a slot from the wrong
                        // one is a wrong address, not a missing one.
                        // Withholding the name degrades to `reg15`, which is
                        // honest.
                        let all_listed = block_predecessors.iter().all(|p| order.contains(p));
                        let mut known = block_predecessors
                            .iter()
                            .filter_map(|p| end_states.get(p))
                            .map(|s| s.reg_values.get("x15"));
                        let stack_pointer = known.next().flatten().cloned().filter(|sp| {
                            all_listed
                                && known.all(|o| o.is_some_and(|o| same_stack_address(sp, o)))
                        });
                        let mut state = pinned_state();
                        for (reg, value) in entry_state.reg_values {
                            if reg != "x15" && !written.contains(&reg) {
                                state.reg_values.insert(reg, value);
                            }
                        }
                        if let Some(value) = stack_pointer {
                            state.reg_values.insert("x15".to_string(), value);
                        }
                        self.state = state;
                    }
                }
            }

            self.bind_merge_variables(*id);

            if labels.contains(id) {
                self.push_line(1, &format!("L{id}:"));
            }
            let Some(block) = self.block_by_id.get(id).copied() else {
                continue;
            };
            if handlers.contains(id) {
                self.push_line(
                    1,
                    &format!(
                        "// exception handler at 0x{:x}: starts with {HANDLER_EXCEPTION} and \
                         {HANDLER_STACK_TRACE}",
                        block.start_va
                    ),
                );
            }
            let mut terminated = false;
            for (at, ins) in block.instrs.iter().enumerate() {
                match ins.op {
                    IROp::Call => self.emit_call(block, at, 1),
                    IROp::LoadPool => self.lift_pool_load(ins),
                    IROp::RuntimeCheck | IROp::Trap => {}
                    IROp::Other => self.apply_other_lift(block, at, 1),
                    IROp::Return => {
                        // An untracked result is unknown, not null: print the
                        // register like every other read.
                        let ret = self.lookup_reg(self.result_register);
                        self.push_line(1, &format!("return {};", ret));
                        terminated = true;
                        break;
                    }
                    IROp::Jump => {
                        match self.branch_target_block(&ins.target) {
                            Some(t) => {
                                self.assign_merge_variables(*id, t, 1);
                                if Some(t) != fallthrough {
                                    self.push_line(1, &format!("goto L{t};"));
                                }
                            }
                            None => self.emit_jump_out(&ins.target, 1),
                        }
                        terminated = true;
                        break;
                    }
                    IROp::Branch => {
                        let (mnemonic, ops) = split_instruction(&ins.src);
                        let condition = match self.branch_condition(&mnemonic, &ops) {
                            Some(c) => Self::clean_expr(c),
                            None => {
                                self.placeholder_ifs += 1;
                                "/* cond */".to_string()
                            }
                        };
                        let taken = self.branch_target_block(&ins.target);
                        match taken {
                            Some(t) => {
                                let guard = self.lines.len();
                                self.push_line(1, &format!("if ({condition}) {{"));
                                self.assign_merge_variables(*id, t, 2);
                                if self.lines.len() > guard + 1 {
                                    self.push_line(2, &format!("goto L{t};"));
                                    self.push_line(1, "}");
                                } else {
                                    self.lines.pop();
                                    self.push_line(1, &format!("if ({condition}) goto L{t};"));
                                }
                            }
                            None => {
                                let target = normalize_target(&ins.target);
                                if target.starts_with("0x") {
                                    self.push_line(
                                        1,
                                        &format!("if ({condition}) /* external branch */;"),
                                    );
                                } else {
                                    self.unresolved_cf += 1;
                                    self.push_line(
                                        1,
                                        &format!(
                                            "if ({condition}) /* unresolved branch target */;"
                                        ),
                                    );
                                }
                            }
                        }
                        let not_taken = block.succs.iter().copied().find(|s| Some(*s) != taken);
                        // A branch to the next block has one successor for both ways.
                        let falls_into = not_taken.or(taken.filter(|t| Some(*t) == fallthrough));
                        if let Some(f) = falls_into {
                            self.assign_merge_variables(*id, f, 1);
                            if Some(f) != fallthrough {
                                self.push_line(1, &format!("goto L{f};"));
                            }
                        }
                        terminated = true;
                        break;
                    }
                }
            }
            // A block whose last instruction is not a terminator falls through
            // to its single successor, which is the next block unless control
            // reaches it another way as well.
            if !terminated {
                if let [only] = block.succs[..] {
                    self.assign_merge_variables(*id, only, 1);
                }
                match block.succs.as_slice() {
                    [only] if Some(*only) != fallthrough => {
                        self.push_line(1, &format!("goto L{only};"));
                    }
                    // The next listed block is not reached from here, and
                    // adjacency in a goto listing says it is.
                    [] if fallthrough.is_some() => self.push_line(1, NO_SUCCESSOR),
                    _ => {}
                }
            }
            end_states.insert(*id, self.state.clone());
        }
    }

    /// Registers written by any block that can reach `roots`, found by walking
    /// `predecessors` backward from them and unioning `written_by_block`.
    ///
    /// `emit_flat` renders blocks in address order, not along paths, so this is
    /// the set no single incoming path determines: a binding for a register
    /// outside it still holds whatever the function was entered with. A block a
    /// back edge reaches is included through the walk reaching it as its own
    /// predecessor, which is why the roots alone are seeded.
    ///
    /// `written_by_block` holds each block's own set, and that set is
    /// `block_writes` - the same rule
    /// `registers_written_between` applies, so the two merges cannot disagree
    /// about what a write is. A block outside the listing holds every register.
    fn registers_written_before(
        written_by_block: &HashMap<usize, Vec<String>>,
        predecessors: &HashMap<usize, Vec<usize>>,
        roots: &[usize],
    ) -> HashSet<String> {
        let mut written: HashSet<String> = HashSet::new();
        let mut seen: HashSet<usize> = HashSet::new();
        let mut pending: Vec<usize> = roots.to_vec();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(block_written) = written_by_block.get(&id) {
                written.extend(block_written.iter().cloned());
            }
            if let Some(block_predecessors) = predecessors.get(&id) {
                pending.extend(block_predecessors.iter().copied());
            }
        }
        written
    }
}
