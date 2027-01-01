/// Recovered Dart AOT dispatch-table call.
///
/// `flutterdec` cannot name the target method without snapshot metadata, but the
/// selector it dispatches on is encoded in the instruction stream. Calls of one
/// selector share an offset across the whole binary. The converse does not hold: two
/// selectors implemented by different classes can have the same one.
#[derive(Clone)]
pub(super) struct DispatchCall {
    /// `DispatchTable` selector offset, canonical: the same integer the Dart
    /// compiler assigned the selector, so a recovered selector table can be
    /// joined onto it by equality.
    pub(super) selector_offset: i64,
    /// The object whose class id indexed the table.
    pub(super) receiver: Option<Argument>,
    /// General registers, then doubles, then slots, each in parameter order.
    pub(super) arguments: Vec<Argument>,
    /// Whether the call can pass nothing beyond `arguments`.
    pub(super) complete: bool,
}

/// Where a caller leaves one argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Argument {
    Register(&'static str),
    /// Byte offset from the Dart stack pointer, `x15`, at the call.
    Slot(i64),
}

/// `DispatchTable::kOriginElement` for ARM64 (`runtime/vm/dispatch_table.h`):
/// the element the dispatch table register points at, chosen as the largest
/// consecutive `sub` immediate so small selector offsets encode in one
/// instruction.
const DISPATCH_TABLE_ORIGIN_ELEMENT: i64 = 4096;

/// `DartCallingConvention::kCpuRegistersForArgs` for ARM64
/// (`runtime/vm/constants_arm64.h`). x0 is the return register and x4 is
/// `ARGS_DESC_REG`, so neither appears; further arguments go on the stack.
pub(super) const DART_ARGUMENT_REGISTERS: [&str; 6] = ["x1", "x2", "x3", "x5", "x6", "x7"];

/// `DartCallingConvention::kFpuRegistersForArgs`, for unboxed doubles.
pub(super) const DART_DOUBLE_ARGUMENT_REGISTERS: [&str; 6] = ["d0", "d1", "d2", "d3", "d4", "d5"];

/// The entry of the dispatch table a call goes through. An object is the number
/// `CallSetup::values` gives it, which copies of it share.
#[derive(Clone, Copy)]
struct TableTarget {
    /// The selector offset, relative to the origin element.
    offset: i64,
    receiver: Option<usize>,
    class_id: usize,
}

/// What an instruction contributes to dispatch-call recognition.
enum DispatchBinding {
    /// Materialised integer, possibly assembled from `movz`/`movk` halves.
    Constant(String, i64),
    /// Register holds the class id of the receiver.
    ClassId(String, usize),
    /// Register holds the index of an entry in the dispatch table.
    TableIndex(String, TableTarget),
    /// Register holds the callee loaded from that entry. Resolved eagerly, because
    /// the load usually overwrites the index register it reads.
    TableEntry(String, TableTarget),
}

/// Where arguments of the next call may already be, over every path to a point.
#[derive(Default, Clone)]
struct PassedSoFar {
    /// Argument registers holding something other than what the last call left there, and
    /// `x0` until something reads or replaces its result. Until it is read the result may
    /// be a double, which is in `d0` and can be an argument without being moved.
    held: BTreeSet<&'static str>,
    /// Slots of the outgoing area stored to since the last call.
    slots: BTreeSet<i64>,
}

impl PassedSoFar {
    fn merge(&mut self, other: &Self) -> bool {
        let known = self.held.len() + self.slots.len();
        self.held.extend(&other.held);
        self.slots.extend(&other.slots);
        self.held.len() + self.slots.len() != known
    }

    fn may_hold(&self, reg: &str) -> bool {
        self.held.contains(reg) || (reg == "d0" && self.held.contains("x0"))
    }
}

/// What a block has set up for its next call.
#[derive(Default)]
struct CallSetup {
    passed: PassedSoFar,
    constants: HashMap<String, i64>,
    class_id_of: HashMap<String, usize>,
    indices: HashMap<String, TableTarget>,
    entries: HashMap<String, TableTarget>,
    /// A number for the value in each register and slot, the same for a copy of it.
    values: HashMap<String, usize>,
    slot_values: BTreeMap<i64, usize>,
    next_value: usize,
    /// Registers written in this block and not read since. A call leaves nothing in
    /// them, so such a value is there for the call to take.
    unread: HashSet<String>,
}

/// Recognise dispatch-table calls, keyed by the `blr` address.
///
/// `FlowGraphCompiler::EmitDispatchTableCall` emits, for ARM64:
///
/// ```text
///   ldur wC, [recv, #-1]         ; object header, receiver is tag-adjusted
///   ubfx xC, xC, #0xc, #0x14     ; class id = header bits 12..31
///   add  x30, xC, #K             ; K = selector_offset - kOriginElement
///   ldr  x30, [x21, x30, lsl #3] ; x21 = DISPATCH_TABLE_REG
///   blr  x30
/// ```
///
/// `AddImmediate` materialises a negative or wide `K` as `sub`, or as
/// `movz`/`movk` into a scratch register followed by `add`, so all three
/// encodings are folded here. Anchoring on the scaled `[x21, ...]` load keeps
/// unrelated constant materialisation out.
///
/// The arguments follow from `ComputeCallingConvention`
/// (`runtime/vm/compiler/backend/dart_calling_conventions.cc`). The callee takes
/// either every argument on the stack or its receiver in `x1`, with the rest of its
/// fixed parameters in the registers after it. Only a register takes evidence: a slot
/// is stored to for nothing else.
///
/// `keeps_registers` tells, from the instructions before a call and its target, whether
/// the call leaves the registers as they were. An argument set before one still counts.
pub(super) fn dispatch_table_calls(
    ir: &FunctionIr,
    keeps_registers: impl Fn(&[LlirInstr], &str) -> bool,
) -> HashMap<u64, DispatchCall> {
    let mut found = HashMap::new();
    let uses_table = |ins: &LlirInstr| ins.src.contains("[x21, ");
    if !ir
        .blocks
        .iter()
        .any(|block| block.instrs.iter().any(uses_table))
    {
        return found;
    }
    let blocks: HashMap<usize, &BasicBlock> = ir.blocks.iter().map(|b| (b.id, b)).collect();
    let mut entered: HashMap<usize, PassedSoFar> = HashMap::new();
    if let Some(first) = ir.blocks.first() {
        let registers = DART_ARGUMENT_REGISTERS.iter();
        let held = registers
            .chain(&DART_DOUBLE_ARGUMENT_REGISTERS)
            .copied()
            .collect();
        entered.insert(
            first.id,
            PassedSoFar {
                held,
                ..PassedSoFar::default()
            },
        );
    }
    // Every block once, those no edge reaches included, and again when more reaches it.
    let mut pending: Vec<usize> = ir.blocks.iter().rev().map(|block| block.id).collect();
    while let Some(id) = pending.pop() {
        let Some(block) = blocks.get(&id) else {
            continue;
        };
        let mut setup = CallSetup {
            passed: entered.get(&id).cloned().unwrap_or_default(),
            ..CallSetup::default()
        };
        for (at, ins) in block.instrs.iter().enumerate() {
            if let Some(call) = setup.step(ins) {
                found.insert(ins.va, call);
            }
            if ins.op == IROp::Call {
                let kept = keeps_registers(&block.instrs[..at], &ins.target);
                setup.after_call(kept);
            }
        }
        for succ in &block.succs {
            if entered.entry(*succ).or_default().merge(&setup.passed) {
                pending.push(*succ);
            }
        }
    }
    found
}

impl CallSetup {
    /// Follow one instruction, and describe the call it makes through the table.
    fn step(&mut self, ins: &LlirInstr) -> Option<DispatchCall> {
        let (mnemonic, ops) = instruction_parts(ins);
        if ins.op == IROp::Call {
            let entry = canonical_reg(&ins.target).and_then(|target| self.entries.get(&target));
            return entry.and_then(|target| self.call(*target));
        }

        let binding = self.binding(&mnemonic, &ops);
        let copied = match (mnemonic.as_str(), ops.as_slice()) {
            ("mov", [_, from]) => canonical_reg(from).map(|from| self.value_in(from)),
            _ => None,
        };
        for reg in registers_read(&mnemonic, &ops) {
            self.unread.remove(&reg);
            if reg == "x0" {
                self.passed.held.remove("x0");
            }
        }
        if let Some(slot) = outgoing_slot(&mnemonic, &ops) {
            for (at, stored) in ops[..ops.len() - 1].iter().enumerate() {
                let value = match canonical_reg(stored) {
                    Some(reg) => self.value_in(reg),
                    None => self.new_value(),
                };
                let slot = slot + 8 * at as i64;
                self.slot_values.insert(slot, value);
                self.passed.slots.insert(slot);
            }
        }
        for reg in written_registers(&mnemonic, &ops) {
            self.constants.remove(&reg);
            self.class_id_of.remove(&reg);
            self.indices.remove(&reg);
            self.entries.remove(&reg);
            if reg == "x15" {
                self.slot_values.clear();
                self.passed.slots.clear();
            }
            let mut registers = DART_ARGUMENT_REGISTERS
                .iter()
                .chain(&DART_DOUBLE_ARGUMENT_REGISTERS);
            self.passed
                .held
                .extend(registers.find(|name| **name == reg));
            let value = copied.unwrap_or_else(|| self.new_value());
            self.values.insert(reg.clone(), value);
            if reg == "x0" && self.passed.held.remove("x0") {
                self.passed.held.insert("d0");
            }
            // Arguments are moved after the class id is loaded. A register reloaded from
            // the frame before that is one the register allocator restored.
            if self.class_id_of.is_empty() && reloads_from_frame(&mnemonic, &ops) {
                self.unread.remove(&reg);
            } else {
                self.unread.insert(reg);
            }
        }
        match binding {
            Some(DispatchBinding::Constant(reg, value)) => {
                self.constants.insert(reg, value);
            }
            Some(DispatchBinding::ClassId(reg, receiver)) => {
                self.class_id_of.insert(reg, receiver);
            }
            Some(DispatchBinding::TableIndex(reg, target)) => {
                self.indices.insert(reg, target);
            }
            Some(DispatchBinding::TableEntry(reg, target)) => {
                self.entries.insert(reg, target);
            }
            None => {}
        }
        None
    }

    fn after_call(&mut self, keeps_registers: bool) {
        let passed = std::mem::take(&mut self.passed);
        *self = Self::default();
        if keeps_registers {
            self.passed = passed;
        } else {
            self.passed.held.insert("x0");
        }
    }

    fn new_value(&mut self) -> usize {
        self.next_value += 1;
        self.next_value
    }

    fn value_in(&mut self, reg: String) -> usize {
        let unnamed = self.next_value + 1;
        let value = *self.values.entry(reg).or_insert(unnamed);
        self.next_value = self.next_value.max(value);
        value
    }

    /// Describe a call through the table. `None` when the offset is negative, which
    /// no selector has: a wide shifted `sub` can get there, and then the arithmetic was
    /// not a selector calculation.
    fn call(&self, target: TableTarget) -> Option<DispatchCall> {
        let receiver = target.receiver;
        let selector_offset = target.offset + DISPATCH_TABLE_ORIGIN_ELEMENT;
        if selector_offset < 0 {
            return None;
        }
        let slots = &self.passed.slots;
        let is_receiver = |value: Option<&usize>| receiver.is_some() && value == receiver.as_ref();
        // Without a slot there is nowhere else for it.
        let in_x1 = is_receiver(self.values.get("x1")) || (receiver.is_none() && slots.is_empty());
        let stored = |slot: &&i64| is_receiver(self.slot_values.get(slot));
        // The class id can come from another block, and then the receiver is not known by
        // its value. `EmitDispatchTableCall` loads `x4` right before the index when a
        // target is generic or has optional parameters. Without it nothing is above the
        // receiver, and a callee that takes it in `x1` gets slots only once the registers
        // have run out. With it the highest slot may hold type arguments.
        let receiver_slot = slots.iter().rev().find(stored).or_else(|| {
            let highest = slots.last()?;
            let not_in_x1 = self.values.get("x1").is_some_and(|value| {
                *value == target.class_id || self.slot_values.get(highest) == Some(value)
            });
            let on_stack = if self.unread.contains("x4") {
                not_in_x1 && slots.len() == 1
            } else {
                not_in_x1 || !self.registers_ran_out()
            };
            (!in_x1 && on_stack).then_some(highest)
        });

        let mut arguments = Vec::new();
        let mut complete = in_x1 || receiver_slot.is_some();
        if receiver_slot.is_none() {
            for registers in [
                &DART_ARGUMENT_REGISTERS[1..],
                &DART_DOUBLE_ARGUMENT_REGISTERS,
            ] {
                let set = registers
                    .iter()
                    .take_while(|reg| self.unread.contains(**reg));
                let set: Vec<_> = set.map(|reg| Argument::Register(reg)).collect();
                let next = registers.get(set.len());
                complete &= next.is_none_or(|reg| !self.passed.may_hold(reg));
                arguments.extend(set);
            }
        }
        let end = receiver_slot.copied().unwrap_or(i64::MAX);
        let mut filled = slots.range(..=end).enumerate();
        complete &= filled.all(|(at, slot)| *slot == 8 * at as i64);
        arguments.extend(slots.range(..end).rev().map(|slot| Argument::Slot(*slot)));
        Some(DispatchCall {
            selector_offset,
            receiver: receiver_slot
                .map(|slot| Argument::Slot(*slot))
                .or(in_x1.then_some(Argument::Register("x1"))),
            arguments,
            complete,
        })
    }

    /// Whether the call may pass an argument in every register of a kind. A register can
    /// also hold something older, so this takes one that the block set and did not read.
    fn registers_ran_out(&self) -> bool {
        let kinds = [
            &DART_ARGUMENT_REGISTERS[1..],
            &DART_DOUBLE_ARGUMENT_REGISTERS,
        ];
        kinds.iter().any(|registers| {
            registers.iter().all(|reg| self.passed.may_hold(reg))
                && registers.iter().any(|reg| self.unread.contains(*reg))
        })
    }

    fn binding(&mut self, mnemonic: &str, ops: &[String]) -> Option<DispatchBinding> {
        let dst = canonical_reg(ops.first()?)?;

        match mnemonic {
            "mov" | "movz" if ops.len() == 2 => match parse_int(&ops[1]) {
                Some(value) => Some(DispatchBinding::Constant(dst, value)),
                None => {
                    let receiver = *self.class_id_of.get(&canonical_reg(&ops[1])?)?;
                    Some(DispatchBinding::ClassId(dst, receiver))
                }
            },
            "movk" if ops.len() >= 2 => {
                let half = parse_int(&ops[1])?;
                let shift = ops
                    .get(2)
                    .and_then(|s| s.split('#').nth(1))
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .unwrap_or(0);
                // `movk` shifts are 0, 16, 32 or 48. The value is parsed from
                // disassembly text, so anything wider is a misparse and would panic
                // the shift in a debug build.
                let mask = 0xffffi64.checked_shl(shift)?;
                let kept = self.constants.get(&dst).copied().unwrap_or(0) & !mask;
                Some(DispatchBinding::Constant(
                    dst,
                    kept | half.checked_shl(shift)?,
                ))
            }
            // The dispatch table load is a scaled register-offset form, which no
            // other Dart idiom uses off x21.
            "ldr" if ops.len() == 2 => {
                let index = dispatch_table_index(&ops[1])?;
                // `AddImmediate` with a zero offset degenerates to a register move, in
                // which case the class id indexes the table directly and the selector
                // offset is the origin element itself.
                let target = match (self.indices.get(&index), self.class_id_of.get(&index)) {
                    (Some(target), _) => *target,
                    (None, Some(receiver)) => TableTarget {
                        offset: 0,
                        receiver: Some(*receiver),
                        class_id: self.value_in(index),
                    },
                    (None, None) => return None,
                };
                Some(DispatchBinding::TableEntry(dst, target))
            }
            // The object header sits one byte below the tagged receiver
            // (`kHeapObjectTag`), which is what proves the loaded word is a header.
            "ldur" if ops.len() == 2 => match parse_mem_operand(&ops[1])? {
                (base, -1) => Some(DispatchBinding::ClassId(dst, self.value_in(base))),
                _ => None,
            },
            // Class id is a bitfield of the header word. The position is derived
            // from the size tag's width (`ClassIdTag` in `runtime/vm/raw_object.h`)
            // and has moved between SDK versions, so it is deliberately not
            // asserted: provenance from the header load plus use as the dispatch
            // table index is what identifies the value. Hardcoding the position
            // would turn a layout change into silent zero recovery.
            "ubfx" | "ubfiz" | "lsr" if ops.len() >= 3 => {
                let receiver = *self.class_id_of.get(&canonical_reg(&ops[1])?)?;
                Some(DispatchBinding::ClassId(dst, receiver))
            }
            // Offsets that are a multiple of 4096 encode as a shifted immediate,
            // e.g. `sub x30, x0, #1, lsl #12`.
            "add" | "sub" if ops.len() == 3 || ops.len() == 4 => {
                let src = canonical_reg(&ops[1])?;
                let magnitude = parse_int(&ops[2])
                    .or_else(|| self.constants.get(&canonical_reg(&ops[2])?).copied())?;
                let shift = match ops.get(3) {
                    Some(op) => shift_amount(op)?,
                    None => 0,
                };
                let magnitude = magnitude.checked_shl(shift)?;
                let offset = if mnemonic == "sub" {
                    -magnitude
                } else {
                    magnitude
                };
                let target = TableTarget {
                    offset,
                    receiver: self.class_id_of.get(&src).copied(),
                    class_id: self.value_in(src),
                };
                Some(DispatchBinding::TableIndex(dst, target))
            }
            _ => None,
        }
    }
}

fn reloads_from_frame(mnemonic: &str, ops: &[String]) -> bool {
    let place = ops.last().and_then(|op| parse_mem_operand(op));
    mnemonic.starts_with("ld") && place.is_some_and(|(base, _)| base == "x29")
}

/// The slot of the outgoing argument area an instruction stores to, the first of a pair.
///
/// A store that moves `x15` pushes a value to pop later, which is no argument, and neither
/// is a pair of anything but whole slots. A single narrow store is: FFI calls pass a 32-bit
/// argument so.
pub(super) fn outgoing_slot(mnemonic: &str, ops: &[String]) -> Option<i64> {
    let place = ops.last()?;
    let fits = match pair_stride(&ops[0]) {
        4 => mnemonic != "stp",
        size => size == 8,
    };
    let stores = matches!(mnemonic, "str" | "stur" | "stp")
        && fits
        && index_writeback(ops).is_none()
        && parse_indexed_operand(place).is_none();
    let (base, offset) = parse_mem_operand(place).filter(|_| stores)?;
    (base == "x15" && offset >= 0).then_some(offset)
}

/// Left-shift amount of a shifted-immediate operand, e.g. `lsl #12`.
fn shift_amount(operand: &str) -> Option<u32> {
    let (kind, amount) = operand.trim().split_once('#')?;
    if !kind.trim().eq_ignore_ascii_case("lsl") {
        return None;
    }
    amount.trim().parse().ok()
}

/// Registers an instruction overwrites.
///
/// Anything not recognised as a pure read is treated as writing its first
/// operands. That is deliberately over-approximate: naming a register that was
/// not written drops a binding needlessly, which costs a `regN`, while missing one
/// lets a stale value read as a resolved fact.
pub(super) fn written_registers(mnemonic: &str, ops: &[String]) -> Vec<String> {
    // A pre- or post-indexed access writes the base register back, so the base is
    // a destination even for a store, which otherwise writes nothing. 2,346 and
    // 1,394 such instructions on the two samples have a base that is not one of
    // the pinned registers, so without this their binding survived a join that had
    // redefined it.
    let mut written: Vec<String> = index_writeback(ops)
        .map(|(base, _)| base)
        .into_iter()
        .collect();
    let reads_only = matches!(
        mnemonic,
        "cmp"
            | "cmn"
            | "tst"
            | "ccmp"
            | "fcmp"
            | "ret"
            | "b"
            | "br"
            | "str"
            | "stur"
            | "strb"
            | "sturb"
            | "strh"
            | "sturh"
            | "stp"
    ) || mnemonic.starts_with("b.")
        || matches!(mnemonic, "cbz" | "cbnz" | "tbz" | "tbnz");
    if reads_only {
        return written;
    }
    // Load-pair writes both destinations; everything else writes the first.
    let count = if mnemonic == "ldp" { 2 } else { 1 };
    written.extend(ops.iter().take(count).filter_map(|o| canonical_reg(o)));
    written
}

/// The mnemonic and operands of an instruction. A pool load carries its operands
/// alone, and a runtime check has none: the program reads nothing that one changes.
pub(super) fn instruction_parts(ins: &LlirInstr) -> (String, Vec<String>) {
    match ins.op {
        IROp::LoadPool => ("ldr".to_string(), split_operands(&ins.src)),
        IROp::RuntimeCheck => Default::default(),
        _ => split_instruction(&ins.src),
    }
}

/// Whether an instruction that is not a call reads `reg`.
pub(super) fn reads_register(mnemonic: &str, ops: &[String], reg: &str) -> bool {
    registers_read(mnemonic, ops).iter().any(|read| read == reg)
}

/// Registers an instruction that is not a call reads.
pub(super) fn registers_read(mnemonic: &str, ops: &[String]) -> Vec<String> {
    if mnemonic == "eor" && ops.len() == 3 && ops[1] == ops[2] {
        return Vec::new();
    }
    let written = written_registers(mnemonic, ops);
    let updates_first = mnemonic == "movk" || mnemonic.starts_with("bf");
    let writes_first = ops.first().and_then(|o| canonical_reg(o)).as_ref() == written.last();
    let destinations = match mnemonic {
        "ldp" => 2,
        _ if written.is_empty() || updates_first || !writes_first => 0,
        _ => 1,
    };
    ops.iter()
        .skip(destinations)
        .flat_map(|op| op.split(|c: char| !c.is_ascii_alphanumeric()))
        .filter_map(canonical_reg)
        .collect()
}

/// The register a function leaves its result in: `d0` for an unboxed double, `x0`
/// for the rest.
///
/// Nothing in the snapshot says which, but the compiler does not write a register
/// nothing reads, so a `d0` written and not read again before a `ret` is the result.
/// One such path decides for the function, unless another returns with `x0` written
/// last or with neither written. A read of `d0` or a call says nothing either way.
pub(super) fn result_register(ir: &FunctionIr) -> &'static str {
    let mut preds: HashMap<usize, Vec<&BasicBlock>> = HashMap::new();
    for block in &ir.blocks {
        for succ in &block.succs {
            preds.entry(*succ).or_default().push(block);
        }
    }
    let mut pending: Vec<(&BasicBlock, usize)> = Vec::new();
    for block in &ir.blocks {
        if let Some(at) = block.instrs.iter().position(|ins| ins.op == IROp::Return) {
            pending.push((block, at));
        }
    }
    let mut seen: HashSet<usize> = HashSet::new();
    let mut leaves_double = false;
    'paths: while let Some((block, end)) = pending.pop() {
        for ins in block.instrs[..end].iter().rev() {
            if ins.op == IROp::Call {
                continue 'paths;
            }
            let (mnemonic, ops) = instruction_parts(ins);
            let written = written_registers(&mnemonic, &ops);
            if written.iter().any(|reg| reg == "x0") {
                return "x0";
            }
            if written.iter().any(|reg| reg == "d0") {
                // A whole vector register is loaded only to restore a spilled one.
                leaves_double |= !(mnemonic.starts_with("ld") && ops[0].starts_with('q'));
                continue 'paths;
            }
            if reads_register(&mnemonic, &ops, "d0") {
                continue 'paths;
            }
        }
        if ir.blocks.first().is_some_and(|entry| entry.id == block.id) {
            return "x0";
        }
        for pred in preds.get(&block.id).into_iter().flatten() {
            if seen.insert(pred.id) {
                pending.push((pred, pred.instrs.len()));
            }
        }
    }
    if leaves_double {
        "d0"
    } else {
        "x0"
    }
}

/// The base register a pre- or post-indexed memory operand writes back, with the
/// displacement it adds when that displacement is an immediate.
///
/// Pre-indexed keeps the offset inside the brackets and marks the writeback with
/// `!`, as in `str x1, [x0, #8]!`. Post-indexed closes the brackets first and puts
/// the offset in the next operand, as in `ldr x1, [x0], #8`, so it is recognised
/// by a bracketed operand followed by an immediate one.
///
/// The base is reported whether or not the displacement is known. The write
/// happens either way, so `written_registers` must see it; a caller that also
/// wants the new value can only have it when the displacement is an immediate.
pub(super) fn index_writeback(ops: &[String]) -> Option<(String, Option<i64>)> {
    for (i, op) in ops.iter().enumerate() {
        let token = op.trim();
        let (inner, displacement) = match token.strip_suffix("]!") {
            Some(pre) => {
                let inner = pre.strip_prefix('[')?;
                let offset = inner.split(',').nth(1);
                (inner, offset.and_then(parse_int))
            }
            None => {
                let closed = token.strip_prefix('[').and_then(|t| t.strip_suffix(']'));
                let offset = ops
                    .get(i + 1)
                    .filter(|next| next.trim_start().starts_with('#'));
                match (closed, offset) {
                    (Some(base), Some(offset)) => (base, parse_int(offset)),
                    _ => continue,
                }
            }
        };
        return Some((
            canonical_reg(inner.split(',').next()?.trim())?,
            displacement,
        ));
    }
    None
}

/// Index register of a scaled load off `DISPATCH_TABLE_REG`, e.g.
/// `[x21, x30, lsl #3]`.
fn dispatch_table_index(operand: &str) -> Option<String> {
    let inside = operand.trim().strip_prefix('[')?.strip_suffix(']')?;
    let mut parts = inside.split(',').map(str::trim);
    if canonical_reg(parts.next()?)? != "x21" {
        return None;
    }
    let index = canonical_reg(parts.next()?)?;
    // Word-scaled: entries are machine words.
    if !parts.next()?.replace(' ', "").eq_ignore_ascii_case("lsl#3") {
        return None;
    }
    Some(index)
}

/// Stable synthetic name for a selector, identical at every call site of the
/// same method across the binary.
pub(super) fn dispatch_selector_name(selector_offset: i64) -> String {
    format!("sel{selector_offset}")
}
