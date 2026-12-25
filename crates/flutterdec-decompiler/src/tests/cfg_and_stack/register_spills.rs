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
        ["stp x1, x3, [x15, #-0x10]!", "bl 0x9000", "ldp x3, x1, [x15], #0x10"].as_slice(),
        &["str x1, [x15, #-0x10]!", "bl 0x9000", "ldr x1, [x15], #8"],
        &["str w1, [x15, #-8]!", "bl 0x9000", "ldr w1, [x15], #8"],
        &["str x1, [x15, #-8]!", "bl 0x9000", "str x0, [x15]", "ldr x1, [x15], #8"],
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
    assert!(out.contains("= slot2;"), "{out}");
}
