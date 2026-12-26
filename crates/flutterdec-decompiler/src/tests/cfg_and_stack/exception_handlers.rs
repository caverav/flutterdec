fn handler_ins(va: u64, op: IROp, src: &str, target: &str) -> LlirInstr {
    LlirInstr {
        va,
        op,
        src: src.to_string(),
        target: target.to_string(),
    }
}

/// A function with a frame, one guarded call and a block after its `ret`:
/// `if (x1 == 0) skip the call; return`. The handler is block 3.
fn function_with_handler(handler: Vec<LlirInstr>, succs: Vec<usize>) -> FunctionIr {
    FunctionIr {
        function_id: 1,
        name: "guarded".to_string(),
        entry_va: 0x1000,
        blocks: vec![
            blk(
                0,
                0x1000,
                vec![
                    stmt(0x1000, "stp x29, x30, [x15, #-0x10]!"),
                    stmt(0x1004, "mov x29, x15"),
                    stmt(0x1008, "sub x15, x15, #0x20"),
                    cbz(0x100c, "x1", 0x1014),
                ],
                vec![1, 2],
            ),
            blk(
                1,
                0x1010,
                vec![handler_ins(0x1010, IROp::Call, "bl #0x8000", "#0x8000")],
                vec![2],
            ),
            blk(
                2,
                0x1014,
                vec![stmt(0x1014, "stur x22, [x29, #-0x10]"), ret(0x1018)],
                vec![],
            ),
            blk(3, 0x101c, handler, succs),
        ],
    }
}

/// A handler no edge leads to is listed after the structured body, with what the
/// runtime puts in x0 and x1 and with the body's frame.
#[test]
fn a_handler_is_listed_after_the_structured_body() {
    let handler = vec![
        stmt(0x101c, "sub x15, x29, #0x20"),
        stmt(0x1020, "stur x0, [x29, #-8]"),
        stmt(0x1024, "str x1, [x15]"),
        stmt(0x1028, "str x3, [x15, #8]"),
        handler_ins(0x102c, IROp::Call, "bl #0x9000", "#0x9000"),
        handler_ins(0x1030, IROp::Trap, "brk #0", ""),
    ];
    let with = emit_pseudocode(&function_with_handler(handler, vec![]), &HashMap::new()).source;
    let (body, listed) = with
        .split_once("  // exception handlers: blocks in address order\n")
        .unwrap_or_else(|| panic!("the handler is listed:\n{with}"));

    let lines: Vec<&str> = listed.lines().map(str::trim).collect();
    assert_eq!(
        lines[0], "// exception handler at 0x101c: starts with exception and stackTrace",
        "{with}"
    );
    assert!(lines[1].ends_with("= exception;"), "{with}");
    // The frame is 0x10 below the entry stack pointer and x15 0x20 below that.
    assert_eq!(lines[2], "sp[-0x30] = stackTrace;", "{with}");
    // An argument the function was entered with is not what x3 holds here.
    assert_eq!(lines[3], "sp[-0x28] = reg3;", "{with}");
    // Nothing wrote x1 since the handler started, so it is not an argument.
    assert!(lines[4].contains("fn_0x9000();"), "{with}");
    assert_eq!(lines.last(), Some(&"}"), "{with}");
    assert!(!body.contains("exception"), "{with}");
    assert!(body.trim_end().ends_with("return resultTmp3;"), "{with}");
}

/// Code a handler goes back to is listed again after a structured body, because
/// the body has no label for it, and counted as repeated.
#[test]
fn a_handler_that_rejoins_the_body_repeats_the_shared_code() {
    let handler = vec![
        stmt(0x101c, "mov x2, x0"),
        stmt(0x1020, "sub x15, x29, #0x20"),
        handler_ins(0x1024, IROp::Jump, "b #0x1014", "#0x1014"),
    ];
    let artifact = emit_pseudocode(&function_with_handler(handler, vec![2]), &HashMap::new());
    let out = &artifact.source;
    let (body, listed) = out.split_once("// exception handlers:").expect(out);
    assert_eq!(body.matches("= null;").count(), 1, "{out}");
    assert_eq!(listed.matches("= null;").count(), 1, "{out}");
    // The shared block comes first in address order.
    let label = listed.find("L2:").expect(out);
    let start = listed.find("// exception handler at 0x101c").expect(out);
    assert!(
        label < start && listed[start..].contains("goto L2;"),
        "{out}"
    );
    assert_eq!(artifact.repeated_blocks, 1, "{out}");
}

/// The repeated code is shown as the handler reaches it. The body's own way in
/// is not a path of the listing, so it takes no value from the state and leaves
/// no label for a `goto` that is not there.
#[test]
fn shared_code_after_a_handler_keeps_the_state_of_the_handler() {
    let mut ir = function_with_handler(vec![stmt(0x101c, "sub x15, x29, #0x20")], vec![4]);
    ir.blocks[2].instrs[1] = handler_ins(0x1018, IROp::Jump, "b #0x1020", "#0x1020");
    ir.blocks[2].succs = vec![4];
    ir.blocks.push(blk(
        4,
        0x1020,
        vec![stmt(0x1020, "str x0, [x15, #8]"), ret(0x1024)],
        vec![],
    ));
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    let (_, listed) = out.split_once("// exception handlers:").expect(&out);
    assert!(listed.contains("sp[-0x28] = exception;"), "{out}");
    assert!(!listed.contains("L4:"), "{out}");
}

/// In a flat listing the handler is one more block, and the code it goes back to
/// is listed once.
#[test]
fn a_flat_listing_includes_the_handler() {
    let mut ir = function_with_handler(vec![ret(0x101c)], vec![]);
    // Blocks 1 and 2 are a cycle entered at both, which no region describes.
    ir.blocks[1].instrs = vec![stmt(0x1010, "stur x22, [x29, #-0x18]")];
    ir.blocks[2].instrs = vec![
        stmt(0x1014, "stur x3, [x29, #-0x10]"),
        cbz(0x1018, "x2", 0x1010),
    ];
    ir.blocks[2].succs = vec![1, 3];
    ir.blocks.push(blk(
        4,
        0x1020,
        vec![
            stmt(0x1020, "sub x15, x29, #0x20"),
            handler_ins(0x1024, IROp::Jump, "b #0x1014", "#0x1014"),
        ],
        vec![2],
    ));
    let artifact = emit_pseudocode(&ir, &HashMap::new());
    let out = &artifact.source;
    assert!(out.contains("// unstructured control flow"), "{out}");
    assert!(!out.contains("// exception handlers:"), "{out}");
    assert!(out.contains("// exception handler at 0x1020"), "{out}");
    assert_eq!(out.matches("L2:").count(), 1, "{out}");
    // The handler does not have x3's entry value, so the code it goes back to
    // cannot count on it.
    assert!(out.contains("= reg3;"), "{out}");
    assert_eq!(artifact.repeated_blocks, 0, "{out}");
}

/// Only a block of this shape is a handler of this function: one after another
/// function's frame push belongs to that function, and unreached code that does
/// not start by taking the stack pointer from x29, or that a branch leads to, is
/// something else.
#[test]
fn other_unreached_code_is_not_listed_as_a_handler() {
    let sub = || stmt(0x1020, "sub x15, x29, #0x20");
    let neighbour = |instrs: Vec<LlirInstr>, next: Vec<LlirInstr>, succs| {
        let mut ir = function_with_handler(instrs, succs);
        ir.blocks.push(blk(4, 0x1040, next, vec![]));
        ir
    };
    let push = stmt(0x101c, "stp x29, x30, [x15, #-0x10]!");
    let mov = || stmt(0x101c, "mov x2, x0");
    for ir in [
        function_with_handler(vec![mov(), mov(), mov(), sub(), ret(0x102c)], vec![]),
        neighbour(vec![push, ret(0x1020)], vec![sub(), ret(0x1044)], vec![]),
        neighbour(vec![mov(), ret(0x1020)], vec![ret(0x1040)], vec![]),
        neighbour(vec![mov()], vec![sub(), ret(0x1044)], vec![4]),
    ] {
        let out = emit_pseudocode(&ir, &HashMap::new()).source;
        assert!(!out.contains("exception handler"), "{out}");
    }
}

/// A value lost in the body is never shown on a handler's line, even when no line
/// of the body reads the register any more and one of the handler does.
#[test]
fn an_annotation_of_the_body_does_not_land_on_a_handler() {
    let ir = function_with_handler(vec![ret(0x101c)], vec![]);
    let symbols = HashMap::new();
    let (join_read, call_read) = ("  sink(reg0);", "  sink(reg9);");
    let annotated = |lines: &[&str]| {
        let mut emitter = emitter_with_candidates(&ir, &symbols, join_read, &[("x0", "obj1.f8")]);
        // The body as rendered: the signature, `sink(obj1.f8);` and both reads.
        emitter.lines.remove(1);
        emitter.render_lines = emitter.lines.clone();
        emitter
            .render_lines
            .extend([join_read.to_string(), call_read.to_string()]);
        emitter.call_annotation_anchors.push(CallAnnotationAnchor {
            call_va: 0x1010,
            register: "x9".to_string(),
            value: "obj1.f8".to_string(),
            snapshot_id: "1:0".to_string(),
            line_index: 3,
        });
        emitter
            .lines
            .extend(lines.iter().map(|line| line.to_string()));
        emitter.append_annotations();
        emitter.lines.split_off(2)
    };

    let header = format!("  {HANDLERS_HEADER}");
    let handlers = [header.as_str(), join_read, call_read, "}"];
    assert_eq!(annotated(&handlers), handlers);

    // The same reads in the body take both values.
    let body = annotated(&[join_read, call_read, "}"]);
    assert!(body[0].starts_with("  sink(reg0 /* "), "{body:?}");
    assert!(body[1].starts_with("  sink(reg9 /* "), "{body:?}");
}

/// A call annotation is anchored by its line in the rendered body, so a handler,
/// which is listed after that body, records none.
#[test]
fn a_handler_records_no_call_annotation() {
    let ir = function_with_handler(
        vec![
            stmt(0x101c, "sub x15, x29, #0x20"),
            stmt(0x1020, "ldur x2, [x0, #7]"),
            handler_ins(0x1024, IROp::Call, "bl #0x9000", "#0x9000"),
            stmt(0x1028, "str x2, [x15]"),
            ret(0x102c),
        ],
        vec![],
    );
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.emit_handlers();
    // The call loses x2, which the store then reads.
    assert!(
        emitter.lines.contains(&"  sp[-0x30] = x2;".to_string()),
        "{:?}",
        emitter.lines
    );
    assert!(emitter.call_annotation_anchors.is_empty());
}
