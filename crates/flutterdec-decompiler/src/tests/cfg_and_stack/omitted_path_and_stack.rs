#[test]
fn folds_nested_stack_offset_arithmetic() {
    let ir = FunctionIr {
        function_id: 18,
        name: "stackOffsetFold".to_string(),
        entry_va: 0xf300,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf300,
            instrs: vec![
                LlirInstr {
                    va: 0xf300,
                    op: IROp::Other,
                    src: "sub x1, x15, #0x20".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf304,
                    op: IROp::Other,
                    src: "add x2, x1, #0x10".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf308,
                    op: IROp::Other,
                    src: "stur x2, [x29, #-8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf30c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let artifact = emit_pseudocode(&ir, &HashMap::new());
    // x1 is `sp - 0x20`, so x2 is `sp - 0x10`: the nested arithmetic has to fold,
    // and under the address notation the sum is written as arithmetic, not as a
    // slot index. `sp[-0x10]` would be the contents of that slot.
    assert!(
        artifact.source.contains("(sp - 0x10)"),
        "stack-offset expression should fold to one address:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("((sp - 0x20) + 0x10)"),
        "unfolded nested arithmetic should not remain:\n{}",
        artifact.source
    );
}

#[test]
fn does_not_inject_alternative_path_comment() {
    let ir = FunctionIr {
        function_id: 19,
        name: "noAlternativePath".to_string(),
        entry_va: 0xf400,
        blocks: vec![
            BasicBlock {
                id: 0,
                start_va: 0xf400,
                instrs: vec![LlirInstr {
                    va: 0xf400,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                }],
                succs: Vec::new(),
                preds: Vec::new(),
            },
            BasicBlock {
                id: 1,
                start_va: 0xf404,
                instrs: vec![LlirInstr {
                    va: 0xf404,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                }],
                succs: Vec::new(),
                preds: Vec::new(),
            },
        ],
    };

    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        !artifact.source.contains("alternative path"),
        "synthetic alternative-path comment should not be emitted:\n{}",
        artifact.source
    );
}

#[test]
fn renders_stack_access_as_indexed_slot() {
    let ir = FunctionIr {
        function_id: 20,
        name: "stackSlots".to_string(),
        entry_va: 0xf500,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf500,
            instrs: vec![
                LlirInstr {
                    va: 0xf500,
                    op: IROp::Other,
                    src: "ldr x1, [x15, #8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf504,
                    op: IROp::Other,
                    src: "str x1, [x15, #-8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf508,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains("sp[8]"),
        "positive stack slots should use index notation:\n{}",
        artifact.source
    );
    assert!(
        artifact.source.contains("sp[-8]"),
        "negative stack slots should use index notation:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("sp.f8") && !artifact.source.contains("sp.m8"),
        "legacy stack field notation should not remain:\n{}",
        artifact.source
    );
}

#[test]
fn collapses_stack_pointer_offset_base_into_indexed_slot() {
    let ir = FunctionIr {
        function_id: 21,
        name: "stackBaseCollapse".to_string(),
        entry_va: 0xf600,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf600,
            instrs: vec![
                LlirInstr {
                    va: 0xf600,
                    op: IROp::Other,
                    src: "sub x1, x15, #0x30".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf604,
                    op: IROp::Other,
                    src: "ldr x2, [x1]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf608,
                    op: IROp::Other,
                    src: "str x2, [x15, #8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf60c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains("sp[-0x30]"),
        "derived stack base should collapse to indexed slot:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("((sp - 0x30)).f0"),
        "legacy synthetic field form should not remain:\n{}",
        artifact.source
    );
}

/// A pre-indexed store writes its base back, and that base is SPREG on every
/// function, so an access after the frame push has to keep naming the slot it
/// reaches.
#[test]
fn a_pre_indexed_writeback_keeps_the_stack_pointer_named() {
    let ir = FunctionIr {
        function_id: 22,
        name: "preIndexFrame".to_string(),
        entry_va: 0xf700,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf700,
            instrs: vec![
                stmt(0xf700, "str x1, [x15, #-0x10]!"),
                stmt(0xf704, "ldr x2, [x15, #8]"),
                stmt(0xf708, "str x2, [x15, #-8]"),
                ret(0xf70c),
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        !out.contains("reg15"),
        "a written-back stack pointer must keep its slot name:\n{out}"
    );
    assert!(
        out.contains("sp[-0x10] = slot0;"),
        "the pre-indexed store itself writes the slot it addresses:\n{out}"
    );
    assert!(
        out.contains("sp[-8]"),
        "a load through the adjusted stack pointer should name its slot:\n{out}"
    );
    assert!(
        out.contains("sp[-0x18]"),
        "a store through the adjusted stack pointer should name its slot:\n{out}"
    );
}

/// The frame record push writes x15 back too, so the slot an access after it
/// reaches has to be named. It is the one store pair that emits nothing: it is
/// prologue bookkeeping, and its matching `ldp` pop is not emitted either.
#[test]
fn a_frame_record_push_keeps_the_stack_pointer_named() {
    let ir = FunctionIr {
        function_id: 33,
        name: "framePush".to_string(),
        entry_va: 0xf710,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf710,
            instrs: vec![
                stmt(0xf710, "stp x29, x30, [x15, #-0x10]!"),
                stmt(0xf714, "ldr x1, [x15, #8]"),
                stmt(0xf718, "str x1, [x15, #-8]"),
                ret(0xf71c),
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        !out.contains("sp[-0x10] = "),
        "the frame record push is prologue bookkeeping, not a store:\n{out}"
    );
    assert!(
        out.contains("sp[-8]") && out.contains("sp[-0x18]"),
        "accesses after the push name the slots it reaches:\n{out}"
    );
}

/// A post-indexed load reads the old base and only then advances it, so the
/// advance is what every later access sees: `sp[0x10]` here, not `sp`.
#[test]
fn a_post_indexed_writeback_advances_the_stack_pointer() {
    let ir = FunctionIr {
        function_id: 23,
        name: "postIndex".to_string(),
        entry_va: 0xf800,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf800,
            instrs: vec![
                stmt(0xf800, "ldr x3, [x15], #16"),
                stmt(0xf804, "str x3, [x15, #8]"),
                ret(0xf808),
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        !out.contains("reg15"),
        "the advanced stack pointer must keep its slot name:\n{out}"
    );
    assert!(
        out.contains("sp[0x18]"),
        "the store after the advance should read base + 16 + 8:\n{out}"
    );
}

/// A store pair is two stores, rendered exactly as two `str` instructions would
/// be, so a reader sees the same slot names either way.
#[test]
fn a_store_pair_emits_the_two_stores_a_pair_of_str_would() {
    let pair = FunctionIr {
        function_id: 24,
        name: "storePair".to_string(),
        entry_va: 0xf900,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf900,
            instrs: vec![stmt(0xf900, "stp x1, x2, [x15, #0x10]"), ret(0xf904)],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };
    let separate = FunctionIr {
        function_id: 25,
        name: "twoStores".to_string(),
        entry_va: 0xfa00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xfa00,
            instrs: vec![
                stmt(0xfa00, "str x1, [x15, #0x10]"),
                stmt(0xfa04, "str x2, [x15, #0x18]"),
                ret(0xfa08),
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let pair_out = emit_pseudocode(&pair, &HashMap::new()).source;
    let separate_out = emit_pseudocode(&separate, &HashMap::new()).source;
    let stores = |source: &str| -> Vec<String> {
        source
            .lines()
            .filter(|line| line.contains(" = "))
            .map(|line| line.trim().to_string())
            .collect()
    };
    assert_eq!(
        stores(&pair_out),
        stores(&separate_out),
        "a pair store should render as the two stores it is:\n{pair_out}"
    );
    assert!(
        stores(&pair_out).len() == 2,
        "both halves of the pair should be emitted:\n{pair_out}"
    );
}

/// The writeback of a base this lifter cannot follow leaves it unresolved. A
/// rebinding to `base + displacement` would claim a value for a register whose
/// contents are unknown.
#[test]
fn a_writeback_over_an_unbound_base_stays_unresolved() {
    let ir = FunctionIr {
        function_id: 26,
        name: "unboundWriteback".to_string(),
        entry_va: 0xfb00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xfb00,
            instrs: vec![
                stmt(0xfb00, "ldr x3, [x9], #16"),
                stmt(0xfb04, "mov x0, x9"),
                ret(0xfb08),
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("reg9"),
        "an untracked base should read as itself:\n{out}"
    );
    assert!(
        !out.contains("reg9 + 0x10"),
        "an untracked base must not be given an invented value:\n{out}"
    );
}

/// A `q` pair holds two 16-byte registers, so the second half of the pair sits
/// 16 bytes along the base, not 8. `ldp` read the stride as 8 unless the first
/// register was a `w`, which is wrong for `q` (16) and `s` (4). x15 is SP on
/// entry, so the pre-indexed pair writes SP-0x20 and SP-0x10.
#[test]
fn a_quad_pair_stores_its_halves_one_register_width_apart() {
    let ir = FunctionIr {
        function_id: 27,
        name: "quadPair".to_string(),
        entry_va: 0xfc00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xfc00,
            instrs: vec![stmt(0xfc00, "stp q0, q1, [x15, #-0x20]!"), ret(0xfc04)],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("sp[-0x20] = q0;"),
        "the first half goes to the addressed slot:\n{out}"
    );
    assert!(
        out.contains("sp[-0x10] = q1;"),
        "the second half goes one q register along, not one x register:\n{out}"
    );
}

/// The same stride rule on the smallest register width. No sample has a `w`
/// pair, so this is the only place the 4-byte case is exercised.
#[test]
fn a_word_pair_stores_its_halves_four_bytes_apart() {
    let ir = FunctionIr {
        function_id: 28,
        name: "wordPair".to_string(),
        entry_va: 0xfd00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xfd00,
            instrs: vec![stmt(0xfd00, "stp w19, w20, [x15, #0x10]"), ret(0xfd04)],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("sp[0x10] = reg19;"),
        "the first half goes to the addressed slot:\n{out}"
    );
    assert!(
        out.contains("sp[0x14] = reg20;"),
        "the second half goes one word along:\n{out}"
    );
}

/// Only `stp x29, x30, [x15, #-0x10]!` is the frame record push. It saves the
/// caller's frame pointer and link register, and the matching `ldp` pop is not
/// emitted either, so printing the push would add two lines per function that no
/// reader can use. Any other pair off x15 stores something a reader needs, so a
/// wider match would drop a real store silently.
#[test]
fn only_the_exact_frame_record_push_is_skipped() {
    let ir = FunctionIr {
        function_id: 29,
        name: "otherPairs".to_string(),
        entry_va: 0xfe00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xfe00,
            instrs: vec![
                // Right registers, right base, different offset.
                stmt(0xfe00, "stp x29, x30, [x15, #-0x20]!"),
                // Right registers and offset, no writeback.
                stmt(0xfe04, "stp x29, x30, [x15, #-0x10]"),
                ret(0xfe08),
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("sp[-0x20] = framePointer;") && out.contains("sp[-0x18] = returnAddress;"),
        "a pair at another offset is a store, not the frame record:\n{out}"
    );
    assert!(
        out.contains("sp[-0x30] = framePointer;") && out.contains("sp[-0x28] = returnAddress;"),
        "the same pair without writeback is a store too:\n{out}"
    );
}

/// Two arms of one diamond that leave x15 `first` / `second` bytes below SP,
/// reached through an irreducible cycle so the flat listing renders them.
///
/// The cycle is the 1 <-> 2 pair entered from both of its blocks, which the
/// structurer declines; nothing in it writes x15, so the arms start from `sp`.
fn flat_stack_pointer_merge(first: &str, second: &str) -> FunctionIr {
    FunctionIr {
        function_id: 30,
        name: "stackPointerMerge".to_string(),
        entry_va: 0x1000,
        blocks: vec![
            blk(0, 0x1000, vec![cbz(0x1000, "x1", 0x2000)], vec![1, 2]),
            blk(1, 0x1004, vec![cbz(0x1004, "x2", 0x2000)], vec![2, 3]),
            blk(2, 0x2000, vec![cbz(0x2000, "x3", 0x1004)], vec![1, 3]),
            blk(3, 0x3000, vec![cbz(0x3000, "x4", 0x4000)], vec![4, 5]),
            blk(4, 0x3004, vec![stmt(0x3004, first)], vec![6]),
            blk(5, 0x4000, vec![stmt(0x4000, second)], vec![6]),
            blk(
                6,
                0x5000,
                vec![stmt(0x5000, "str x0, [x15, #8]"), ret(0x5004)],
                Vec::new(),
            ),
        ],
    }
}

/// A merge keeps the stack pointer only where its predecessors leave it at the
/// same address. Two paths that pushed different amounts describe no single
/// slot, and claiming one path's address for both is a wrong address rather than
/// a missing one: the merge reads the register instead.
#[test]
fn a_flat_merge_with_disagreeing_stack_pointers_leaves_it_unnamed() {
    let ir = flat_stack_pointer_merge("sub x15, x15, #0x10", "sub x15, x15, #0x20");
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("// unstructured control flow: blocks in address order"),
        "an irreducible CFG takes the flat listing:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "x15 at the merge is either SP-0x10 or SP-0x20, so it stays unnamed:\n{out}"
    );
}

/// The same shape with both arms leaving x15 at one address: the merge keeps the
/// name, which is what most joins in a real binary look like.
#[test]
fn a_flat_merge_with_agreeing_stack_pointers_keeps_its_name() {
    let ir = flat_stack_pointer_merge("sub x15, x15, #0x10", "sub x15, x15, #0x10");
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("// unstructured control flow: blocks in address order"),
        "an irreducible CFG takes the flat listing:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = reg0;"),
        "both paths leave x15 at SP-0x10, so the store names its slot:\n{out}"
    );
    assert!(
        !out.contains("reg15"),
        "agreeing predecessors describe one address:\n{out}"
    );
}

/// A predecessor that left x15 unbound counts as disagreeing, like one that left
/// it somewhere else: its address is unknown, so no address can be shown to be
/// the one every path holds. The join at 7 has one path that still holds SP-0x10
/// (3) and one that comes through the join in 6, which dropped the name because
/// its own predecessors pushed different amounts.
#[test]
fn a_flat_merge_treats_an_unbound_stack_pointer_as_disagreeing() {
    let ir = FunctionIr {
        function_id: 34,
        name: "unboundStackPointerMerge".to_string(),
        entry_va: 0x1000,
        blocks: vec![
            // The 1 <-> 2 pair entered from both of its blocks: the structurer
            // declines and the flat listing renders every block.
            blk(0, 0x1000, vec![cbz(0x1000, "x1", 0x2000)], vec![1, 2]),
            blk(1, 0x1004, vec![cbz(0x1004, "x2", 0x2000)], vec![2, 3]),
            blk(2, 0x2000, vec![cbz(0x2000, "x3", 0x1004)], vec![1, 3]),
            blk(
                3,
                0x3000,
                vec![
                    stmt(0x3000, "sub x15, x15, #0x10"),
                    cbz(0x3004, "x4", 0x6000),
                ],
                vec![4, 7],
            ),
            blk(4, 0x3004, vec![cbz(0x3004, "x5", 0x4000)], vec![5, 6]),
            // 4 and 5 leave x15 0x20 apart, so the join in 6 names no address.
            blk(
                5,
                0x4000,
                vec![stmt(0x4000, "sub x15, x15, #0x20")],
                vec![6],
            ),
            blk(6, 0x5000, vec![stmt(0x5000, "mov x6, x7")], vec![7]),
            blk(
                7,
                0x6000,
                vec![stmt(0x6000, "str x0, [x15, #8]"), ret(0x6004)],
                Vec::new(),
            ),
        ],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("// unstructured control flow: blocks in address order"),
        "an irreducible CFG takes the flat listing:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "one path into the join names no address, so the join keeps none:\n{out}"
    );
}

/// The structured emitter's joins apply the same rule, and need it more: the
/// merge starts from the branch-point value, which is neither arm's address, so
/// an access after arms that pushed different amounts would be 0x10 out.
#[test]
fn a_structured_join_with_disagreeing_stack_pointers_leaves_it_unnamed() {
    let ir = FunctionIr {
        function_id: 31,
        name: "structuredStackPointerMerge".to_string(),
        entry_va: 0x6000,
        blocks: vec![
            blk(0, 0x6000, vec![cbz(0x6000, "x1", 0x7000)], vec![1, 2]),
            blk(
                1,
                0x6004,
                vec![stmt(0x6004, "sub x15, x15, #0x10")],
                vec![3],
            ),
            blk(
                2,
                0x7000,
                vec![stmt(0x7000, "sub x15, x15, #0x20")],
                vec![3],
            ),
            blk(
                3,
                0x8000,
                vec![stmt(0x8000, "str x0, [x15, #8]"), ret(0x8004)],
                Vec::new(),
            ),
        ],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        !out.contains("unstructured control flow"),
        "a diamond structures:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "x15 at the join is either SP-0x10 or SP-0x20, so it stays unnamed:\n{out}"
    );
}

/// The same diamond with both arms pushing one frame: every path into the join
/// leaves x15 at SP-0x10, so the name comes from the arms rather than from the
/// branch point, which is a frame higher than either of them.
#[test]
fn a_structured_join_with_agreeing_stack_pointers_keeps_its_name() {
    let ir = FunctionIr {
        function_id: 35,
        name: "structuredAgreeingStackPointerMerge".to_string(),
        entry_va: 0x6000,
        blocks: vec![
            blk(0, 0x6000, vec![cbz(0x6000, "x1", 0x7000)], vec![1, 2]),
            blk(
                1,
                0x6004,
                vec![stmt(0x6004, "sub x15, x15, #0x10")],
                vec![3],
            ),
            blk(
                2,
                0x7000,
                vec![stmt(0x7000, "sub x15, x15, #0x10")],
                vec![3],
            ),
            blk(
                3,
                0x8000,
                vec![stmt(0x8000, "str x0, [x15, #8]"), ret(0x8004)],
                Vec::new(),
            ),
        ],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        !out.contains("unstructured control flow"),
        "a diamond structures:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = reg0;"),
        "both arms leave x15 at SP-0x10, so the store names its slot:\n{out}"
    );
}

/// Both arms move x15 somewhere the lifter cannot follow, so no path into the
/// join has a known address, and the branch point's is neither arm's.
#[test]
fn a_structured_join_whose_arms_lose_the_stack_pointer_leaves_it_unnamed() {
    let ir = FunctionIr {
        function_id: 37,
        name: "structuredLostStackPointerMerge".to_string(),
        entry_va: 0x6000,
        blocks: vec![
            blk(0, 0x6000, vec![cbz(0x6000, "x1", 0x7000)], vec![1, 2]),
            blk(1, 0x6004, vec![stmt(0x6004, "rbit x15, x15")], vec![3]),
            blk(2, 0x7000, vec![stmt(0x7000, "rbit x15, x15")], vec![3]),
            blk(
                3,
                0x8000,
                vec![stmt(0x8000, "str x0, [x15, #8]"), ret(0x8004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        !out.contains("unstructured control flow"),
        "a diamond structures:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "no path has a known x15:\n{out}"
    );
}

/// The same rule at a loop header. The header is reached from two arms that
/// pushed different amounts, so no single path describes its x15: an access in
/// the header is 0x10 out if it names one arm's slot.
#[test]
fn a_loop_header_with_disagreeing_entry_stack_pointers_leaves_it_unnamed() {
    let ir = loop_header_stack_pointer_ir("sub x15, x15, #0x10", "sub x15, x15, #0x20");
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "x15 at the header is either SP-0x10 or SP-0x20, so it stays unnamed:\n{out}"
    );
}

/// The agreeing arms of the same shape keep the slot name.
#[test]
fn a_loop_header_with_agreeing_entry_stack_pointers_keeps_its_name() {
    let ir = loop_header_stack_pointer_ir("sub x15, x15, #0x10", "sub x15, x15, #0x10");
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = reg0;"),
        "both entries leave x15 at SP-0x10, so the store names its slot:\n{out}"
    );
    assert!(
        !out.contains("reg15"),
        "agreeing entries describe one address:\n{out}"
    );
}

/// Agreeing entries, but the latch pushes a frame it never pops: x15 at the
/// header is SP-0x10 on the first iteration and 0x10 lower on each later one.
#[test]
fn a_loop_whose_body_moves_the_stack_pointer_leaves_the_header_unnamed() {
    let mut ir = loop_header_stack_pointer_ir("sub x15, x15, #0x10", "sub x15, x15, #0x10");
    ir.blocks[4] = blk(
        4,
        0xc008,
        vec![stmt(0xc008, "sub x15, x15, #0x10")],
        vec![3],
    );
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "the back edge leaves x15 lower each iteration, so no slot is named:\n{out}"
    );
}

/// One entry path, so the entry agrees with itself; the latch still moves x15,
/// and the loop exits after any iteration.
#[test]
fn a_single_entry_loop_whose_body_moves_the_stack_pointer_names_no_slot() {
    let ir = FunctionIr {
        function_id: 36,
        name: "loopMovesStackPointer".to_string(),
        entry_va: 0xe000,
        blocks: vec![
            blk(
                0,
                0xe000,
                vec![stmt(0xe000, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                1,
                0xe004,
                vec![stmt(0xe004, "str x0, [x15, #8]"), cbz(0xe008, "x3", 0xf000)],
                vec![2, 3],
            ),
            blk(
                2,
                0xe00c,
                vec![stmt(0xe00c, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                3,
                0xf000,
                vec![stmt(0xf000, "str x1, [x15, #8]"), ret(0xf004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "the header names no slot:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = slot0;"),
        "nor does the block after the loop:\n{out}"
    );
}

/// The body pushes a frame for a call and pops it again before the back edge,
/// so x15 is at the header's entry address on every iteration and the header's
/// store names its slot. A rule that dropped the name on any x15 write in the
/// loop would cost it here.
#[test]
fn a_loop_whose_body_pushes_and_pops_around_a_call_keeps_the_header_named() {
    let ir = FunctionIr {
        function_id: 38,
        name: "loopBalancedFrame".to_string(),
        entry_va: 0x10000,
        blocks: vec![
            blk(
                0,
                0x10000,
                vec![stmt(0x10000, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                1,
                0x10004,
                vec![
                    stmt(0x10004, "str x0, [x15, #8]"),
                    cbz(0x10008, "x3", 0x11000),
                ],
                vec![2, 3],
            ),
            blk(
                2,
                0x1000c,
                vec![
                    stmt(0x1000c, "stp x29, x30, [x15, #-0x10]!"),
                    LlirInstr {
                        va: 0x10010,
                        op: IROp::Call,
                        src: "bl #0x2345".to_string(),
                        target: "0x2345".to_string(),
                    },
                    stmt(0x10014, "ldp x29, x30, [x15], #0x10"),
                ],
                vec![1],
            ),
            blk(
                3,
                0x11000,
                vec![stmt(0x11000, "str x1, [x15, #8]"), ret(0x11004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = resultTmp1;"),
        "the push is popped before the back edge, so the header names its slot:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = reg1;"),
        "and the loop leaves x15 where it found it:\n{out}"
    );
}

/// The latch restores x15, but the header branches out of the loop while it is
/// still lowered, so the path that leaves the loop holds no address the entries
/// do: the block after the loop names no slot.
#[test]
fn a_loop_that_leaves_the_stack_pointer_lowered_keeps_no_name() {
    let ir = FunctionIr {
        function_id: 39,
        name: "loopLoweredOnExit".to_string(),
        entry_va: 0x12000,
        blocks: vec![
            blk(
                0,
                0x12000,
                vec![stmt(0x12000, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                1,
                0x12004,
                vec![
                    stmt(0x12004, "str x0, [x15, #8]"),
                    stmt(0x12008, "sub x15, x15, #8"),
                    cbz(0x1200c, "x3", 0x13000),
                ],
                vec![2, 3],
            ),
            blk(2, 0x12010, vec![stmt(0x12010, "add x15, x15, #8")], vec![1]),
            blk(
                3,
                0x13000,
                vec![stmt(0x13000, "str x1, [x15, #8]"), ret(0x13004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = slot0;"),
        "the exit edge leaves x15 8 lower than the entries, so it names no slot:\n{out}"
    );
}

/// The outer latch is balanced, but the inner loop pushes a frame on every
/// iteration and never pops it, so after the first outer iteration the outer
/// header's x15 is lower by 0x10 per inner iteration run so far.
#[test]
fn an_inner_loop_that_moves_the_stack_pointer_leaves_the_outer_header_unnamed() {
    let ir = FunctionIr {
        function_id: 40,
        name: "nestedLoopMovesStackPointer".to_string(),
        entry_va: 0x14000,
        blocks: vec![
            blk(
                0,
                0x14000,
                vec![stmt(0x14000, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                1,
                0x14004,
                vec![
                    stmt(0x14004, "str x0, [x15, #8]"),
                    cbz(0x14008, "x3", 0x15000),
                ],
                vec![2, 5],
            ),
            blk(2, 0x1400c, vec![cbz(0x1400c, "x4", 0x14100)], vec![3, 4]),
            blk(
                3,
                0x14010,
                vec![stmt(0x14010, "sub x15, x15, #0x10")],
                vec![2],
            ),
            blk(4, 0x14100, vec![stmt(0x14100, "sub x3, x3, #1")], vec![1]),
            blk(
                5,
                0x15000,
                vec![stmt(0x15000, "str x1, [x15, #8]"), ret(0x15004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the loops structure:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "the inner back edge leaves x15 lower, so the outer header names no slot:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = slot0;"),
        "nor does the block after the loops:\n{out}"
    );
}

/// A native call is reached with x15 16-aligned, which is a write this cannot
/// follow, and the frame pointer carries the address across it: the latch saves
/// x15 to x29, aligns x15, calls, and restores x15 from x29 before popping. Both
/// ends of that save are known, so the loop still brings x15 back to its entry
/// address and the header names its slot.
#[test]
fn a_loop_that_saves_the_stack_pointer_in_the_frame_pointer_keeps_its_name() {
    let ir = FunctionIr {
        function_id: 41,
        name: "loopSavesStackPointerInFramePointer".to_string(),
        entry_va: 0x16000,
        blocks: vec![
            blk(
                0,
                0x16000,
                vec![stmt(0x16000, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                1,
                0x16004,
                vec![
                    stmt(0x16004, "str x0, [x15, #8]"),
                    cbz(0x16008, "x3", 0x17000),
                ],
                vec![2, 3],
            ),
            blk(
                2,
                0x1600c,
                vec![
                    stmt(0x1600c, "stp x29, x30, [x15, #-0x10]!"),
                    stmt(0x16010, "mov x29, x15"),
                    stmt(0x16014, "and x15, x15, #-0x10"),
                    stmt(0x16018, "mov sp, x15"),
                    LlirInstr {
                        va: 0x1601c,
                        op: IROp::Call,
                        src: "bl #0x2345".to_string(),
                        target: "0x2345".to_string(),
                    },
                    stmt(0x16020, "mov x15, x29"),
                    stmt(0x16024, "ldp x29, x30, [x15], #0x10"),
                ],
                vec![1],
            ),
            blk(
                3,
                0x17000,
                vec![stmt(0x17000, "str x1, [x15, #8]"), ret(0x17004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = resultTmp1;"),
        "the save in x29 is undone before the back edge, so the header names its slot:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = reg1;"),
        "and the loop leaves x15 where it found it:\n{out}"
    );
}

/// The body lowers x15 from the frame pointer it saved and raises it again: the
/// frame pointer is the header's own, so the displacement from the entry address
/// is known on both sides of the move.
#[test]
fn a_loop_that_lowers_the_stack_pointer_from_the_frame_pointer_keeps_its_name() {
    let ir = FunctionIr {
        function_id: 42,
        name: "loopLowersStackPointerFromFramePointer".to_string(),
        entry_va: 0x18000,
        blocks: vec![
            blk(
                0,
                0x18000,
                vec![stmt(0x18000, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                1,
                0x18004,
                vec![
                    stmt(0x18004, "str x0, [x15, #8]"),
                    cbz(0x18008, "x3", 0x19000),
                ],
                vec![2, 3],
            ),
            blk(
                2,
                0x1800c,
                vec![
                    stmt(0x1800c, "mov x29, x15"),
                    stmt(0x18010, "sub x15, x29, #0x10"),
                    stmt(0x18014, "add x15, x15, #0x10"),
                ],
                vec![1],
            ),
            blk(
                3,
                0x19000,
                vec![stmt(0x19000, "str x1, [x15, #8]"), ret(0x19004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("sp[-8] = reg0;"),
        "x15 is lowered from x29 and raised back, so the header names its slot:\n{out}"
    );
}

/// The same restore, but x29 holds a value loaded from memory rather than the
/// saved stack pointer, so the move into x15 says nothing about the entry
/// address: following it would name a slot from an unknown value.
#[test]
fn a_loop_that_restores_the_stack_pointer_from_a_loaded_frame_pointer_stays_unnamed() {
    let ir = FunctionIr {
        function_id: 43,
        name: "loopRestoresLoadedFramePointer".to_string(),
        entry_va: 0x1a000,
        blocks: vec![
            blk(
                0,
                0x1a000,
                vec![stmt(0x1a000, "sub x15, x15, #0x10")],
                vec![1],
            ),
            blk(
                1,
                0x1a004,
                vec![
                    stmt(0x1a004, "str x0, [x15, #8]"),
                    cbz(0x1a008, "x3", 0x1b000),
                ],
                vec![2, 3],
            ),
            blk(
                2,
                0x1a00c,
                vec![
                    stmt(0x1a00c, "ldp x29, x30, [x15, #0x10]"),
                    stmt(0x1a010, "mov x15, x29"),
                ],
                vec![1],
            ),
            blk(
                3,
                0x1b000,
                vec![stmt(0x1b000, "str x1, [x15, #8]"), ret(0x1b004)],
                Vec::new(),
            ),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "x29 was loaded inside the loop, so the restore names no slot:\n{out}"
    );
}

/// The frame offset must be measured from the address the header's entries
/// agree on, not the branch point's. Both arms lower x15 by the same amount, so
/// the branch point's x15 is not the header's entry address: reading the offset
/// there makes the latch look like it restores the entry address when it leaves
/// x15 short, and the header would name a slot no path reaches.
#[test]
fn a_loop_header_measures_the_frame_from_its_entry_address() {
    let ir = FunctionIr {
        function_id: 44,
        name: "loopHeaderMeasuresFrameFromEntry".to_string(),
        entry_va: 0x1c000,
        blocks: vec![
            blk(
                0,
                0x1c000,
                vec![
                    stmt(0x1c000, "stp x29, x30, [x15, #-0x10]!"),
                    stmt(0x1c004, "mov x29, x15"),
                    stmt(0x1c008, "sub x15, x15, #0x20"),
                    cbz(0x1c00c, "x1", 0x1c014),
                ],
                vec![1, 2],
            ),
            blk(
                1,
                0x1c010,
                vec![stmt(0x1c010, "sub x15, x15, #0x10")],
                vec![3],
            ),
            blk(
                2,
                0x1c014,
                vec![stmt(0x1c014, "sub x15, x15, #0x10")],
                vec![3],
            ),
            blk(
                3,
                0x1c018,
                vec![
                    stmt(0x1c018, "str x0, [x15, #8]"),
                    cbz(0x1c01c, "x3", 0x1d000),
                ],
                vec![4, 5],
            ),
            blk(
                4,
                0x1c020,
                vec![
                    stmt(0x1c020, "mov x15, x29"),
                    stmt(0x1c024, "sub x15, x15, #0x20"),
                ],
                vec![3],
            ),
            blk(5, 0x1d000, vec![ret(0x1d000)], Vec::new()),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "the latch leaves x15 short of the entry address the arms agree on:\n{out}"
    );
}

/// A back edge must restore x29 as well as x15: only the first iteration enters
/// the header with the frame offset the forward edges gave it. The latch restores
/// x15 from x29 and then loads x29 from memory, so from the second iteration x29
/// holds no address and the restore says nothing. Only the first iteration puts
/// x15 back, so the header names no slot.
#[test]
fn a_loop_whose_back_edge_loses_the_frame_pointer_stays_unnamed() {
    let ir = FunctionIr {
        function_id: 45,
        name: "loopBackEdgeLosesFramePointer".to_string(),
        entry_va: 0x1e000,
        blocks: vec![
            blk(
                0,
                0x1e000,
                vec![
                    stmt(0x1e000, "stp x29, x30, [x15, #-0x10]!"),
                    stmt(0x1e004, "mov x29, x15"),
                    stmt(0x1e008, "sub x15, x15, #0x20"),
                ],
                vec![1],
            ),
            blk(
                1,
                0x1e00c,
                vec![
                    stmt(0x1e00c, "str x0, [x15, #8]"),
                    cbz(0x1e010, "x3", 0x1f000),
                ],
                vec![2, 3],
            ),
            blk(
                2,
                0x1e014,
                vec![
                    stmt(0x1e014, "sub x15, x29, #0x20"),
                    stmt(0x1e018, "ldp x29, x30, [x15, #0x10]"),
                ],
                vec![1],
            ),
            blk(3, 0x1f000, vec![ret(0x1f000)], Vec::new()),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("reg15.f8 = reg0;"),
        "the back edge does not restore x29, so the second iteration names no slot:\n{out}"
    );
}

/// The same restore, but the latch never overwrites x29, so every iteration
/// enters the header with the frame offset its forward edges gave it and puts x15
/// back: the header names its slot. This is the shape the recoveries rely on.
#[test]
fn a_loop_that_restores_the_frame_pointer_on_every_iteration_keeps_its_name() {
    let ir = FunctionIr {
        function_id: 46,
        name: "loopRestoresFramePointerEveryIteration".to_string(),
        entry_va: 0x20000,
        blocks: vec![
            blk(
                0,
                0x20000,
                vec![
                    stmt(0x20000, "stp x29, x30, [x15, #-0x10]!"),
                    stmt(0x20004, "mov x29, x15"),
                    stmt(0x20008, "sub x15, x15, #0x20"),
                ],
                vec![1],
            ),
            blk(
                1,
                0x2000c,
                vec![
                    stmt(0x2000c, "str x0, [x15, #8]"),
                    cbz(0x20010, "x3", 0x21000),
                ],
                vec![2, 3],
            ),
            blk(
                2,
                0x20014,
                vec![stmt(0x20014, "sub x15, x29, #0x20")],
                vec![1],
            ),
            blk(3, 0x21000, vec![ret(0x21000)], Vec::new()),
        ],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        out.contains("while (true) {"),
        "the header structures as a loop:\n{out}"
    );
    assert!(
        out.contains("sp[-0x28] = reg0;"),
        "x29 is the header's own frame on every iteration, so the header names its slot:\n{out}"
    );
}

/// The loop's follow is reached from the header's entries, so it holds the
/// address they agree on, and none where they disagree; never the branch point's.
#[test]
fn a_loop_follow_takes_the_stack_pointer_its_entries_agree_on() {
    let with_store = |taken: &str, not_taken: &str| {
        let mut ir = loop_header_stack_pointer_ir(taken, not_taken);
        ir.blocks[5] = blk(
            5,
            0xd000,
            vec![stmt(0xd000, "str x1, [x15, #8]"), ret(0xd004)],
            Vec::new(),
        );
        emit_pseudocode(&ir, &HashMap::new()).source
    };
    let agreeing = with_store("sub x15, x15, #0x10", "sub x15, x15, #0x10");
    assert!(
        agreeing.contains("sp[-8] = slot0;"),
        "both entries leave x15 at SP-0x10, and so does the loop:\n{agreeing}"
    );
    let disagreeing = with_store("sub x15, x15, #0x10", "sub x15, x15, #0x20");
    assert!(
        disagreeing.contains("reg15.f8 = slot0;"),
        "x15 after the loop is either SP-0x10 or SP-0x20, so it stays unnamed:\n{disagreeing}"
    );
}

/// An if/else whose arms push different amounts, both landing on a loop header
/// that stores through x15 and is closed by a latch back edge.
fn loop_header_stack_pointer_ir(taken: &str, not_taken: &str) -> FunctionIr {
    FunctionIr {
        function_id: 33,
        name: "loopHeaderStackPointer".to_string(),
        entry_va: 0xa000,
        blocks: vec![
            blk(0, 0xa000, vec![cbz(0xa000, "x1", 0xb000)], vec![1, 2]),
            blk(1, 0xa004, vec![stmt(0xa004, taken)], vec![3]),
            blk(2, 0xb000, vec![stmt(0xb000, not_taken)], vec![3]),
            blk(
                3,
                0xc000,
                vec![stmt(0xc000, "str x0, [x15, #8]"), cbz(0xc004, "x3", 0xd000)],
                vec![4, 5],
            ),
            blk(4, 0xc008, vec![stmt(0xc008, "sub x3, x3, #1")], vec![3]),
            blk(5, 0xd000, vec![ret(0xd000)], Vec::new()),
        ],
    }
}

/// A value loaded from a stack slot is that slot's contents, not an address. In
/// `ldr x0, [x15]; ldur x4, [x0, #-1]` the machine reads the tag word of
/// whatever object the slot holds; folding the loaded value as an address would
/// print `sp[-0x29]`, a slot no store reaches.
#[test]
fn a_loaded_stack_slot_is_not_folded_as_an_address() {
    let ir = FunctionIr {
        function_id: 32,
        name: "loadedSlotIsNotAnAddress".to_string(),
        entry_va: 0x9000,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0x9000,
            instrs: vec![
                stmt(0x9000, "sub x15, x15, #0x28"),
                stmt(0x9004, "ldr x0, [x15]"),
                stmt(0x9008, "ldur x4, [x0, #-1]"),
                stmt(0x900c, "mov x0, x4"),
                ret(0x9010),
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(
        !out.contains("sp[-0x29]"),
        "the loaded value must not be folded as an address:\n{out}"
    );
    assert!(
        out.contains("(sp[-0x28])._tag"),
        "the tag word of the object in SP-0x28:\n{out}"
    );
}
