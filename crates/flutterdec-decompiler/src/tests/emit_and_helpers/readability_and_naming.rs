#[test]
fn compacts_empty_else_and_duplicate_null_returns() {
    let ir = FunctionIr {
        function_id: 6,
        name: "manualCompact".to_string(),
        entry_va: 0x6000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic manualCompact(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0 == null) {".to_string(),
            "    return null;".to_string(),
            "  }".to_string(),
            "  else {".to_string(),
            "  }".to_string(),
            "  return null;".to_string(),
            "  return null;".to_string(),
            "}".to_string(),
        ];

    emitter.compact_lines();
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("else {\n  }"),
        "empty else should be removed:\n{out}"
    );
    assert!(
        !out.contains("return null;\n  return null;"),
        "duplicate null returns should collapse:\n{out}"
    );
}

#[test]
fn prunes_duplicate_null_returns_as_dead_statements() {
    // No rule of its own: a `return null;` behind another `return null;` is
    // unreachable, and the terminal-statement pruning drops it.
    let ir = FunctionIr {
        function_id: 47,
        name: "dupNull".to_string(),
        entry_va: 0x21000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic dupNull(dynamic arg0) {".to_string(),
        "  return null;".to_string(),
        "  return null;".to_string(),
        "}".to_string(),
    ];

    emitter.compact_lines();
    assert_eq!(
        emitter.lines.join("\n"),
        "dynamic dupNull(dynamic arg0) {\n  return null;\n}"
    );
}

#[test]
fn emits_flag_predicate_when_cmp_is_missing() {
    let ir = FunctionIr {
        function_id: 7,
        name: "flagFallback".to_string(),
        entry_va: 0x7000,
        blocks: vec![
            BasicBlock {
                id: 0,
                start_va: 0x7000,
                instrs: vec![LlirInstr {
                    va: 0x7000,
                    op: IROp::Branch,
                    src: "b.eq #0x7008".to_string(),
                    target: "#0x7008".to_string(),
                }],
                succs: vec![1, 2],
                preds: Vec::new(),
            },
            BasicBlock {
                id: 1,
                start_va: 0x7008,
                instrs: vec![LlirInstr {
                    va: 0x7008,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                }],
                succs: Vec::new(),
                preds: vec![0],
            },
            BasicBlock {
                id: 2,
                start_va: 0x7004,
                instrs: vec![LlirInstr {
                    va: 0x7004,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                }],
                succs: Vec::new(),
                preds: vec![0],
            },
        ],
    };
    let symbols = HashMap::new();
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact.source.contains("if (flags.b_eq) {"),
        "missing flag predicate fallback:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("/* cond */"),
        "placeholder cond should not be emitted:\n{}",
        artifact.source
    );
}

#[test]
fn infers_local_names_and_int_types() {
    let ir = FunctionIr {
        function_id: 8,
        name: "manualHints".to_string(),
        entry_va: 0x8000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.locals.insert(-8, "local_m8".to_string());
    emitter.locals.insert(-16, "local_m16".to_string());
    emitter.lines = vec![
            "dynamic manualHints(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  var local_m8;".to_string(),
            "  var local_m16;".to_string(),
            "".to_string(),
            "  local_m8 = (arg2 + 1);".to_string(),
            "  local_m8 = (local_m8 + 2);".to_string(),
            "  local_m8 = (local_m8 << 1);".to_string(),
            "  local_m16 = pool[42];".to_string(),
            "  if (local_m16.f7 == null) {".to_string(),
            "    return local_m8;".to_string(),
            "  }".to_string(),
            "}".to_string(),
        ];

    emitter.apply_name_and_type_hints("manualHints");
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("local_m8"),
        "stack local should be renamed:\n{out}"
    );
    assert!(
        !out.contains("local_m16"),
        "stack local should be renamed:\n{out}"
    );
    assert!(
        out.contains("int tmp1;"),
        "arithmetic local should get int type:\n{out}"
    );
    assert!(
        out.contains("dynamic poolVal"),
        "pool-assigned local should get poolVal naming:\n{out}"
    );
}

#[test]
fn infers_receiver_type_from_semantic_call_path() {
    let ir = FunctionIr {
        function_id: 801,
        name: "typedReceiver".to_string(),
        entry_va: 0x801000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic typedReceiver(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = flutter.widgets.State.setState(arg0, arg1, arg2, arg3); // framework:flutter.widgets.State.setState".to_string(),
        "  return t1;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("typedReceiver");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("flutter.widgets.State slot0"),
        "semantic call path should type receiver as flutter State:\n{out}"
    );
}

#[test]
fn infers_receiver_type_from_semantic_comment_path() {
    let ir = FunctionIr {
        function_id: 802,
        name: "typedFuture".to_string(),
        entry_va: 0x802000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic typedFuture(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = customFutureCall(arg1, arg2, arg3, arg4); // stdlib:dart.async.Future.then [selector], was: sub_7000".to_string(),
        "  return t1;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("typedFuture");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("dart.async.Future slot1"),
        "semantic intent comment should type Future receiver:\n{out}"
    );
}

#[test]
fn infers_receiver_type_from_package_owner_semantic_comment_path() {
    let ir = FunctionIr {
        function_id: 808,
        name: "typedPackageReceiver".to_string(),
        entry_va: 0x808000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic typedPackageReceiver(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = sub_9300(arg1, arg2, arg3, arg4); // package:spotube.models.connect.load.ConnectService.executeCommandAsync [selector], was: sub_9300".to_string(),
        "  return t1;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("typedPackageReceiver");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("spotube.models.connect.load.ConnectService slot1"),
        "package owner semantic comment should type receiver with package owner path:\n{out}"
    );
}

#[test]
fn infers_receiver_type_from_classid_receiver_pattern() {
    let ir = FunctionIr {
        function_id: 804,
        name: "typedClassIdReceiver".to_string(),
        entry_va: 0x804000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic typedClassIdReceiver(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = flutter.widgets.State.dispose(classId(arg0), arg0, \"_dispose\" /* pool[42] */, arg3); // framework:flutter.widgets.State.dispose [selector], indirect via: dispatchTarget".to_string(),
        "  return t1;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("typedClassIdReceiver");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("flutter.widgets.State slot0"),
        "classId(receiver), receiver pattern should infer typed receiver:\n{out}"
    );
}

#[test]
fn does_not_infer_receiver_type_from_constructor_semantic_path() {
    let ir = FunctionIr {
        function_id: 805,
        name: "ctorNoReceiverType".to_string(),
        entry_va: 0x805000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic ctorNoReceiverType(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = dart.typed_data.Int64List.new(arg0, arg1, arg2, arg3); // stdlib:dart.typed_data.Int64List.new [selector], was: sub_9000".to_string(),
        "  return t1;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("ctorNoReceiverType");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("dynamic slot0"),
        "constructor semantic paths should not force receiver typing:\n{out}"
    );
    assert!(
        !out.contains("dart.typed_data.Int64List slot0"),
        "constructor semantic paths should not be treated as instance receiver calls:\n{out}"
    );
}

#[test]
fn infers_string_and_bool_types_for_literal_assigned_locals() {
    let ir = FunctionIr {
        function_id: 803,
        name: "typedLiterals".to_string(),
        entry_va: 0x803000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.locals.insert(-8, "local_m8".to_string());
    emitter.locals.insert(-16, "local_m16".to_string());
    emitter.lines = vec![
        "dynamic typedLiterals(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  var local_m8;".to_string(),
        "  var local_m16;".to_string(),
        "".to_string(),
        "  local_m8 = \"setState\";".to_string(),
        "  local_m16 = true;".to_string(),
        "  return local_m8;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("typedLiterals");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("String tmp"),
        "string literal assignment should infer String local type:\n{out}"
    );
    assert!(
        out.contains("bool "),
        "bool literal assignment should infer bool local type:\n{out}"
    );
}

#[test]
fn infers_string_type_for_pool_mapped_literal_assignment() {
    let ir = FunctionIr {
        function_id: 810,
        name: "typedPoolLiteral".to_string(),
        entry_va: 0x80a000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.locals.insert(-8, "local_m8".to_string());
    emitter.lines = vec![
        "dynamic typedPoolLiteral(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  var local_m8;".to_string(),
        "".to_string(),
        "  local_m8 = \"setState\" /* pool[42] */;".to_string(),
        "  return local_m8;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("typedPoolLiteral");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("String tmp"),
        "pool-mapped literal assignment should infer String local type:\n{out}"
    );
}

#[test]
fn infers_bool_types_from_if_condition_context() {
    let ir = FunctionIr {
        function_id: 811,
        name: "typedConditionBools".to_string(),
        entry_va: 0x80b000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.locals.insert(-8, "local_m8".to_string());
    emitter.lines = vec![
        "dynamic typedConditionBools(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  var local_m8;".to_string(),
        "".to_string(),
        "  if (arg1 && (local_m8 == true)) {".to_string(),
        "    return arg0;".to_string(),
        "  }".to_string(),
        "  return arg0;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("typedConditionBools");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("bool slot1"),
        "if-condition use should infer bool argument type:\n{out}"
    );
    assert!(
        out.contains("bool tmp"),
        "if-condition bool comparison should infer bool local type:\n{out}"
    );
}

#[test]
fn aliases_repeated_pool_mapped_literals() {
    let ir = FunctionIr {
        function_id: 812,
        name: "poolLiteralAlias".to_string(),
        entry_va: 0x80c000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic poolLiteralAlias(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = dispatch.customAction(arg0, \"setState\" /* pool[42] */, arg2, arg3);".to_string(),
        "  final t2 = dispatch.customAction(arg0, \"setState\" /* pool[42] */, arg2, arg3);".to_string(),
        "  final t3 = dispatch.customAction(arg0, \"setState\" /* pool[42] */, arg2, arg3);".to_string(),
        "  return t3;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("poolLiteralAlias");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("final String poolStr42 = \"setState\" /* pool[42] */;"),
        "repeated pool literal should hoist to String alias:\n{out}"
    );
    assert!(
        out.contains("dispatch.customAction(slot0, poolStr42, slot2, slot3);"),
        "repeated pool literal callsites should use hoisted alias:\n{out}"
    );
    assert_eq!(
        out.matches("\"setState\" /* pool[42] */").count(),
        1,
        "pool literal should appear only in hoisted alias declaration:\n{out}"
    );
}

#[test]
fn does_not_alias_pool_mapped_literal_when_usage_is_sparse() {
    let ir = FunctionIr {
        function_id: 813,
        name: "poolLiteralNoAlias".to_string(),
        entry_va: 0x80d000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic poolLiteralNoAlias(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = dispatch.customAction(arg0, \"setState\" /* pool[42] */, arg2, arg3);".to_string(),
        "  final t2 = dispatch.customAction(arg0, \"setState\" /* pool[42] */, arg2, arg3);".to_string(),
        "  return t2;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("poolLiteralNoAlias");
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("final String poolStr42"),
        "sparse pool literal usage should not create alias noise:\n{out}"
    );
}

#[test]
fn renames_receiver_argument_from_field_usage() {
    let ir = FunctionIr {
        function_id: 9,
        name: "receiverHints".to_string(),
        entry_va: 0x9000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic receiverHints(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  if (arg0.f7 == null) {".to_string(),
            "    return arg0;".to_string(),
            "  }".to_string(),
            "  return arg0.f11;".to_string(),
            "}".to_string(),
        ];

    emitter.apply_name_and_type_hints("receiverHints");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("dynamic slot0"),
        "arg0 should be renamed to slot0:\n{out}"
    );
    assert!(
        !out.contains("arg0.f"),
        "field access should use slot0:\n{out}"
    );
}

#[test]
fn renames_receiver_argument_without_field_usage() {
    let ir = FunctionIr {
        function_id: 10,
        name: "receiverDefault".to_string(),
        entry_va: 0xa000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic receiverDefault(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  final t1 = fn_0x10(arg0, arg1, arg2, arg3);".to_string(),
            "  return t1;".to_string(),
            "}".to_string(),
        ];

    emitter.apply_name_and_type_hints("receiverDefault");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("dynamic slot0"),
        "arg0 should default to slot0:\n{out}"
    );
    assert!(!out.contains("arg0"), "arg0 should be replaced:\n{out}");
    assert!(
        out.contains("dynamic slot1"),
        "non-inferred args should use positional naming:\n{out}"
    );
}

#[test]
fn unrecovered_value_spellings_cover_every_register_alias() {
    for index in 0..=30 {
        let canonical = format!("x{index}");
        let mut expected = vec![
            canonical.clone(),
            named_register_alias(index),
            named_indirect_target(&canonical),
        ];
        expected.sort();
        expected.dedup();
        assert_eq!(
            unrecovered_value_spellings(&canonical),
            expected,
            "rendered spelling list omitted an alias for {canonical}"
        );
    }
    assert!(unrecovered_value_spellings("not-a-register").is_empty());
}

#[test]
fn aliases_raw_register_names_after_hinting() {
    let ir = FunctionIr {
        function_id: 11,
        name: "regAlias".to_string(),
        entry_va: 0xb000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic regAlias(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  final t1 = invoke(x2, [arg0, arg1, arg2, arg3]);".to_string(),
            "  final t2 = invoke(x30, [arg0, arg1, arg2, arg3]);".to_string(),
            "  return t2;".to_string(),
            "}".to_string(),
        ];

    emitter.apply_name_and_type_hints("regAlias");
    let out = emitter.lines.join("\n");
    assert!(!out.contains("x2"), "x2 should be aliased:\n{out}");
    assert!(!out.contains("x30"), "x30 should be aliased:\n{out}");
    assert!(out.contains("reg2"), "reg2 alias missing:\n{out}");
    assert!(
        out.contains("returnAddress"),
        "x30 should map to returnAddress:\n{out}"
    );
}

#[test]
fn aliases_frame_and_return_registers_with_semantic_names() {
    let ir = FunctionIr {
        function_id: 21,
        name: "frameRegs".to_string(),
        entry_va: 0xf600,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
            "dynamic frameRegs(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
            "  final t1 = x29;".to_string(),
            "  final t2 = x30;".to_string(),
            "  return t2;".to_string(),
            "}".to_string(),
        ];

    emitter.apply_name_and_type_hints("frameRegs");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("framePointer") && out.contains("returnAddress"),
        "x29/x30 should use semantic aliases:\n{out}"
    );
}

#[test]
fn strip_join_annotation_span_leaves_other_comments_intact() {
    let line = "  sink(reg0 /* cond */); // unlifted instruction: x1 { }";
    assert_eq!(
        crate::strip_join_annotation_span(line),
        line,
        "pre-existing comments must remain visible to historical consumers"
    );
}

#[test]
fn strip_join_annotation_span_removes_only_join_annotation() {
    let line = "  sink(reg0 /* = obj1.f8 */); // unlifted instruction: x1";
    assert_eq!(
        crate::strip_join_annotation_span(line),
        "  sink(reg0); // unlifted instruction: x1",
        "only the exact annotation opener is stripped"
    );
}

#[test]
fn ident_stats_read_every_pattern_off_the_text_after_the_identifier() {
    let code = [
        "arg1.f8 = arg1.f16 + arg10.f8;",
        "x = arg1 + arg1 << 2;",
        "if (arg1 < 3 && arg1 == null) {",
        "arg1 = pool[4];",
        "if (y) arg1 = pool[4];",
        "arg1 = (pool[1] + arg1 = ((pool[2]));",
        "arg1 = t8;",
        "arg1 = t8.f12;",
        "arg1 = true;",
    ];
    let stats = FuncEmitter::collect_ident_stats(&code, "arg1");
    assert_eq!(stats.field_access, 2);
    assert_eq!(stats.arith_ops, 2);
    assert_eq!(stats.pool_assign, 2, "counted once per line");
    assert_eq!(stats.call_assign, 1);
}

#[test]
fn code_before_annotation_hides_annotation_from_analysis_but_not_rewrites() {
    let line = "  sink(reg0 /* = arg3 | sp[-16] | (reg1 - 1) */);";
    assert_eq!(
        crate::code_before_annotation(line),
        "  sink(reg0",
        "analysis must stop before the annotation"
    );
    assert!(
        crate::control_flow::replay_identifier_renames(
            line,
            &HashMap::from([("arg3".to_string(), "receiver".to_string())]),
        )
        .contains("/* = receiver | sp[-16] | (reg1 - 1) */"),
        "rewrites must preserve and rename candidate text"
    );
}

#[test]
fn annotation_comment_does_not_trigger_stack_or_pool_aliasing() {
    let ir = FunctionIr {
        function_id: 1020,
        name: "annotationAliasInert".to_string(),
        entry_va: 0x1000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic annotationAliasInert() {".to_string(),
        "  sink(reg0 /* = sp[-16] | \"x\" /* pool[7] */ */);".to_string(),
        "}".to_string(),
    ];
    emitter.apply_name_and_type_hints("annotationAliasInert");
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("stackSlotNeg16") && !out.contains("poolStr7"),
        "annotation must not create aliases:\n{out}"
    );
}

/// Page-based pool loads that the disassembler's register tracker could not follow
/// still reach the decompiler as raw `((pool + <page> /* lsl #N */)).f<off>` text.
/// That text carries a byte displacement, not an entry index, and the decompiler has
/// no pool geometry to convert it, so it must surface the displacement and decline
/// to resolve, rather than divide by the stride and land on a neighbouring slot.
#[test]
fn residual_shifted_pool_syntax_reports_displacement_and_does_not_resolve() {
    let ir = FunctionIr {
        function_id: 215,
        name: "shiftedPoolTarget".to_string(),
        entry_va: 0xf640,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf640,
            instrs: vec![
                LlirInstr {
                    va: 0xf640,
                    op: IROp::Other,
                    src: "mov x9, ((pool + 0x8000)).f3640".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xf644,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xf648,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };
    let mut symbols = HashMap::new();
    symbols.insert(0x9100, "dart_core_print".to_string());
    let pool = HashMap::new();
    let mut semantic = HashMap::new();
    semantic.insert(
        4551u64,
        PoolSemanticHint {
            target_va: Some(0x9100),
            ..PoolSemanticHint::default()
        },
    );

    let artifact = emit_pseudocode_with_pool_context(&ir, &symbols, &pool, &semantic);
    // (8 << 12) + 3640 == 36408 bytes from PP.
    assert!(
        artifact.source.contains("poolOff[36408]"),
        "residual shifted pool access should surface its byte displacement:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("pool[4551]"),
        "displacement 36408 must not be reported as entry index 4551; the real entry \
         index depends on pool geometry the decompiler does not have:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dart.core.print"),
        "an unresolvable pool displacement must not pick up a semantic hint:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("pool + 0x8000"),
        "normalized output should not leak shifted-pool raw syntax:\n{}",
        artifact.source
    );
}

#[test]
fn aliases_repeated_stack_slot_reads() {
    let ir = FunctionIr {
        function_id: 212,
        name: "stackSlotAlias".to_string(),
        entry_va: 0xf620,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic stackSlotAlias(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = fn_0x10(sp[0x10], arg1, arg2, arg3);".to_string(),
        "  final t2 = fn_0x10(sp[0x10], arg1, arg2, arg3);".to_string(),
        "  final t3 = fn_0x10(sp[0x10], arg1, arg2, arg3);".to_string(),
        "  final t4 = fn_0x10(sp[-8], arg1, arg2, arg3);".to_string(),
        "  return t3;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("stackSlotAlias");
    let out = emitter.lines.join("\n");
    assert!(
        out.contains("final stackSlot0x10 = sp[0x10];"),
        "repeated stack slot should be aliased into a prelude local:\n{out}"
    );
    assert!(
        out.contains("fn_0x10(stackSlot0x10, slot1, slot2, slot3);"),
        "stack slot call arguments should use alias:\n{out}"
    );
    assert_eq!(
        out.matches("sp[0x10]").count(),
        1,
        "original stack slot token should remain only in alias declaration:\n{out}"
    );
}

/// A slot below the entry stack pointer holds nothing until this function writes
/// it, so three reads of one are not a value that can be named once at the top:
/// a skipped frame record push writes the slot without printing `sp[N] =`, which
/// is exactly what the written check cannot see. fn_0x9620b4 printed
/// `final stackSlotNeg0x1d0 = sp[-0x1d0];` above the write that fills it.
#[test]
fn does_not_alias_a_slot_below_the_entry_stack_pointer() {
    let ir = FunctionIr {
        function_id: 215,
        name: "stackSlotBelowEntrySp".to_string(),
        entry_va: 0xf638,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic stackSlotBelowEntrySp(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = fn_0x10(sp[-0x1d0], arg1, arg2, arg3);".to_string(),
        "  final t2 = fn_0x10(sp[-0x1d0], arg1, arg2, arg3);".to_string(),
        "  final t3 = fn_0x10(sp[-0x1d0], arg1, arg2, arg3);".to_string(),
        "  return t3;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("stackSlotBelowEntrySp");
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("stackSlotNeg0x1d0"),
        "a slot below the entry stack pointer has no value to hoist:\n{out}"
    );
    assert_eq!(
        out.matches("sp[-0x1d0]").count(),
        3,
        "every read stays at the site that reads it:\n{out}"
    );
}

fn calls_with_pool_string(pool_string: &str, sources: &[&str]) -> String {
    let mut instrs = lines_at(0x1000, sources);
    for instr in &mut instrs {
        if instr.src == "x1" {
            instr.op = IROp::LoadPool;
            instr.target = "pool[5]".to_string();
        }
    }
    let ir = FunctionIr {
        function_id: 911,
        name: "slotText".to_string(),
        entry_va: 0x1000,
        blocks: vec![blk(0, 0x1000, instrs, vec![])],
    };
    let pool = HashMap::from([(5, pool_string.to_string())]);
    emit_pseudocode_with_pool_hints(&ir, &HashMap::new(), &pool).source
}

#[test]
fn a_stack_slot_alias_leaves_recovered_text_alone() {
    let out = calls_with_pool_string(
        "see sp[0x10]",
        &[
            "ldr x2, [x15, #0x10]",
            "bl #0x2000",
            "ldr x2, [x15, #0x10]",
            "bl #0x2000",
            "ldr x2, [x15, #0x10]",
            "x1",
            "bl #0x2000",
            "ret",
        ],
    );
    assert!(out.contains("final stackSlot0x10 = sp[0x10];"), "{out}");
    assert!(out.contains(r#""see sp[0x10]""#), "{out}");
}

#[test]
fn recovered_text_that_spells_a_stack_slot_is_not_a_read_of_it() {
    let out = calls_with_pool_string(
        "see sp[0x10]",
        &[
            "x1",
            "bl #0x2000",
            "x1",
            "bl #0x2000",
            "x1",
            "bl #0x2000",
            "ret",
        ],
    );
    assert_eq!(out.matches(r#""see sp[0x10]""#).count(), 1, "{out}");
    assert!(!out.contains("stackSlot0x10"), "{out}");
}

#[test]
fn does_not_alias_non_repeated_stack_slot_reads() {
    let ir = FunctionIr {
        function_id: 213,
        name: "stackSlotNoAlias".to_string(),
        entry_va: 0xf628,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic stackSlotNoAlias(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = fn_0x10(sp[-0x10], arg1, arg2, arg3);".to_string(),
        "  final t2 = fn_0x10(sp[-0x10], arg1, arg2, arg3);".to_string(),
        "  return t2;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("stackSlotNoAlias");
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("final stackSlotNeg0x10 = sp[-0x10];"),
        "stack slot alias should not be emitted below repetition threshold:\n{out}"
    );
    assert!(
        out.matches("sp[-0x10]").count() >= 2,
        "non-aliased stack slot reads should remain inline:\n{out}"
    );
}

#[test]
fn does_not_alias_repeated_stack_slot_when_written() {
    let ir = FunctionIr {
        function_id: 214,
        name: "stackSlotWrittenNoAlias".to_string(),
        entry_va: 0xf630,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.lines = vec![
        "dynamic stackSlotWrittenNoAlias(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {".to_string(),
        "  final t1 = fn_0x10(sp[-0x60], arg1, arg2, arg3);".to_string(),
        "  sp[-0x60] = t1;".to_string(),
        "  final t2 = fn_0x10(sp[-0x60], arg1, arg2, arg3);".to_string(),
        "  final t3 = fn_0x10(sp[-0x60], arg1, arg2, arg3);".to_string(),
        "  return t3;".to_string(),
        "}".to_string(),
    ];

    emitter.apply_name_and_type_hints("stackSlotWrittenNoAlias");
    let out = emitter.lines.join("\n");
    assert!(
        !out.contains("stackSlotNeg0x60"),
        "written stack slots should not be aliased into immutable locals:\n{out}"
    );
    assert!(
        out.contains("sp[-0x60] = t1;"),
        "stack write site should remain explicit:\n{out}"
    );
}

#[test]
fn annotates_stdlib_call_intent_when_symbol_is_named() {
    let ir = FunctionIr {
        function_id: 22,
        name: "stdlibCall".to_string(),
        entry_va: 0xf700,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf700,
            instrs: vec![
                LlirInstr {
                    va: 0xf700,
                    op: IROp::Call,
                    src: "bl #0x5000".to_string(),
                    target: "#0x5000".to_string(),
                },
                LlirInstr {
                    va: 0xf704,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(0x5000, "dart_core_print".to_string());
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("dart.core.print(); // stdlib:dart.core.print, was: dart_core_print"),
        "missing stdlib call intent annotation:\n{}",
        artifact.source
    );
}

#[test]
fn preserves_dart_patch_library_segments_in_call_intent() {
    let ir = FunctionIr {
        function_id: 220,
        name: "dartPatchCall".to_string(),
        entry_va: 0xf710,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf710,
            instrs: vec![
                LlirInstr {
                    va: 0xf710,
                    op: IROp::Call,
                    src: "bl #0x5100".to_string(),
                    target: "#0x5100".to_string(),
                },
                LlirInstr {
                    va: 0xf714,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(
        0x5100,
        "dart_core_patch_bool_patch_fromEnvironment".to_string(),
    );
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact.source.contains(
            "dart.core_patch.bool_patch.fromEnvironment(); // stdlib:dart.core_patch.bool_patch.fromEnvironment, was: dart_core_patch_bool_patch_fromEnvironment"
        ),
        "dart patch library segment should be preserved in semantic direct-call rewrite:\n{}",
        artifact.source
    );
}

#[test]
fn preserves_dart_owner_segment_in_call_intent() {
    let ir = FunctionIr {
        function_id: 221,
        name: "dartOwnerCall".to_string(),
        entry_va: 0xf718,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf718,
            instrs: vec![
                LlirInstr {
                    va: 0xf718,
                    op: IROp::Call,
                    src: "bl #0x5200".to_string(),
                    target: "#0x5200".to_string(),
                },
                LlirInstr {
                    va: 0xf71c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(
        0x5200,
        "dart_typed_data_TypedData_offsetInBytes".to_string(),
    );
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact.source.contains(
            "dart.typed_data.TypedData.offsetInBytes(); // stdlib:dart.typed_data.TypedData.offsetInBytes, was: dart_typed_data_TypedData_offsetInBytes"
        ),
        "dart owner segment should be preserved in semantic direct-call rewrite:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_canonical_names_the_intent_parser_cannot_split() {
    // The canonical model form joins library, class and method with `_`, so a
    // method that holds one cannot be split back out. These names are the model's
    // own record of the callee; printing an invented library and a numeric
    // method would be worse than leaving the table name alone.
    let ir = FunctionIr {
        function_id: 222,
        name: "canonicalNames".to_string(),
        entry_va: 0xf720,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf720,
            instrs: vec![
                LlirInstr {
                    va: 0xf720,
                    op: IROp::Call,
                    src: "bl #0x5300".to_string(),
                    target: "#0x5300".to_string(),
                },
                LlirInstr {
                    va: 0xf724,
                    op: IROp::Call,
                    src: "bl #0x5310".to_string(),
                    target: "#0x5310".to_string(),
                },
                LlirInstr {
                    va: 0xf728,
                    op: IROp::Call,
                    src: "bl #0x5320".to_string(),
                    target: "#0x5320".to_string(),
                },
                LlirInstr {
                    va: 0xf72c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(0x5300, "dart_io_toUtf8Array_14069316".to_string());
    symbols.insert(0x5310, "dart_io_get_current".to_string());
    symbols.insert(
        0x5320,
        "flutter_material_ElevatedButtonWithIcon_354256481_ElevatedButtonWithIcon_354256481"
            .to_string(),
    );
    let artifact = emit_pseudocode(&ir, &symbols);
    for name in [
        "dart_io_toUtf8Array_14069316",
        "dart_io_get_current",
        "flutter_material_ElevatedButtonWithIcon_354256481_ElevatedButtonWithIcon_354256481",
    ] {
        assert!(
            artifact.source.contains(&format!("{name}();")),
            "a name the intent parser cannot split should be emitted unchanged: {name}\n{}",
            artifact.source
        );
    }
    assert!(
        !artifact.source.contains("was:"),
        "an unsplittable name should not be rewritten with a traceability comment:\n{}",
        artifact.source
    );
}

#[test]
fn annotates_runtime_and_native_call_intents() {
    let ir = FunctionIr {
        function_id: 23,
        name: "runtimeNativeCalls".to_string(),
        entry_va: 0xf800,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf800,
            instrs: vec![
                LlirInstr {
                    va: 0xf800,
                    op: IROp::Call,
                    src: "bl #0x6000".to_string(),
                    target: "#0x6000".to_string(),
                },
                LlirInstr {
                    va: 0xf804,
                    op: IROp::Call,
                    src: "bl #0x7000".to_string(),
                    target: "#0x7000".to_string(),
                },
                LlirInstr {
                    va: 0xf808,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(0x6000, "vm_runtime_Invoke".to_string());
    symbols.insert(0x7000, "native_libc_memcpy".to_string());
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("dart_vm.invoke(); // runtime:dart_vm.invoke, was: vm_runtime_Invoke"),
        "missing runtime call intent annotation:\n{}",
        artifact.source
    );
    assert!(
        artifact
            .source
            .contains("libc.memcpy(); // native:libc.memcpy, was: native_libc_memcpy"),
        "missing native call intent annotation:\n{}",
        artifact.source
    );
}

#[test]
fn annotates_flutter_framework_call_intents() {
    let ir = FunctionIr {
        function_id: 24,
        name: "frameworkCalls".to_string(),
        entry_va: 0xf900,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf900,
            instrs: vec![
                LlirInstr {
                    va: 0xf900,
                    op: IROp::Call,
                    src: "bl #0x6100".to_string(),
                    target: "#0x6100".to_string(),
                },
                LlirInstr {
                    va: 0xf904,
                    op: IROp::Call,
                    src: "bl #0x6200".to_string(),
                    target: "#0x6200".to_string(),
                },
                LlirInstr {
                    va: 0xf908,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(0x6100, "flutter_widgets_State_setState".to_string());
    symbols.insert(
        0x6200,
        "flutter_widgets_StatefulWidget_createState".to_string(),
    );
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("flutter.widgets.State.setState(); // framework:flutter.widgets.State.setState, was: flutter_widgets_State_setState"),
        "missing flutter setState intent annotation:\n{}",
        artifact.source
    );
    assert!(
        artifact
            .source
            .contains("flutter.widgets.StatefulWidget.createState(); // framework:flutter.widgets.StatefulWidget.createState, was: flutter_widgets_StatefulWidget_createState"),
        "missing flutter createState intent annotation:\n{}",
        artifact.source
    );
}

#[test]
fn preserves_flutter_class_and_method_tokens_with_underscores() {
    let ir = FunctionIr {
        function_id: 241,
        name: "frameworkUnderscoreCall".to_string(),
        entry_va: 0xf910,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xf910,
            instrs: vec![
                LlirInstr {
                    va: 0xf910,
                    op: IROp::Call,
                    src: "bl #0x6210".to_string(),
                    target: "#0x6210".to_string(),
                },
                LlirInstr {
                    va: 0xf914,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(
        0x6210,
        "flutter_widgets_Render_Flex_perform_layout".to_string(),
    );
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact.source.contains(
            "flutter.widgets.Render_Flex.perform_layout(); // framework:flutter.widgets.Render_Flex.perform_layout, was: flutter_widgets_Render_Flex_perform_layout"
        ),
        "flutter intent parsing should preserve underscore-heavy class/method splits:\n{}",
        artifact.source
    );
}

/// A resolved pool slot is a known string wherever it is used, not only where
/// it happens to land in a call argument.
#[test]
fn pool_values_render_as_literals_outside_call_arguments() {
    let ir = FunctionIr {
        function_id: 900,
        name: "poolValueUses".to_string(),
        entry_va: 0x11000,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0x11000,
            instrs: vec![
                LlirInstr {
                    va: 0x11000,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[40]".to_string(),
                },
                // store to a frame local
                LlirInstr {
                    va: 0x11004,
                    op: IROp::Other,
                    src: "stur x1, [x29, #-8]".to_string(),
                    target: String::new(),
                },
                // compare against another register
                LlirInstr {
                    va: 0x11008,
                    op: IROp::Other,
                    src: "cmp x2, x1".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0x1100c,
                    op: IROp::Other,
                    src: "mov x0, x1".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0x11010,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let symbols = HashMap::new();
    let mut pool = HashMap::new();
    pool.insert(40u64, "onError".to_string());
    let out = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool).source;

    assert!(
        out.contains("= \"onError\" /* pool[40] */;"),
        "pool value assigned to a local should read as the string:\n{out}"
    );
    assert!(
        out.contains("return \"onError\" /* pool[40] */;"),
        "returned pool value should read as the string:\n{out}"
    );
    assert!(
        !out.contains("= pool[40];"),
        "no use should be left as a bare slot when the value is known:\n{out}"
    );
}

/// Dereferencing a pooled object is not the same as using its value. `pool[40].f7`
/// reads a field of the object in slot 40, so rendering the string there would claim a
/// field access on a literal; the slot keeps its inline mapping instead.
#[test]
fn pool_field_access_keeps_the_slot_rather_than_the_literal() {
    let ir = FunctionIr {
        function_id: 901,
        name: "poolFieldUse".to_string(),
        entry_va: 0x12000,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0x12000,
            instrs: vec![
                LlirInstr {
                    va: 0x12000,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[40]".to_string(),
                },
                LlirInstr {
                    va: 0x12004,
                    op: IROp::Other,
                    src: "ldur x2, [x1, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0x12008,
                    op: IROp::Other,
                    src: "stur x2, [x29, #-8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0x1200c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let symbols = HashMap::new();
    let mut pool = HashMap::new();
    pool.insert(40u64, "onError".to_string());
    let out = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool).source;

    assert!(
        !out.contains("\"onError\" /* pool[40] */.f"),
        "a field read must not be rendered as a field of a string literal:\n{out}"
    );
    assert!(
        out.contains("pool[40 /* \"onError\" */].f8"),
        "the field base stays a slot, and the offset is reported untagged:\n{out}"
    );
}

#[test]
fn annotates_package_call_intents_from_machine_symbol_names() {
    let ir = FunctionIr {
        function_id: 26,
        name: "packageCalls".to_string(),
        entry_va: 0xfb00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xfb00,
            instrs: vec![
                LlirInstr {
                    va: 0xfb00,
                    op: IROp::Call,
                    src: "bl #0x6300".to_string(),
                    target: "#0x6300".to_string(),
                },
                LlirInstr {
                    va: 0xfb04,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(
        0x6300,
        "package_spotube_ConnectService_executeCommandAsync".to_string(),
    );
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("spotube.ConnectService.executeCommandAsync(); // package:spotube.ConnectService.executeCommandAsync, was: package_spotube_ConnectService_executeCommandAsync"),
        "missing package call intent annotation:\n{}",
        artifact.source
    );
}

#[test]
fn preserves_package_owner_and_method_tokens_with_underscores() {
    let ir = FunctionIr {
        function_id: 27,
        name: "packageUnderscoreCall".to_string(),
        entry_va: 0xfb08,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xfb08,
            instrs: vec![
                LlirInstr {
                    va: 0xfb08,
                    op: IROp::Call,
                    src: "bl #0x6310".to_string(),
                    target: "#0x6310".to_string(),
                },
                LlirInstr {
                    va: 0xfb0c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut symbols = HashMap::new();
    symbols.insert(0x6310, "package_spotube_Foo_Bar_internal_init".to_string());
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact.source.contains(
            "spotube.Foo_Bar.internal_init(); // package:spotube.Foo_Bar.internal_init, was: package_spotube_Foo_Bar_internal_init"
        ),
        "package intent parsing should preserve underscore-heavy owner/method splits:\n{}",
        artifact.source
    );
}

/// A string in an argument register is what the call passes, not what it calls.
///
/// Every value below is a selector-shaped name passed to an unnamed direct
/// call. The instruction stream only shows `bl #<address>`, so the recovered
/// name stays and nothing claims what the callee is.
#[test]
fn does_not_name_a_direct_call_from_a_selector_like_pool_string() {
    let cases: &[(u64, &str, u64, &str)] = &[
        (0x6100, "sub_6100", 42, "setState"),
        (0x7000, "sub_7000", 7, "addPostFrameCallback"),
        (0x7100, "sub_7100", 9, "catchError"),
        (0x7200, "sub_7200", 13, "offsetInBytes"),
        (0x7240, "sub_7240", 28, "_nativeSetFloat32x4"),
        (0x7250, "sub_7250", 29, "_UnmodifiableUint8ArrayView"),
        (0x7260, "sub_7260", 30, "_Int32ArrayView"),
        (0x7280, "sub_7280", 21, "match_end_index"),
        (0x7300, "sub_7300", 14, "supportsAnsiEscapes"),
        (0x7400, "sub_7400", 15, "nativeSetFloat32"),
        (0x7500, "sub_7500", 16, "yieldStarIterable"),
        (0x7900, "sub_7900", 24, "_listEquals"),
        (0x7910, "sub_7910", 25, "_prependTypeArguments"),
        (0x7920, "sub_7920", 26, "_StreamController"),
        (0x7930, "sub_7930", 27, "_RawDatagramSocket"),
        (0x7600, "sub_7600", 17, "_CompileTimeError"),
        (0x7700, "sub_7700", 18, "_NativeSocket"),
        (0x7800, "sub_7800", 19, "_Closure"),
        (0x7900, "sub_7900", 20, "_TypeParameter"),
    ];
    for (i, (callee_va, callee_name, pool_index, selector)) in cases.iter().enumerate() {
        let ir = FunctionIr {
            function_id: 520 + i as u64,
            name: "selectorLikeArgument".to_string(),
            entry_va: 0x1f00,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: 0x1f00,
                instrs: vec![
                    LlirInstr {
                        va: 0x1f00,
                        op: IROp::LoadPool,
                        src: "x1".to_string(),
                        target: format!("pool[{pool_index}]"),
                    },
                    LlirInstr {
                        va: 0x1f04,
                        op: IROp::Call,
                        src: format!("bl #0x{callee_va:x}"),
                        target: format!("0x{callee_va:x}"),
                    },
                    LlirInstr {
                        va: 0x1f08,
                        op: IROp::Return,
                        src: "ret".to_string(),
                        target: String::new(),
                    },
                ],
                succs: Vec::new(),
                preds: Vec::new(),
            }],
        };
        let mut symbols = HashMap::new();
        symbols.insert(*callee_va, callee_name.to_string());
        let mut pool = HashMap::new();
        pool.insert(*pool_index, selector.to_string());
        let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
        assert!(
            artifact.source.contains(&format!(
                "{callee_name}(\"{selector}\" /* pool[{pool_index}] */)"
            )),
            "{selector} in an argument must not rename {callee_name}:\n{}",
            artifact.source
        );
        for tag in [
            "framework:",
            "stdlib:",
            "runtime:",
            "native:",
            "owner:",
            "[selector]",
        ] {
            assert!(
                !artifact.source.contains(tag),
                "{selector} in an argument must not be printed as a {tag} claim about {callee_name}:\n{}",
                artifact.source
            );
        }
    }
}

/// `resultTmpN` claims the local was assigned from a call result, so a `t`-prefixed
/// value that is not a numbered call temporary must not earn that name.
///
/// `thread.f104.f1968` and `true` both start with `t` and are ubiquitous in
/// real output, so a prefix test is not enough.
#[test]
fn a_t_prefixed_value_that_is_not_a_call_result_is_not_named_result_tmp() {
    let ir = FunctionIr {
        function_id: 9,
        name: "tPrefix".to_string(),
        entry_va: 0x9000,
        blocks: Vec::new(),
    };
    let symbols = HashMap::new();
    let mut emitter = FuncEmitter::new(&ir, &symbols);
    emitter.locals.insert(-8, "local_m8".to_string());
    emitter.locals.insert(-16, "local_m16".to_string());
    emitter.locals.insert(-24, "local_m24".to_string());
    emitter.locals.insert(-32, "local_m32".to_string());
    emitter.locals.insert(-40, "local_m40".to_string());
    emitter.locals.insert(-48, "local_m48".to_string());
    emitter.lines = vec![
        "dynamic tPrefix(dynamic arg0) {".to_string(),
        "  var local_m8;".to_string(),
        "  var local_m16;".to_string(),
        "  var local_m24;".to_string(),
        "  var local_m32;".to_string(),
        "  var local_m40;".to_string(),
        "  var local_m48;".to_string(),
        "  local_m8 = thread.f104.f1968;".to_string(),
        "  local_m16 = true;".to_string(),
        "  local_m24 = t7;".to_string(),
        // Side by side, as they appear in 00115_sub_613bb8: one local assigned the
        // whole call temporary, a different local assigned a field of it.
        "  local_m32 = t8;".to_string(),
        "  local_m40 = t8.f12;".to_string(),
        // An unnumbered `t` is not a call temporary either. This is the only case the
        // digit half of the predicate decides on its own: the terminator half already
        // rejects `thread` and `true`, so without this line that half tests nothing.
        "  local_m48 = t;".to_string(),
        "  return local_m8;".to_string(),
        "}".to_string(),
    ];
    emitter.apply_name_and_type_hints("tPrefix");
    let out = emitter.lines.join("\n");
    // Every rejection below is a negative assertion, so an unregistered local would
    // look like a pass: it keeps its `local_mN` spelling, contains no `resultTmp`, and
    // the case silently tests nothing. This makes that failure loud, once, for all of
    // them - it already caught two omissions while this fixture was being written.
    assert!(
        !out.contains("local_m"),
        "every local must be registered in `emitter.locals` or its case is vacuous:\n{out}"
    );
    let line_with = |rhs: &str| -> String {
        out.lines()
            .find(|line| line.trim_end().ends_with(rhs))
            .unwrap_or_else(|| panic!("no line ending in {rhs}:\n{out}"))
            .to_string()
    };
    for claim in ["= thread.f104.f1968;", "= true;", "= t8.f12;", "= t;"] {
        let line = line_with(claim);
        assert!(
            !line.contains("resultTmp"),
            "{claim} is not a call result, so its local must not be named resultTmp: {line}"
        );
    }
    // The genuine cases still earn the name, so the check is not vacuous. `t8` is the
    // discriminating pair with `t8.f12` above: same temporary, different assignment shape.
    for genuine in ["= t7;", "= t8;"] {
        let line = line_with(genuine);
        assert!(
            line.contains("resultTmp"),
            "an assignment from a whole numbered call temporary must be resultTmp: {line}"
        );
    }
}

#[test]
fn split_operands_keeps_bracketed_commas_and_drops_empty_pieces() {
    assert_eq!(
        split_operands(" x0, [x1, #0x10]! ,, {v0.16b, v1.16b}, lsl #2,"),
        ["x0", "[x1, #0x10]!", "{v0.16b", "v1.16b}", "lsl #2"]
    );
    assert!(split_operands("  ").is_empty());
}
