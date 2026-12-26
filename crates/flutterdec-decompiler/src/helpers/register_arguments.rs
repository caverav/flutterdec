use super::*;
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
    /// A value written in this block that nothing has read yet.
    fresh: RegisterSet,
    /// Whatever a call left in them, its result included.
    lost: RegisterSet,
}

impl HeldRegisters {
    const AT_ENTRY: Self = Self {
        entry: RegisterSet::ALL,
        fresh: RegisterSet::NONE,
        lost: RegisterSet::NONE,
    };
    const AFTER_CALL: Self = Self {
        entry: RegisterSet::NONE,
        fresh: RegisterSet::NONE,
        lost: RegisterSet::ALL,
    };

    /// Add what a block that comes before leaves.
    fn merge(&mut self, before: Self) -> bool {
        let known = *self;
        self.entry = self.entry.with(before.entry);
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
    /// Direct calls and tail calls out of the body, with the registers at each.
    calls: Vec<(u64, HeldRegisters)>,
}

/// The registers each function takes from a direct call, by entry address.
///
/// The snapshot rarely says, but the code does. A caller sets every register its callee
/// reads, so those are arguments, and so are the ones the callee hands on untouched to
/// another that reads them. A parameter the body ignores leaves no read, and only the
/// calls show it.
pub(crate) fn register_arguments(
    functions: &[&FunctionIr],
    runtime_stubs: &HashMap<u64, RuntimeStubEffect>,
    workers: usize,
) -> HashMap<u64, RegisterSet> {
    let mut by_entry: HashMap<u64, usize> = HashMap::new();
    for (index, ir) in functions.iter().enumerate() {
        by_entry.insert(ir.entry_va, index);
        let instrs = ir.blocks.first().map_or(&[][..], |block| &block.instrs);
        let after_check = instrs.iter().find(|ins| ins.op != IROp::RuntimeCheck);
        by_entry.extend(after_check.map(|ins| (ins.va, index)));
    }
    let mut uses = parallel_map(
        functions,
        workers,
        || (),
        |_, ir| register_use(ir, runtime_stubs),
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

fn register_use(ir: &FunctionIr, runtime_stubs: &HashMap<u64, RuntimeStubEffect>) -> RegisterUse {
    let mut found = RegisterUse::default();
    let Some((first, rest)) = ir.blocks.split_first() else {
        return found;
    };
    let blocks: HashMap<usize, &BasicBlock> = ir.blocks.iter().map(|b| (b.id, b)).collect();
    let starts: HashSet<u64> = ir.blocks.iter().map(|b| b.start_va).collect();
    let reached: HashSet<usize> = ir.blocks.iter().flat_map(|b| b.succs.clone()).collect();
    let restored = restored_registers(ir);
    let reserved = RegisterSet::of(RESERVED_REGISTERS);

    let step = |held: &mut HeldRegisters, block: &BasicBlock, ins: &LlirInstr| -> RegisterSet {
        if ins.op == IROp::RuntimeCheck {
            return RegisterSet::NONE;
        }
        if ins.op == IROp::Call {
            let stub = target_va(&ins.target).and_then(|va| runtime_stubs.get(&va));
            match stub.filter(|effect| effect.preserves_registers) {
                Some(effect) if effect.writes_result => {
                    held.step(RegisterSet::NONE, RegisterSet::of(["x0"]));
                }
                Some(_) => {}
                None => *held = HeldRegisters::AFTER_CALL,
            }
            return RegisterSet::NONE;
        }
        let (mnemonic, ops) = instruction_parts(ins);
        let mut read = RegisterSet::of(registers_read(&mnemonic, &ops));
        if !pushed_registers(&mnemonic, &ops).is_empty() {
            // Pushed before the frame is set up, a register is only saved.
            let framed = !held.entry.contains("x29");
            read = if framed {
                read.without(restored[&block.id])
            } else {
                RegisterSet::NONE
            };
        }
        let from_caller = read.and(held.entry).without(reserved);
        held.step(read, RegisterSet::of(written_registers(&mnemonic, &ops)));
        from_caller
    };

    let mut held_at = HashMap::from([(first.id, HeldRegisters::AT_ENTRY)]);
    // Nothing branches to an exception handler, and it runs after a call.
    let handlers = rest.iter().filter(|block| !reached.contains(&block.id));
    held_at.extend(handlers.map(|block| (block.id, HeldRegisters::AFTER_CALL)));
    let mut pending: Vec<usize> = held_at.keys().copied().collect();
    while let Some(id) = pending.pop() {
        let mut held = held_at[&id];
        for ins in &blocks[&id].instrs {
            step(&mut held, blocks[&id], ins);
        }
        for succ in &blocks[&id].succs {
            if held_at.entry(*succ).or_default().merge(held) {
                pending.push(*succ);
            }
        }
    }

    // A Dart function is passed its arguments descriptor in x4 and loads the counts from it.
    let mut descriptor = RegisterSet::NONE;
    for block in &ir.blocks {
        let Some(mut held) = held_at.get(&block.id).copied() else {
            continue;
        };
        for ins in &block.instrs {
            let target = target_va(&ins.target).filter(|va| match ins.op {
                IROp::Call => true,
                IROp::Jump => !starts.contains(va),
                _ => false,
            });
            found.calls.extend(target.map(|va| (va, held)));
            found.returns |= ins.op == IROp::Return;
            found.takes_stack |= uses_stack_argument(ins);
            let read = step(&mut held, block, ins);
            found.reads = found.reads.with(read);
            if ins.src.contains("[x4,") {
                descriptor = descriptor.with(read.and(RegisterSet::of(["x4"])));
            }
        }
    }
    found.reads = found.reads.without(descriptor);
    found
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
    let pushes =
        mnemonic.starts_with("st") && index_writeback(ops).is_some_and(|(base, _)| base == "x15");
    let values = ops.iter().take_while(|op| !op.starts_with('['));
    if pushes {
        RegisterSet::of(values.filter_map(|op| canonical_reg(op)))
    } else {
        RegisterSet::NONE
    }
}

/// The registers popped from the Dart stack in each block or in later ones it leads to, by
/// block id.
fn restored_registers(ir: &FunctionIr) -> HashMap<usize, RegisterSet> {
    let popped = |ins: &LlirInstr| {
        let (mnemonic, ops) = instruction_parts(ins);
        let pops = mnemonic.starts_with("ld")
            && index_writeback(&ops).is_some_and(|(base, _)| base == "x15");
        if pops {
            RegisterSet::of(written_registers(&mnemonic, &ops))
        } else {
            RegisterSet::NONE
        }
    };
    let mut restored = HashMap::new();
    for block in ir.blocks.iter().rev() {
        let here = block.instrs.iter().map(popped);
        let later = block
            .succs
            .iter()
            .filter_map(|succ| restored.get(succ).copied());
        let all = here.chain(later).fold(RegisterSet::NONE, RegisterSet::with);
        restored.insert(block.id, all);
    }
    restored
}
