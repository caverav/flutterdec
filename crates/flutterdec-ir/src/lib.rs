use flutterdec_disasm_arm64::parallel::{default_workers, parallel_map};
use flutterdec_disasm_arm64::{AsmInstruction, FunctionDisassembly};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub enum IROp {
    Call,
    Branch,
    Jump,
    Return,
    /// `brk`, which the compiler puts where control must not arrive, such as after
    /// a call that never returns. Nothing runs past it.
    Trap,
    LoadPool,
    /// Dart AOT runtime bookkeeping the source program never expressed:
    /// recognised instruction groups that carry no user-level semantics and
    /// must not contribute control-flow edges.
    RuntimeCheck,
    Other,
}

/// Dart AOT ARM64 emits a stack-overflow check as a fixed three-instruction
/// group before the body of any function that can recurse or loop:
///
/// ```text
///   ldr x16, [x26, #stack_limit]   ; TMP = THR->stack_limit_
///   cmp x15, x16                   ; Dart SP vs limit
///   b.ls <slow>                    ; call StackOverflowStub, then jump back
/// ```
///
/// The taken edge is a runtime guard, not program control flow, and its slow
/// path re-enters the body. Left in the CFG it manufactures a spurious
/// conditional, a spurious call and a spurious back edge in every affected
/// function. Returns the indices of the three instructions when the group
/// starts at `cmp`.
fn stack_overflow_check_at(instrs: &[AsmInstruction], cmp_idx: usize) -> Option<[usize; 3]> {
    let cmp = instrs.get(cmp_idx)?;
    if cmp.mnemonic != "cmp" {
        return None;
    }
    // Dart SP (R15) compared against a scratch register.
    let tmp = cmp.op_str.strip_prefix("x15, ")?.trim();
    if !matches!(tmp, "x16" | "x17") {
        return None;
    }
    let ldr = instrs.get(cmp_idx.checked_sub(1)?)?;
    if ldr.mnemonic != "ldr" {
        return None;
    }
    // THR (R26) field load into that same scratch register.
    let rest = ldr.op_str.strip_prefix(tmp)?.strip_prefix(", [x26,")?;
    if !rest.trim_end().ends_with(']') {
        return None;
    }
    let br = instrs.get(cmp_idx + 1)?;
    // Unsigned lower-or-same: SP has crossed the limit.
    if br.mnemonic != "b.ls" {
        return None;
    }
    Some([cmp_idx - 1, cmp_idx, cmp_idx + 1])
}

/// How many instructions the class check at the start of a function takes, or 0.
///
/// `Assembler::MonomorphicCheckedEntryAOT` emits it for a function that a
/// switchable call can reach:
///
/// ```text
///   miss: ldr  x16, [x26, #switchable_call_miss_entry]
///         br   x16
///         ldur x16, [x0, #-1]     ; class of the receiver
///         ubfx x16, x16, #12, #20
///         cmp  w5, w16, lsl #1    ; class the call site cached
///         b.ne miss
/// ```
///
/// Such a call enters at the third instruction and any other after the last one,
/// so no path leads from the first instruction to the body.
fn monomorphic_check_len(instrs: &[AsmInstruction]) -> usize {
    let [load, jump, ..] = instrs else {
        return 0;
    };
    let loads_target = load.mnemonic == "ldr"
        && load
            .op_str
            .strip_prefix(jump.op_str.as_str())
            .is_some_and(|rest| rest.starts_with(", [x26,"));
    if jump.mnemonic != "br" || !loads_target {
        return 0;
    }
    instrs
        .iter()
        .take(6)
        .position(|ins| ins.mnemonic == "b.ne" && parse_target_hex(&ins.op_str) == Some(load.va))
        .map_or(0, |branch| branch + 1)
}

/// The write barrier whose mask test is at `tst_idx`, up to where the program goes on.
///
/// `Assembler::StoreBarrier` and `ArrayStoreBarrier` put it after a store of a
/// reference, for the garbage collector:
///
/// ```text
///   tbz   w0, #0, done        ; a Smi needs none. Absent if the value cannot be one
///   ldurb w16, [x1, #-1]      ; header of the object
///   ldurb w17, [x0, #-1]      ; header of the value
///   and   x16, x17, x16, lsr #2
///   tst   x16, x28, lsr #32   ; the upper half of HEAP_BITS is the barrier mask
///   b.eq  done
///   bl    <barrier stub>      ; or through a Thread slot, or between spills
/// done:
/// ```
///
/// The stub changes no register that the code after it reads.
fn write_barrier_at(instrs: &[AsmInstruction], tst_idx: usize) -> Option<Range<usize>> {
    let start = tst_idx.checked_sub(3)?;
    let [object_tags, value_tags, combine, test, skip, guarded @ ..] = instrs.get(start..)? else {
        return None;
    };
    let shape = [object_tags, value_tags, combine, test, skip].map(|ins| ins.mnemonic.as_str());
    let object = object_tags.op_str.strip_prefix("w16, [x")?;
    let value = value_tags.op_str.strip_prefix("w17, [x")?;
    let value = value.strip_suffix(", #-1]")?;
    if shape != ["ldurb", "ldurb", "and", "tst", "b.eq"]
        || !object.ends_with(", #-1]")
        || combine.op_str != "x16, x17, x16, lsr #2"
        || test.op_str != "x16, x28, lsr #32"
    {
        return None;
    }
    let done = parse_target_hex(&skip.op_str)?;
    let len = guarded.iter().position(|ins| ins.va == done)?;
    if !only_calls_a_stub(&guarded[..len]) {
        return None;
    }
    let smi_test = start.checked_sub(1).filter(|at| {
        let ins = &instrs[*at];
        ins.mnemonic == "tbz"
            && ins.op_str.starts_with(&format!("w{value}, #0, "))
            && parse_target_hex(&ins.op_str) == Some(done)
    });
    Some(smi_test.unwrap_or(start)..start + shape.len() + len)
}

/// Whether the instructions are one call, direct or through a `Thread` slot, between
/// pushes and the pops that undo them, and the copies that set up a pushed register.
fn only_calls_a_stub(mut instrs: &[AsmInstruction]) -> bool {
    let mut pushed = Vec::new();
    while let [push, inner @ .., pop] = instrs {
        let op_str = push.op_str.strip_suffix("]!");
        let Some((registers, size)) = op_str.and_then(|op| op.split_once(", [x15, #-")) else {
            break;
        };
        let undoes = [("str", "ldr"), ("stp", "ldp")]
            .contains(&(push.mnemonic.as_str(), pop.mnemonic.as_str()));
        if !undoes || pop.op_str != format!("{registers}, [x15], #{size}") {
            return false;
        }
        pushed.extend(registers.split(", "));
        instrs = inner;
    }
    while let [copy, rest @ ..] = instrs {
        let into = copy.op_str.split(", ").next().unwrap_or_default();
        if copy.mnemonic != "mov" || !pushed.contains(&into) {
            break;
        }
        instrs = rest;
    }
    match instrs {
        [call] => call.mnemonic == "bl",
        [load, call] => {
            load.mnemonic == "ldr"
                && load.op_str.starts_with("x30, [x26, #")
                && call.mnemonic == "blr"
                && call.op_str == "x30"
        }
        _ => false,
    }
}

fn is_call(mnemonic: &str) -> bool {
    matches!(mnemonic, "bl" | "blr")
}

#[derive(Debug, Clone, Serialize)]
pub struct LlirInstr {
    pub va: u64,
    pub op: IROp,
    pub src: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BasicBlock {
    pub id: usize,
    pub start_va: u64,
    pub instrs: Vec<LlirInstr>,
    pub succs: Vec<usize>,
    pub preds: Vec<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionIr {
    pub function_id: u64,
    pub name: String,
    pub entry_va: u64,
    pub blocks: Vec<BasicBlock>,
}

fn parse_target_hex(s: &str) -> Option<u64> {
    let mut last = None;
    for token in s.split(|c: char| c.is_whitespace() || c == ',') {
        let t = token.trim().trim_start_matches('#');
        if let Some(hex) = t.strip_prefix("0x") {
            if let Ok(v) = u64::from_str_radix(hex, 16) {
                last = Some(v);
                continue;
            }
        }
        if t.chars().all(|c| c.is_ascii_hexdigit()) && t.len() > 6 {
            if let Ok(v) = u64::from_str_radix(t, 16) {
                last = Some(v);
            }
        }
    }
    last
}

fn llir_from_disasm(d: &FunctionDisassembly) -> Vec<LlirInstr> {
    let mut runtime_check = vec![None; d.instructions.len()];
    runtime_check[..monomorphic_check_len(&d.instructions)].fill(Some("monomorphic entry check"));
    for idx in 0..d.instructions.len() {
        if let Some(group) = stack_overflow_check_at(&d.instructions, idx) {
            for i in group {
                runtime_check[i] = Some("stack-overflow check");
            }
        }
        if let Some(group) = write_barrier_at(&d.instructions, idx) {
            runtime_check[group].fill(Some("write barrier"));
        }
    }

    d.instructions
        .iter()
        .enumerate()
        .map(|(idx, ins)| {
            let mut op = IROp::Other;
            let mut src = if ins.op_str.is_empty() {
                ins.mnemonic.clone()
            } else {
                format!("{} {}", ins.mnemonic, ins.op_str)
            };
            let mut target = String::new();

            if let Some(check) = runtime_check[idx] {
                return LlirInstr {
                    va: ins.va,
                    op: IROp::RuntimeCheck,
                    src: format!("{src} /* dart {check} */"),
                    // Retained so the slow path it branches to can be
                    // identified and dropped without a blanket reachability
                    // prune, which would also delete code the adapter merged in
                    // from neighbouring functions. A call has no such path.
                    target: if is_call(&ins.mnemonic) {
                        String::new()
                    } else {
                        ins.op_str.clone()
                    },
                };
            }

            match ins.mnemonic.as_str() {
                m if is_call(m) => {
                    op = IROp::Call;
                    target = ins.op_str.clone();
                }
                "b.cond" => {
                    op = IROp::Branch;
                    target = ins.op_str.clone();
                }
                m if m.starts_with("b.") => {
                    op = IROp::Branch;
                    target = ins.op_str.clone();
                }
                "cbz" | "cbnz" | "tbz" | "tbnz" => {
                    op = IROp::Branch;
                    target = ins.op_str.clone();
                }
                // `br xN` transfers control for good, like `b`: the block ends
                // here and nothing falls through. Its target is a register, so
                // it resolves to no block, even when it is a switch table whose
                // cases are blocks of this function.
                "b" | "br" => {
                    op = IROp::Jump;
                    target = ins.op_str.clone();
                }
                "ret" => {
                    op = IROp::Return;
                }
                "brk" => {
                    op = IROp::Trap;
                }
                "ldr"
                    if ins.annotation.starts_with("pool[")
                        || ins.annotation.starts_with("poolOff[") =>
                {
                    op = IROp::LoadPool;
                    src = ins.op_str.clone();
                    target = ins.annotation.clone();
                }
                _ => {}
            }

            LlirInstr {
                va: ins.va,
                op,
                src,
                target,
            }
        })
        .collect()
}

pub fn build_function_ir(d: &FunctionDisassembly) -> FunctionIr {
    let llir = llir_from_disasm(d);
    let mut leaders = BTreeSet::new();

    if let Some(first) = llir.first() {
        leaders.insert(first.va);
    }

    for (idx, ins) in llir.iter().enumerate() {
        // Code after any terminator starts a new block. Without this, a
        // trailing runtime-check slow path is absorbed into the returning
        // block and its jump back becomes that block's terminator,
        // resurrecting the edge the check elision removed.
        match ins.op {
            IROp::Branch | IROp::Jump => {
                if let Some(t) = parse_target_hex(&ins.target) {
                    leaders.insert(t);
                }
                if let Some(next) = llir.get(idx + 1) {
                    leaders.insert(next.va);
                }
            }
            IROp::Return | IROp::Trap => {
                if let Some(next) = llir.get(idx + 1) {
                    leaders.insert(next.va);
                }
            }
            _ => {}
        }
    }

    let leader_vec: Vec<u64> = leaders.into_iter().collect();
    let mut instrs_by_leader: Vec<Vec<LlirInstr>> = vec![Vec::new(); leader_vec.len()];
    for ins in llir {
        let leaders_up_to_here = leader_vec.partition_point(|start| *start <= ins.va);
        if let Some(index) = leaders_up_to_here.checked_sub(1) {
            instrs_by_leader[index].push(ins);
        }
    }

    let mut blocks = Vec::new();
    for (start, instrs) in leader_vec.iter().zip(instrs_by_leader) {
        if !instrs.is_empty() {
            blocks.push(BasicBlock {
                id: blocks.len(),
                start_va: *start,
                instrs,
                succs: Vec::new(),
                preds: Vec::new(),
            });
        }
    }

    let mut start_to_id = BTreeMap::new();
    for b in &blocks {
        start_to_id.insert(b.start_va, b.id);
    }

    for i in 0..blocks.len() {
        let mut succs = Vec::new();
        let last = blocks[i].instrs.last().cloned();

        if let Some(last) = last {
            match last.op {
                IROp::Branch => {
                    if let Some(t) = parse_target_hex(&last.target) {
                        if let Some(id) = start_to_id.get(&t) {
                            succs.push(*id);
                        }
                    }
                    if i + 1 < blocks.len() {
                        succs.push(blocks[i + 1].id);
                    }
                }
                IROp::Jump => {
                    if let Some(t) = parse_target_hex(&last.target) {
                        if let Some(id) = start_to_id.get(&t) {
                            succs.push(*id);
                        }
                    }
                }
                IROp::Return | IROp::Trap => {}
                _ => {
                    if i + 1 < blocks.len() {
                        succs.push(blocks[i + 1].id);
                    }
                }
            }
        }

        succs.sort_unstable();
        succs.dedup();
        blocks[i].succs = succs;
    }

    // Drop only what the runtime-check elision stranded: the guard's slow path,
    // which calls a stub and jumps back into the body. Left in place its jump
    // registers as a predecessor of a body block, fabricating a join and a back
    // edge, so the elision has no effect until it is removed.
    //
    // Deliberately not a blanket reachability prune. Blocks unreachable for
    // other reasons are code the adapter merged in from neighbouring functions
    // (broken function-boundary recovery); deleting those would silently lose
    // real program text. They are reported instead.
    let reach = |blocks: &[BasicBlock], extra: bool| {
        let mut seen = vec![false; blocks.len()];
        let mut stack = Vec::new();
        if !blocks.is_empty() {
            seen[0] = true;
            stack.push(0usize);
        }
        while let Some(i) = stack.pop() {
            let mut targets = blocks[i].succs.clone();
            if extra {
                // The guard edge as it was before elision.
                for ins in &blocks[i].instrs {
                    if ins.op == IROp::RuntimeCheck {
                        if let Some(t) = parse_target_hex(&ins.target) {
                            if let Some(id) = start_to_id.get(&t) {
                                targets.push(*id);
                            }
                        }
                    }
                }
            }
            for s in targets {
                if let Some(next) = blocks.iter().position(|b| b.id == s) {
                    if !seen[next] {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        seen
    };
    let with_guard = reach(&blocks, true);
    let without_guard = reach(&blocks, false);

    let mut remap = BTreeMap::new();
    let mut kept = Vec::with_capacity(blocks.len());
    for (i, b) in blocks.into_iter().enumerate() {
        if with_guard[i] && !without_guard[i] {
            continue;
        }
        remap.insert(b.id, kept.len());
        kept.push(b);
    }
    let mut blocks = kept;
    for (i, b) in blocks.iter_mut().enumerate() {
        b.id = i;
        b.succs = b
            .succs
            .iter()
            .filter_map(|s| remap.get(s).copied())
            .collect();
    }

    for i in 0..blocks.len() {
        let succs = blocks[i].succs.clone();
        let pred_id = blocks[i].id;
        for s in succs {
            if let Some(target) = blocks.iter_mut().find(|b| b.id == s) {
                target.preds.push(pred_id);
            }
        }
    }

    for b in &mut blocks {
        b.preds.sort_unstable();
        b.preds.dedup();
    }

    FunctionIr {
        function_id: d.function_id,
        name: d.display_name(),
        entry_va: d.entry_va,
        blocks,
    }
}

pub fn build_program_ir(disasm: &[FunctionDisassembly]) -> Vec<FunctionIr> {
    parallel_map(
        disasm,
        default_workers(),
        || (),
        |_, d| build_function_ir(d),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use flutterdec_disasm_arm64::AsmInstruction;

    fn ins(va: u64, mnemonic: &str, op_str: &str) -> AsmInstruction {
        AsmInstruction {
            va,
            word: 0,
            mnemonic: mnemonic.to_string(),
            op_str: op_str.to_string(),
            annotation: String::new(),
        }
    }

    /// The Dart stack-overflow guard must not reach the CFG: its taken edge is
    /// runtime bookkeeping, and its slow path jumps back into the body, so an
    /// edge for it fabricates a conditional, a call and a back edge.
    #[test]
    fn elides_the_dart_stack_overflow_check_and_its_slow_path() {
        let d = FunctionDisassembly {
            function_id: 7,
            function_name: Some("guarded".to_string()),
            owner_class: None,
            entry_va: 0x1000,
            size: 24,
            instructions: vec![
                ins(0x1000, "ldr", "x16, [x26, #0x38]"),
                ins(0x1004, "cmp", "x15, x16"),
                ins(0x1008, "b.ls", "#0x1014"),
                ins(0x100c, "mov", "x0, x1"),
                ins(0x1010, "ret", ""),
                // Slow path: call the stub, then re-enter the body.
                ins(0x1014, "bl", "#0x9000"),
                ins(0x1018, "b", "#0x100c"),
            ],
        };

        let ir = build_function_ir(&d);

        let ops: Vec<&IROp> = ir
            .blocks
            .iter()
            .flat_map(|b| b.instrs.iter().map(|i| &i.op))
            .collect();
        assert_eq!(
            ops.iter().filter(|op| ***op == IROp::RuntimeCheck).count(),
            3,
            "the whole three-instruction group is the guard"
        );
        assert!(
            !ops.contains(&&IROp::Call),
            "the stub call is on the elided slow path: {ops:?}"
        );
        assert!(
            ir.blocks.iter().all(|b| b.succs.len() <= 1),
            "no block should branch two ways: {:?}",
            ir.blocks.iter().map(|b| &b.succs).collect::<Vec<_>>()
        );
        assert!(
            ir.blocks.iter().all(|b| b.preds.len() <= 1),
            "the slow path's jump back must not survive as a predecessor: {:?}",
            ir.blocks.iter().map(|b| &b.preds).collect::<Vec<_>>()
        );
    }

    /// `Thread::stack_limit_offset` moves between SDK releases: 0x38 through Dart
    /// 3.5, 0x48 by 3.12, both observed in real binaries. The scratch register is
    /// TMP or TMP2. Recognition keys on the shape, so none of that matters, and
    /// this pins it: an offset-keyed matcher would silently recover nothing after
    /// a version bump.
    #[test]
    fn recognises_the_guard_across_sdk_offsets_and_scratch_registers() {
        for scratch in ["x16", "x17"] {
            for offset in ["0x38", "0x48", "0x60"] {
                let d = FunctionDisassembly {
                    function_id: 9,
                    function_name: Some("guarded".to_string()),
                    owner_class: None,
                    entry_va: 0x1000,
                    size: 20,
                    instructions: vec![
                        ins(0x1000, "ldr", &format!("{scratch}, [x26, #{offset}]")),
                        ins(0x1004, "cmp", &format!("x15, {scratch}")),
                        ins(0x1008, "b.ls", "#0x1014"),
                        ins(0x100c, "mov", "x0, x1"),
                        ins(0x1010, "ret", ""),
                        ins(0x1014, "bl", "#0x9000"),
                        ins(0x1018, "b", "#0x100c"),
                    ],
                };
                let ir = build_function_ir(&d);
                let ops: Vec<&IROp> = ir
                    .blocks
                    .iter()
                    .flat_map(|b| b.instrs.iter().map(|i| &i.op))
                    .collect();
                assert_eq!(
                    ops.iter().filter(|op| ***op == IROp::RuntimeCheck).count(),
                    3,
                    "guard with {scratch} and offset {offset} should be recognised"
                );
                assert!(
                    !ops.contains(&&IROp::Call),
                    "slow path should be elided for {scratch} at {offset}"
                );
            }
        }
    }

    /// A compare of the Dart stack pointer against something that is not a THR
    /// field is not the guard.
    #[test]
    fn does_not_treat_an_unrelated_stack_compare_as_the_guard() {
        let d = FunctionDisassembly {
            function_id: 10,
            function_name: Some("notGuarded".to_string()),
            owner_class: None,
            entry_va: 0x1000,
            size: 12,
            instructions: vec![
                // Loaded from the object pool, not from THR.
                ins(0x1000, "ldr", "x16, [x27, #0x38]"),
                ins(0x1004, "cmp", "x15, x16"),
                ins(0x1008, "b.ls", "#0x1010"),
                ins(0x100c, "ret", ""),
                ins(0x1010, "ret", ""),
            ],
        };
        let ir = build_function_ir(&d);
        assert!(
            !ir.blocks
                .iter()
                .any(|b| b.instrs.iter().any(|i| i.op == IROp::RuntimeCheck)),
            "only a THR field load is the guard"
        );
    }

    /// A register jump is a terminator even though its target cannot be read
    /// from the instruction. Treated as an ordinary instruction it falls
    /// through, which glues the next block onto code the machine cannot reach
    /// that way.
    #[test]
    fn a_register_jump_ends_its_block_without_a_fallthrough() {
        let d = FunctionDisassembly {
            function_id: 11,
            function_name: Some("tail".to_string()),
            owner_class: None,
            entry_va: 0x3000,
            size: 12,
            instructions: vec![
                ins(0x3000, "ldr", "x16, [x26, #0x278]"),
                ins(0x3004, "br", "x16"),
                ins(0x3008, "ret", ""),
            ],
        };

        let ir = build_function_ir(&d);
        assert_eq!(ir.blocks.len(), 2, "br x16 did not end its block");
        let jump = ir.blocks[0].instrs.last().expect("the jump");
        assert_eq!(jump.op, IROp::Jump);
        assert_eq!(jump.target, "x16");
        assert!(
            ir.blocks[0].succs.is_empty(),
            "br x16 invented a fall-through edge: {:?}",
            ir.blocks[0].succs
        );
        assert!(
            ir.blocks[1].preds.is_empty(),
            "the code after br x16 was entered from it: {:?}",
            ir.blocks[1].preds
        );
    }

    /// LocalSend 1.17.0, 0x941d4c `ASN1OctetString.dyn:get:elements`. Read as
    /// program flow, the check ends the function at its second instruction.
    #[test]
    fn a_monomorphic_entry_check_does_not_hide_the_body() {
        let instructions = vec![
            ins(0x5000, "ldr", "x16, [x26, #0x250]"),
            ins(0x5004, "br", "x16"),
            ins(0x5008, "ldur", "x16, [x0, #-1]"),
            ins(0x500c, "ubfx", "x16, x16, #0xc, #0x14"),
            ins(0x5010, "cmp", "w5, w16, lsl #1"),
            ins(0x5014, "b.ne", "#0x5000"),
            ins(0x5018, "ldr", "x1, [x15]"),
            ins(0x501c, "ldur", "w0, [x1, #0x23]"),
            ins(0x5020, "ret", ""),
        ];
        let ops = |instructions: Vec<AsmInstruction>| {
            let d = FunctionDisassembly {
                function_id: 13,
                function_name: Some("checked".to_string()),
                owner_class: None,
                entry_va: 0x5000,
                size: 4 * instructions.len() as u64,
                instructions,
            };
            let ir = build_function_ir(&d);
            let entry = ir.blocks.first().expect("the entry block");
            entry
                .instrs
                .iter()
                .map(|ins| ins.op.clone())
                .collect::<Vec<_>>()
        };

        let mut whole = vec![IROp::RuntimeCheck; 6];
        whole.extend([IROp::Other, IROp::Other, IROp::Return]);
        assert_eq!(ops(instructions.clone()), whole);

        let mut no_miss_branch = instructions;
        no_miss_branch[5] = ins(0x5014, "b.ne", "#0x5020");
        assert_eq!(ops(no_miss_branch), [IROp::Other, IROp::Jump]);
    }

    /// Every form LocalSend 1.17.0 has, with and without the Smi test, and groups that
    /// are not the barrier.
    #[test]
    fn a_write_barrier_is_left_out() {
        let group = [
            ("tbz", "w0, #0, #0x2000"),
            ("ldurb", "w16, [x1, #-1]"),
            ("ldurb", "w17, [x0, #-1]"),
            ("and", "x16, x17, x16, lsr #2"),
            ("tst", "x16, x28, lsr #32"),
            ("b.eq", "#0x2000"),
        ];
        let ops = |group: &[(&str, &str)], guarded: &[(&str, &str)]| {
            let body = [&[("stur", "w0, [x1, #7]")], group, guarded, &[("ret", "")]].concat();
            let entry_va = 0x2004 - 4 * body.len() as u64;
            let instructions = (entry_va..)
                .step_by(4)
                .zip(&body)
                .map(|(va, (mnemonic, op_str))| ins(va, mnemonic, op_str))
                .collect();
            let ir = build_function_ir(&FunctionDisassembly {
                function_id: 14,
                function_name: Some("stores".to_string()),
                owner_class: None,
                entry_va,
                size: 4 * body.len() as u64,
                instructions,
            });
            let ops = ir.blocks.iter().flat_map(|block| &block.instrs);
            ops.map(|ins| ins.op.clone()).collect::<Vec<_>>()
        };

        let stub = ("bl", "#0xd50264");
        let (spill, reload) = (("str", "x30, [x15, #-8]!"), ("ldr", "x30, [x15], #8"));
        let (push, pop) = (
            ("stp", "x0, x2, [x15, #-0x10]!"),
            ("ldp", "x0, x2, [x15], #0x10"),
        );
        let (object, value) = (("mov", "x2, x0"), ("mov", "x0, x22"));
        let (load, call) = (("ldr", "x30, [x26, #0x620]"), ("blr", "x30"));
        for guarded in [
            &[stub][..],
            &[spill, stub, reload],
            &[load, call],
            &[push, object, value, load, call, pop],
            &[spill, push, object, value, load, call, pop, reload],
        ] {
            for group in [&group[..], &group[1..]] {
                let mut left = vec![IROp::RuntimeCheck; group.len() + guarded.len()];
                left.insert(0, IROp::Other);
                left.push(IROp::Return);
                assert_eq!(ops(group, guarded), left, "{guarded:?}");
            }
        }

        for (at, op_str) in [
            (1, "w16, [x1, #7]"),
            (2, "w17, [x0, #7]"),
            (3, "x16, x17, x16, lsr #1"),
            (4, "x16, #1"),
            (4, "x17, x28, lsr #32"),
            (5, "#0x3000"),
        ] {
            let mut other = group;
            other[at].1 = op_str;
            let kept = ops(&other, &[stub]);
            assert!(!kept.contains(&IROp::RuntimeCheck), "{op_str}");
        }
        let store = ("stur", "w2, [x3, #7]");
        for guarded in [
            &[spill, reload][..],
            &[stub, stub],
            &[stub, store],
            &[spill, stub, pop],
            &[spill, stub],
            &[value, stub],
            &[("ldr", "x30, [x1, #7]"), call],
        ] {
            let kept = ops(&group, guarded);
            assert!(!kept.contains(&IROp::RuntimeCheck), "{guarded:?}");
        }
        for other_test in ["w0, #1, #0x2000", "w2, #0, #0x2000", "w0, #0, #0x3000"] {
            let mut other = group;
            other[0].1 = other_test;
            let left = ops(&other, &[stub]);
            assert_eq!(left[1], IROp::Branch, "{other_test}");
            assert_eq!(left[2..8], vec![IROp::RuntimeCheck; 6], "{other_test}");
        }
    }

    /// Nothing runs past a `brk`. Treated as an ordinary instruction it falls
    /// through, and a path that ends in a call that never returns joins the code
    /// after it.
    #[test]
    fn a_trap_ends_its_block_without_a_fallthrough() {
        let d = FunctionDisassembly {
            function_id: 12,
            function_name: Some("throws".to_string()),
            owner_class: None,
            entry_va: 0x4000,
            size: 20,
            instructions: vec![
                ins(0x4000, "cbz", "x0, #0x4010"),
                ins(0x4004, "bl", "#0x9000"),
                ins(0x4008, "brk", "#0"),
                // No branch names this address: only the `brk` starts a block here.
                ins(0x400c, "mov", "x0, x1"),
                ins(0x4010, "ret", ""),
            ],
        };

        let ir = build_function_ir(&d);
        assert_eq!(ir.blocks.len(), 4);
        assert_eq!(ir.blocks[1].instrs[1].op, IROp::Trap);
        assert!(ir.blocks[1].succs.is_empty(), "{:?}", ir.blocks[1].succs);
        assert!(ir.blocks[2].preds.is_empty(), "{:?}", ir.blocks[2].preds);
    }

    /// A `ret` ends a basic block. Without that, a trailing slow path is glued
    /// onto the returning block and its jump becomes that block's terminator.
    #[test]
    fn code_after_a_return_starts_a_new_block() {
        let d = FunctionDisassembly {
            function_id: 8,
            function_name: Some("two_exits".to_string()),
            owner_class: None,
            entry_va: 0x2000,
            size: 12,
            instructions: vec![
                ins(0x2000, "ret", ""),
                ins(0x2004, "mov", "x0, x1"),
                ins(0x2008, "ret", ""),
            ],
        };

        let ir = build_function_ir(&d);
        assert_eq!(ir.blocks.len(), 2);
        assert_eq!(ir.blocks[0].instrs.len(), 1);
    }

    #[test]
    fn builds_cfg_with_branch_and_fallthrough() {
        let d = FunctionDisassembly {
            function_id: 1,
            function_name: Some("f".to_string()),
            owner_class: None,
            entry_va: 0x1000,
            size: 16,
            instructions: vec![
                AsmInstruction {
                    va: 0x1000,
                    word: 0,
                    mnemonic: "b.cond".to_string(),
                    op_str: "#0x1008".to_string(),
                    annotation: "branch".to_string(),
                },
                AsmInstruction {
                    va: 0x1004,
                    word: 0,
                    mnemonic: "ret".to_string(),
                    op_str: String::new(),
                    annotation: "return".to_string(),
                },
                AsmInstruction {
                    va: 0x1008,
                    word: 0,
                    mnemonic: "ret".to_string(),
                    op_str: String::new(),
                    annotation: "return".to_string(),
                },
            ],
        };

        let ir = build_function_ir(&d);
        assert_eq!(ir.blocks.len(), 3);
        assert_eq!(ir.blocks[0].succs, vec![1, 2]);
    }

    #[test]
    fn parses_tbnz_target_from_last_operand_token() {
        let d = FunctionDisassembly {
            function_id: 2,
            function_name: Some("g".to_string()),
            owner_class: None,
            entry_va: 0x2000,
            size: 16,
            instructions: vec![
                AsmInstruction {
                    va: 0x2000,
                    word: 0,
                    mnemonic: "tbnz".to_string(),
                    op_str: "x0, #0x3f, #0x2008".to_string(),
                    annotation: "branch".to_string(),
                },
                AsmInstruction {
                    va: 0x2004,
                    word: 0,
                    mnemonic: "ret".to_string(),
                    op_str: String::new(),
                    annotation: "return".to_string(),
                },
                AsmInstruction {
                    va: 0x2008,
                    word: 0,
                    mnemonic: "ret".to_string(),
                    op_str: String::new(),
                    annotation: "return".to_string(),
                },
            ],
        };

        let ir = build_function_ir(&d);
        assert_eq!(ir.blocks.len(), 3);
        assert_eq!(ir.blocks[0].succs, vec![1, 2]);
    }
}
