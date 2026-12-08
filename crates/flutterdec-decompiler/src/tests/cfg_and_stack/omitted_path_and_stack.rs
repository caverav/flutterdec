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

/// A value loaded from a stack slot is that slot's contents, not an address.
/// Both used to print `sp[N]`, so the next dereference folded the loaded value
/// as an address: `ldr x0, [x15]; ldur x4, [x0, #-1]` printed `sp[-0x29]`, a
/// slot no store reaches. The machine reads the tag word of whatever object
/// SP-0x28 holds.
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
