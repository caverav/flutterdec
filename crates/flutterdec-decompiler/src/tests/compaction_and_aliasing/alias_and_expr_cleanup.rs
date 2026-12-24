#[test]
fn collapses_nested_guarded_returns_inside_if_body() {
    let ir = FunctionIr {
        function_id: 36,
        name: "nestedReturnGuards".to_string(),
        entry_va: 0x15000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic nestedReturnGuards(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 > 0x20) {".to_string(),
            "    if (arg0 == 0x2028) {".to_string(),
            "      return null;".to_string(),
            "    }".to_string(),
            "    return null;".to_string(),
            "  }".to_string(),
            "  return arg1;".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("if (arg0 > 0x20) {\n    return null;\n  }"),
        "nested redundant guarded return should collapse:\n{out}"
    );
    assert!(
        !out.contains("if (arg0 == 0x2028) {"),
        "inner guard should be removed:\n{out}"
    );
}

#[test]
fn repeated_register_arithmetic_is_not_hoisted_into_one_alias() {
    // `x1` is not recovered, so every read renders as `reg1`, and each call
    // clobbers it. One function-top `final int reg1Minus1` would state that the
    // reads after the second call saw the value the first two did.
    let call = |va: u64| LlirInstr {
        va,
        op: IROp::Call,
        src: "bl #0x9000".to_string(),
        target: "0x9000".to_string(),
    };
    let ir = FunctionIr {
        function_id: 41,
        name: "clobberedRegister".to_string(),
        entry_va: 0x11000,
        blocks: vec![blk(
            0,
            0x11000,
            vec![
                call(0x11000),
                stmt(0x11004, "sub x9, x1, #1"),
                stmt(0x11008, "stur x9, [x2, #7]"),
                stmt(0x1100c, "sub x9, x1, #1"),
                stmt(0x11010, "stur x9, [x2, #15]"),
                call(0x11014),
                stmt(0x11018, "sub x9, x1, #1"),
                stmt(0x1101c, "stur x9, [x2, #23]"),
                stmt(0x11020, "sub x9, x1, #1"),
                stmt(0x11024, "stur x9, [x2, #31]"),
                ret(0x11028),
            ],
            vec![],
        )],
    };
    let out = emit_pseudocode(&ir, &HashMap::new()).source;
    assert_eq!(
        out.matches("(reg1 - 1)").count(),
        4,
        "every read of the register should render as itself:\n{out}"
    );
    assert!(
        !out.contains("Minus1"),
        "arithmetic on an unrecovered register must not become a named alias:\n{out}"
    );
}

#[test]
fn collapses_trailing_null_return_guards_after_continue_branches() {
    let ir = FunctionIr {
        function_id: 38,
        name: "nullGuardsAfterContinue".to_string(),
        entry_va: 0x17000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic nullGuardsAfterContinue(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 > 0x20) {".to_string(),
            "    if (arg0 < 0x85) {".to_string(),
            "      return arg1;".to_string(),
            "    }".to_string(),
            "    if ((arg0 == 0x85) || (arg0 == 0xa0)) {".to_string(),
            "      continue;".to_string(),
            "    }".to_string(),
            "    if (arg0 > 0x200a) {".to_string(),
            "      if (arg0 == 0x2028) {".to_string(),
            "        return null;".to_string(),
            "      }".to_string(),
            "      return null;".to_string(),
            "    }".to_string(),
            "    if (arg0 == 0x1680) {".to_string(),
            "      return null;".to_string(),
            "    }".to_string(),
            "    return null;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("if (arg0 == 0x2028) {"),
        "nested redundant null guard should be removed:\n{out}"
    );
    assert!(
        !out.contains("if (arg0 == 0x1680) {"),
        "trailing redundant null guard should be removed:\n{out}"
    );
}

#[test]
fn rewrites_negated_not_equal_comparisons() {
    let line = "if (!((classId(arg1) << 1) != 0xbc)) {".to_string();
    let got = FuncEmitter::clean_expr(line);
    assert_eq!(got, "if ((classId(arg1) << 1) == 0xbc) {");
}

#[test]
fn a_negated_comparison_becomes_its_opposite() {
    for (line, want) in [
        (
            "if (!((x + ((t1 != 0) ? 1 : 0)) == (y >> 1))) {",
            "if ((x + ((t1 != 0) ? 1 : 0)) != (y >> 1)) {",
        ),
        (
            r#"if (!((t1 == ") != ") != t2)) {"#,
            r#"if ((t1 == ") != ") == t2) {"#,
        ),
        ("if (!(t1 == null)) {", "if (t1 != null) {"),
        ("if (!(d0 != d1)) {", "if (d0 == d1) {"),
        (
            "if ((t1) && (!(t2.f8 != t3))) {",
            "if ((t1) && ((t2.f8 == t3))) {",
        ),
        (
            "if (!(unsignedLess((t1 - 1), t2))) {",
            "if (unsignedGreaterOrEqual((t1 - 1), t2)) {",
        ),
        (
            "if ((t1) && (!(unsignedLessOrEqual(t2, t3)))) {",
            "if ((t1) && (unsignedGreater(t2, t3))) {",
        ),
        (
            "if (!(unsignedGreater(t1, t2))) {",
            "if (unsignedLessOrEqual(t1, t2)) {",
        ),
        (
            "if (!(unsignedGreaterOrEqual(t1, t2))) {",
            "if (unsignedLess(t1, t2)) {",
        ),
        ("if (!(!(d0 > d1))) {", "if (d0 > d1) {"),
        (
            "if ((t1) && (!((!(d0 > d1))))) {",
            "if ((t1) && (((d0 > d1)))) {",
        ),
        (
            "if (!(unsignedLess(t1, t2) == t3)) {",
            "if (unsignedLess(t1, t2) != t3) {",
        ),
    ] {
        assert_eq!(FuncEmitter::clean_expr(line.to_string()), want);
    }
}

#[test]
fn a_negation_without_an_exact_opposite_is_kept() {
    for line in [
        "if (!(((t1 != null) ? t2 : t3) < 5)) {",
        "if (!((t1) != 0 && t2)) {",
        "if (!((t1) != 0 || t2)) {",
        "if (!((t1) != 0 ? t2 : t3)) {",
        "if (!((t1) != 0 == t2)) {",
        "if (!(d0 < d1)) {",
        "if (!(t1 >= t2)) {",
        "if (!(flags.b_vs)) {",
        "if (!(!(d0 > d1) || !(d2 > d3))) {",
        "if (!(unsignedLess(t1, t2) || unsignedLess(t3, t4))) {",
        r#"t1 = "!((a) == b)";"#,
    ] {
        assert_eq!(FuncEmitter::clean_expr(line.to_string()), line);
    }
}

#[test]
fn simplifies_redundant_wrapped_if_conditions() {
    let line = "  if (((arg0 == 1))) {".to_string();
    let got = FuncEmitter::clean_expr(line);
    assert_eq!(got, "  if (arg0 == 1) {");
}

#[test]
fn simplifies_wrapped_field_access_chains() {
    let line = "((((obj1.f15)).f7)).f23".to_string();
    let got = FuncEmitter::clean_expr(line);
    assert_eq!(got, "obj1.f15.f7.f23");
}

#[test]
fn keeps_parentheses_for_non_member_field_base() {
    let line = "((arg0 + 1)).f7".to_string();
    let got = FuncEmitter::clean_expr(line);
    assert_eq!(got, "((arg0 + 1)).f7");
}
/// Recovered pool strings are program data and routinely contain the
/// punctuation the expression rewrites look for. This one is from a real
/// Flutter engine build.
#[test]
fn clean_expr_does_not_rewrite_inside_string_literals() {
    let line =
        "\"a native peer has been collected (nullptr). This is usually a bug\"".to_string();
    assert_eq!(FuncEmitter::clean_expr(line.clone()), line);
}

#[test]
fn clean_expr_still_simplifies_around_a_string_literal() {
    let line = "f(\"(x).y\", ((arg0)).f7)".to_string();
    let got = FuncEmitter::clean_expr(line);
    assert!(
        got.contains("\"(x).y\""),
        "literal must survive verbatim: {got}"
    );
    assert!(
        got.contains("arg0.f7"),
        "code outside the literal should still simplify: {got}"
    );
}
