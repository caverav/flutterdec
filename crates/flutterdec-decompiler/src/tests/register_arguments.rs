use super::*;

/// How the first function calls `callee`, or `pool[7]`, in a program that holds the others
/// too. 0x2000, in `pool[5]`, and 0x5000 are named `callee`. 0x3000, in `pool[7]`, has no
/// name. 0x5000 to 0x7000 are runtime stubs, the second in `pool[6]`.
fn call_among(functions: &[(u64, &str)]) -> String {
    let ir: Vec<FunctionIr> = functions
        .iter()
        .map(|(va, source)| assembled(*va, source))
        .collect();
    let in_pool = [(5, 0x2000), (6, 0x6000), (7, 0x3000)].map(|(index, va)| {
        let hint = PoolSemanticHint {
            target_va: Some(va),
            ..Default::default()
        };
        (index, hint)
    });
    let stub = |writes_result, preserves_registers| RuntimeStubEffect {
        writes_result,
        preserves_registers,
    };
    let source = emit_program_with_callees(
        &ir[..1],
        &ir[1..],
        &HashMap::from([0x2000, 0x5000].map(|va| (va, "callee".to_string()))),
        &HashMap::new(),
        &HashMap::from(in_pool),
        &HashMap::from([
            (0x5000, stub(false, true)),
            (0x6000, stub(true, true)),
            (0x7000, stub(false, false)),
        ]),
    )
    .remove(0)
    .source;
    let call = source.lines().find_map(|line| {
        let start = line
            .find("callee(")
            .or_else(|| line.find("indirectTarget9("))?;
        line[start..].split(';').next()
    });
    call.unwrap_or_else(|| panic!("no call:\n{source}"))
        .to_string()
}

#[test]
fn a_call_passes_the_registers_its_callee_reads() {
    // `slot0` in x1, 4 in x2 and `slot2 + 1` in x3. Something other than the call reads the
    // last two, so they are not there only for it.
    let caller = "mov x2, #4; add x3, x3, #1; stur x3, [x2, #7]; bl #0x2000; ret";
    for (callee, call) in [
        ("add x0, x1, x2; ret", "callee(slot0, 4)"),
        // Dart fills the positions in order, so it ignores the ones below.
        ("mov x0, x3; ret", "callee(slot0, 4, (slot2 + 1))"),
        (
            "fcvtzs x0, d0; add x0, x0, x2; ret",
            "callee(slot0, 4, dslot0)",
        ),
        ("ret", "callee()"),
        // Written before it is read.
        ("mov x2, #1; add x0, x1, x2; ret", "callee(slot0)"),
        ("eor x3, x3, x3; add x0, x1, x2; ret", "callee(slot0, 4)"),
        // Written on one of the paths that lead to the read, whichever is seen first.
        (
            "cbz x26, #0x200c; mov x1, #1; b #0x2010; nop; mov x0, x1; ret",
            "callee(slot0)",
        ),
        (
            "cbz x26, #0x200c; nop; b #0x2010; mov x1, #1; mov x0, x1; ret",
            "callee(slot0)",
        ),
        // Handed on to a callee that reads them, by a jump or a call.
        ("b #0x3000", "callee(slot0, 4)"),
        ("cbz x1, #0x2008; ret; bl #0x3000; ret", "callee(slot0, 4)"),
        (
            "ldr x9, [x27, #0x48] // pool[7]; ldur x9, [x9, #7]; blr x9; ret",
            "callee(slot0, 4)",
        ),
        // The address of a call.
        ("blr x1; ret", "callee(slot0)"),
        // What a call leaves is not the caller's, unless it goes to a stub that saves it.
        ("bl #0x4000; add x0, x1, x2; ret", "callee()"),
        ("bl #0x5000; add x0, x1, x2; ret", "callee(slot0, 4)"),
        ("bl #0x6000; add x0, x0, x1; ret", "callee(slot0)"),
        ("bl #0x7000; add x0, x1, x2; ret", "callee()"),
        (
            "ldr x9, [x27, #0x40] // pool[6]; ldur x9, [x9, #7]; blr x9; add x0, x1, x2; ret",
            "callee(slot0, 4)",
        ),
        // Nothing branches to an exception handler, and it runs after a call.
        ("ret; add x0, x1, x2; ret", "callee()"),
        // Saved for later, or passed on the stack.
        ("str x1, [x15, #-8]!; ret", "callee()"),
        (
            "mov x29, x15; str x1, [x15, #-8]!; ldr x1, [x15], #8; ret",
            "callee()",
        ),
        (
            "mov x29, x15; str x1, [x15, #-8]!; cbz x26, #0x2010; nop; ldr x1, [x15], #8; ret",
            "callee()",
        ),
        (
            "mov x29, x15; str x1, [x15, #-8]!; bl #0x4000; ret",
            "callee(slot0)",
        ),
        (
            "mov x29, x15; b #0x2014; ldr x1, [x15], #8; ret; b #0x2008; \
             str x1, [x15, #-8]!; b #0x2010",
            "callee()",
        ),
        // Used once restored, unless what was pushed is not the caller's.
        (
            "mov x29, x15; str x1, [x15, #-8]!; bl #0x4000; b #0x2010; \
             ldr x1, [x15], #8; mov x0, x1; ret",
            "callee(slot0)",
        ),
        (
            "mov x1, #1; mov x29, x15; str x1, [x15, #-8]!; ldr x1, [x15], #8; mov x0, x1; ret",
            "callee()",
        ),
        (
            "mov x29, x15; str x1, [x15, #-8]!; mov x1, #1; str x1, [x15, #-8]!; \
             ldr x1, [x15], #8; mov x0, x1; ret",
            "callee()",
        ),
        // Neither a push nor a pop.
        ("str x1, [x2, #8]!; ret", "callee(slot0, 4)"),
        (
            "mov x29, x15; str x1, [x15, #-8]!; mov x9, x26; ldr x1, [x9], #8; ret",
            "callee(slot0)",
        ),
        // A stub picks its own registers.
        ("add x0, x2, x9; ret", "callee(4, reg9)"),
        ("mov x0, x4; ret", "callee(reg4)"),
        // Only the carry comes of it.
        ("adds x0, x0, #0; adcs x0, x1, x2; ret", "callee(slot0, 4)"),
        ("adds x0, x0, #1; ret", "callee(reg0)"),
        ("adds x2, x2, #0; mov x0, x2; ret", "callee(slot0, 4)"),
        ("subs x2, x2, #0; mov x0, x2; ret", "callee(slot0, 4)"),
        // The arguments descriptor.
        (
            "ldur w0, [x4, #0x13]; add x0, x1, x2; ret",
            "callee(slot0, 4)",
        ),
        (
            "mov x29, x15; stur x4, [x29, #-8]; add x0, x1, x2; ret",
            "callee(slot0, 4)",
        ),
    ] {
        let functions = [
            (0x1000, caller),
            (0x2000, callee),
            (0x3000, "add x0, x1, x2; ret"),
            (0x4000, "ret"),
        ];
        assert_eq!(call_among(&functions), call, "{callee}");
    }
}

#[test]
fn a_call_passes_a_parameter_its_callee_ignores() {
    let reads_x1 = "mov x0, x1; ret";
    let sets_both = "mov x1, #3; mov x2, #4; bl #0x2000; ret";
    for (caller, callee, other_caller, call) in [
        (sets_both, reads_x1, "ret", "callee(3, 4)"),
        (sets_both, "ret", "ret", "callee(3, 4)"),
        (
            "bl #0x4000; mov x1, #3; mov x2, #4; bl #0x2000; ret",
            "ret",
            "ret",
            "callee(3, 4)",
        ),
        // x2 is there for something else, in this call or in another.
        (
            "mov x1, #3; mov x2, #4; str x2, [x1]; bl #0x2000; ret",
            reads_x1,
            "ret",
            "callee(3)",
        ),
        (
            sets_both,
            reads_x1,
            "mov x2, #4; str x2, [x3]; mov x1, #3; bl #0x2000; ret",
            "callee(3)",
        ),
        // An exception handler calls it too, without x2.
        (
            sets_both,
            reads_x1,
            "ret; mov x1, #3; bl #0x2000; ret",
            "callee(3)",
        ),
        // It held the address of a stub, which leaves the registers alone.
        (
            "mov x1, #3; ldr x2, [x27, #0x40] // pool[6]; ldur x2, [x2, #7]; blr x2; \
             bl #0x2000; ret",
            reads_x1,
            "ret",
            "callee(3)",
        ),
        // x2 may be there for something else: the code that set it does not go on to the call.
        (
            "mov x2, #4; cbz x5, #0x1008; mov x1, #3; bl #0x2000; ret",
            reads_x1,
            "ret",
            "callee(3)",
        ),
        // The callee takes its arguments on the stack. Below them are its own locals.
        (sets_both, "ldr x0, [x29, #0x10]; ret", "ret", "callee()"),
        (sets_both, "ldr x0, [x29, #-8]; ret", "ret", "callee(3, 4)"),
        (
            sets_both,
            "ldr x0, [x26, #0x48]; ret",
            "ret",
            "callee(3, 4)",
        ),
        // There, and in the registers.
        (
            sets_both,
            "ldr x0, [x29, #0x10]; add x0, x0, x1; ret",
            "ret",
            "callee(3, 4)",
        ),
        // It never returns, so its callers say nothing about it.
        (sets_both, "mov x0, x1; brk #0", "ret", "callee(3)"),
        // x2 is below x3, but a call leaves it unset, so this is a stub.
        (
            "bl #0x4000; mov x3, #5; bl #0x2000; ret",
            "mov x0, x3; ret",
            "ret",
            "callee(5)",
        ),
        (
            "mov x3, #5; bl #0x2000; ret",
            "mov x0, x3; ret",
            "ret",
            "callee(5)",
        ),
        (
            "bl #0x4000; cbz x0, #0x1008; mov x3, #5; bl #0x2000; ret",
            "mov x0, x3; ret",
            "ret",
            "callee(5)",
        ),
        // The callee calls itself without x2. Going back to its start is a loop.
        (
            sets_both,
            "ldur x1, [x1, #7]; bl #0x2000; ret",
            "ret",
            "callee(3)",
        ),
        (
            sets_both,
            "ldur x1, [x1, #7]; cbz x1, #0x200c; b #0x2000; ret",
            "ret",
            "callee(3, 4)",
        ),
    ] {
        let functions = [
            (0x1000, caller),
            (0x2000, callee),
            (0x3000, other_caller),
            (0x4000, "ret"),
        ];
        assert_eq!(
            call_among(&functions),
            call,
            "{caller} | {callee} | {other_caller}"
        );
    }
}

#[test]
fn every_way_to_reach_a_known_callee_passes_its_registers() {
    let entry_check = "ldr x16, [x26, #0x250]; br x16; ldur x16, [x0, #-1]; \
                       ubfx x16, x16, #0xc, #0x14; cmp w5, w16, lsl #1; b.ne #0x1fe8";
    let checked = format!("{entry_check}; mov x0, x1; ret");
    for (caller, callee, call) in [
        (
            "mov x2, #4; b #0x2000",
            (0x2000, "add x0, x1, x2; ret"),
            "callee(slot0, 4)",
        ),
        (
            "mov x2, #4; str x2, [x1]; bl #0x2000; ret",
            (0x1fe8, &*checked),
            "callee(slot0)",
        ),
        (
            "mov x2, #4; str x2, [x1]; \
             ldr x9, [x27, #0x38] // pool[5]; ldur x9, [x9, #7]; blr x9; ret",
            (0x2000, "mov x0, x1; ret"),
            "callee(slot0)",
        ),
        (
            "mov x2, #4; str x2, [x1]; \
             ldr x9, [x27, #0x48] // pool[7]; ldur x9, [x9, #7]; blr x9; ret",
            (0x3000, "mov x0, x1; ret"),
            "indirectTarget9(slot0)",
        ),
        // The result of a call, which the next one reads.
        (
            "bl #0x4000; bl #0x2000; ret",
            (0x2000, "mov x9, x0; ret"),
            "callee(t1)",
        ),
        // A runtime stub picks its own registers.
        (
            "mov x1, #3; mov x2, #4; bl #0x5000; ret",
            (0x5000, "mov x0, x2; ret"),
            "callee(4)",
        ),
        (
            "mov x4, #7; bl #0x5000; ret",
            (0x5000, "mov x29, x15; stur x4, [x29, #-8]; mov x0, x4; ret"),
            "callee(7)",
        ),
    ] {
        let functions = [(0x1000, caller), callee, (0x4000, "ret")];
        assert_eq!(call_among(&functions), call, "{caller}");
    }
}

#[test]
fn a_function_declares_the_registers_it_takes() {
    for (source, parameters) in [
        ("ret", ""),
        ("ldur x0, [x1, #7]; ret", "dynamic slot0"),
        ("mov x0, x2; ret", "dynamic slot0, dynamic slot1"),
        (
            "fadd d2, d0, d1; fsub d3, d0, d1; fmul d0, d2, d3; ret",
            "double dslot0, double dslot1",
        ),
        ("str d0, [x1, #7]; ret", "dynamic slot0, double dslot0"),
        ("mov x0, x9; ret", "dynamic reg9"),
    ] {
        let out = emit_pseudocode(&assembled(0x1000, source), &HashMap::new()).source;
        let header = out.lines().find(|line| line.starts_with("dynamic "));
        let declared = header.and_then(|line| line.split_once('(')?.1.strip_suffix(") {"));
        assert_eq!(declared, Some(parameters), "{source}:\n{out}");
    }
}

#[test]
fn a_call_passes_a_value_the_paths_into_it_disagree_on() {
    for (reach, call) in [
        ("bl #0x2000; ret", "callee(slot0, tmp1)"),
        ("b #0x2000", "callee(slot0, tmp1)"),
        ("bl #0x5000; ret", "callee(tmp1)"),
    ] {
        let caller = format!("cbz x5, #0x100c; mov x2, #4; b #0x1010; mov x2, #7; {reach}");
        let functions = [
            (0x1000, &*caller),
            (0x2000, "add x0, x1, x2; ret"),
            (0x5000, "mov x0, x2; ret"),
        ];
        assert_eq!(call_among(&functions), call, "{reach}");
    }
}

/// The class id comes from the blocks before, so only the call reads the receiver.
#[test]
fn a_call_through_the_table_passes_a_receiver_the_paths_disagree_on() {
    let ir = assembled(
        0x1000,
        "cbz x5, #0x1014; \
         ldur x1, [x2, #7]; ldur x0, [x1, #-1]; ubfx x0, x0, #0xc, #0x14; b #0x1020; \
         ldur x1, [x3, #7]; ldur x0, [x1, #-1]; ubfx x0, x0, #0xc, #0x14; \
         sub x30, x0, #0xf5d; ldr x30, [x21, x30, lsl #3]; blr x30; ret",
    );
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert!(out.contains("tmp1 = slot1.f8;"), "{out}");
    assert!(out.contains("tmp1 = slot2.f8;"), "{out}");
    assert!(out.contains("tmp1.sel163("), "{out}");
}
