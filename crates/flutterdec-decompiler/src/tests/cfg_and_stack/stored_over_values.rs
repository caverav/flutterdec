// A register is bound to the text of the place it was loaded from. Once that
// place is stored to, the text names the new value and the register still holds
// the old one, so every fixture below reads a register after such a store.

fn lines_at(va: u64, sources: &[&str]) -> Vec<LlirInstr> {
    sources
        .iter()
        .enumerate()
        .map(|(i, src)| {
            let (op, target) = match src.split_whitespace().next() {
                Some("bl") => (IROp::Call, src.trim_start_matches("bl ").to_string()),
                Some("ret") => (IROp::Return, String::new()),
                Some("b") => (IROp::Jump, src.trim_start_matches("b ").to_string()),
                Some(m) if m.starts_with("b.") || m.starts_with("cb") => (
                    IROp::Branch,
                    src.rsplit(' ').next().unwrap_or_default().to_string(),
                ),
                _ => (IROp::Other, String::new()),
            };
            LlirInstr {
                va: va + 4 * i as u64,
                op,
                src: (*src).to_string(),
                target,
            }
        })
        .collect()
}

fn stored_over(blocks: Vec<BasicBlock>) -> String {
    emit_pseudocode(
        &FunctionIr {
            function_id: 910,
            name: "storedOver".to_string(),
            entry_va: 0x1000,
            blocks,
        },
        &HashMap::new(),
    )
    .source
}

fn body(source: &str) -> Vec<&str> {
    source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("dynamic "))
        .collect()
}

#[test]
fn a_post_increment_returns_the_value_from_before_the_store() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "ldur x0, [x1, #7]",
                "add x2, x0, #1",
                "stur x2, [x1, #7]",
                "ret",
            ],
        ),
        vec![],
    )]);
    assert_eq!(
        body(&out),
        [
            "final t1 = slot0.f8;",
            "slot0.f8 = (slot0.f8 + 1);",
            "return t1;",
            "}"
        ],
        "{out}"
    );
}

#[test]
fn an_argument_loaded_from_a_reused_stack_slot_keeps_the_old_value() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "stur x1, [x29, #-0x10]",
                "bl #0x2000",
                "ldur x1, [x29, #-0x10]",
                "stur x0, [x29, #-0x10]",
                "bl #0x3000",
                "ldur x0, [x29, #-0x10]",
                "ret",
            ],
        ),
        vec![],
    )]);
    let lines = body(&out);
    let call = lines
        .iter()
        .position(|line| line.contains("fn_0x3000("))
        .unwrap_or_else(|| panic!("no second call:\n{out}"));
    let argument = lines[call]
        .split_once("fn_0x3000(")
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(args, _)| args)
        .expect("an argument list");
    let saved = lines
        .iter()
        .position(|line| line.starts_with(&format!("final {argument} = ")))
        .unwrap_or_else(|| panic!("`{argument}` is not a saved value:\n{out}"));
    assert!(saved < call - 1, "saved before the slot is reused:\n{out}");
}

#[test]
fn a_register_stored_back_to_its_own_slot_reads_as_the_slot() {
    let out = stored_over(vec![
        blk(
            0,
            0x1000,
            lines_at(
                0x1000,
                &[
                    "stur x1, [x29, #-0x10]",
                    "ldur x3, [x29, #-0x10]",
                    "sub x0, x3, #1",
                    "stur x0, [x29, #-0x10]",
                    "cbz x2, #0x1030",
                ],
            ),
            vec![1, 2],
        ),
        blk(1, 0x1014, lines_at(0x1014, &["ret"]), vec![]),
        blk(
            2,
            0x1030,
            lines_at(0x1030, &["mov x0, #2", "ret"]),
            vec![],
        ),
    ]);
    assert_eq!(
        body(&out),
        [
            "tmp1 = slot0;",
            "tmp1 = (tmp1 - 1);",
            "if (slot1 == 0) {",
            "return 2;",
            "}",
            "return tmp1;",
            "}"
        ],
        "{out}"
    );
}

#[test]
fn a_comparison_made_before_the_store_keeps_its_operand() {
    let out = stored_over(vec![
        blk(
            0,
            0x1000,
            lines_at(
                0x1000,
                &[
                    "ldur x0, [x1, #7]",
                    "cmp x0, #5",
                    "stur x2, [x1, #7]",
                    "b.eq #0x1020",
                ],
            ),
            vec![1, 2],
        ),
        blk(
            1,
            0x1010,
            lines_at(0x1010, &["mov x0, #1", "ret"]),
            vec![],
        ),
        blk(
            2,
            0x1020,
            lines_at(0x1020, &["mov x0, #2", "ret"]),
            vec![],
        ),
    ]);
    assert!(out.contains("final t1 = slot0.f8;"), "{out}");
    assert!(out.contains("if (t1 "), "{out}");
}

#[test]
fn the_second_half_of_a_pair_store_reads_the_value_from_before_the_first() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "ldur x3, [x1, #7]",
                "stp x2, x3, [x1, #7]",
                "mov x0, x2",
                "ret",
            ],
        ),
        vec![],
    )]);
    assert!(out.contains("final t1 = slot0.f8;"), "{out}");
    assert!(out.contains("slot0.f16 = t1;"), "{out}");
}

#[test]
fn a_value_nothing_reads_again_is_not_saved() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "ldur x3, [x1, #7]",
                "stur x2, [x1, #7]",
                "mov x3, x2",
                "mov x0, x3",
                "ret",
            ],
        ),
        vec![],
    )]);
    assert_eq!(body(&out), ["slot0.f8 = slot1;", "return slot1;", "}"], "{out}");
}

fn loaded_then_stored_in_one_arm(load: &str, store: &str) -> String {
    stored_over(vec![
        blk(0, 0x1000, lines_at(0x1000, &[load]), vec![1]),
        blk(1, 0x1010, lines_at(0x1010, &["cbz x3, #0x1030"]), vec![2, 3]),
        blk(2, 0x1020, lines_at(0x1020, &[store]), vec![3]),
        blk(3, 0x1030, lines_at(0x1030, &["mov x0, x4", "ret"]), vec![]),
    ])
}

#[test]
fn a_store_in_one_arm_is_not_read_back_through_an_older_load_after_the_join() {
    for (load, store) in [
        ("ldur x4, [x1, #7]", "stur x2, [x1, #7]"),
        ("ldur x4, [x1, #0xf]", "stp x2, x3, [x1, #7]"),
        ("ldur x4, [x29, #-8]", "stur x2, [x29, #-8]"),
        ("ldr x4, [x1, x3, lsl #3]", "str x2, [x1, x3, lsl #3]"),
    ] {
        let out = loaded_then_stored_in_one_arm(load, store);
        let (_, storing_arm) = out.split_once("else {").expect(&out);
        let (_, saved) = storing_arm.split_once("final t1 = ").expect(&out);
        let (place, after_load) = saved.split_once(';').expect(&out);
        let (between, after_store) = after_load
            .split_once(&format!("{place} = "))
            .expect(&out);
        assert!(between.trim().is_empty(), "`{load}` then `{store}`:\n{out}");
        assert!(after_store.contains(" = t1;"), "`{load}` then `{store}`:\n{out}");
    }
}

#[test]
fn a_store_to_another_place_leaves_the_load_readable_after_the_join() {
    let out = loaded_then_stored_in_one_arm("ldur x4, [x1, #7]", "stur x2, [x1, #0x57]");
    assert!(out.contains("return slot0.f8;"), "{out}");
}

#[test]
fn a_store_in_a_loop_body_is_not_read_back_through_a_load_from_before_the_loop() {
    let out = stored_over(vec![
        blk(
            0,
            0x1000,
            lines_at(0x1000, &["ldur x4, [x1, #7]"]),
            vec![1],
        ),
        blk(
            1,
            0x1010,
            lines_at(0x1010, &["cmp x4, #5", "b.eq #0x1030"]),
            vec![2, 3],
        ),
        blk(
            2,
            0x1020,
            lines_at(0x1020, &["stur x2, [x1, #7]", "b #0x1010"]),
            vec![1],
        ),
        blk(
            3,
            0x1030,
            lines_at(0x1030, &["mov x0, x4", "ret"]),
            vec![],
        ),
    ]);
    assert!(out.contains("while (true) {"), "{out}");
    let (before_loop, loop_and_after) = out.split_once("while (true) {").expect(&out);
    assert!(before_loop.contains("tmp1 = slot0.f8;"), "{out}");
    assert_eq!(loop_and_after.matches("slot0.f8").count(), 1, "only the store:\n{out}");
    assert!(loop_and_after.contains("return tmp1;"), "{out}");
}

#[test]
fn a_jump_in_a_later_block_goes_through_the_field_value_from_before_the_store() {
    let mut jump = lines_at(0x1010, &["br x3"]);
    jump[0].op = IROp::Jump;
    jump[0].target = "x3".to_string();
    let out = stored_over(vec![
        blk(
            0,
            0x1000,
            lines_at(
                0x1000,
                &["ldur x3, [x1, #7]", "stur xzr, [x1, #7]", "cbz x2, #0x1020"],
            ),
            vec![1, 2],
        ),
        blk(1, 0x1010, jump, vec![]),
        blk(2, 0x1020, lines_at(0x1020, &["mov x0, #2", "ret"]), vec![]),
    ]);
    assert!(out.contains("final t1 = slot0.f8;"), "{out}");
    assert!(out.contains("return tailCall(t1);"), "{out}");
}

#[test]
fn a_comparison_branched_on_in_a_later_block_keeps_its_operand() {
    let out = stored_over(vec![
        blk(
            0,
            0x1000,
            lines_at(
                0x1000,
                &[
                    "ldur x3, [x1, #7]",
                    "cmp x3, #5",
                    "stur x2, [x1, #7]",
                    "b #0x1010",
                ],
            ),
            vec![1],
        ),
        blk(1, 0x1010, lines_at(0x1010, &["b.eq #0x1030"]), vec![2, 3]),
        blk(2, 0x1020, lines_at(0x1020, &["mov x0, #1", "ret"]), vec![]),
        blk(3, 0x1030, lines_at(0x1030, &["mov x0, #2", "ret"]), vec![]),
    ]);
    assert!(out.contains("final t1 = slot0.f8;"), "{out}");
    assert!(out.contains("if (t1 "), "{out}");
}

#[test]
fn a_value_read_after_a_call_that_preserves_its_register_is_saved() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "ldur x19, [x1, #7]",
                "stur x2, [x1, #7]",
                "bl #0x2000",
                "mov x0, x19",
                "ret",
            ],
        ),
        vec![],
    )]);
    assert!(out.contains("final t1 = slot0.f8;"), "{out}");
    assert!(out.contains("return t1;"), "{out}");
}

fn stored_over_around_a_stub(writes_result: bool, loaded: &str) -> String {
    let load = format!("ldur {loaded}, [x1, #7]");
    let read = format!("mov x0, {loaded}");
    let ir = FunctionIr {
        function_id: 911,
        name: "storedOverAroundStub".to_string(),
        entry_va: 0x1000,
        blocks: vec![blk(
            0,
            0x1000,
            lines_at(
                0x1000,
                &[&load, "stur x2, [x1, #7]", "bl #0x2000", &read, "ret"],
            ),
            vec![],
        )],
    };
    let symbol_names = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbol_names);
    emitter.register_arguments = taking(&ir, &["x1", "x2"]);
    emitter.runtime_stubs = Cow::Owned(HashMap::from([(
        0x2000,
        RuntimeStubEffect {
            writes_result,
            preserves_registers: true,
        },
    )]));
    emitter.emit().source
}

#[test]
fn a_value_read_after_a_stub_that_saves_registers_is_saved() {
    let out = stored_over_around_a_stub(false, "x4");
    assert!(out.contains("final t1 = slot0.f8;"), "{out}");
    assert!(out.contains("return t1;"), "{out}");
}

/// `blr x30` to a stub whose `Code` was loaded from pool slot 5, with the store
/// before or after that load.
fn stored_over_around_a_pool_stub(preserves_registers: bool, sources: &[&str]) -> String {
    let mut instrs = lines_at(0x1000, sources);
    for ins in &mut instrs {
        if ins.src.starts_with("blr") {
            ins.op = IROp::Call;
            ins.target = "x30".to_string();
        } else if ins.src.contains(", [x27") {
            ins.op = IROp::LoadPool;
            ins.target = "pool[5]".to_string();
        }
    }
    let ir = FunctionIr {
        function_id: 912,
        name: "storedOverAroundPoolStub".to_string(),
        entry_va: 0x1000,
        blocks: vec![blk(0, 0x1000, instrs, vec![])],
    };
    let symbol_names = HashMap::from([(0x2000, "allocate_mint_stub".to_string())]);
    let mut emitter = FuncEmitter::new(&ir, &symbol_names);
    emitter.register_arguments = taking(&ir, &["x1", "x2"]);
    emitter.pool_semantic_hints = Cow::Owned(HashMap::from([(
        5,
        PoolSemanticHint {
            target_va: Some(0x2000),
            ..Default::default()
        },
    )]));
    emitter.runtime_stubs = Cow::Owned(HashMap::from([(
        0x2000,
        RuntimeStubEffect {
            writes_result: true,
            preserves_registers,
        },
    )]));
    emitter.emit().source
}

#[test]
fn a_value_read_after_a_stub_called_through_the_pool_is_saved() {
    let load_after_the_store = [
        "ldur x8, [x1, #7]",
        "stur x2, [x1, #7]",
        "x30, [x27, #0x28]",
        "ldur x30, [x30, #7]",
        "blr x30",
        "mov x0, x8",
        "ret",
    ];
    let load_before_the_store = [
        "x30, [x27, #0x28]",
        "ldur x30, [x30, #7]",
        "ldur x8, [x1, #7]",
        "stur x2, [x1, #7]",
        "blr x30",
        "mov x0, x8",
        "ret",
    ];
    for sources in [load_after_the_store, load_before_the_store] {
        let out = stored_over_around_a_pool_stub(true, &sources);
        assert!(out.contains("final t1 = slot0.f8;"), "{out}");
        assert!(out.contains("allocate_mint_stub();"), "{out}");
        assert!(out.contains("return t1;"), "{out}");

        let out = stored_over_around_a_pool_stub(false, &sources);
        assert!(!out.contains("= slot0.f8;"), "{out}");
    }
}

#[test]
fn a_stub_target_loaded_from_the_place_stored_to_is_saved() {
    let sources = [
        "x16, [x27, #0x28]",
        "ldur x30, [x16, #7]",
        "stur x2, [x16, #7]",
        "blr x30",
        "ret",
    ];
    let out = stored_over_around_a_pool_stub(true, &sources);
    assert!(out.contains("final t1 = pool[5].f8;"), "{out}");
}

/// `kDartVolatileCpuRegs` (`runtime/vm/constants_arm64.h`) is R0 to R14. The assembler uses
/// TMP and TMP2, R18 is volatile off Fuchsia, and the call writes LR.
#[test]
fn a_call_keeps_only_the_registers_dart_code_preserves() {
    for n in (0..=30).filter(|n| pinned_value(&format!("x{n}")).is_none()) {
        let set = format!("mov x{n}, x1");
        let read = format!("mov x0, x{n}");
        let sources = [set.as_str(), "bl 0x9000", &read, "ret"];
        let out = stored_over(vec![blk(0, 0x1000, lines_at(0x1000, &sources), vec![])]);
        let preserved = n == 15 || (19..=29).contains(&n);
        assert_eq!(out.contains("return slot0;"), preserved, "x{n}\n{out}");
    }
}

#[test]
fn a_value_the_stub_result_replaces_is_not_saved() {
    let out = stored_over_around_a_stub(true, "x0");
    assert!(!out.contains("= slot0.f8;"), "{out}");
}

#[test]
fn a_pool_load_ends_the_life_of_the_value_before_it() {
    let mut instrs = lines_at(
        0x1000,
        &[
            "ldur x3, [x1, #7]",
            "stur x2, [x1, #7]",
            "x3, [x27, #0x28]",
            "mov x0, x3",
            "ret",
        ],
    );
    instrs[2].op = IROp::LoadPool;
    instrs[2].target = "pool[5]".to_string();
    let out = stored_over(vec![blk(0, 0x1000, instrs, vec![])]);
    assert!(!out.contains("= slot0.f8;"), "{out}");
}

#[test]
fn a_string_that_spells_a_place_does_not_mention_it() {
    assert!(!mentions_place(r#"f("slot0.f8")"#, ".f8"));
    assert!(!mentions_place("pool[7 /* field: Widget.f8 */]", ".f8"));
    assert!(mentions_place(r#"f("slot0.f8", slot0.f8)"#, ".f8"));
    assert!(mentions_place("pool[7 /* field: Widget.x */].f8", "pool[7 /* field: Widget.x */].f8"));
    assert!(!mentions_place("slot0.f80", ".f8"));
}

#[test]
fn a_popped_frame_pointer_is_not_saved() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "ldp x29, x30, [x15], #0x10",
                "str x2, [x15, #-0x10]",
                "mov x15, x29",
                "ret",
            ],
        ),
        vec![],
    )]);
    assert!(!out.contains("final t1"), "{out}");
}
