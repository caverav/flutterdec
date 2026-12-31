/// The body of a function that runs `sources` and stores `stored` in a field.
fn stored_float(sources: &[&str], stored: &str) -> String {
    let store = format!("stur {stored}, [x1, #7]");
    let lines: Vec<&str> = sources
        .iter()
        .copied()
        .chain([store.as_str(), "ret"])
        .collect();
    stored_over(vec![blk(0, 0x1000, lines_at(0x1000, &lines), vec![])])
}

#[test]
fn a_double_reads_as_the_expression_that_computes_it() {
    for (sources, stored, expected) in [
        (
            ["fmov d1, #2.00000000", "fadd d0, d2, d1"].as_slice(),
            "d0",
            "(dslot2 + 2.0)",
        ),
        (&["fsub d0, d1, d2"], "d0", "(dslot1 - dslot2)"),
        (&["fmul d0, d1, d2"], "d0", "(dslot1 * dslot2)"),
        (&["fdiv d0, d1, d2"], "d0", "(dslot1 / dslot2)"),
        (&["fneg d0, d1"], "d0", "(-dslot1)"),
        (
            &["fmov d1, #2.00000000", "fneg d2, d1", "fneg d0, d2"],
            "d0",
            "(-(-2.0))",
        ),
        (&["fsqrt d0, d1"], "d0", "sqrt(dslot1)"),
        (
            &["ldur d1, [x2, #0xf]", "mov v0.16b, v1.16b"],
            "d0",
            "slot1.f16",
        ),
        (&["eor v0.16b, v0.16b, v0.16b"], "d0", "0.0"),
        (&["scvtf d0, x2"], "d0", "toDouble(slot1)"),
        (&["scvtf d0, w2"], "d0", "toDouble(signExtend(slot1, 32))"),
        (
            &["sbfx x3, x2, #1, #0x1f", "scvtf d0, w3"],
            "d0",
            "toDouble(smiUntag(slot1))",
        ),
        (&["fcvt s0, d1"], "s0", "toFloat32(dslot1)"),
        (&["ldur s1, [x2, #7]", "fcvt d0, s1"], "d0", "slot1.f8"),
        (&["fcvtzs x0, d1"], "x0", "truncateToInt(dslot1)"),
        (&["fcvtms x0, d1"], "x0", "floorToInt(dslot1)"),
        (&["fcvtps x0, d1"], "x0", "ceilToInt(dslot1)"),
        (&["fmov x0, d1"], "x0", "doubleToBits(dslot1)"),
        (&["mov x0, v1.d[0]"], "x0", "doubleToBits(dslot1)"),
        (&["mov v0.16b, v1.16b"], "d0", "dslot1"),
        (&["fmov d0, x2"], "d0", "bitsToDouble(slot1)"),
    ] {
        let out = stored_float(sources, stored);
        let expected = format!("slot0.f8 = {expected};");
        assert!(out.contains(&expected), "{sources:?}: `{expected}`\n{out}");
    }
}

/// `fadd s0, s1, s2` rounds to single precision and a lane write keeps the other lanes, so
/// neither may read as a plain expression, nor as what the register held before.
#[test]
fn an_unmodelled_float_write_leaves_no_value() {
    for (write, stored) in [
        ("fadd s0, s1, s2", "s0"),
        ("mov v0.d[1], v1.d[0]", "d0"),
        ("fadd v0.2d, v1.2d, v2.2d", "d0"),
        ("fmadd d0, d1, d2, d3", "d0"),
    ] {
        let out = stored_float(&["fmov d0, #2.00000000", write], stored);
        assert!(
            out.contains(&format!("slot0.f8 = {stored};")),
            "{write}\n{out}"
        );
    }
}

#[test]
fn a_pool_immediate_loaded_into_a_float_register_is_a_double() {
    let stored = |register: &str, immediate: Option<&str>| {
        let mut instrs = lines_at(
            0x1000,
            &[
                &format!("ldr {register}, [x27, #0x38]"),
                &format!("stur {register}, [x1, #7]"),
                "ret",
            ],
        );
        instrs[0].op = IROp::LoadPool;
        instrs[0].src = format!("{register}, [x27, #0x38]");
        instrs[0].target = "pool[5]".to_string();
        let ir = FunctionIr {
            function_id: 920,
            name: "pooledDouble".to_string(),
            entry_va: 0x1000,
            blocks: vec![blk(0, 0x1000, instrs, vec![])],
        };
        let hints = HashMap::from([(
            5,
            PoolSemanticHint {
                selector: None,
                owner_class: None,
                library_uri: None,
                target_va: None,
                field: None,
                immediate: immediate.map(str::to_string),
            },
        )]);
        emit_pseudocode_with_pool_context(&ir, &HashMap::new(), &HashMap::new(), &hints).source
    };
    for (register, immediate, expected) in [
        (
            "d0",
            Some("4607182418800017408 (0x3ff0000000000000)"),
            "slot0.f8 = 1.0;",
        ),
        (
            "d0",
            Some("-4616189618054758400 (0xbff0000000000000)"),
            "slot0.f8 = -1.0;",
        ),
        ("d0", Some("0"), "slot0.f8 = 0.0;"),
        (
            "d0",
            Some("9218868437227405312 (0x7ff0000000000000)"),
            "slot0.f8 = double.infinity;",
        ),
        ("d0", None, "slot0.f8 = pool[5];"),
        (
            "x0",
            Some("4607182418800017408 (0x3ff0000000000000)"),
            "slot0.f8 = pool[5 /* imm: 4607182418800017408 (0x3ff0000000000000) */];",
        ),
    ] {
        let out = stored(register, immediate);
        assert!(out.contains(expected), "{register} {immediate:?}\n{out}");
    }
}

#[test]
fn a_call_leaves_only_its_result_in_the_float_registers() {
    let around = |register: &str| {
        let set = format!("fmov {register}, #2.00000000");
        stored_float(&[&set, "bl 0x9000"], register)
    };
    let out = around("d0");
    assert!(
        out.contains("final t1 = ") && out.contains(".f8 = t1;"),
        "{out}"
    );
    let out = around("d1");
    assert!(out.contains(".f8 = d1;"), "{out}");
}

/// Past the merge `d6` names whichever value arrived, so a text that says `d6` for the
/// value from before the branch may not be carried over it. No argument is passed in it, so
/// its name is the register's.
#[test]
fn a_value_naming_a_float_register_an_arm_writes_does_not_cross_the_merge() {
    let past_an_arm = |write: &str| {
        stored_over(vec![
            blk(0, 0x1000, lines_at(0x1000, &["fadd d0, d6, d7"]), vec![1]),
            blk(1, 0x1004, lines_at(0x1004, &["cbz x2, 0x1010"]), vec![2, 3]),
            blk(
                2,
                0x1008,
                lines_at(0x1008, &[write, "stur d3, [x3, #7]"]),
                vec![3],
            ),
            blk(
                3,
                0x1010,
                lines_at(0x1010, &["stur d0, [x1, #7]", "ret"]),
                vec![],
            ),
        ])
    };
    let out = past_an_arm("fmov d6, #2.00000000");
    let (without_write, with_write) = out.split_once("else {").expect(&out);
    assert!(without_write.contains("tmp1 = (d6 + d7);"), "{out}");
    assert!(with_write.contains("tmp1 = d0;"), "{out}");
    assert!(out.contains("slot0.f8 = tmp1;"), "{out}");
    let out = past_an_arm("fmov d3, #2.00000000");
    assert!(out.contains("slot0.f8 = (d6 + d7);"), "{out}");
}

/// An arm that computes a double shows it where something reads it, and otherwise must
/// not read as empty.
#[test]
fn an_arm_that_only_computes_a_double_says_so() {
    let stored_after = |store: &str| {
        stored_over(vec![
            blk(0, 0x1000, lines_at(0x1000, &["cbz x2, 0x1008"]), vec![1, 2]),
            blk(1, 0x1004, lines_at(0x1004, &["fmul d0, d1, d2"]), vec![2]),
            blk(2, 0x1008, lines_at(0x1008, &[store, "ret"]), vec![]),
        ])
    };
    let out = stored_after("stur d0, [x1, #7]");
    assert!(out.contains("tmp1 = (dslot1 * dslot2);"), "{out}");
    assert!(!out.contains("not lifted"), "{out}");
    let out = stored_after("stur d3, [x1, #7]");
    assert!(out.contains("// 1 instructions not lifted"), "{out}");
}

#[test]
fn a_function_that_leaves_a_double_returns_it() {
    let returned = |sources: &[&str]| {
        let lines: Vec<&str> = sources.iter().copied().chain(["ret"]).collect();
        stored_over(vec![blk(0, 0x1000, lines_at(0x1000, &lines), vec![])])
    };
    for (sources, expected) in [
        (
            ["mov x0, x1", "fmov d0, #2.00000000"].as_slice(),
            "return 2.0;",
        ),
        (
            &["fmov d0, #2.00000000", "fadd d0, d0, d1"],
            "return (2.0 + dslot1);",
        ),
        (&["fmul s0, s1, s2"], "return d0;"),
        (&["fmov d0, #2.00000000", "mov x0, x1"], "return slot0;"),
        (
            &["mov x0, x1", "fmov d0, #2.00000000", "stur d0, [x0, #7]"],
            "return slot0;",
        ),
        (&["mov x0, x1", "ldr q0, [x15], #0x10"], "return slot0;"),
        (&["mov x0, x1", "fmov d1, #2.00000000"], "return slot0;"),
    ] {
        let out = returned(sources);
        assert!(out.contains(expected), "{sources:?}: `{expected}`\n{out}");
    }
}

#[test]
fn every_return_of_a_function_agrees_on_the_register() {
    let arms = |other: &[&str]| {
        let other: Vec<&str> = other.iter().copied().chain(["ret"]).collect();
        stored_over(vec![
            blk(0, 0x1000, lines_at(0x1000, &["cbz x2, 0x1100"]), vec![1, 2]),
            blk(
                1,
                0x1004,
                lines_at(0x1004, &["fmov d0, #2.00000000", "ret"]),
                vec![],
            ),
            blk(2, 0x1100, lines_at(0x1100, &other), vec![]),
        ])
    };
    let out = arms(&["bl 0x9000"]);
    assert!(
        out.contains("return 2.0;") && out.contains("return t1;"),
        "{out}"
    );
    let out = arms(&["fmov d0, #1.00000000", "stur d0, [x1, #7]"]);
    assert!(
        out.contains("return 2.0;") && out.contains("return 1.0;"),
        "{out}"
    );
    let out = arms(&["mov x0, x1"]);
    assert!(
        !out.contains("return 2.0;") && out.contains("return slot0;"),
        "{out}"
    );
}
