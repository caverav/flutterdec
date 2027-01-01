use super::*;

const PROLOGUE: &str = "stp x29, x30, [x15, #-0x10]!; mov x29, x15; sub x15, x15, #0x20";

/// The first function, in a program that holds the others too. 0x2000, in `pool[5]`, is
/// named `callee`. 0x5000 and 0x6000 are runtime stubs, and only the first leaves the
/// registers alone. `pool[8]` and `pool[9]` are the names `growable` and `x1`.
fn first_of(functions: &[(u64, &str)]) -> String {
    let ir: Vec<FunctionIr> = functions
        .iter()
        .map(|(va, source)| assembled(*va, source))
        .collect();
    let callee = PoolSemanticHint {
        target_va: Some(0x2000),
        ..Default::default()
    };
    let stub = |preserves_registers| RuntimeStubEffect {
        writes_result: true,
        preserves_registers,
    };
    let names = [(0x2000, "callee"), (0x5000, "box_stub"), (0x6000, "stub")];
    emit_program_with_callees(
        &ir[..1],
        &ir[1..],
        &names.map(|(va, name)| (va, name.to_string())).into(),
        &[(8, "growable"), (9, "x1")]
            .map(|(index, name)| (index, name.to_string()))
            .into(),
        &HashMap::from([(5, callee)]),
        &HashMap::from([(0x5000, stub(true)), (0x6000, stub(false))]),
    )
    .remove(0)
    .source
}

fn parameters(source: &str) -> &str {
    let header = source.lines().find(|line| line.starts_with("dynamic "));
    header
        .and_then(|line| line.split_once('(')?.1.strip_suffix(") {"))
        .unwrap_or_else(|| panic!("no signature:\n{source}"))
}

/// The statements of the first function, which is entered as compiled Dart code is.
fn body_calling(source: &str, callee: &str) -> Vec<String> {
    let source = format!("{PROLOGUE}; {source}");
    let out = first_of(&[
        (0x1000, &source),
        (0x2000, callee),
        (0x5000, "ret"),
        (0x6000, "ret"),
    ]);
    out.lines()
        .map(|line| line.trim().trim_end_matches(';').to_string())
        .skip_while(|line| !line.starts_with("dynamic "))
        .skip(1)
        .take_while(|line| line != "}")
        .collect()
}

#[test]
fn a_function_declares_the_slots_it_reads() {
    for (source, declared) in [
        ("ldr x0, [x29, #0x10]; ret", "dynamic stack0"),
        // The last argument is in the lowest slot.
        (
            "ldr x0, [x29, #0x18]; ret",
            "dynamic stack1, dynamic stack0",
        ),
        (
            "ldp x0, x1, [x29, #0x10]; add x0, x0, x1; ret",
            "dynamic stack1, dynamic stack0",
        ),
        (
            "ldr x1, [x29, #0x10]; ldr d0, [x29, #0x18]; str d0, [x1, #7]; ret",
            "double stack1, dynamic stack0",
        ),
        (
            "mov x0, #2; add x5, x29, w0, sxtw #2; ldr x0, [x5, #0x10]; ret",
            "dynamic stack1, dynamic stack0",
        ),
        (
            "ldr x0, [x29, #0x10]; add x0, x0, x1; ret",
            "dynamic slot0, dynamic stack0",
        ),
        // In an exception handler.
        ("ret; ldr x0, [x29, #0x10]; ret", "dynamic stack0"),
        // The saved frame record, a local, and half of a slot.
        ("ldr x0, [x29, #8]; ret", ""),
        ("ldr x0, [x29, #-8]; ret", ""),
        ("ldr w0, [x29, #0x10]; ret", ""),
    ] {
        let out = first_of(&[(0x1000, &format!("{PROLOGUE}; {source}"))]);
        assert_eq!(parameters(&out), declared, "{source}:\n{out}");
    }
    let without_frame = first_of(&[(0x1000, "ldr x0, [x15, #8]; ret")]);
    assert_eq!(parameters(&without_frame), "dynamic stack1, dynamic stack0");
    assert!(without_frame.contains("return stack1;"), "{without_frame}");
}

#[test]
fn a_function_declares_what_it_finds_through_the_arguments_descriptor() {
    // The value of the named argument in this pool slot, or null.
    let named = |pool_index: u64| {
        format!(
            "ldur w0, [x4, #0x13]; ldur w2, [x4, #0x1f]; add x2, x2, x28, lsl #32; \
             ldr x16, [x27, #0x50] // pool[{pool_index}]; cmp w2, w16; b.ne #0x1038; \
             ldur w3, [x4, #0x23]; sub w1, w0, w3; add x0, x29, w1, sxtw #2; \
             ldr x0, [x0, #8]; ret; mov x0, x22; ret"
        )
    };
    for (source, declared, returned) in [
        // The third argument, whose position is twice that in the count.
        (
            "ldur w0, [x4, #0x13]; sub x3, x0, #4; add x1, x29, w3, sxtw #2; \
             ldr x0, [x1, #8]; ret"
                .to_string(),
            "dynamic param2",
            "param2",
        ),
        // The same after a stub that leaves the descriptor alone.
        (
            "bl #0x5000; ldur w0, [x4, #0x13]; sub x3, x0, #4; add x1, x29, w3, sxtw #2; \
             ldr x0, [x1, #8]; ret"
                .to_string(),
            "dynamic param2",
            "param2",
        ),
        (
            "ldur w0, [x4, #0x17]; add x1, x29, w0, sxtw #2; ldr x0, [x1, #0x10]; \
             ldr x1, [x29, #0x10]; ret"
                .to_string(),
            "dynamic typeArguments, dynamic stack0",
            "typeArguments",
        ),
        (named(8), "{dynamic growable}", "growable"),
        // Spelled like a register, which has an alias.
        (named(9), "{dynamic x1}", "x1"),
        // A name the pool has no text for.
        (named(3), "{dynamic named3}", "named3"),
    ] {
        let out = first_of(&[(0x1000, &format!("{PROLOGUE}; {source}"))]);
        assert_eq!(parameters(&out), declared, "{source}:\n{out}");
        assert!(out.contains(&format!("return {returned};")), "{out}");
    }
}

/// The count is in the result register of the stub, or in one that no stub saves.
#[test]
fn a_stub_that_preserves_registers_leaves_neither_its_result_nor_its_scratch_alone() {
    for count in ["0", "16"] {
        let out = first_of(&[(
            0x1000,
            &format!(
                "{PROLOGUE}; ldur w{count}, [x4, #0x13]; bl #0x5000; sub x3, x{count}, #4; \
                 add x1, x29, w3, sxtw #2; ldr x0, [x1, #8]; ret"
            ),
        )]);
        assert_eq!(parameters(&out), "", "{out}");
    }
}

/// Two named arguments, the second one required, so nothing looks at its name.
#[test]
fn a_required_argument_does_not_get_the_name_of_the_one_before_it() {
    let out = first_of(&[(
        0x1000,
        &format!(
            "{PROLOGUE}; ldur w0, [x4, #0x13]; ldur w2, [x4, #0x1f]; \
             ldr x16, [x27, #0x50] // pool[8]; cmp w2, w16; b.ne #0x1034; \
             ldur w3, [x4, #0x23]; sub w1, w0, w3; add x5, x29, w1, sxtw #2; \
             ldr x5, [x5, #8]; str x5, [x29, #-8]; \
             ldur w3, [x4, #0x2b]; sub w1, w0, w3; add x5, x29, w1, sxtw #2; \
             ldr x0, [x5, #8]; ret"
        ),
    )]);
    assert_eq!(parameters(&out), "{dynamic growable}", "{out}");
    assert_eq!(out.matches("= growable;").count(), 1, "{out}");
    assert!(!out.contains("return growable;"), "{out}");
}

#[test]
fn a_store_to_an_incoming_slot_writes_the_parameter() {
    for frame in ["", "stp x29, x30, [x15, #-0x10]!; mov x29, x15; "] {
        let slot = if frame.is_empty() {
            "x15"
        } else {
            "x29, #0x10"
        };
        let source = format!("{frame}mov x1, #5; str x1, [{slot}]; ldr x0, [{slot}]; ret");
        let out = first_of(&[(0x1000, &source)]);
        let body = "(int stack0) {\n  stack0 = 5;\n  return stack0;\n}";
        assert!(out.contains(body), "{out}");
    }
}

#[test]
fn a_function_declares_the_slots_its_calls_agree_on() {
    let passes_two = "stp x1, x2, [x15]; bl #0x1000; ret";
    let passes_one = "str x1, [x15]; bl #0x1000; ret";
    for (source, other_caller, declared) in [
        ("ret", passes_two, "dynamic stack1, dynamic stack0"),
        (
            "ldr x0, [x29, #0x10]; ret",
            passes_two,
            "dynamic stack1, dynamic stack0",
        ),
        ("ret", passes_one, ""),
        ("ldr x0, [x29, #0x10]; ret", passes_one, "dynamic stack0"),
        // It asks how many it got, so a call may leave some out.
        ("ldur w0, [x4, #0x13]; ret", passes_two, ""),
    ] {
        let out = first_of(&[
            (0x1000, &format!("{PROLOGUE}; {source}")),
            (0x3000, passes_two),
            (0x4000, other_caller),
        ]);
        assert_eq!(parameters(&out), declared, "{source} | {other_caller}");
    }
}

#[test]
fn a_call_passes_the_slots_it_fills() {
    for (source, callee, lines) in [
        (
            "mov x1, #3; mov x2, #4; stp x2, x1, [x15]; bl #0x2000; ret",
            "ret",
            &["final t1 = callee(3, 4)", "return t1"][..],
        ),
        (
            "mov x1, #3; mov x2, #4; str x2, [x15]; bl #0x2000; ret",
            "mov x0, x1; ret",
            &["final t1 = callee(3, 4)", "return t1"],
        ),
        (
            "fmov d0, #1.00000000; str d0, [x15]; bl #0x2000; ret",
            "ret",
            &["final t1 = callee(1.0)", "return t1"],
        ),
        (
            "mov x3, #4; str x3, [x15]; \
             ldr x5, [x27, #0x38] // pool[5]; ldur x5, [x5, #7]; blr x5; ret",
            "ret",
            &[
                "final t1 = callee(4); // indirect via: indirectTarget5, \
                 target: pool[5].f8, target_va: 0x2000",
                "return t1",
            ],
        ),
        // A closure and a switchable call take nothing in registers.
        (
            "mov x3, #4; stp x3, x1, [x15]; ldur x2, [x1, #0x1f]; blr x2; ret",
            "ret",
            &[
                "final t1 = cachedTarget(slot0, 4); // target: slot0.f32, \
                 indirect via: cachedTarget",
                "return t1",
            ],
        ),
        (
            "mov x3, #4; stp x3, x1, [x15]; ldr x0, [x15, #8]; \
             add x16, x27, #0x38; ldp x5, x30, [x16]; blr x30; ret",
            "ret",
            &[
                "final t1 = poolOff[64](slot0, 4); // indirect via: dispatchTarget",
                "return t1",
            ],
        ),
        // A stub that leaves the registers alone runs before the call, or one that does not.
        (
            "mov x2, #4; str x2, [x15]; bl #0x5000; bl #0x2000; ret",
            "ret",
            &["final t1 = box_stub()", "final t2 = callee(4)", "return t2"],
        ),
        (
            "mov x2, #4; str x2, [x15]; bl #0x6000; bl #0x2000; ret",
            "ret",
            &[
                "sp[-0x30] = 4",
                "final t1 = stub()",
                "final t2 = callee()",
                "return t2",
            ],
        ),
        // The slot below it is empty, so this is no list of arguments.
        (
            "mov x2, #4; str x2, [x15, #8]; bl #0x2000; ret",
            "ret",
            &["sp[-0x28] = 4", "final t1 = callee()", "return t1"],
        ),
    ] {
        assert_eq!(body_calling(source, callee), lines, "{source}");
    }
}

#[test]
fn a_store_stays_when_the_call_does_not_say_all_it_does() {
    for (source, lines) in [
        // Read after the call, right there or on one of the paths from it.
        (
            "mov x2, #4; str x2, [x15]; bl #0x2000; ldr x0, [x15]; ret",
            &["sp[-0x30] = 4", "final t1 = callee(4)", "return sp[-0x30]"][..],
        ),
        (
            "mov x2, #4; str x2, [x15]; bl #0x2000; cbz x0, #0x1020; ret; ldr x0, [x15]; ret",
            &[
                "sp[-0x30] = 4",
                "final t1 = callee(4)",
                "if (t1 == 0) {",
                "return sp[-0x30]",
            ],
        ),
        // Read by the load that takes the slot off the stack.
        (
            "mov x2, #4; str x2, [x15]; bl #0x2000; ldr x0, [x15], #8; ret",
            &["sp[-0x30] = 4", "final t1 = callee(4)", "return sp[-0x30]"],
        ),
        // Read after a stub that leaves the slots alone.
        (
            "mov x2, #4; str x2, [x15]; bl #0x2000; bl #0x5000; ldr x0, [x15]; ret",
            &[
                "sp[-0x30] = 4",
                "final t1 = callee(4)",
                "final t2 = box_stub()",
                "return sp[-0x30]",
            ],
        ),
        // The second store leaves part of the first.
        (
            "mov x2, #0x100; str x2, [x15]; mov x3, #1; strb w3, [x15]; bl #0x2000; ret",
            &[
                "sp[-0x30] = 0x100",
                "sp[-0x30] = 1",
                "final t1 = callee(sp[-0x30])",
                "return t1",
            ],
        ),
        (
            "mov x2, #0x100; str x2, [x15]; mov x3, #1; str w3, [x15]; bl #0x2000; ret",
            &[
                "sp[-0x30] = 0x100",
                "sp[-0x30] = 1",
                "final t1 = callee(sp[-0x30])",
                "return t1",
            ],
        ),
        (
            "mov x1, #4; mov x2, #5; stp x1, x2, [x15]; mov x3, #1; strh w3, [x15, #7]; \
             bl #0x2000; ret",
            &[
                "sp[-0x30] = 4",
                "sp[-0x28] = 5",
                "sp[-0x29] = 1",
                "final t1 = callee(sp[-0x28], sp[-0x30])",
                "return t1",
            ],
        ),
        (
            "mov x2, #4; str x2, [x15]; bl #0x2000; mov x3, #5; str w3, [x15]; \
             ldr w0, [x15, #4]; ret",
            &[
                "sp[-0x30] = 4",
                "final t1 = callee(4)",
                "sp[-0x30] = 5",
                "return sp[-0x2c]",
            ],
        ),
        // The store after the call leaves the upper half of the second slot.
        (
            "mov x1, #4; mov x2, #5; stp x1, x2, [x15]; bl #0x2000; mov x3, #6; \
             stur x3, [x15, #4]; ldr w0, [x15, #0xc]; ret",
            &[
                "sp[-0x30] = 4",
                "sp[-0x28] = 5",
                "final t1 = callee(5, 4)",
                "sp[-0x2c] = 6",
                "return sp[-0x24]",
            ],
        ),
        // Two halves of one slot.
        (
            "mov x1, #4; mov x2, #5; stp w1, w2, [x15]; bl #0x2000; ret",
            &[
                "sp[-0x30] = 4",
                "sp[-0x2c] = 5",
                "final t1 = callee()",
                "return t1",
            ],
        ),
        // A native call gets the address of its slots.
        (
            "mov x2, #4; str x2, [x15]; add x2, x15, #0; bl #0x2000; ret",
            &["sp[-0x30] = 4", "final t1 = callee()", "return t1"],
        ),
        // Each load reads what the store before it left.
        (
            "mov x2, #4; stp x2, x2, [x15]; bl #0x2000; mov x3, #5; str x3, [x15]; \
             ldr x1, [x15]; bl #0x2000; ret",
            &[
                "final t1 = callee(4, 4)",
                "final t2 = callee(5)",
                "return t2",
            ],
        ),
        // The call shows what the second store left.
        (
            "mov x2, #4; str x2, [x15]; mov x2, #5; str x2, [x15]; bl #0x2000; ret",
            &["sp[-0x30] = 4", "final t1 = callee(5)", "return t1"],
        ),
        // Another path leads on from the store.
        (
            "mov x2, #4; str x2, [x15]; cbz x26, #0x1020; bl #0x2000; ret; mov x0, x22; ret",
            &["sp[-0x30] = 4", "if (thread == 0) {", "return null"],
        ),
    ] {
        let body = body_calling(source, "ret");
        assert_eq!(body[..lines.len()], *lines, "{source}:\n{body:#?}");
    }
}
