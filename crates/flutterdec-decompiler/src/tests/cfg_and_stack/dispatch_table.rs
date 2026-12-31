fn other(va: u64, src: &str) -> LlirInstr {
    LlirInstr {
        va,
        op: IROp::Other,
        src: src.to_string(),
        target: String::new(),
    }
}

fn dispatch_call_ir(index_setup: Vec<LlirInstr>) -> FunctionIr {
    let mut instrs = vec![
        // Receiver in x1: load its header, extract the class id.
        other(0xd000, "ldur x0, [x1, #-1]"),
        other(0xd004, "ubfx x0, x0, #0xc, #0x14"),
    ];
    instrs.extend(index_setup);
    instrs.push(other(0xd020, "ldr x30, [x21, x30, lsl #3]"));
    instrs.push(LlirInstr {
        va: 0xd024,
        op: IROp::Call,
        src: "blr x30".to_string(),
        target: "x30".to_string(),
    });
    instrs.push(LlirInstr {
        va: 0xd028,
        op: IROp::Return,
        src: "ret".to_string(),
        target: String::new(),
    });

    FunctionIr {
        function_id: 900,
        name: "dispatches".to_string(),
        entry_va: 0xd000,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xd000,
            instrs,
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    }
}

/// `sub` form: `selector_offset = kOriginElement - 0xf5d = 4096 - 3933 = 163`.
#[test]
fn names_dispatch_table_calls_from_the_sub_encoding() {
    let ir = dispatch_call_ir(vec![other(0xd008, "sub x30, x0, #0xf5d")]);
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains(".sel163("),
        "sub-encoded selector offset should resolve to 163:\n{}",
        artifact.source
    );
    assert_eq!(
        artifact.dispatch_table_calls, 1,
        "recovered selector should be counted as a dispatch call"
    );
}

/// Wide offsets are materialised `movz`+`movk` then added, so both halves must
/// be folded: `0x9624 | (1 << 16) = 0x19624`, plus the origin element.
#[test]
fn folds_movk_halves_into_the_selector_offset() {
    let ir = dispatch_call_ir(vec![
        other(0xd008, "mov x17, #0x9624"),
        other(0xd00c, "movk x17, #1, lsl #16"),
        other(0xd010, "add x30, x0, x17"),
    ]);
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    let expected = 0x19624 + 4096;
    assert!(
        artifact.source.contains(&format!(".sel{expected}(")),
        "movk half must be folded, expected sel{expected}:\n{}",
        artifact.source
    );
}

/// Offsets that are a multiple of 4096 encode as a shifted immediate:
/// `sub x30, x0, #1, lsl #12` is -4096, so the selector offset is 0.
#[test]
fn folds_shifted_immediates_into_the_selector_offset() {
    let ir = dispatch_call_ir(vec![other(0xd008, "sub x30, x0, #1, lsl #12")]);
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains(".sel0("),
        "shifted immediate must scale by its lsl amount, expected sel0:\n{}",
        artifact.source
    );
}

/// A zero offset degenerates to a register move, so the class id indexes the
/// table directly and the selector offset is the origin element.
#[test]
fn recovers_the_zero_offset_register_move_encoding() {
    let ir = dispatch_call_ir(vec![other(0xd008, "mov x30, x0")]);
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains(".sel4096("),
        "a bare register move is a zero offset, expected sel4096:\n{}",
        artifact.source
    );
}

/// The receiver is the object whose header supplied the class id, rendered as
/// the callee's target and never repeated in the argument list.
#[test]
fn renders_the_receiver_and_omits_it_from_the_arguments() {
    let ir = dispatch_call_ir(vec![
        other(0xd008, "mov x2, x10"),
        // x4 is ARGS_DESC_REG, never an argument.
        other(0xd00c, "mov x4, x11"),
        other(0xd010, "sub x30, x0, #0xf5d"),
    ]);
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    let call = artifact
        .source
        .lines()
        .find(|l| l.contains(".sel163("))
        .expect("dispatch call line");
    let (head, rest) = call.split_once(".sel163(").expect("selector call");
    let receiver = head.rsplit([' ', '=']).next().unwrap_or_default();
    let args = rest.split(')').next().unwrap_or_default();
    assert!(
        !receiver.is_empty() && receiver != "dispatch",
        "receiver register x1 should resolve to a named value: {call}"
    );
    assert_eq!(
        args.split(", ").count(),
        1,
        "only x2 is an argument: x1 is the receiver and x4 is the arguments descriptor: {call}"
    );
    assert!(
        !args.split(", ").any(|a| a == receiver),
        "receiver {receiver} must not also appear as an argument: {call}"
    );
}

/// Redefining the receiver register between the header load and the call makes
/// the receiver unknown. Rendering the new occupant would be a wrong receiver.
///
/// A literal `dispatch` in the receiver position would read as an object the
/// call was made on. The selector stands alone and the comment says the
/// receiver was not recovered.
#[test]
fn drops_a_receiver_whose_register_was_redefined() {
    let ir = dispatch_call_ir(vec![
        other(0xd008, "mov x1, x9"),
        other(0xd00c, "sub x30, x0, #0xf5d"),
    ]);
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains("receiver: unrecovered"),
        "a clobbered receiver must be reported as unrecovered:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.sel"),
        "an unknown receiver must not be spelled as an object:\n{}",
        artifact.source
    );
}

/// A stale table entry must not name an unrelated indirect call. Overwriting the
/// target register between the load and the call kills the binding.
#[test]
fn does_not_name_an_unrelated_indirect_call() {
    let mut ir = dispatch_call_ir(vec![other(0xd008, "sub x30, x0, #0xf5d")]);
    let instrs = &mut ir.blocks[0].instrs;
    // Redefine the call target after the dispatch table load.
    instrs.insert(instrs.len() - 2, other(0xd022, "mov x30, x5"));
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        !artifact.source.contains(".sel163("),
        "a redefined target must not inherit the dispatch selector:\n{}",
        artifact.source
    );
    assert_eq!(artifact.dispatch_table_calls, 0);
}

/// The class-id bitfield position has moved between SDK versions, so recovery
/// must key on the header load rather than on the immediates.
#[test]
fn recovers_the_receiver_under_a_shifted_class_id_bitfield() {
    let mut instrs = vec![
        other(0xd000, "ldur x0, [x1, #-1]"),
        // Not the 3.9/3.11 position; a later layout change would look like this.
        other(0xd004, "ubfx x0, x0, #0xd, #0x14"),
        other(0xd008, "sub x30, x0, #0xf5d"),
        other(0xd020, "ldr x30, [x21, x30, lsl #3]"),
    ];
    instrs.push(LlirInstr {
        va: 0xd024,
        op: IROp::Call,
        src: "blr x30".to_string(),
        target: "x30".to_string(),
    });
    instrs.push(LlirInstr {
        va: 0xd028,
        op: IROp::Return,
        src: "ret".to_string(),
        target: String::new(),
    });
    let ir = FunctionIr {
        function_id: 901,
        name: "shiftedCid".to_string(),
        entry_va: 0xd000,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xd000,
            instrs,
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    let call = artifact
        .source
        .lines()
        .find(|l| l.contains(".sel163("))
        .expect("dispatch call line");
    // Anchored on the receiver actually resolving: the emitter never writes a
    // `dispatch.` marker, so a negative assertion against it would pass without
    // testing anything.
    assert!(
        !call.contains("receiver: unrecovered"),
        "receiver must still resolve when the bitfield position differs: {call}"
    );
    assert!(
        call.contains("slot0.sel163(") || call.contains("slot1.sel163("),
        "the resolved receiver must appear in the callee position: {call}"
    );
}

/// An empty argument list must not read as a recovered zero-arity method.
#[test]
fn labels_an_empty_argument_list_as_unknown() {
    let ir = dispatch_call_ir(vec![other(0xd008, "sub x30, x0, #0xf5d")]);
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains(".sel163(); // dispatch table")
            && artifact.source.contains("args: unknown"),
        "no defined argument register, so the arity is unknown, not zero:\n{}",
        artifact.source
    );
}

fn call_through_x30(va: u64) -> LlirInstr {
    LlirInstr {
        va,
        op: IROp::Call,
        src: "blr x30".to_string(),
        target: "x30".to_string(),
    }
}

/// One block per list, each falling through to the next, the last one returning.
fn blocks_ir(blocks: &[&[&str]]) -> FunctionIr {
    let mut va = 0xd000;
    let count = blocks.len();
    let block = |(id, sources): (usize, &&[&str])| {
        let start_va = va;
        let mut instrs: Vec<LlirInstr> = Vec::new();
        for src in sources.iter() {
            instrs.push(match *src {
                "blr x30" => call_through_x30(va),
                src => other(va, src),
            });
            va += 4;
        }
        if id + 1 == count {
            instrs.push(LlirInstr {
                va,
                op: IROp::Return,
                src: "ret".to_string(),
                target: String::new(),
            });
        }
        BasicBlock {
            id,
            start_va,
            instrs,
            succs: (id + 1 < count).then_some(id + 1).into_iter().collect(),
            preds: id.checked_sub(1).into_iter().collect(),
        }
    };
    FunctionIr {
        function_id: 902,
        name: "passes".to_string(),
        entry_va: 0xd000,
        blocks: blocks.iter().enumerate().map(block).collect(),
    }
}

/// The last call through the table in the pseudocode, without what it is assigned to.
fn dispatch_line(ir: &FunctionIr) -> String {
    last_dispatch_call(&emit_pseudocode(ir, &HashMap::new()).source)
}

fn last_dispatch_call(source: &str) -> String {
    let line = source
        .lines()
        .rfind(|line| line.contains("// dispatch table"));
    let line = line
        .unwrap_or_else(|| panic!("no dispatch call:\n{source}"))
        .trim();
    let call = line.split_once(" = ").map_or(line, |(_, call)| call);
    call.to_string()
}

const LOAD_CLASS_ID: [&str; 2] = ["ldur x0, [x1, #-1]", "ubfx x0, x0, #0xc, #0x14"];
const CALL_SEL163: [&str; 3] = [
    "sub x30, x0, #0xf5d",
    "ldr x30, [x21, x30, lsl #3]",
    "blr x30",
];

fn sel163(before: &[&str], arguments: &[&str]) -> FunctionIr {
    blocks_ir(&[&[before, &LOAD_CLASS_ID, arguments, &CALL_SEL163].concat()])
}

/// Registers are filled in order, so the first one the call site did not set ends the
/// list. `x5` past an unset `x3` is scratch, not a third argument.
#[test]
fn a_register_after_an_unset_one_is_no_argument() {
    let ir = sel163(&[], &["mov x2, #6", "mov x5, #8"]);
    let call = dispatch_line(&ir);
    assert!(
        call.starts_with("slot0.sel163(6);") && call.ends_with("args: lower bound"),
        "{call}"
    );
}

/// A value another instruction already used was not put there for the call.
#[test]
fn a_register_read_before_the_call_is_no_argument() {
    let ir = sel163(&[], &["mov x2, #6", "mov x3, #8", "add x8, x3, #1"]);
    let call = dispatch_line(&ir);
    assert!(call.starts_with("slot0.sel163(6);"), "{call}");
}

/// A store saves the old value of its place only for a register something reads later.
#[test]
fn a_call_through_the_table_reads_only_what_it_passes() {
    let printed = |before: &[&str], arguments: &[&str]| {
        emit_pseudocode(&sel163(before, arguments), &HashMap::new()).source
    };
    let stored_over_x3 = ["ldur x3, [x1, #7]", "stur x6, [x1, #7]"];

    let argument = printed(&stored_over_x3, &["mov x2, #6"]);
    assert!(argument.contains("final t1 = slot0.f8;"), "{argument}");
    assert!(argument.contains("slot0.sel163(6, t1);"), "{argument}");

    let not_passed = printed(&stored_over_x3, &[]);
    assert!(!not_passed.contains("= slot0.f8;"), "{not_passed}");
    assert!(not_passed.contains("slot0.sel163();"), "{not_passed}");
}

/// The register allocator restores values from the frame before the class id is loaded.
/// The arguments are moved after it, from the frame included.
#[test]
fn a_register_restored_before_the_class_id_is_no_argument() {
    let restored = sel163(&["ldur x3, [x29, #-8]"], &["mov x2, #6"]);
    assert!(
        dispatch_line(&restored).starts_with("slot0.sel163(6);"),
        "{}",
        dispatch_line(&restored)
    );
    let moved = sel163(&[], &["mov x2, #6", "ldur x3, [x29, #-8]"]);
    assert!(
        dispatch_line(&moved).starts_with("slot0.sel163(6, "),
        "{}",
        dispatch_line(&moved)
    );
}

/// A call leaves nothing in the argument registers, so after one the next register can
/// only hold an argument if something writes it.
#[test]
fn a_list_is_complete_when_the_next_register_was_lost_to_a_call() {
    let first: &[&str] = &[&LOAD_CLASS_ID[..], &CALL_SEL163].concat();
    let setup = [
        "mov x1, x0",
        "ldur x0, [x1, #-1]",
        "ubfx x0, x0, #0xc, #0x14",
        "mov x2, #6",
    ];
    let same_block = blocks_ir(&[&[first, &setup, &CALL_SEL163].concat()]);
    let next_block = blocks_ir(&[first, &[&setup[..], &CALL_SEL163].concat()]);
    for ir in [same_block, next_block] {
        let call = dispatch_line(&ir);
        assert!(
            call.ends_with(".sel163(6); // dispatch table, selector_offset: 163"),
            "{call}"
        );
    }

    let empty = blocks_ir(&[first, &[&setup[..3], &CALL_SEL163].concat()]);
    let call = dispatch_line(&empty);
    assert!(
        call.ends_with(".sel163(); // dispatch table, selector_offset: 163"),
        "{call}"
    );

    let set_earlier = blocks_ir(&[first, &["mov x3, #8"], &[&setup[..], &CALL_SEL163].concat()]);
    let call = dispatch_line(&set_earlier);
    assert!(
        call.contains(".sel163(6);") && call.ends_with("args: lower bound"),
        "x3 may be an argument set in another block: {call}"
    );
}

/// The stub that boxes an integer saves the registers, so an argument set before it is
/// still there for the call.
#[test]
fn a_stub_that_saves_the_registers_does_not_complete_a_list() {
    let boxes = LlirInstr {
        va: 0xc000,
        op: IROp::Call,
        src: "bl #0x5000".to_string(),
        target: "0x5000".to_string(),
    };
    let first: &[&str] = &[&LOAD_CLASS_ID[..], &CALL_SEL163].concat();
    let second: &[&str] = &[
        "stur x0, [x29, #-0x10]",
        "ldr x1, [x29, #0x10]",
        "ldur x0, [x1, #-1]",
        "ubfx x0, x0, #0xc, #0x14",
        "mov x2, #6",
    ];
    let mut ir = blocks_ir(&[
        first,
        &["stur x0, [x29, #-8]", "mov x3, #8"],
        &[second, &CALL_SEL163].concat(),
    ]);
    ir.blocks[1].instrs.push(boxes);
    let rendered = |preserves_registers: bool| {
        let effect = RuntimeStubEffect {
            writes_result: true,
            preserves_registers,
        };
        let artifacts = emit_program_with_runtime_stubs(
            std::slice::from_ref(&ir),
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::from([(0x5000, effect)]),
        );
        last_dispatch_call(&artifacts[0].source)
    };
    let call = rendered(true);
    assert!(
        call.contains(".sel163(6);") && call.ends_with("args: lower bound"),
        "{call}"
    );
    let call = rendered(false);
    assert!(call.ends_with("selector_offset: 163"), "{call}");
}

/// A double comes back in `d0`, where it can be the next call's argument without a move.
#[test]
fn a_result_nothing_read_may_be_a_double_argument() {
    let first: &[&str] = &[&LOAD_CLASS_ID[..], &CALL_SEL163].concat();
    let second: &[&str] = &[
        "ldr x1, [x29, #0x10]",
        "ldur x0, [x1, #-1]",
        "ubfx x0, x0, #0xc, #0x14",
        "mov x2, #6",
    ];
    let unread = blocks_ir(&[&[first, second, &CALL_SEL163].concat()]);
    let call = dispatch_line(&unread);
    assert!(call.ends_with("args: lower bound"), "{call}");

    let read = blocks_ir(&[&[first, &["stur x0, [x29, #-8]"], second, &CALL_SEL163].concat()]);
    let call = dispatch_line(&read);
    assert!(call.ends_with("selector_offset: 163"), "{call}");
}

/// Doubles have registers of their own, so they do not show where they go in the list.
#[test]
fn a_double_register_is_an_argument() {
    let ir = sel163(&[], &["mov x2, #6", "fmov d0, #0.5"]);
    let call = dispatch_line(&ir);
    assert!(call.starts_with("slot0.sel163(6, 0.5);"), "{call}");
}

/// The stack convention passes everything in slots, the receiver in the highest one and the
/// last argument at `[x15]`.
#[test]
fn stack_slots_give_the_receiver_and_the_arguments_in_order() {
    let ir = sel163(
        &[],
        &[
            "mov x16, #6",
            "str x16, [x15]",
            "mov x17, #8",
            "stp x17, x1, [x15, #8]",
            "mov x2, #4",
        ],
    );
    assert_eq!(
        dispatch_line(&ir),
        "slot0.sel163(8, 6); // dispatch table, selector_offset: 163"
    );
}

/// The slot above the receiver holds the type arguments of a generic method.
#[test]
fn a_slot_above_the_receiver_is_no_argument() {
    let ir = sel163(
        &[],
        &["mov x16, #6", "stp x16, x1, [x15]", "str x22, [x15, #0x10]"],
    );
    assert_eq!(
        dispatch_line(&ir),
        "slot0.sel163(6); // dispatch table, selector_offset: 163"
    );
}

/// With more parameters than registers the rest is in slots, below a receiver in `x1`.
#[test]
fn slots_follow_the_registers_when_the_receiver_is_in_one() {
    let ir = sel163(
        &[],
        &[
            "mov x2, #6",
            "mov x16, #8",
            "str x16, [x15]",
            "ldr x4, [x27, #0x58]",
        ],
    );
    let call = dispatch_line(&ir);
    assert!(call.starts_with("slot0.sel163(6, 8);"), "{call}");
}

/// The value a slot was given, even after its register was used for something else.
#[test]
fn a_slot_keeps_the_value_it_was_stored_with() {
    let ir = sel163(
        &[],
        &[
            "mov x16, #6",
            "stp x16, x1, [x15]",
            "mov x16, #8",
            "mov x1, #4",
        ],
    );
    let call = dispatch_line(&ir);
    assert!(call.starts_with("slot0.sel163(6);"), "{call}");
}

/// The class id of an object that may be a Smi comes from another block, so nothing in this
/// one says whose it is.
#[test]
fn a_receiver_whose_class_id_came_from_another_block() {
    let table = &CALL_SEL163;
    let sel =
        |setup: &[&str]| dispatch_line(&blocks_ir(&[&LOAD_CLASS_ID, &[setup, table].concat()]));
    assert_eq!(
        sel(&["str x6, [x15]"]),
        "slot4.sel163(); // dispatch table, selector_offset: 163",
        "a slot and no arguments descriptor: the callee takes everything on the stack"
    );
    assert!(
        sel(&["mov x2, #6"]).starts_with("slot0.sel163(6);"),
        "no slot, so the receiver can only be in x1"
    );
    let copied = ["ldur x1, [x6, #-1]", "ubfx x1, x1, #0xc, #0x14"];
    let call = dispatch_line(&blocks_ir(&[
        &copied,
        &[
            &["str x6, [x15]", "mov x0, x1", "ldr x4, [x27, #0x58]"][..],
            table,
        ]
        .concat(),
    ]));
    assert_eq!(
        call, "slot4.sel163(); // dispatch table, selector_offset: 163",
        "x1 holds the class id, so the receiver is in the slot"
    );
    let call = sel(&["str x6, [x15]", "ldr x4, [x27, #0x58]"]);
    assert!(
        call.starts_with("sel163(slot4);")
            && call.ends_with("args: lower bound, receiver: unrecovered"),
        "x1 or the slot, and nothing says which: {call}"
    );
}

/// The slot above a receiver holds the type arguments of a generic method. Such a method
/// always gets an arguments descriptor in `x4`.
#[test]
fn type_arguments_are_not_taken_for_an_unknown_receiver() {
    let class_id = ["ldur x1, [x6, #-1]", "ubfx x1, x1, #0xc, #0x14"];
    let setup = ["stp x6, x22, [x15]", "mov x0, x1", "ldr x4, [x27, #0x58]"];
    let ir = blocks_ir(&[&class_id, &[&setup[..], &CALL_SEL163].concat()]);
    let call = dispatch_line(&ir);
    assert!(
        call.starts_with("sel163(") && call.ends_with("args: lower bound, receiver: unrecovered"),
        "{call}"
    );
}

/// A callee that takes its receiver in `x1` gets the arguments past the last register in
/// slots, and then the highest slot is no receiver.
#[test]
fn an_argument_past_the_registers_is_not_taken_for_an_unknown_receiver() {
    let registers = [
        [
            "mov x2, #2",
            "mov x3, #4",
            "mov x5, #6",
            "mov x6, #8",
            "mov x7, #10",
            "mov x16, #12",
        ],
        [
            "fmov d0, #1.0",
            "fmov d1, #2.0",
            "fmov d2, #3.0",
            "fmov d3, #4.0",
            "fmov d4, #5.0",
            "fmov d5, #6.0",
        ],
    ];
    for registers in registers {
        let setup = [&registers[..], &["str x16, [x15]"], &CALL_SEL163].concat();
        let call = dispatch_line(&blocks_ir(&[&LOAD_CLASS_ID, &setup]));
        assert!(
            call.starts_with("sel163(") && call.ends_with("receiver: unrecovered"),
            "{call}"
        );
    }
}

/// Nothing stored to the slot at 8 that this can see, but a receiver above it means that
/// the call passes an argument there.
#[test]
fn a_gap_below_the_receiver_leaves_the_list_incomplete() {
    let store_receiver = "str x1, [x15, #0x10]";
    let one = sel163(&[], &["mov x16, #6", "str x16, [x15]", store_receiver]);
    assert!(dispatch_line(&one).ends_with("args: lower bound"));
    let none = sel163(&[], &[store_receiver]);
    assert!(dispatch_line(&none).ends_with("args: unknown"));
}

/// An offset of zero needs no `add`, so the class id is the index in whatever register it is.
#[test]
fn a_class_id_indexes_the_table_directly() {
    let load = "ldr x30, [x21, x0, lsl #3]";
    let ir = blocks_ir(&[&[&LOAD_CLASS_ID[..], &[load, "blr x30"]].concat()]);
    let call = dispatch_line(&ir);
    assert!(call.starts_with("slot0.sel4096("), "{call}");
}

#[test]
fn a_copied_class_id_keeps_its_receiver() {
    let load = ["ldur x3, [x1, #-1]", "ubfx x3, x3, #0xc, #0x14"];
    let ir = blocks_ir(&[&[&load[..], &["mov x0, x3"], &CALL_SEL163].concat()]);
    let call = dispatch_line(&ir);
    assert!(call.starts_with("slot0.sel163("), "{call}");
}
