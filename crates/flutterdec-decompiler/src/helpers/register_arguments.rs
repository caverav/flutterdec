use super::*;
use crate::PoolSemanticHint;
use flutterdec_disasm_arm64::parallel::parallel_map;

/// Registers no value is passed in: the scratch ones, the pinned ones and the frame.
const RESERVED_REGISTERS: [&str; 12] = [
    "x15", "x16", "x17", "x18", "x21", "x22", "x26", "x27", "x28", "x29", "x30", "d31",
];

/// What the registers may hold at one point. A register is in several sets where paths
/// that differ on it meet.
#[derive(Clone, Copy, Default, PartialEq)]
struct HeldRegisters {
    /// What the caller left in them.
    entry: RegisterSet,
    /// What the caller left in them when they were last pushed on the Dart stack.
    saved: RegisterSet,
    /// A value written in this block that nothing has read yet.
    fresh: RegisterSet,
    /// Whatever a call left in them, its result included.
    lost: RegisterSet,
}

impl HeldRegisters {
    const AT_ENTRY: Self = Self {
        entry: RegisterSet::ALL,
        saved: RegisterSet::NONE,
        fresh: RegisterSet::NONE,
        lost: RegisterSet::NONE,
    };
    const AFTER_CALL: Self = Self {
        entry: RegisterSet::NONE,
        saved: RegisterSet::NONE,
        fresh: RegisterSet::NONE,
        lost: RegisterSet::ALL,
    };

    /// Add what a block that comes before leaves.
    fn merge(&mut self, before: Self) -> bool {
        let known = *self;
        self.entry = self.entry.with(before.entry);
        self.saved = self.saved.with(before.saved);
        self.lost = self.lost.with(before.lost);
        *self != known
    }

    /// Follow an instruction that reads and writes these registers.
    fn step(&mut self, read: RegisterSet, written: RegisterSet) {
        self.entry = self.entry.without(written);
        self.lost = self.lost.without(written);
        self.fresh = self.fresh.without(read).with(written);
    }
}

/// What a body does with the registers its caller left.
#[derive(Default)]
struct RegisterUse {
    reads: RegisterSet,
    /// Whether its caller leaves arguments on the stack.
    takes_stack: bool,
    returns: bool,
    /// Calls and tail calls out of the body to a known address, with the registers at each.
    calls: Vec<(u64, HeldRegisters)>,
}

/// The registers each function takes its arguments in, by entry address.
///
/// The snapshot rarely says, but the code does. A caller sets every register its callee
/// reads, so those are arguments, and so are the ones the callee hands on untouched to
/// another that reads them. A parameter the body ignores leaves no read, and only the
/// calls show it.
pub(crate) fn register_arguments(
    functions: &[&FunctionIr],
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
    runtime_stubs: &HashMap<u64, RuntimeStubEffect>,
    workers: usize,
) -> HashMap<u64, RegisterSet> {
    let by_entry = bodies_by_entry(functions);
    let mut uses = parallel_map(
        functions,
        workers,
        || (),
        |_, ir| register_use(ir, pool_semantic_hints, runtime_stubs),
    );
    for body in &mut uses {
        body.calls
            .retain(|(target, _)| by_entry.contains_key(target));
    }

    let mut changed = true;
    while changed {
        changed = false;
        for index in 0..uses.len() {
            let calls = uses[index].calls.iter();
            let reads = calls.fold(uses[index].reads, |set, (target, held)| {
                set.with(uses[by_entry[target]].reads.and(held.entry))
            });
            changed |= reads != uses[index].reads;
            uses[index].reads = reads;
        }
    }

    let mut callers: Vec<Vec<(usize, HeldRegisters)>> = vec![Vec::new(); uses.len()];
    for (caller, body) in uses.iter().enumerate() {
        for (target, held) in &body.calls {
            callers[by_entry[target]].push((caller, *held));
        }
    }
    let stubs: HashSet<usize> = runtime_stubs
        .keys()
        .filter_map(|va| by_entry.get(va))
        .copied()
        .collect();
    let not_dart = RegisterSet::ALL
        .without(RegisterSet::FLOATS)
        .without(RegisterSet::of(DART_ARGUMENT_REGISTERS));
    let mut passed: Vec<RegisterSet> = uses.iter().map(|body| body.reads).collect();
    for (index, body) in uses.iter().enumerate() {
        // A stub picks its own registers, so what it does not read says nothing.
        if stubs.contains(&index) || !body.reads.and(not_dart).is_empty() {
            continue;
        }
        let read = DART_ARGUMENT_REGISTERS
            .iter()
            .rposition(|reg| body.reads.contains(reg));
        let (below, above) = DART_ARGUMENT_REGISTERS.split_at(read.map_or(0, |last| last + 1));
        passed[index] = passed[index].with(RegisterSet::of(below));
        let on_stack = read.is_none() && body.takes_stack;
        // An allocation stub sets its own arguments and jumps to the shared one, so what
        // its callers leave in the registers is not for it.
        if body.returns && !on_stack && !callers[index].is_empty() {
            let ignored = above.iter().take_while(|reg| {
                callers[index]
                    .iter()
                    .all(|(_, held)| held.fresh.contains(reg))
            });
            passed[index] = passed[index].with(RegisterSet::of(ignored));
        }
    }
    // A Dart call sets every position up to the last, so a callee that some call leaves
    // one unset for is a stub.
    let mut changed = true;
    while changed {
        changed = false;
        for (index, body) in uses.iter().enumerate() {
            let ignored = passed[index].without(body.reads);
            let left_unset = callers[index].iter().any(|(caller, held)| {
                let unset = held.lost.with(held.entry.without(passed[*caller]));
                !ignored.and(unset).is_empty()
            });
            if left_unset {
                passed[index] = body.reads;
                changed = true;
            }
        }
    }
    by_entry
        .into_iter()
        .map(|(va, index)| (va, passed[index]))
        .collect()
}

/// The index of each function by the addresses its callers use: its entry, and the one
/// after its monomorphic entry check.
pub(super) fn bodies_by_entry(functions: &[&FunctionIr]) -> HashMap<u64, usize> {
    let mut by_entry = HashMap::new();
    for (index, ir) in functions.iter().enumerate() {
        by_entry.insert(ir.entry_va, index);
        let instrs = ir.blocks.first().map_or(&[][..], |block| &block.instrs);
        let after_check = instrs.iter().find(|ins| ins.op != IROp::RuntimeCheck);
        by_entry.extend(after_check.map(|ins| (ins.va, index)));
    }
    by_entry
}

fn register_use(
    ir: &FunctionIr,
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
    runtime_stubs: &HashMap<u64, RuntimeStubEffect>,
) -> RegisterUse {
    let mut found = RegisterUse::default();
    let Some((first, rest)) = ir.blocks.split_first() else {
        return found;
    };
    let blocks: HashMap<usize, &BasicBlock> = ir.blocks.iter().map(|b| (b.id, b)).collect();
    let starts: HashSet<u64> = ir.blocks.iter().map(|b| b.start_va).collect();
    let reached: HashSet<usize> = ir.blocks.iter().flat_map(|b| b.succs.clone()).collect();
    let restored = restored_registers(ir);
    let reserved = RegisterSet::of(RESERVED_REGISTERS);

    let callee = |block: &BasicBlock, at: usize| {
        let target = &block.instrs[at].target;
        match block.instrs[at].op {
            IROp::Call => callee(&block.instrs[..at], target, pool_semantic_hints),
            IROp::Jump => target_va(target).filter(|va| !starts.contains(va)),
            _ => None,
        }
    };
    let step = |held: &mut HeldRegisters, block: &BasicBlock, at: usize| -> RegisterSet {
        let ins = &block.instrs[at];
        if ins.op == IROp::Call {
            let target = RegisterSet::of(canonical_reg(&ins.target));
            let from_caller = target.and(held.entry).without(reserved);
            let stub = callee(block, at).and_then(|va| runtime_stubs.get(&va));
            match stub.filter(|effect| effect.preserves_registers) {
                Some(effect) => {
                    let result = effect.writes_result.then_some("x0");
                    held.step(target, RegisterSet::of(result));
                }
                None => {
                    let saved = held.saved;
                    *held = HeldRegisters {
                        saved,
                        ..HeldRegisters::AFTER_CALL
                    };
                }
            }
            return from_caller;
        }
        let (mnemonic, ops) = instruction_parts(ins);
        if only_sets_carry(&mnemonic, &ops) {
            return RegisterSet::NONE;
        }
        let mut read = RegisterSet::of(registers_read(&mnemonic, &ops));
        let pushed = pushed_registers(&mnemonic, &ops);
        if !pushed.is_empty() {
            // Pushed before the frame is set up, a register is only saved.
            let framed = !held.entry.contains("x29");
            read = if framed {
                read.without(restored[&block.id])
            } else {
                RegisterSet::NONE
            };
            held.saved = held.saved.without(pushed).with(pushed.and(held.entry));
        }
        let from_caller = read.and(held.entry).without(reserved);
        held.step(read, RegisterSet::of(written_registers(&mnemonic, &ops)));
        let popped = popped_registers(&mnemonic, &ops);
        held.entry = held.entry.with(popped.and(held.saved));
        from_caller
    };

    let mut held_at = HashMap::from([(first.id, HeldRegisters::AT_ENTRY)]);
    // Nothing branches to an exception handler, and it runs after a call.
    let handlers = rest.iter().filter(|block| !reached.contains(&block.id));
    held_at.extend(handlers.map(|block| (block.id, HeldRegisters::AFTER_CALL)));
    let mut pending: Vec<usize> = held_at.keys().copied().collect();
    while let Some(id) = pending.pop() {
        let mut held = held_at[&id];
        for at in 0..blocks[&id].instrs.len() {
            step(&mut held, blocks[&id], at);
        }
        for succ in &blocks[&id].succs {
            if held_at.entry(*succ).or_default().merge(held) {
                pending.push(*succ);
            }
        }
    }

    // A Dart function is passed its arguments descriptor in x4. It loads the counts from it,
    // or keeps it in its frame. A stub can keep any value there.
    let is_stub = runtime_stubs.contains_key(&ir.entry_va);
    let mut descriptor = RegisterSet::NONE;
    for block in &ir.blocks {
        let Some(mut held) = held_at.get(&block.id).copied() else {
            continue;
        };
        for (at, ins) in block.instrs.iter().enumerate() {
            found.calls.extend(callee(block, at).map(|va| (va, held)));
            found.returns |= ins.op == IROp::Return;
            found.takes_stack |= uses_stack_argument(ins);
            let read = step(&mut held, block, at);
            found.reads = found.reads.with(read);
            if ins.src.contains("[x4,") || (!is_stub && ins.src.contains("x4, [x29,")) {
                descriptor = descriptor.with(read.and(RegisterSet::of(["x4"])));
            }
        }
    }
    found.reads = found.reads.without(descriptor);
    found
}

/// The address a call goes to, when it is direct or its register was loaded from a pool
/// object that names one. `before` is the block up to the call.
pub(crate) fn callee(
    before: &[LlirInstr],
    target: &str,
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
) -> Option<u64> {
    if let Some(va) = target_va(target) {
        return Some(va);
    }
    let mut target = normalize_target(target);
    for ins in before.iter().rev() {
        if ins.op == IROp::LoadPool {
            let ops = split_operands(&ins.src);
            if ops.first().and_then(|o| canonical_reg(o)).as_ref() == Some(&target) {
                let mut indices = collect_pool_indices(&ins.target).into_iter();
                return indices.find_map(|index| pool_semantic_hints.get(&index)?.target_va);
            }
            continue;
        }
        if ins.op == IROp::Call {
            return None;
        }
        let (mnemonic, ops) = split_instruction(&ins.src);
        if !written_registers(&mnemonic, &ops).contains(&target) {
            continue;
        }
        if !matches!(mnemonic.as_str(), "ldr" | "ldur") {
            return None;
        }
        target = canonical_reg(ops.get(1)?.trim_start_matches('[').split(',').next()?)?;
    }
    None
}

/// Whether an instruction leaves its register as it is, as intrinsics do to set or clear the
/// carry before a chain of `adcs` or `sbcs`.
fn only_sets_carry(mnemonic: &str, ops: &[String]) -> bool {
    matches!(mnemonic, "adds" | "subs")
        && matches!(ops, [to, from, zero] if to == from && zero == "#0")
}

/// Whether an instruction goes to memory above the frame record, where a caller puts the
/// arguments it passes on the stack.
fn uses_stack_argument(ins: &LlirInstr) -> bool {
    let (_, ops) = instruction_parts(ins);
    let slot = ops.last().and_then(|op| parse_mem_operand(op));
    slot.is_some_and(|(base, at)| base == "x29" && at >= 0x10)
}

/// The registers an instruction pushes on the Dart stack.
fn pushed_registers(mnemonic: &str, ops: &[String]) -> RegisterSet {
    if mnemonic.starts_with("st") && moves_dart_stack(ops) {
        let values = ops.iter().take_while(|op| !op.starts_with('['));
        RegisterSet::of(values.filter_map(|op| canonical_reg(op)))
    } else {
        RegisterSet::NONE
    }
}

/// The registers an instruction pops from the Dart stack.
fn popped_registers(mnemonic: &str, ops: &[String]) -> RegisterSet {
    if mnemonic.starts_with("ld") && moves_dart_stack(ops) {
        RegisterSet::of(written_registers(mnemonic, ops))
    } else {
        RegisterSet::NONE
    }
}

fn moves_dart_stack(ops: &[String]) -> bool {
    index_writeback(ops).is_some_and(|(base, _)| base == "x15")
}

/// The registers popped from the Dart stack in each block or in those it leads to, by block
/// id.
fn restored_registers(ir: &FunctionIr) -> HashMap<usize, RegisterSet> {
    let popped = |ins: &LlirInstr| {
        let (mnemonic, ops) = instruction_parts(ins);
        popped_registers(&mnemonic, &ops)
    };
    let mut restored: HashMap<usize, RegisterSet> = ir
        .blocks
        .iter()
        .map(|block| {
            let here = block.instrs.iter().map(popped);
            (block.id, here.fold(RegisterSet::NONE, RegisterSet::with))
        })
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for block in ir.blocks.iter().rev() {
            let later = block.succs.iter().filter_map(|succ| restored.get(succ));
            let all = later.copied().fold(restored[&block.id], RegisterSet::with);
            changed |= restored.insert(block.id, all) != Some(all);
        }
    }
    restored
}
