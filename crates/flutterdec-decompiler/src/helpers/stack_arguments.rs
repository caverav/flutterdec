use super::register_arguments::bodies_by_entry;
use super::*;
use crate::PoolSemanticHint;
use flutterdec_disasm_arm64::parallel::parallel_map;

/// Which argument a load from the caller's side of the stack reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum StackParameter {
    /// The type arguments of a generic function, in the slot above the arguments.
    TypeArguments,
    /// The argument at this position among all the call passes, found from their count.
    Position(i64),
    /// The argument this many places before the last one.
    Slot(i64),
    /// The named argument whose name is in this slot of the object pool.
    Named(u64),
}

impl StackParameter {
    pub(crate) fn id(self) -> String {
        match self {
            StackParameter::TypeArguments => "typeArguments".to_string(),
            StackParameter::Position(position) => format!("param{position}"),
            StackParameter::Slot(slot) => format!("stack{slot}"),
            StackParameter::Named(pool_index) => format!("named{pool_index}"),
        }
    }
}

/// The slots a call finds filled from the lowest up, each with an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PassedSlots {
    pub(crate) count: i64,
    /// Whether the callee takes nothing in registers.
    pub(crate) all_arguments: bool,
    /// Whether the caller reads the slots after the call.
    pub(crate) read_back: bool,
}

/// What a body does with the slots its caller filled, and with those of its callees.
#[derive(Default, Clone)]
pub(crate) struct StackUse {
    /// By the address of the load and the position of the register it fills.
    pub(crate) loads: HashMap<(u64, usize), StackParameter>,
    doubles: HashSet<StackParameter>,
    /// Whether the body asks its arguments descriptor what the call passes.
    reads_descriptor: bool,
    /// How many of the lowest slots are arguments.
    slots: i64,
    /// By the address of the call.
    pub(crate) passed: HashMap<u64, PassedSlots>,
}

impl StackUse {
    /// The parameters in the order of their arguments, the named ones last.
    pub(crate) fn parameters(&self) -> Vec<StackParameter> {
        let found: HashSet<StackParameter> = self.loads.values().copied().collect();
        let is_type = |parameter: &StackParameter| *parameter == StackParameter::TypeArguments;
        let mut parameters: Vec<StackParameter> = found.iter().copied().filter(is_type).collect();
        let positions: BTreeSet<i64> = found
            .iter()
            .filter_map(|parameter| match parameter {
                StackParameter::Position(position) => Some(*position),
                _ => None,
            })
            .collect();
        let named: BTreeSet<u64> = found
            .iter()
            .filter_map(|parameter| match parameter {
                StackParameter::Named(pool_index) => Some(*pool_index),
                _ => None,
            })
            .collect();
        parameters.extend(positions.into_iter().map(StackParameter::Position));
        parameters.extend((0..self.slots).rev().map(StackParameter::Slot));
        parameters.extend(named.into_iter().map(StackParameter::Named));
        parameters
    }

    /// The parameter in the slot at `offset` from `x29`, above the saved frame record.
    pub(crate) fn parameter_in_frame(&self, offset: i64) -> Option<StackParameter> {
        let slot = (offset - 0x10) / 8;
        let is_slot = offset >= 0x10 && offset % 8 == 0 && slot < self.slots;
        is_slot.then_some(StackParameter::Slot(slot))
    }

    pub(crate) fn is_double(&self, parameter: StackParameter) -> bool {
        self.doubles.contains(&parameter)
    }
}

/// What each function does with the slots arguments are passed in, by entry address.
///
/// A parameter the body ignores leaves no load, and only the calls show it. They say how
/// many slots a function takes when they agree, unless it has optional parameters.
pub(crate) fn stack_arguments(
    functions: &[&FunctionIr],
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
    runtime_stubs: &HashMap<u64, RuntimeStubEffect>,
    workers: usize,
) -> HashMap<u64, StackUse> {
    let by_entry = bodies_by_entry(functions);
    let found = parallel_map(
        functions,
        workers,
        || (),
        |_, ir| {
            let mut targets = Vec::new();
            for block in &ir.blocks {
                for (at, ins) in block.instrs.iter().enumerate() {
                    if ins.op == IROp::Call {
                        let target = callee(&block.instrs[..at], &ins.target, pool_semantic_hints);
                        targets.extend(target.map(|target| (ins.va, target)));
                    }
                }
            }
            let stub = |(va, target): &(u64, u64)| Some((*va, *runtime_stubs.get(target)?));
            let stubs: Stubs = targets.iter().filter_map(stub).collect();
            let mut body = incoming_slots(ir, &stubs);
            body.passed = passed_slots(ir, &stubs);
            let count = |va| body.passed.get(va).map_or(0, |passed| passed.count);
            let calls: Vec<(u64, i64)> = targets
                .iter()
                .map(|(va, target)| (*target, count(va)))
                .collect();
            (body, calls)
        },
    );

    // `None` where two calls disagree.
    let mut filled: HashMap<usize, Option<i64>> = HashMap::new();
    for (_, calls) in &found {
        for (target, count) in calls {
            if let Some(index) = by_entry.get(target) {
                let agreed = filled.entry(*index).or_insert(Some(*count));
                *agreed = agreed.filter(|known| known == count);
            }
        }
    }
    let mut bodies: Vec<StackUse> = found.into_iter().map(|(body, _)| body).collect();
    for (index, count) in filled {
        let body = &mut bodies[index];
        if !body.reads_descriptor {
            body.slots = body.slots.max(count.unwrap_or(0));
        }
    }
    functions
        .iter()
        .zip(bodies)
        .map(|(ir, body)| (ir.entry_va, body))
        .collect()
}

/// The runtime stubs a body calls, by the address of the call.
type Stubs = HashMap<u64, RuntimeStubEffect>;

/// A part of an address or a number that a body computes to find an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Term {
    One,
    /// `x15` at entry, where the slot of the last argument is.
    Stack,
    /// The arguments descriptor, which the caller leaves in `x4`.
    Descriptor,
    /// An offset into the descriptor that differs between the paths to this point.
    SomeEntry,
    /// How many arguments the call passes.
    Count,
    /// How many slots they take, the same unless some are wider than one.
    Size,
    /// The name of a named argument or its position, read from the descriptor after its
    /// name was compared with the one in this pool slot.
    Entry(Option<u64>),
    Pool(u64),
}

/// Terms and how many times each counts, none of them zero.
type Sum = BTreeMap<Term, i64>;

fn plus(a: &Sum, b: &Sum, times: i64) -> Sum {
    let mut sum = a.clone();
    for (term, count) in b {
        let total = sum.entry(*term).or_insert(0);
        *total = total.wrapping_add(count.wrapping_mul(times));
    }
    sum.retain(|_, count| *count != 0);
    sum
}

fn constant(value: i64) -> Sum {
    plus(&Sum::new(), &Sum::from([(Term::One, 1)]), value)
}

/// What is known at one point of a body.
#[derive(Clone, Default, PartialEq)]
struct Known {
    registers: BTreeMap<String, Sum>,
    /// By offset from `x15` at entry.
    frame: BTreeMap<i64, Sum>,
    /// The pool slot of the name that was last compared with one of the descriptor's.
    compared: Option<u64>,
}

impl Known {
    fn merge(&mut self, other: &Self) -> bool {
        let before = self.clone();
        self.registers
            .retain(|reg, value| other.registers.get(reg) == Some(value));
        self.frame
            .retain(|slot, value| other.frame.get(slot) == Some(value));
        self.compared = self.compared.filter(|name| other.compared == Some(*name));
        *self != before
    }

    fn operand(&self, op: &str) -> Option<Sum> {
        match canonical_reg(op) {
            Some(reg) => self.registers.get(&reg).cloned(),
            None => parse_int(op).map(constant),
        }
    }

    fn address(&self, op: &str) -> Option<Sum> {
        let (base, offset) = parse_mem_operand(op)?;
        let base = self.registers.get(&base)?;
        parse_indexed_operand(op)
            .is_none()
            .then(|| plus(base, &constant(offset), 1))
    }

    /// Follow one instruction, and call `load` with the address each register is loaded from.
    fn step(&mut self, ins: &LlirInstr, stubs: &Stubs, mut load: impl FnMut(usize, &Sum)) {
        if ins.op == IROp::Call {
            let stub = stubs.get(&ins.va).filter(|stub| stub.preserves_registers);
            self.registers.retain(|reg, _| match stub {
                Some(stub) => {
                    let is_result = stub.writes_result && reg == "x0";
                    !is_result && !STUB_SCRATCH_REGISTERS.contains(&reg.as_str())
                }
                None => !is_clobbered_by_call(reg),
            });
            return;
        }
        let (mnemonic, ops) = instruction_parts(ins);
        let moved = index_writeback(&ops).map(|(base, by)| {
            let from = self.registers.get(&base);
            let value = from.zip(by).map(|(from, by)| plus(from, &constant(by), 1));
            (base, value)
        });
        let place = ops.last().filter(|_| moved.is_none());
        let address = place.and_then(|op| self.address(op));
        let mut values: Vec<(String, Sum)> = Vec::new();
        match (mnemonic.as_str(), ops.as_slice()) {
            ("ldr" | "ldur" | "ldp", _) if ins.op != IROp::LoadPool => {
                let registers = &ops[..ops.len().saturating_sub(1)];
                for (at, reg) in registers.iter().enumerate() {
                    let by = constant(pair_stride(reg) * at as i64);
                    let Some(from) = address.as_ref().map(|address| plus(address, &by, 1)) else {
                        continue;
                    };
                    if let Some(value) = self.loaded(&from) {
                        values.extend(canonical_reg(reg).map(|reg| (reg, value)));
                    }
                    load(at, &from);
                }
            }
            ("ldr", [reg, _]) => {
                let index = collect_pool_indices(&ins.target).into_iter().next();
                let value = index.map(|index| Sum::from([(Term::Pool(index), 1)]));
                values.extend(canonical_reg(reg).zip(value));
            }
            ("str" | "stur" | "stp", _) => {
                let slot = address.as_ref().and_then(stack_offset);
                for (at, reg) in ops[..ops.len().saturating_sub(1)].iter().enumerate() {
                    let Some(slot) = slot.map(|slot| slot + pair_stride(reg) * at as i64) else {
                        continue;
                    };
                    match self.operand(reg) {
                        Some(value) => self.frame.insert(slot, value),
                        None => self.frame.remove(&slot),
                    };
                }
            }
            ("cmp", [a, b]) => {
                let sides = self.operand(a).zip(self.operand(b));
                if let Some((a, b)) = sides {
                    let pool_slot = |side: &Sum| match side.first_key_value() {
                        Some((Term::Pool(index), _)) => Some(*index),
                        _ => None,
                    };
                    let is_entry = |side: &Sum| {
                        let first = side.first_key_value();
                        matches!(first, Some((Term::Entry(_) | Term::SomeEntry, _)))
                    };
                    let name = pool_slot(&a).filter(|_| is_entry(&b));
                    let name = name.or_else(|| pool_slot(&b).filter(|_| is_entry(&a)));
                    self.compared = name.or(self.compared);
                }
            }
            ("mov", [dst, from]) => {
                values.extend(canonical_reg(dst).zip(self.operand(from)));
            }
            // A compressed pointer made whole.
            ("add", [dst, from, heap, _]) if canonical_reg(heap).as_deref() == Some("x28") => {
                values.extend(canonical_reg(dst).zip(self.operand(from)));
            }
            ("add" | "sub", [dst, a, b, rest @ ..]) => {
                let times = match rest {
                    [] => Some(1),
                    [modifier, ..] => scale(modifier),
                };
                let sign = if mnemonic == "sub" { -1 } else { 1 };
                let sum = self
                    .operand(a)
                    .and_then(|a| match (self.operand(b), times) {
                        (Some(b), Some(times)) => Some(plus(&a, &b, sign * times)),
                        _ if a.contains_key(&Term::Descriptor) => {
                            Some(Sum::from([(Term::Descriptor, 1), (Term::SomeEntry, 1)]))
                        }
                        _ => None,
                    });
                values.extend(canonical_reg(dst).zip(sum));
            }
            ("lsl", [dst, from, by]) => {
                let times = parse_int(by).filter(|by| (0..32).contains(by));
                let sum = self.operand(from).zip(times);
                let sum = sum.map(|(from, by)| plus(&Sum::new(), &from, 1 << by));
                values.extend(canonical_reg(dst).zip(sum));
            }
            // A small integer made a plain one.
            ("sbfx", [dst, from, low, _]) if parse_int(low) == Some(1) => {
                let even = |sum: &Sum| sum.values().all(|count| count % 2 == 0);
                let half = self.operand(from).filter(even).map(|sum| {
                    let halves = sum.into_iter().map(|(term, count)| (term, count / 2));
                    halves.collect::<Sum>()
                });
                values.extend(canonical_reg(dst).zip(half));
            }
            _ => {}
        }
        for reg in written_registers(&mnemonic, &ops) {
            self.registers.remove(&reg);
        }
        if let Some((base, Some(value))) = moved {
            values.push((base, value));
        }
        self.registers.extend(values);
    }

    /// What a load from `address` gives. The descriptor's fields are small integers, which
    /// are twice what they count, except the names.
    fn loaded(&mut self, address: &Sum) -> Option<Sum> {
        if let Some(offset) = stack_offset(address) {
            return self.frame.get(&offset).cloned();
        }
        if address.get(&Term::Descriptor) != Some(&1) {
            return None;
        }
        let offset = address.get(&Term::One).copied().unwrap_or(0);
        let term = match (address.contains_key(&Term::SomeEntry), offset) {
            (false, 0x13) => Term::Count,
            (false, 0x17) => Term::Size,
            (false, ..0x1f) => return None,
            // A required argument is taken without a look at its name, so the name compared
            // for the one before it says nothing here.
            _ => Term::Entry(self.compared.take()),
        };
        Some(Sum::from([(term, 2)]))
    }
}

/// The offset from `x15` at entry, when the address is nothing else.
fn stack_offset(address: &Sum) -> Option<i64> {
    let offset = address.get(&Term::One).copied().unwrap_or(0);
    (*address == plus(&Sum::from([(Term::Stack, 1)]), &constant(offset), 1)).then_some(offset)
}

/// How many times an operand with this modifier counts, such as `sxtw #2`.
fn scale(modifier: &str) -> Option<i64> {
    let (kind, by) = match modifier.split_once('#') {
        Some((kind, by)) => (kind, parse_int(by)?),
        None => (modifier, 0),
    };
    let known = matches!(kind.trim(), "lsl" | "sxtw" | "uxtw" | "sxtx" | "uxtx");
    (known && (0..32).contains(&by)).then(|| 1 << by)
}

/// How many slots a load can reach with an offset in the instruction.
const REACHED_SLOTS: i64 = 4096;

/// The argument at an address on the caller's side of the stack.
///
/// The last argument is in the lowest slot, so the one at position `p` of `n` is `n - p`
/// slots above the end, and the type arguments are in the slot after the first argument.
fn parameter_at(address: &Sum) -> Option<StackParameter> {
    let mut terms = address.clone();
    let offset = terms.remove(&Term::One).unwrap_or(0);
    if terms.remove(&Term::Stack) != Some(1) || offset % 8 != 0 {
        return None;
    }
    let slot = offset / 8;
    let terms: Vec<(Term, i64)> = terms.into_iter().collect();
    match terms.as_slice() {
        [] if (0..REACHED_SLOTS).contains(&slot) => Some(StackParameter::Slot(slot)),
        [(Term::Count, 8)] if slot < 0 => Some(StackParameter::Position(-slot - 1)),
        [(Term::Count, 8), (Term::Entry(Some(name)), -8)] if slot == -1 => {
            Some(StackParameter::Named(*name))
        }
        [(Term::Size, 8)] if slot == 0 => Some(StackParameter::TypeArguments),
        _ => None,
    }
}

fn incoming_slots(ir: &FunctionIr, stubs: &Stubs) -> StackUse {
    let mut found = StackUse::default();
    let Some((first, rest)) = ir.blocks.split_first() else {
        return found;
    };
    let blocks: HashMap<usize, &BasicBlock> = ir.blocks.iter().map(|b| (b.id, b)).collect();
    let reached: HashSet<usize> = ir.blocks.iter().flat_map(|b| b.succs.clone()).collect();
    let stack = Sum::from([(Term::Stack, 1)]);
    let at_entry = Known {
        registers: BTreeMap::from([
            ("x15".to_string(), stack.clone()),
            ("x4".to_string(), Sum::from([(Term::Descriptor, 1)])),
        ]),
        ..Known::default()
    };
    // Nothing branches to an exception handler, and it runs in the function's frame.
    let in_handler = Known {
        registers: BTreeMap::from([("x29".to_string(), plus(&stack, &constant(-0x10), 1))]),
        ..Known::default()
    };
    let mut entered = HashMap::from([(first.id, at_entry)]);
    let handlers = rest.iter().filter(|block| !reached.contains(&block.id));
    entered.extend(handlers.map(|block| (block.id, in_handler.clone())));
    let mut pending: Vec<usize> = entered.keys().copied().collect();
    while let Some(id) = pending.pop() {
        let Some(block) = blocks.get(&id) else {
            continue;
        };
        let mut known = entered[&id].clone();
        for ins in &block.instrs {
            known.step(ins, stubs, |_, _| {});
        }
        for succ in &block.succs {
            let changed = match entered.get_mut(succ) {
                Some(before) => before.merge(&known),
                None => entered.insert(*succ, known.clone()).is_none(),
            };
            if changed {
                pending.push(*succ);
            }
        }
    }

    for (id, mut known) in entered {
        for ins in blocks.get(&id).map_or(&[][..], |block| &block.instrs) {
            let (_, ops) = instruction_parts(ins);
            known.step(ins, stubs, |at, address| {
                found.reads_descriptor |= address.contains_key(&Term::Descriptor);
                let parameter = parameter_at(address).filter(|_| !is_w_register(&ops[at]));
                let Some(parameter) = parameter else {
                    return;
                };
                if let StackParameter::Slot(slot) = parameter {
                    found.slots = found.slots.max(slot + 1);
                }
                if is_float_reg(&ops[at]) {
                    found.doubles.insert(parameter);
                }
                found.loads.insert((ins.va, at), parameter);
            });
        }
    }
    found
}

/// What a path to a point has left for the next call.
#[derive(Clone, Default, PartialEq)]
struct Outgoing {
    /// Slots stored to on every path since the last call.
    slots: BTreeSet<i64>,
    /// Whether the address of the slots was taken, which makes them more than arguments: a
    /// native call gets its arguments and leaves its result through it.
    address_taken: bool,
}

/// The slots each call passes arguments in, by the address of the call. A runtime stub takes
/// its operands in registers.
fn passed_slots(ir: &FunctionIr, stubs: &Stubs) -> HashMap<u64, PassedSlots> {
    let mut found = HashMap::new();
    let stores = |ins: &LlirInstr| {
        let (mnemonic, ops) = instruction_parts(ins);
        ins.src.contains("[x15") && outgoing_slot(&mnemonic, &ops).is_some()
    };
    if !ir.blocks.iter().any(|b| b.instrs.iter().any(stores)) {
        return found;
    }
    let blocks: HashMap<usize, &BasicBlock> = ir.blocks.iter().map(|b| (b.id, b)).collect();
    let reached: HashSet<usize> = ir.blocks.iter().flat_map(|b| b.succs.clone()).collect();
    let mut entered: HashMap<usize, Outgoing> = HashMap::new();
    let mut pending = Vec::new();
    for (at, block) in ir.blocks.iter().enumerate() {
        if at == 0 || !reached.contains(&block.id) {
            entered.insert(block.id, Outgoing::default());
            pending.push(block.id);
        }
    }
    while let Some(id) = pending.pop() {
        let Some(block) = blocks.get(&id) else {
            continue;
        };
        let mut outgoing = entered[&id].clone();
        for (at, ins) in block.instrs.iter().enumerate() {
            if ins.op == IROp::Call {
                let stub = stubs.get(&ins.va);
                let mut contiguous = (0..).step_by(8).zip(&outgoing.slots);
                let is_list = contiguous.all(|(expected, slot)| expected == *slot);
                let is_passed = is_list && !outgoing.slots.is_empty() && !outgoing.address_taken;
                found.remove(&ins.va);
                if is_passed && stub.is_none() {
                    let passed = PassedSlots {
                        count: outgoing.slots.len() as i64,
                        all_arguments: takes_no_registers(&block.instrs[..at], &ins.target),
                        read_back: reads_slots_after(&blocks, block, at, &outgoing.slots),
                    };
                    found.insert(ins.va, passed);
                }
                if !stub.is_some_and(|stub| stub.preserves_registers) {
                    outgoing = Outgoing::default();
                }
                continue;
            }
            let (mnemonic, ops) = instruction_parts(ins);
            if let Some(slot) = outgoing_slot(&mnemonic, &ops) {
                let stored = 0..ops.len() as i64 - 1;
                outgoing.slots.extend(stored.map(|at| slot + 8 * at));
            }
            outgoing.address_taken |= takes_slot_address(&mnemonic, &ops);
            if written_registers(&mnemonic, &ops).contains(&"x15".to_string()) {
                outgoing = Outgoing::default();
            }
        }
        for succ in &block.succs {
            let changed = match entered.get_mut(succ) {
                Some(before) => {
                    let known = before.clone();
                    before.slots.retain(|slot| outgoing.slots.contains(slot));
                    before.address_taken |= outgoing.address_taken;
                    *before != known
                }
                None => entered.insert(*succ, outgoing.clone()).is_none(),
            };
            if changed {
                pending.push(*succ);
            }
        }
    }
    found
}

fn takes_slot_address(mnemonic: &str, ops: &[String]) -> bool {
    matches!(mnemonic, "mov" | "add") && ops.len() > 1 && ops[1] == "x15" && ops[0] != "x29"
}

/// Whether the call's target shows that its callee takes every argument on the stack.
///
/// A closure's entry is called from a register that holds the second argument in every
/// other call. A switchable call loads its entry together with the object in `x5`
/// (`FlowGraphCompiler::EmitInstanceCallAOT`).
fn takes_no_registers(before: &[LlirInstr], target: &str) -> bool {
    let Some(target) = canonical_reg(target) else {
        return false;
    };
    if DART_ARGUMENT_REGISTERS.contains(&target.as_str()) {
        return true;
    }
    let loads = before.iter().rev().map(instruction_parts);
    let mut writes =
        loads.filter(|(mnemonic, ops)| written_registers(mnemonic, ops).contains(&target));
    writes.next().is_some_and(|(mnemonic, ops)| {
        mnemonic == "ldp" && canonical_reg(&ops[0]).as_deref() == Some("x5")
    })
}

/// Whether anything after a call may read what is in `slots` before a store replaces it.
///
/// Only `x15` reaches them: what Dart keeps in its frame through `x29` is above
/// (`FlowGraphAllocator::AllocateOutgoingArguments`).
fn reads_slots_after(
    blocks: &HashMap<usize, &BasicBlock>,
    block: &BasicBlock,
    at: usize,
    slots: &BTreeSet<i64>,
) -> bool {
    let mut seen: HashMap<usize, BTreeSet<i64>> = HashMap::new();
    let mut pending = vec![(block, at + 1, slots.clone())];
    while let Some((block, from, mut kept)) = pending.pop() {
        for ins in &block.instrs[from..] {
            if ins.op == IROp::Call {
                continue;
            }
            let (mnemonic, ops) = instruction_parts(ins);
            let reads = ops.iter().enumerate().any(|(registers, op)| {
                let size = pair_stride(&ops[0]) * registers as i64;
                mnemonic.starts_with("ld")
                    && parse_mem_operand(op).is_some_and(|(base, from)| {
                        let read = |slot: &i64| from < slot + 8 && *slot < from + size;
                        base == "x15" && kept.iter().any(read)
                    })
            });
            if reads || takes_slot_address(&mnemonic, &ops) {
                return true;
            }
            if written_registers(&mnemonic, &ops).contains(&"x15".to_string()) {
                kept.clear();
            }
            if let Some(from) = outgoing_slot(&mnemonic, &ops) {
                let to = from + pair_stride(&ops[0]) * (ops.len() as i64 - 1);
                kept.retain(|slot| *slot < from || to < slot + 8);
            }
            if kept.is_empty() {
                break;
            }
        }
        for succ in block.succs.iter().filter(|_| !kept.is_empty()) {
            let before = seen.entry(*succ).or_default();
            if !kept.is_subset(before) {
                before.extend(&kept);
                pending.extend(blocks.get(succ).map(|block| (*block, 0, kept.clone())));
            }
        }
    }
    false
}
