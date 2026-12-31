/// `if (slot1 == 0) { slow } return slot0;`, where `slow` is the out-of-line path.
fn returned_past_a_slow_path(slow: &[&str]) -> String {
    let blocks = vec![
        blk(0, 0x1000, lines_at(0x1000, &["cbz x2, 0x3000"]), vec![1, 2]),
        blk(1, 0x1004, lines_at(0x1004, &["mov x0, x1", "ret"]), vec![]),
        blk(2, 0x3000, lines_at(0x3000, slow), vec![1]),
    ];
    stored_over(blocks)
}

#[test]
fn a_register_spilled_around_a_call_keeps_its_value() {
    for slow in [
        ["str x1, [x15, #-8]!", "bl 0x9000", "ldr x1, [x15], #8"].as_slice(),
        &[
            "str q0, [x15, #-0x10]!",
            "stp x1, x3, [x15, #-0x10]!",
            "bl 0x9000",
            "mov x5, x0",
            "ldp x1, x3, [x15], #0x10",
            "ldr q0, [x15], #0x10",
        ],
    ] {
        let out = returned_past_a_slow_path(slow);
        assert!(out.contains("return slot0;"), "{out}");
    }
}

/// The value also comes back inside the slow path, not only past it.
#[test]
fn a_popped_register_reads_as_what_was_pushed() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "add x4, x1, #1",
                "str x4, [x15, #-8]!",
                "bl 0x9000",
                "ldr x4, [x15], #8",
                "mov x0, x4",
                "ret",
            ],
        ),
        vec![],
    )]);
    assert!(out.contains("return (slot0 + 1);"), "{out}");
}

#[test]
fn a_pop_that_does_not_undo_the_push_is_a_write() {
    for slow in [
        [
            "stp x1, x3, [x15, #-0x10]!",
            "bl 0x9000",
            "ldp x3, x1, [x15], #0x10",
        ]
        .as_slice(),
        &["str x1, [x15, #-0x10]!", "bl 0x9000", "ldr x1, [x15], #8"],
        &["str w1, [x15, #-8]!", "bl 0x9000", "ldr w1, [x15], #8"],
        &[
            "str x1, [x15, #-8]!",
            "bl 0x9000",
            "str x0, [x15]",
            "ldr x1, [x15], #8",
        ],
        &["str x1, [x15, #-8]!", "bl 0x9000", "add x15, x15, #8"],
    ] {
        let out = returned_past_a_slow_path(slow);
        assert!(!out.contains("return slot0;"), "{slow:?}\n{out}");
    }
}

/// `identical` with a number check takes its operands from the slots the caller
/// pushes and then pops, so those stores are the only place they appear.
#[test]
fn only_the_push_of_a_float_register_is_left_out() {
    let out = returned_past_a_slow_path(&[
        "str q0, [x15, #-0x10]!",
        "stp x1, x3, [x15, #-0x10]!",
        "bl 0x9000",
        "ldp x1, x3, [x15], #0x10",
        "ldr q0, [x15], #0x10",
    ]);
    assert!(!out.contains("q0"), "{out}");
    assert!(out.contains("= slot0;"), "{out}");
    assert!(out.contains("= reg3;"), "{out}");
}

/// A slow path that only calls such a stub takes no register with it past the merge.
#[test]
fn a_register_keeps_its_value_past_a_stub_that_saves_registers() {
    let returned = |register: &str, writes_result, preserves_registers| {
        let ir = FunctionIr {
            function_id: 913,
            name: "pastAStub".to_string(),
            entry_va: 0x1000,
            blocks: vec![
                blk(
                    0,
                    0x1000,
                    lines_at(0x1000, &["mov x0, x1", "mov x16, x1"]),
                    vec![1],
                ),
                blk(1, 0x1008, lines_at(0x1008, &["cbz x2, 0x3000"]), vec![2, 3]),
                blk(
                    2,
                    0x100c,
                    lines_at(0x100c, &[&format!("mov x0, {register}"), "ret"]),
                    vec![],
                ),
                blk(3, 0x3000, lines_at(0x3000, &["bl 0x9000"]), vec![2]),
            ],
        };
        let symbol_names = HashMap::new();
        let mut emitter = FuncEmitter::new(&ir, &symbol_names);
        emitter.register_arguments = taking(&ir, &["x1", "x2"]);
        emitter.runtime_stubs = Cow::Owned(HashMap::from([(
            0x9000,
            RuntimeStubEffect {
                writes_result,
                preserves_registers,
            },
        )]));
        emitter.emit().source
    };
    for (register, writes_result, preserves_registers, kept) in [
        ("x1", false, true, true),
        ("x0", false, true, true),
        ("x0", true, true, false),
        ("x16", false, true, false),
        ("x1", false, false, false),
    ] {
        let out = returned(register, writes_result, preserves_registers);
        assert_eq!(
            out.contains("return slot0;"),
            kept,
            "{register} {writes_result} {preserves_registers}\n{out}"
        );
    }
}

/// The barriers that push registers around their call, before a `ret` and in a loop.
#[test]
fn a_write_barrier_changes_no_register() {
    for guarded in [
        "str x30, [x15, #-8]!; bl #0x9000; ldr x30, [x15], #8",
        "stp x0, x2, [x15, #-0x10]!; mov x2, x1; mov x0, x5; \
         ldr x30, [x26, #0x620]; blr x30; ldp x0, x2, [x15], #0x10",
    ] {
        let store = |done: usize| {
            format!(
                "stur w5, [x1, #7]; ldurb w16, [x1, #-1]; ldurb w17, [x5, #-1]; \
                 and x16, x17, x16, lsr #2; tst x16, x28, lsr #32; b.eq #{done:#x}; {guarded}"
            )
        };
        let printed =
            |code: &str| emit_pseudocode(&assembled(0x1000, code), &HashMap::new()).source;

        let done = 0x1020 + 4 * guarded.split("; ").count();
        let out = printed(&format!(
            "mov x0, x2; cbz x3, #{done:#x}; {}; ret",
            store(done)
        ));
        assert_eq!(out.matches("return slot1;").count(), 1, "{out}");

        let done = done + 4;
        let out = printed(&format!(
            "sub x15, x15, #0x10; str x2, [x15, #8]; cbz x3, #{:#x}; {}; b #0x1004; ret",
            done + 4,
            store(done)
        ));
        assert!(out.contains("while (true) {"), "{out}");
        assert!(out.contains("sp[-8] = slot1;"), "{out}");
    }
}
