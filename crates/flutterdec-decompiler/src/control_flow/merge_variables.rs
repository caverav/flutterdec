//! Variables for registers whose value depends on the path taken into a block.
//!
//! A register holds an expression only while one path describes it. Where paths
//! meet, each edge into the block assigns the register's value to a variable, which
//! is what the code after it reads. Nothing else prints an update that only ever
//! lives in registers, such as a loop's accumulator.
//!
//! Which registers need one is not known before the body is rendered: a register
//! that is live by its instructions may never be printed, and one that every path
//! leaves equal needs no variable. So the body is rendered with every candidate,
//! what it printed settles them, and it is rendered again until nothing changes.

use super::*;

/// Rounds before the variables are given up for a function. Every round moves at
/// least one binding towards `Same`, a settled variable or none at all, so this only
/// bounds the time a long chain of them takes. No function of the two sample binaries
/// takes more than 19.
const MAX_MERGE_ROUNDS: usize = 24;

/// Where the function's entry comes from, an edge that no block has.
pub(super) const FUNCTION_ENTRY: usize = usize::MAX;

/// Values a binding may try and lose before it stays a variable.
const MAX_REJECTED: usize = 3;

/// A block and a register its entry merges.
type Merged = (usize, String);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Binding {
    /// Assigned on every edge into the block. `rejected` lists the values it was given
    /// as the same on every path that stopped being so once the body read them.
    Variable { rejected: Vec<String> },
    /// Every edge into the block leaves the register with this value.
    Same {
        value: String,
        rejected: Vec<String>,
    },
}

/// The blocks one rendering shows, as edges between block ids.
pub(super) struct MergeGraph {
    pub(super) successors: HashMap<usize, Vec<usize>>,
    pub(super) predecessors: HashMap<usize, Vec<usize>>,
    /// Blocks rendered from a merged state.
    pub(super) merges: BTreeSet<usize>,
    /// Blocks control also enters from outside the graph with only these registers
    /// known, such as an exception handler.
    pub(super) entered_with: HashMap<usize, &'static [&'static str]>,
    pub(super) kind: Rendering,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rendering {
    #[default]
    Structured,
    /// Blocks in address order. One can follow a structured body and show some of its
    /// blocks again, so its variables need names of their own.
    Listing,
}

#[derive(Debug, Default)]
pub(crate) struct MergeVariables {
    kind: Rendering,
    predecessors: HashMap<usize, Vec<usize>>,
    bindings: BTreeMap<Merged, Binding>,
    /// What each edge left in the register, `None` where the state held no value.
    incoming: HashMap<Merged, Vec<(usize, Option<String>)>>,
    /// Names that hold a variable's old value while one edge assigns several.
    saved: HashSet<String>,
    rounds: usize,
}

impl MergeVariables {
    pub(crate) fn names(&self) -> Vec<String> {
        self.bindings
            .iter()
            .filter(|(_, binding)| matches!(binding, Binding::Variable { .. }))
            .map(|((block, reg), _)| self.name_of(*block, reg))
            .collect()
    }

    fn name_of(&self, block: usize, reg: &str) -> String {
        match self.kind {
            Rendering::Structured => format!("local_j{block}_{reg}"),
            Rendering::Listing => format!("local_l{block}_{reg}"),
        }
    }

    fn start_round(&mut self) {
        self.incoming.clear();
        self.saved.clear();
        self.rounds += 1;
    }

    fn at(&self, block: usize) -> impl Iterator<Item = (&String, &Binding)> {
        self.bindings
            .range((block, String::new())..(block + 1, String::new()))
            .map(|((_, reg), binding)| (reg, binding))
    }
}

/// The register a merge variable holds.
fn register_of(name: &str) -> Option<&str> {
    let merge = name.strip_prefix("local_")?.strip_prefix(['j', 'l'])?;
    merge.split_once('_').map(|(_, reg)| reg)
}

/// Whether `value` is the variable some merge gave `reg` itself, so that nothing has
/// written the register since.
pub(crate) fn is_own_merge_variable(value: &str, reg: &str) -> bool {
    register_of(value) == Some(reg)
}

/// Whether a merge variable holds a floating-point register.
pub(crate) fn is_float_merge_variable(name: &str) -> bool {
    register_of(name).is_some_and(is_float_reg)
}

impl<'a> FuncEmitter<'a> {
    /// Every register some path reads after a block where the state is merged, unless
    /// a call on the way there may have left anything in it. Such a register is not
    /// one the code can read, whatever the argument list of a later call suggests.
    pub(super) fn merge_variable_candidates(&self, graph: MergeGraph) -> MergeVariables {
        let mut bindings = BTreeMap::new();
        if !graph.merges.is_empty() {
            let live = self.live_at_entry(&graph);
            let holds_value = self.registers_holding_a_value_at_entry(&graph);
            let fixed = PINNED_REGISTERS
                .iter()
                .map(|(reg, _)| *reg)
                .chain(["x15", "x29"]);
            let fixed = RegisterSet::of(fixed);
            for &block in &graph.merges {
                let regs = live[&block].and(holds_value[&block]).without(fixed);
                bindings.extend(regs.names().map(|reg| {
                    (
                        (block, reg),
                        Binding::Variable {
                            rejected: Vec::new(),
                        },
                    )
                }));
            }
        }
        MergeVariables {
            kind: graph.kind,
            predecessors: graph.predecessors,
            bindings,
            ..MergeVariables::default()
        }
    }

    /// The graph of a structured body, where a merged state is what a join starts from
    /// and what follows a branch or a loop.
    pub(super) fn structured_merge_graph(&self, regions: &Regions) -> MergeGraph {
        let blocks = || (0..self.ir.blocks.len()).filter(|id| regions.is_reachable(*id));
        let after_branches = blocks()
            .filter(|id| regions.successors(*id).len() > 1)
            .filter_map(|id| regions.follow_of(id));
        MergeGraph {
            successors: blocks()
                .map(|id| (id, regions.successors(id).to_vec()))
                .collect(),
            predecessors: blocks()
                .map(|id| (id, regions.predecessors(id).to_vec()))
                .collect(),
            merges: blocks()
                .filter(|id| {
                    regions.is_join(*id) || *id == 0 && !regions.predecessors(0).is_empty()
                })
                .chain(blocks().filter_map(|id| regions.loop_follow_of(id)))
                .chain(after_branches)
                .collect(),
            entered_with: HashMap::new(),
            kind: Rendering::Structured,
        }
    }

    fn live_at_entry(&self, graph: &MergeGraph) -> BTreeMap<usize, RegisterSet> {
        let effects: BTreeMap<usize, (RegisterSet, RegisterSet)> = graph
            .successors
            .keys()
            .map(|id| (*id, self.block_reads_and_writes(self.block_by_id[id])))
            .collect();
        let mut live: BTreeMap<usize, RegisterSet> =
            effects.keys().map(|id| (*id, RegisterSet::NONE)).collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (id, (reads, writes)) in effects.iter().rev() {
                let after = graph.successors[id]
                    .iter()
                    .fold(RegisterSet::NONE, |set, next| set.with(live[next]));
                let entry = after.without(*writes).with(*reads);
                changed |= live.insert(*id, entry) != Some(entry);
            }
        }
        live
    }

    /// What a block reads before writing it, and everything it writes.
    fn block_reads_and_writes(&self, block: &BasicBlock) -> (RegisterSet, RegisterSet) {
        let mut reads = RegisterSet::NONE;
        let mut writes = RegisterSet::NONE;
        for at in 0..block.instrs.len() {
            let (read, written) = self.reads_and_writes(&block.instrs, at);
            reads = reads.with(read.without(writes));
            writes = writes.with(written);
        }
        (reads, writes)
    }

    /// What the instruction at `at` reads, and what it may change. A call to an unknown
    /// callee reads every argument register, because it prints any of them that is bound.
    pub(super) fn reads_and_writes(
        &self,
        instrs: &[LlirInstr],
        at: usize,
    ) -> (RegisterSet, RegisterSet) {
        let (before, ins) = (&instrs[..at], &instrs[at]);
        match ins.op {
            IROp::RuntimeCheck | IROp::Trap => (RegisterSet::NONE, RegisterSet::NONE),
            IROp::Return => (RegisterSet::of([self.result_register]), RegisterSet::NONE),
            IROp::Call => {
                let target = RegisterSet::of(canonical_reg(&ins.target));
                let passed = self.passed_registers(before, &ins.target);
                let (passed, written) = match self.called_stub(before, &ins.target) {
                    Some(stub) => (passed.unwrap_or_default(), Self::changed_by_stub(stub)),
                    None => (
                        passed
                            .or_else(|| self.passed_through_dispatch_table(ins.va))
                            .unwrap_or_else(|| RegisterSet::of(DART_ARGUMENT_REGISTERS)),
                        RegisterSet::clobbered_by_call(),
                    ),
                };
                (passed.with(target), written)
            }
            IROp::Jump
                if target_va(&ins.target).is_some_and(|va| !self.va_to_id.contains_key(&va)) =>
            {
                let passed = self.passed_registers(before, &ins.target);
                (passed.unwrap_or_default(), RegisterSet::NONE)
            }
            _ => {
                let (mnemonic, ops) = instruction_parts(ins);
                (
                    RegisterSet::of(registers_read(&mnemonic, &ops)),
                    RegisterSet::of(written_registers(&mnemonic, &ops))
                        .with(Self::lost_to_a_tail_call(&mnemonic)),
                )
            }
        }
    }

    fn passed_through_dispatch_table(&self, va: u64) -> Option<RegisterSet> {
        let call = self.dispatch_calls.get(&va)?;
        let printed = call.receiver.iter().chain(&call.arguments);
        Some(RegisterSet::of(printed.filter_map(|at| match at {
            Argument::Register(reg) => Some(*reg),
            Argument::Slot(_) => None,
        })))
    }

    fn lost_to_a_tail_call(mnemonic: &str) -> RegisterSet {
        if mnemonic == "br" {
            RegisterSet::clobbered_by_call()
        } else {
            RegisterSet::NONE
        }
    }

    fn changed_by_stub(stub: RuntimeStubEffect) -> RegisterSet {
        let clobbered = if stub.preserves_registers {
            RegisterSet::of(STUB_SCRATCH_REGISTERS)
        } else {
            RegisterSet::clobbered_by_call()
        };
        if stub.writes_result {
            clobbered.with(RegisterSet::of(["x0"]))
        } else {
            clobbered
        }
    }

    /// Per block, the registers that no path leaves to whatever a call put in them.
    fn registers_holding_a_value_at_entry(
        &self,
        graph: &MergeGraph,
    ) -> BTreeMap<usize, RegisterSet> {
        let mut entries: BTreeMap<usize, RegisterSet> = graph
            .successors
            .keys()
            .map(|id| {
                let known = graph.entered_with.get(id);
                (
                    *id,
                    known.map_or(RegisterSet::ALL, |regs| RegisterSet::of(*regs)),
                )
            })
            .collect();
        let ids: Vec<usize> = entries.keys().copied().collect();
        let mut changed = true;
        while changed {
            changed = false;
            for id in &ids {
                let exit = self.registers_holding_a_value_after(self.block_by_id[id], entries[id]);
                for next in &graph.successors[id] {
                    let entry = entries[next].and(exit);
                    changed |= entries.insert(*next, entry) != Some(entry);
                }
            }
        }
        entries
    }

    fn registers_holding_a_value_after(
        &self,
        block: &BasicBlock,
        entry: RegisterSet,
    ) -> RegisterSet {
        let mut holding = entry;
        for (at, ins) in block.instrs.iter().enumerate() {
            let (lost, defined) = match ins.op {
                IROp::Call => match self.called_stub(&block.instrs[..at], &ins.target) {
                    Some(stub) if stub.writes_result => {
                        (Self::changed_by_stub(stub), RegisterSet::of(["x0"]))
                    }
                    Some(stub) => (Self::changed_by_stub(stub), RegisterSet::NONE),
                    None => (
                        RegisterSet::clobbered_by_call(),
                        RegisterSet::of(["x0", "d0"]),
                    ),
                },
                _ => {
                    let (mnemonic, ops) = instruction_parts(ins);
                    (
                        Self::lost_to_a_tail_call(&mnemonic),
                        RegisterSet::of(written_registers(&mnemonic, &ops)),
                    )
                }
            };
            holding = holding.without(lost).with(defined);
        }
        holding
    }

    /// Declare the variables of the round about to be rendered.
    pub(super) fn start_merge_round(&mut self) {
        self.merges.start_round();
        let names = self.merges.names();
        if names.is_empty() {
            return;
        }
        if self.lines.last().is_some_and(String::is_empty) {
            self.lines.pop();
        }
        self.lines
            .extend(names.iter().map(|name| format!("  var {name};")));
        self.lines.push(String::new());
    }

    /// Give a register the merge into `block` left without a value the variable the
    /// edges into it assigned.
    pub(super) fn bind_merge_variables(&mut self, block: usize) {
        for (reg, binding) in self.merges.at(block) {
            if self.state.reg_values.contains_key(reg) {
                continue;
            }
            let value = match binding {
                Binding::Variable { .. } => self.merges.name_of(block, reg),
                Binding::Same { value, .. } => value.clone(),
            };
            self.state.reg_values.insert(reg.clone(), value);
        }
    }

    /// Assign what this path leaves in the registers `to` reads. Called with the state
    /// at the end of `from`, where the edge between them is taken.
    pub(super) fn assign_merge_variables(&mut self, from: usize, to: usize, indent: usize) {
        let mut pending: Vec<(String, String)> = Vec::new();
        let mut incoming = Vec::new();
        for (reg, binding) in self.merges.at(to) {
            let returned = self.merges.kind == Rendering::Structured
                && *reg == self.result_register
                && self.returns_its_own_value(to);
            if matches!(binding, Binding::Variable { .. }) && !returned {
                let name = self.merges.name_of(to, reg);
                let printed = self.lookup_reg(reg);
                if printed != name {
                    pending.push((name, printed));
                }
            }
            incoming.push(((to, reg.clone()), (from, self.capped_reg_value(reg))));
        }
        for (key, value) in incoming {
            self.merges.incoming.entry(key).or_default().push(value);
        }

        // The edge assigns all of them at once, so a value that reads one of the
        // variables has to be printed before that variable changes.
        while !pending.is_empty() {
            let unread = (0..pending.len()).find(|&i| {
                let mut others = pending.iter().enumerate().filter(|(j, _)| *j != i);
                others.all(|(_, (_, value))| !contains_identifier_token(value, &pending[i].0))
            });
            let (name, value) = pending.remove(unread.unwrap_or(0));
            if unread.is_none() {
                self.call_index += 1;
                let saved = format!("t{}", self.call_index);
                self.push_line(indent, &format!("final {saved} = {name};"));
                for (_, value) in &mut pending {
                    *value = Self::replace_identifier_token(value, &name, &saved);
                }
                self.merges.saved.insert(saved);
            }
            self.push_line(indent, &format!("{name} = {value};"));
        }
    }

    /// Decide every binding from the body just rendered with them, whose first line is
    /// `body_start`. Returns whether they all held.
    pub(super) fn settle_merge_variables(&mut self, body_start: usize) -> bool {
        if self.settle_bindings(body_start) {
            self.merge_variable_names.extend(self.merges.names());
            return true;
        }
        false
    }

    fn settle_bindings(&mut self, body_start: usize) -> bool {
        if self.merges.bindings.is_empty() {
            return true;
        }
        if self.merges.rounds >= MAX_MERGE_ROUNDS {
            self.merges.bindings.clear();
            return false;
        }
        let same = self.values_equal_on_every_edge();
        let given = self.variables_given_a_value();
        let mut held = true;
        for (key, binding) in std::mem::take(&mut self.merges.bindings) {
            let next = self
                .settled_binding(&key, &binding, &same)
                .filter(|_| given.contains(&self.merges.name_of(key.0, &key.1)));
            held &= next.as_ref() == Some(&binding);
            if let Some(next) = next {
                self.merges.bindings.insert(key, next);
            }
        }
        if !held {
            return false;
        }
        // Only now, because a call prints an argument it did not print before once the
        // value of a later one is known.
        let read = self.merge_variables_read(body_start);
        let unread: Vec<Merged> = self
            .merges
            .bindings
            .iter()
            .filter(|(_, binding)| matches!(binding, Binding::Variable { .. }))
            .filter(|((block, reg), _)| !read.contains(&self.merges.name_of(*block, reg)))
            .map(|(key, _)| key.clone())
            .collect();
        for key in &unread {
            self.merges.bindings.remove(key);
        }
        unread.is_empty()
    }

    fn settled_binding(
        &self,
        key: &Merged,
        binding: &Binding,
        same: &HashMap<String, String>,
    ) -> Option<Binding> {
        let incoming = self.merges.incoming.get(key)?;
        let every_edge = self
            .merges
            .predecessors
            .get(&key.0)
            .is_none_or(|predecessors| {
                predecessors
                    .iter()
                    .all(|pred| incoming.iter().any(|(from, _)| from == pred))
            });
        if !every_edge {
            return None;
        }
        Some(match binding {
            Binding::Same { value, .. }
                if incoming.iter().all(|(_, v)| v.as_ref() == Some(value)) =>
            {
                binding.clone()
            }
            Binding::Same { value, rejected } => {
                let mut rejected = rejected.clone();
                rejected.push(value.clone());
                Binding::Variable { rejected }
            }
            Binding::Variable { rejected } => match same.get(&self.merges.name_of(key.0, &key.1)) {
                Some(value) => Binding::Same {
                    value: value.clone(),
                    rejected: rejected.clone(),
                },
                None => binding.clone(),
            },
        })
    }

    /// The variables the body reads, not counting an assignment to one it never reads.
    fn merge_variables_read(&self, body_start: usize) -> HashSet<String> {
        let mut names: HashSet<String> = self.merges.names().into_iter().collect();
        names.extend(self.merges.saved.iter().cloned());
        let mut assigned: HashMap<&str, HashSet<String>> = HashMap::new();
        let mut pending: Vec<String> = Vec::new();
        for line in &self.lines[body_start..] {
            let reads = |code: &str| {
                let mut tokens = live_identifier_tokens(&[code.to_string()]);
                tokens.retain(|token| names.contains(token));
                tokens
            };
            let code = line.trim();
            let assignment = code
                .strip_prefix("final ")
                .unwrap_or(code)
                .split_once(" = ")
                .filter(|(target, _)| names.contains(*target));
            match assignment {
                Some((target, value)) => assigned.entry(target).or_default().extend(reads(value)),
                None => pending.extend(reads(code)),
            }
        }
        let mut read: HashSet<String> = HashSet::new();
        while let Some(name) = pending.pop() {
            if read.insert(name.clone()) {
                pending.extend(assigned.get(name.as_str()).into_iter().flatten().cloned());
            }
        }
        read
    }

    /// Bindings some edge brings a value to. A loop whose entry leaves the register
    /// unknown and whose body never writes it only ever hands the variable to itself.
    fn variables_given_a_value(&self) -> HashSet<String> {
        let names: HashSet<String> = self
            .merges
            .bindings
            .keys()
            .map(|(block, reg)| self.merges.name_of(*block, reg))
            .collect();
        let mut given: HashSet<String> = HashSet::new();
        loop {
            let before = given.len();
            for ((block, reg), incoming) in &self.merges.incoming {
                let mut values = incoming.iter().filter_map(|(_, value)| value.as_ref());
                if values.any(|value| !names.contains(value) || given.contains(value)) {
                    given.insert(self.merges.name_of(*block, reg));
                }
            }
            if given.len() == before {
                return given;
            }
        }
    }

    /// Variables that hold one value whichever edge assigned them, with that value.
    /// One that only ever receives itself or another such variable is among them.
    fn values_equal_on_every_edge(&self) -> HashMap<String, String> {
        let mut same: HashMap<String, String> = HashMap::new();
        let mut changed = true;
        while changed {
            changed = false;
            for (key, binding) in &self.merges.bindings {
                let name = self.merges.name_of(key.0, &key.1);
                let Binding::Variable { rejected } = binding else {
                    continue;
                };
                if rejected.len() == MAX_REJECTED || same.contains_key(&name) {
                    continue;
                }
                let Some(values) = self.merges.incoming.get(key).and_then(|incoming| {
                    incoming
                        .iter()
                        .map(|(_, value)| {
                            let value = value.as_ref()?;
                            Some(Self::rename_identifiers(value, &same).unwrap_or(value.clone()))
                        })
                        .collect::<Option<HashSet<String>>>()
                }) else {
                    continue;
                };
                let mut values = values.into_iter().filter(|value| *value != name);
                let (Some(value), None) = (values.next(), values.next()) else {
                    continue;
                };
                if Self::reads_the_same_past_a_merge(&value)
                    && !rejected.contains(&value)
                    && !contains_identifier_token(&value, &name)
                {
                    let mut substituted = same.clone();
                    for earlier in substituted.values_mut() {
                        *earlier = Self::replace_identifier_token(earlier, &name, &value);
                    }
                    substituted.insert(name, value);
                    // Each value may name the one before it twice, which doubles at
                    // every merge.
                    if substituted.values().all(|v| Self::capped_expr(v).is_some()) {
                        same = substituted;
                        changed = true;
                    }
                }
            }
        }
        same
    }

    /// Whether `value` means the same after the merge as on an edge into it. A `tN` is
    /// declared inside the arm that made it, and a register's name says nothing about
    /// which of its values is meant.
    fn reads_the_same_past_a_merge(value: &str) -> bool {
        !names_a_register(value)
            && !Self::code_identifiers(value).any(|(start, end)| is_temporary(&value[start..end]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_blocks() -> FunctionIr {
        FunctionIr {
            function_id: 1,
            name: "merged".to_string(),
            entry_va: 0x1000,
            blocks: Vec::new(),
        }
    }

    #[test]
    fn bindings_that_take_too_many_rounds_are_given_up() {
        let (ir, symbols) = (no_blocks(), HashMap::new());
        for (rounds, held) in [(MAX_MERGE_ROUNDS - 1, true), (MAX_MERGE_ROUNDS, false)] {
            let mut emitter = FuncEmitter::new(&ir, &symbols);
            let key = (1, "x3".to_string());
            let binding = Binding::Same {
                value: "7".to_string(),
                rejected: Vec::new(),
            };
            let edges = vec![(0, Some("7".to_string()))];
            emitter.merges.incoming.insert(key.clone(), edges);
            emitter.merges.bindings.insert(key, binding);
            emitter.merges.rounds = rounds;
            assert_eq!(emitter.settle_merge_variables(0), held);
            assert_eq!(emitter.merges.bindings.is_empty(), !held);
        }
    }

    #[test]
    fn a_value_that_doubles_at_every_merge_stays_short() {
        let (ir, symbols) = (no_blocks(), HashMap::new());
        for order in [|i: usize| i, |i: usize| 17 - i] {
            let mut emitter = FuncEmitter::new(&ir, &symbols);
            for i in 1..=16 {
                let before = match i {
                    1 => "this.f16".to_string(),
                    _ => emitter.merges.name_of(order(i - 1), "x3"),
                };
                let doubled = Some(format!("({before} + {before})"));
                let key = (order(i), "x3".to_string());
                let rejected = Vec::new();
                emitter
                    .merges
                    .bindings
                    .insert(key.clone(), Binding::Variable { rejected });
                let edges = vec![(20, doubled.clone()), (21, doubled)];
                emitter.merges.incoming.insert(key, edges);
            }
            let same = emitter.values_equal_on_every_edge();
            assert!(!same.is_empty());
            let longest = same.values().map(String::len).max();
            assert!(longest <= Some(MAX_SUBSTITUTED_EXPR), "{longest:?}");
        }
    }
}
