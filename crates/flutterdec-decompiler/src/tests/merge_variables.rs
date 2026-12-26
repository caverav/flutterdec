use super::*;

/// `x2 == 0` picks `taken`; both arms go on to `after`.
fn two_arms(taken: &[&str], not_taken: &[&str], after: &[&str]) -> String {
    stored_over(vec![
        blk(0, 0x1000, lines_at(0x1000, &["cbz x2, 0x1200"]), vec![1, 2]),
        blk(1, 0x1100, lines_at(0x1100, not_taken), vec![3]),
        blk(2, 0x1200, lines_at(0x1200, taken), vec![3]),
        blk(3, 0x1300, lines_at(0x1300, after), vec![]),
    ])
}

/// `entry`, then `latch` for as long as `x7` is not zero, then `after`.
fn counted_loop(entry: &[&str], latch: &[&str], after: &[&str]) -> String {
    stored_over(vec![
        blk(0, 0x1000, lines_at(0x1000, entry), vec![1]),
        blk(1, 0x1100, lines_at(0x1100, &["cbz x7, 0x1300"]), vec![2, 3]),
        blk(2, 0x1200, lines_at(0x1200, latch), vec![1]),
        blk(3, 0x1300, lines_at(0x1300, after), vec![]),
    ])
}

#[test]
fn a_loop_prints_the_update_of_a_value_that_lives_in_a_register() {
    let out = counted_loop(
        &["mov x3, #0"],
        &["mul x3, x3, x5", "eor x3, x3, x2", "sub x7, x7, #1"],
        &["mov x0, x3", "ret"],
    );
    let (entry, looped) = out.split_once("while (true) {").expect(&out);
    assert!(entry.contains("tmp1 = 0;"), "{out}");
    assert!(looped.contains("tmp1 = ((tmp1 * slot3) ^ slot1);"), "{out}");
    assert!(looped.contains("return tmp1;"), "{out}");
}

#[test]
fn a_value_two_arms_disagree_on_is_assigned_in_each() {
    let out = two_arms(
        &["mov x3, #9"],
        &["mov x3, #7"],
        &["stur x3, [x1, #7]", "ret"],
    );
    let (taken, not_taken) = out.split_once("else {").expect(&out);
    assert!(taken.contains("tmp1 = 9;"), "{out}");
    assert!(not_taken.contains("tmp1 = 7;"), "{out}");
    assert!(not_taken.contains("slot0.f8 = tmp1;"), "{out}");
}

#[test]
fn a_value_every_path_agrees_on_needs_no_variable() {
    for (set, value) in [("mov x3, #7", "7"), ("ldr x3, [x26, #0x48]", "thread.f72")] {
        let out = two_arms(
            &[set, "stur x5, [x1, #15]"],
            &[set],
            &["stur x3, [x1, #7]", "ret"],
        );
        assert!(out.contains(&format!("slot0.f8 = {value};")), "{out}");
        assert!(!out.contains("tmp"), "{out}");
    }
}

/// The call changes `x9` and `d6`, so past the merge their names mean either of two values.
#[test]
fn a_value_that_names_a_register_is_assigned_even_if_every_path_spells_it_the_same() {
    for (compute, register, value) in [
        ("add x3, x9, #1", "x3", "(reg9 + 1)"),
        ("fadd d0, d6, d7", "d0", "(d6 + d7)"),
    ] {
        let store = format!("stur {register}, [x19, #7]");
        let out = two_arms(&["bl 0x9000", compute], &[compute], &[&store, "ret"]);
        assert_eq!(out.matches(&format!(" = {value};")).count(), 2, "{out}");
        assert!(!out.contains(&format!("reg19.f8 = {value};")), "{out}");
    }
}

/// `t1` is declared in the body of the loop.
#[test]
fn a_call_result_is_not_named_past_the_loop_that_makes_it() {
    let out = stored_over(vec![
        blk(
            0,
            0x1100,
            lines_at(0x1100, &["bl 0x9000", "cbz x19, 0x1400"]),
            vec![1, 3],
        ),
        blk(
            1,
            0x1200,
            lines_at(0x1200, &["cbz x20, 0x1400"]),
            vec![2, 3],
        ),
        blk(2, 0x1300, lines_at(0x1300, &["b 0x1100"]), vec![0]),
        blk(
            3,
            0x1400,
            lines_at(0x1400, &["stur x0, [x23, #7]", "ret"]),
            vec![],
        ),
    ]);
    let (looped, after) = out.split_once("\n  }\n").expect(&out);
    assert_eq!(looped.matches("resultTmp1 = t1;").count(), 2, "{out}");
    assert!(after.contains("reg23.f8 = resultTmp1;"), "{out}");
}

/// The back edge assigns both at once, so neither may read the other's new value.
#[test]
fn registers_a_loop_swaps_are_assigned_through_a_saved_value() {
    let out = counted_loop(
        &["mov x3, #1", "mov x5, #2"],
        &["mov x6, x3", "mov x3, x5", "mov x5, x6", "sub x7, x7, #1"],
        &["stp x3, x5, [x1, #7]", "ret"],
    );
    let (_, looped) = out.split_once("while (true) {").expect(&out);
    let latch: Vec<&str> = looped
        .lines()
        .map(str::trim)
        .filter(|line| line.contains("t1") || line.contains("tmp1 = "))
        .collect();
    assert_eq!(
        latch,
        ["final t1 = tmp1;", "tmp1 = resultTmp2;", "resultTmp2 = t1;"],
        "{out}"
    );
}

/// A call takes every argument register by its liveness, but prints only those with
/// evidence of an argument, and a variable that is only assigned says nothing.
#[test]
fn a_variable_nothing_reads_is_not_printed() {
    let out = two_arms(&["mov x7, #9"], &["mov x7, #7"], &["bl 0x9000", "ret"]);
    assert!(out.contains("fn_0x9000()"), "{out}");
    assert!(!out.contains("tmp"), "{out}");
}

/// The body is rendered again until the variables settle.
#[test]
fn a_call_is_counted_once_however_many_rounds_print_it() {
    let ir = FunctionIr {
        function_id: 914,
        name: "calledBeforeAMerge".to_string(),
        entry_va: 0x1000,
        blocks: vec![
            blk(
                0,
                0x1000,
                lines_at(0x1000, &["bl 0x9000", "cbz x19, 0x1200"]),
                vec![1, 2],
            ),
            blk(1, 0x1100, lines_at(0x1100, &["mov x3, #7"]), vec![3]),
            blk(2, 0x1200, lines_at(0x1200, &["mov x3, #9"]), vec![3]),
            blk(
                3,
                0x1300,
                lines_at(0x1300, &["stur x3, [x20, #7]", "ret"]),
                vec![],
            ),
        ],
    };
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains("reg20.f8 = tmp1;"),
        "{}",
        artifact.source
    );
    assert_eq!(artifact.total_calls, 1);
}

#[test]
fn a_register_the_function_never_writes_is_not_given_a_variable() {
    let out = counted_loop(&[], &["stur x9, [x1, #7]", "sub x7, x7, #1"], &["ret"]);
    assert!(out.contains("slot0.f8 = reg9;"), "{out}");
}

/// Whatever the call left in `x3` is not the 9 of the other path, nor anything the
/// code could mean to read.
#[test]
fn a_register_a_call_leaves_undefined_on_one_path_is_not_given_a_variable() {
    let out = two_arms(
        &["mov x3, #9"],
        &["bl 0x9000"],
        &["stur x3, [x22, #7]", "ret"],
    );
    assert!(!out.contains("= 9;"), "{out}");
    assert!(out.contains("= reg3"), "{out}");
}

/// The function is entered at the header, so the entry is an edge no block has.
#[test]
fn a_loop_headed_by_the_entry_block_starts_from_the_argument() {
    let out = stored_over(vec![
        blk(
            0,
            0x1000,
            lines_at(0x1000, &["sub x2, x2, #1", "cbnz x2, 0x1000"]),
            vec![1, 0],
        ),
        blk(1, 0x1100, lines_at(0x1100, &["mov x0, x2", "ret"]), vec![]),
    ]);
    let (entry, looped) = out.split_once("while (true) {").expect(&out);
    assert!(entry.contains("tmp1 = slot1;"), "{out}");
    assert!(looped.contains("tmp1 = (tmp1 - 1);"), "{out}");
}

#[test]
fn a_value_naming_a_register_an_arm_writes_does_not_cross_the_merge() {
    let past_an_arm = |write: &str| {
        stored_over(vec![
            blk(0, 0x1000, lines_at(0x1000, &["add x3, x9, #1"]), vec![1]),
            blk(1, 0x1100, lines_at(0x1100, &["cbz x2, 0x1300"]), vec![2, 3]),
            blk(
                2,
                0x1200,
                lines_at(0x1200, &[write, "stur x9, [x1, #15]"]),
                vec![3],
            ),
            blk(
                3,
                0x1300,
                lines_at(0x1300, &["stur x3, [x1, #7]", "ret"]),
                vec![],
            ),
        ])
    };
    let out = past_an_arm("mov x10, #3");
    assert!(out.contains("slot0.f8 = (reg9 + 1);"), "{out}");
    let out = past_an_arm("mov x9, #3");
    assert!(!out.contains("slot0.f8 = (reg9 + 1);"), "{out}");
}

/// The pushed value comes back, but `x9` does not, so its name no longer stands for
/// what the value was computed from.
#[test]
fn a_pushed_value_naming_a_register_does_not_outlive_a_call() {
    let out = stored_over(vec![blk(
        0,
        0x1000,
        lines_at(
            0x1000,
            &[
                "add x3, x9, #1",
                "str x3, [x15, #-8]!",
                "bl 0x9000",
                "ldr x3, [x15], #8",
                "stur x3, [x22, #7]",
                "ret",
            ],
        ),
        vec![],
    )]);
    assert!(!out.contains(".f8 = (reg9 + 1);"), "{out}");
}

#[test]
fn a_variable_is_declared_with_a_literal_type_only_when_every_path_gives_it() {
    let declared = |other: &str| two_arms(&["mov x3, #9"], &[other], &["stur x3, [x1, #7]", "ret"]);
    let out = declared("mov x3, #7");
    assert!(out.contains("int tmp1;"), "{out}");
    let out = declared("mov x3, x5");
    assert!(out.contains("dynamic tmp1;"), "{out}");
}

#[test]
fn a_variable_of_a_double_is_not_declared_an_integer() {
    let out = counted_loop(
        &["fmov d0, #2.00000000"],
        &["fadd d0, d0, d1", "fmul d0, d0, d2", "sub x7, x7, #1"],
        &["stur d0, [x1, #7]", "ret"],
    );
    assert!(out.contains("tmp1 = ((tmp1 + dslot1) * dslot2);"), "{out}");
    assert!(out.contains("dynamic tmp1;"), "{out}");
}

/// The handler goes on to the body's merge from two arms of its own.
#[test]
fn a_handler_assigns_what_its_arms_disagree_on_before_each_jump() {
    let entry = [
        "stp x29, x30, [x15, #-0x10]!",
        "mov x29, x15",
        "cbz x2, 0x1200",
    ];
    let handler = ["sub x15, x29, #0x20", "cbz x0, 0x1600"];
    let out = stored_over(vec![
        blk(0, 0x1000, lines_at(0x1000, &entry), vec![1, 2]),
        blk(1, 0x1100, lines_at(0x1100, &["mov x3, #7"]), vec![3]),
        blk(2, 0x1200, lines_at(0x1200, &["mov x3, #9"]), vec![3]),
        blk(
            3,
            0x1300,
            lines_at(0x1300, &["stur x3, [x22, #7]", "ret"]),
            vec![],
        ),
        blk(4, 0x1400, lines_at(0x1400, &handler), vec![5, 6]),
        blk(
            5,
            0x1500,
            lines_at(0x1500, &["mov x3, #11", "b 0x1300"]),
            vec![3],
        ),
        blk(
            6,
            0x1600,
            lines_at(0x1600, &["mov x3, #13", "b 0x1300"]),
            vec![3],
        ),
    ]);
    let (body, listed) = out.split_once("// exception handlers:").expect(&out);
    assert!(
        body.contains("tmp1 = 7;") && body.contains("tmp1 = 9;"),
        "{out}"
    );
    assert!(!body.contains("tmp2 = "), "{out}");
    // The body's variable belongs to the body's paths, so the listing has its own.
    assert_eq!(
        listed.matches("dynamic tmp2;").count() + listed.matches("int tmp2;").count(),
        1,
        "{out}"
    );
    assert!(listed.contains("tmp2 = 11;\n  goto L3;"), "{out}");
    assert!(listed.contains("tmp2 = 13;\n  goto L3;"), "{out}");
    assert!(listed.contains("null.f8 = tmp2;"), "{out}");
    assert!(!listed.contains("tmp1"), "{out}");
}

/// The runtime hands a handler `x0` and `x1` only, so an arm that leaves `x3` alone
/// leaves whatever the throw found in it.
#[test]
fn a_register_a_handler_starts_without_is_not_given_a_variable() {
    let entry = [
        "stp x29, x30, [x15, #-0x10]!",
        "mov x29, x15",
        "cbz x2, 0x1300",
    ];
    let handler = ["sub x15, x29, #0x20", "cbz x0, 0x1300"];
    let out = stored_over(vec![
        blk(0, 0x1000, lines_at(0x1000, &entry), vec![1, 2]),
        blk(1, 0x1100, lines_at(0x1100, &["ret"]), vec![]),
        blk(
            2,
            0x1300,
            lines_at(0x1300, &["stur x3, [x22, #7]", "ret"]),
            vec![],
        ),
        blk(3, 0x1400, lines_at(0x1400, &handler), vec![4, 2]),
        blk(
            4,
            0x1500,
            lines_at(0x1500, &["mov x3, #11", "b 0x1300"]),
            vec![2],
        ),
    ]);
    let (_, listed) = out.split_once("// exception handlers:").expect(&out);
    assert!(listed.contains("null.f8 = reg3;"), "{out}");
    assert!(!listed.contains("= 11;"), "{out}");
}

/// Blocks 1 and 2 are a cycle entered at both, so the function is listed. Block 4
/// falls through to 5, and `unreached` is a block no path from the entry reaches.
fn listed_with(unreached: Option<BasicBlock>) -> String {
    let mut blocks = vec![
        blk(0, 0x1000, lines_at(0x1000, &["cbz x2, 0x1200"]), vec![1, 2]),
        blk(1, 0x1100, lines_at(0x1100, &["sub x7, x7, #1"]), vec![2]),
        blk(2, 0x1200, lines_at(0x1200, &["cbz x7, 0x1100"]), vec![1, 3]),
        blk(3, 0x1300, lines_at(0x1300, &["cbz x5, 0x1500"]), vec![4, 5]),
        blk(4, 0x1400, lines_at(0x1400, &["mov x3, #7"]), vec![5]),
        blk(
            5,
            0x1500,
            lines_at(0x1500, &["stur x3, [x22, #7]", "ret"]),
            vec![],
        ),
    ];
    blocks.extend(unreached);
    let out = stored_over(blocks);
    assert!(out.contains("// unstructured control flow"), "{out}");
    out
}

#[test]
fn a_listed_block_assigns_before_it_falls_through() {
    let out = listed_with(None);
    let (before, after) = out.split_once("  L5:").expect(&out);
    assert!(before.trim_end().ends_with("= 7;"), "{out}");
    assert!(!after.contains("reg3") && !after.contains("slot2"), "{out}");
}

#[test]
fn a_register_an_unreached_jump_brings_is_not_given_a_variable() {
    let out = listed_with(Some(blk(
        6,
        0x1600,
        lines_at(0x1600, &["b 0x1300"]),
        vec![3],
    )));
    assert!(out.contains("null.f8 = reg3;"), "{out}");
    assert!(!out.contains("= 7;"), "{out}");
}

/// Only text the emitter wrote counts as a read.
#[test]
fn a_variable_named_inside_a_string_is_not_read() {
    let ir = FunctionIr {
        function_id: 911,
        name: "namedInAString".to_string(),
        entry_va: 0x1000,
        blocks: vec![
            blk(0, 0x1000, lines_at(0x1000, &["cbz x2, 0x1200"]), vec![1, 2]),
            blk(1, 0x1100, lines_at(0x1100, &["mov x7, #7"]), vec![3]),
            blk(2, 0x1200, lines_at(0x1200, &["mov x7, #9"]), vec![3]),
            blk(
                3,
                0x1300,
                [
                    vec![LlirInstr {
                        va: 0x1300,
                        op: IROp::LoadPool,
                        src: "x6, [x27, #0x40]".to_string(),
                        target: "pool[8]".to_string(),
                    }],
                    lines_at(0x1304, &["stur x6, [x1, #7]", "bl 0x9000", "ret"]),
                ]
                .concat(),
                vec![],
            ),
        ],
    };
    let hints = HashMap::from([(8, "local_j3_x7".to_string())]);
    let out = emit_pseudocode_with_pool_hints(&ir, &HashMap::new(), &hints).source;
    assert!(out.contains("\"local_j3_x7\""), "{out}");
    assert!(!out.contains("= 7;") && !out.contains("= 9;"), "{out}");
}

#[test]
fn a_branch_to_the_next_block_assigns_whichever_way_it_goes() {
    let out = stored_over(vec![
        blk(
            0,
            0x1000,
            lines_at(0x1000, &["mov x3, #0", "cbz x2, 0x1008"]),
            vec![1],
        ),
        blk(1, 0x1008, lines_at(0x1008, &["cbz x7, 0x1300"]), vec![2, 3]),
        blk(
            2,
            0x1200,
            lines_at(0x1200, &["add x3, x3, #1", "sub x7, x7, #1"]),
            vec![1],
        ),
        blk(3, 0x1300, lines_at(0x1300, &["mov x0, x3", "ret"]), vec![]),
    ]);
    let (entry, looped) = out.split_once("while (true) {").expect(&out);
    assert!(entry.contains("tmp1 = 0;"), "{out}");
    assert!(!entry.contains("if ("), "{out}");
    assert!(looped.contains("tmp1 = (tmp1 + 1);"), "{out}");
}
