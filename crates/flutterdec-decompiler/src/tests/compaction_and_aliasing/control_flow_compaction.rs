#[test]
fn rewrites_empty_then_else_to_negated_if() {
    let ir = FunctionIr {
        function_id: 22,
        name: "emptyThen".to_string(),
        entry_va: 0xf700,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic emptyThen(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 == null) {".to_string(),
            "  }".to_string(),
            "  else {".to_string(),
            "    return arg1;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("if (!(arg0 == null)) {"),
        "empty then/else should be rewritten:\n{out}"
    );
    assert!(
        !out.contains("else {"),
        "else branch should be absorbed:\n{out}"
    );
}

#[test]
fn collapses_if_else_with_identical_returns() {
    let ir = FunctionIr {
        function_id: 25,
        name: "sameReturn".to_string(),
        entry_va: 0xfa00,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic sameReturn(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 == null) {".to_string(),
            "    return arg1;".to_string(),
            "  }".to_string(),
            "  else {".to_string(),
            "    return arg1;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("if (arg0 == null) {"),
        "identical return branches should collapse:\n{out}"
    );
    assert_eq!(
        out.matches("return arg1;").count(),
        1,
        "collapsed output should keep one return:\n{out}"
    );
}

#[test]
fn collapses_if_then_return_followed_by_same_return() {
    let ir = FunctionIr {
        function_id: 34,
        name: "sameReturnNoElse".to_string(),
        entry_va: 0x13000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic sameReturnNoElse(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 == null) {".to_string(),
            "    return arg1;".to_string(),
            "  }".to_string(),
            "  return arg1;".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("if (arg0 == null) {"),
        "redundant guarded return should collapse:\n{out}"
    );
    assert_eq!(
        out.matches("return arg1;").count(),
        1,
        "collapsed output should keep one return:\n{out}"
    );
}

#[test]
fn hoists_else_when_then_terminates() {
    let ir = FunctionIr {
        function_id: 26,
        name: "hoistElse".to_string(),
        entry_va: 0xfb00,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic hoistElse(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 == null) {".to_string(),
            "    return arg1;".to_string(),
            "  }".to_string(),
            "  else {".to_string(),
            "    final t1 = fn_0x1(arg0, arg1, arg2, arg3);".to_string(),
            "    return t1;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("if (arg0 == null) {\n    return arg1;\n  }\n  final t1 = fn_0x1"),
        "else body should be hoisted after terminating then-branch:\n{out}"
    );
    assert!(!out.contains("else {"), "else should be removed:\n{out}");
}

#[test]
fn merges_nested_single_if_guards() {
    let ir = FunctionIr {
        function_id: 29,
        name: "mergeNestedIf".to_string(),
        entry_va: 0xfe00,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic mergeNestedIf(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 != null) {".to_string(),
            "    if (arg1 != null) {".to_string(),
            "      return arg2;".to_string(),
            "    }".to_string(),
            "  }".to_string(),
            "  return null;".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("if ((arg0 != null) && (arg1 != null)) {"),
        "nested if guards should merge:\n{out}"
    );
    assert!(
        !out.contains("if (arg0 != null) {\n    if (arg1 != null) {"),
        "legacy nested guard shape should be removed:\n{out}"
    );
}

#[test]
fn a_nested_if_is_not_merged_when_the_outer_one_has_an_else() {
    let ir = FunctionIr {
        function_id: 29,
        name: "nestedIfElse".to_string(),
        entry_va: 0xfe00,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    let source = [
        "dynamic nestedIfElse(dynamic arg0, dynamic arg1) {",
        "  if (arg0 != null) {",
        "    if (arg1 != null) {",
        "      fn_0x1();",
        "    }",
        "  }",
        "  else {",
        "    fn_0x2();",
        "  }",
        "}",
    ];
    emitter.lines = source.map(str::to_string).to_vec();

    emitter.compact_lines();
    assert_eq!(emitter.lines, source);
}

#[test]
fn unwraps_single_iteration_while_and_drops_its_trailing_break() {
    let ir = FunctionIr {
        function_id: 23,
        name: "loopWrapper".to_string(),
        entry_va: 0xf800,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic loopWrapper(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  while (true) {".to_string(),
            "    if (arg0 == null) {".to_string(),
            "      return arg1;".to_string(),
            "    }".to_string(),
            "    break;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("while (true) {"),
        "single-iteration wrappers should be removed:\n{out}"
    );
    assert!(
        !out.contains("break;"),
        "the break that exited the removed loop must go with it:\n{out}"
    );
    assert!(
        out.contains("  if (arg0 == null) {\n    return arg1;\n  }"),
        "body should remain after unwrap:\n{out}"
    );
}

#[test]
fn keeps_while_wrapper_when_a_nested_break_targets_the_loop() {
    // A `break;` inside an `if` still leaves this loop, so unwrapping would put
    // it outside any loop.
    let ir = FunctionIr {
        function_id: 48,
        name: "nestedBreak".to_string(),
        entry_va: 0x22000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic nestedBreak(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  while (true) {".to_string(),
            "    if (arg0 == null) {".to_string(),
            "      break;".to_string(),
            "    }".to_string(),
            "    return arg0;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("while (true) {"),
        "a break that leaves the loop must keep it:\n{out}"
    );
    assert!(
        out.contains("    if (arg0 == null) {\n      break;\n    }"),
        "the guarded break should stay where it is:\n{out}"
    );
}

#[test]
fn unwraps_while_wrapper_when_the_only_break_leaves_an_inner_loop() {
    let ir = FunctionIr {
        function_id: 49,
        name: "innerLoopBreak".to_string(),
        entry_va: 0x23000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic innerLoopBreak(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  while (true) {".to_string(),
            "    while (arg0 != null) {".to_string(),
            "      break;".to_string(),
            "    }".to_string(),
            "    return arg0;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("while (true) {"),
        "the outer wrapper should go:\n{out}"
    );
    assert!(
        out.contains("  while (arg0 != null) {\n    break;\n  }"),
        "the inner loop keeps its own break:\n{out}"
    );
}

#[test]
fn keeps_while_wrapper_when_continue_exists() {
    let ir = FunctionIr {
        function_id: 24,
        name: "loopContinue".to_string(),
        entry_va: 0xf900,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic loopContinue(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  while (true) {".to_string(),
            "    if (arg0 == null) {".to_string(),
            "      continue;".to_string(),
            "    }".to_string(),
            "    break;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("while (true) {"),
        "real loop control flow should keep wrapper:\n{out}"
    );
    assert!(out.contains("continue;"), "continue should remain:\n{out}");
}

#[test]
fn rewrites_multi_continue_loop_as_retry_condition() {
    let ir = FunctionIr {
        function_id: 30,
        name: "retryLoop".to_string(),
        entry_va: 0xff00,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic retryLoop(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  while (true) {".to_string(),
            "    if (arg0 == null) {".to_string(),
            "      continue;".to_string(),
            "    }".to_string(),
            "    if (arg1 == null) {".to_string(),
            "      continue;".to_string(),
            "    }".to_string(),
            "    return arg2;".to_string(),
            "    break;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("bool retryLoop1 = true;") && out.contains("while (retryLoop1) {"),
        "multi-continue loop should get retry condition:\n{out}"
    );
    assert!(
        !out.contains("retryLoop1 = false;"),
        "dead retry fall-through update should be removed:\n{out}"
    );
    assert!(
        !out.contains("while (true) {"),
        "generic while(true) should be removed for multi-continue loops:\n{out}"
    );
}

#[test]
fn merges_consecutive_continue_guards() {
    let ir = FunctionIr {
        function_id: 33,
        name: "continueGuards".to_string(),
        entry_va: 0x12000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic continueGuards(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  while (true) {".to_string(),
            "    if (arg0 == 0x85) {".to_string(),
            "      continue;".to_string(),
            "    }".to_string(),
            "    if (arg0 == 0xa0) {".to_string(),
            "      continue;".to_string(),
            "    }".to_string(),
            "    return arg1;".to_string(),
            "    break;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("if ((arg0 == 0x85) || (arg0 == 0xa0)) {"),
        "continue guards should merge:\n{out}"
    );
    assert_eq!(
        out.matches("continue;").count(),
        1,
        "merged guard should keep one continue:\n{out}"
    );
}

#[test]
fn rewrites_return_then_continue_range_pattern() {
    let ir = FunctionIr {
        function_id: 35,
        name: "rangeContinue".to_string(),
        entry_va: 0x14000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic rangeContinue(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 > 0xd) {".to_string(),
            "    return arg1;".to_string(),
            "  }".to_string(),
            "  if (arg0 >= 9) {".to_string(),
            "    continue;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("if ((arg0 >= 9) && (arg0 <= 0xd)) {"),
        "range continue guard should be emitted:\n{out}"
    );
    assert!(
        out.contains("if (arg0 > 0xd) {\n    return arg1;\n  }"),
        "upper tail return branch should remain:\n{out}"
    );
}

/// A block finder returns the opening line itself when the braces on that line
/// balance. The nested-`if` merge then walks from the line after the opening
/// one to the block end, which is a walk backwards: it has to be empty, not a
/// slice whose start is past its end.
#[test]
fn an_if_line_whose_braces_balance_does_not_panic_the_nested_if_merge() {
    let ir = FunctionIr {
        function_id: 23,
        name: "balancedIf".to_string(),
        entry_va: 0xf800,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();

    // The outer `if` closes on its own line.
    let mut outer = FuncEmitter::new(&ir, &symbols);
    outer.lines = vec![
        "dynamic balancedIf(dynamic arg0, dynamic arg1) {".to_string(),
        "  if (arg0 == pool[3 }]) {".to_string(),
        "    return arg1;".to_string(),
        "  }".to_string(),
        "  return null;".to_string(),
        "}".to_string(),
    ];
    assert_eq!(FuncEmitter::find_block_end(&outer.lines, 1), Some(1));
    outer.compact_lines();
    let out = outer.lines.join("\n");
    assert!(
        out.contains("if (arg0 == pool[3 }]) {"),
        "the line no rule understands should be left alone:\n{out}"
    );

    // The inner `if` closes on its own line and has no body.
    let mut inner = FuncEmitter::new(&ir, &symbols);
    inner.lines = vec![
        "dynamic balancedIf(dynamic arg0, dynamic arg1) {".to_string(),
        "  if (arg0 == null) {".to_string(),
        "    if (arg1 == pool[3 }]) {".to_string(),
        "  }".to_string(),
        "  return null;".to_string(),
        "}".to_string(),
    ];
    assert_eq!(FuncEmitter::find_block_end(&inner.lines, 2), Some(2));
    inner.compact_lines();
    let out = inner.lines.join("\n");
    assert!(
        out.contains("arg1 == pool[3 }]"),
        "the unbalanced condition should survive compaction:\n{out}"
    );
}
