#[test]
fn emits_callable_style_for_generic_indirect_targets() {
    let ir = FunctionIr {
        function_id: 12,
        name: "indirectCall".to_string(),
        entry_va: 0xc000,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc000,
            instrs: vec![
                LlirInstr {
                    va: 0xc000,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc004,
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
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("indirectTarget9(); // indirect via: indirectTarget9"),
        "generic indirect calls should render callable style:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dynamicCall(indirectTarget9"),
        "generic indirect calls should avoid dynamicCall text:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_recovered_name_at_every_site_when_the_selector_is_an_argument() {
    // Both sites pass the same string and neither says anything about the
    // callee: an argument register carries what this call passes. Naming from it
    // used to rename the first site and, in an earlier pass, every site that
    // resolved to the same address.
    let ir = vec![
        FunctionIr {
            function_id: 511,
            name: "selectorSites".to_string(),
            entry_va: 0x1900,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: 0x1900,
                instrs: vec![
                    LlirInstr {
                        va: 0x1900,
                        op: IROp::LoadPool,
                        src: "x1".to_string(),
                        target: "pool[64]".to_string(),
                    },
                    LlirInstr {
                        va: 0x1904,
                        op: IROp::Call,
                        src: "bl #0x9000".to_string(),
                        target: "0x9000".to_string(),
                    },
                    LlirInstr {
                        va: 0x1908,
                        op: IROp::LoadPool,
                        src: "x1".to_string(),
                        target: "pool[64]".to_string(),
                    },
                    LlirInstr {
                        va: 0x190c,
                        op: IROp::Call,
                        src: "bl #0x9000".to_string(),
                        target: "0x9000".to_string(),
                    },
                    LlirInstr {
                        va: 0x1910,
                        op: IROp::Return,
                        src: "ret".to_string(),
                        target: String::new(),
                    },
                ],
                succs: Vec::new(),
                preds: Vec::new(),
            }],
        },
        FunctionIr {
            function_id: 512,
            name: "noSelectorSite".to_string(),
            entry_va: 0x1c00,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: 0x1c00,
                instrs: vec![
                    LlirInstr {
                        va: 0x1c00,
                        op: IROp::Call,
                        src: "bl #0x9000".to_string(),
                        target: "0x9000".to_string(),
                    },
                    LlirInstr {
                        va: 0x1c04,
                        op: IROp::Return,
                        src: "ret".to_string(),
                        target: String::new(),
                    },
                ],
                succs: Vec::new(),
                preds: Vec::new(),
            }],
        },
    ];
    let mut symbols = HashMap::new();
    symbols.insert(0x9000u64, "sub_9000".to_string());
    let mut pool = HashMap::new();
    pool.insert(64u64, "_CompileTimeError".to_string());
    let artifacts = emit_program_with_pool_hints(&ir, &symbols, &pool);
    let selector_sites = artifacts
        .iter()
        .find(|a| a.function_id == 511)
        .expect("selectorSites artifact");
    let no_selector_site = artifacts
        .iter()
        .find(|a| a.function_id == 512)
        .expect("noSelectorSite artifact");
    assert!(
        selector_sites.source.contains("sub_9000("),
        "an argument's contents must not name the callee:\n{}",
        selector_sites.source
    );
    assert!(
        !selector_sites.source.contains("_CompileTimeError.new("),
        "a selector-like argument must not be printed as the callee:\n{}",
        selector_sites.source
    );
    assert!(
        no_selector_site.source.contains("sub_9000("),
        "a site with no evidence should keep the recovered address:\n{}",
        no_selector_site.source
    );
    assert!(
        !no_selector_site.source.contains("inferred from:"),
        "a callee name must not be inferred from other call sites:\n{}",
        no_selector_site.source
    );
}

/// An unnamed callee whose argument happens to be a selector-shaped string
/// keeps the address it was recovered at.
///
/// On a real Serwalker decompile of LocalSend this read
/// `dart.core.contains(receiver, "contains-task-list") // was: fn_0xc61608`:
/// the callee's name came from a string it was passed, so the artifact claimed a
/// stdlib method that nothing in the instruction stream identifies.
#[test]
fn keeps_recovered_name_when_a_pool_string_argument_looks_like_a_selector() {
    let ir = FunctionIr {
        function_id: 513,
        name: "selectorLikeArgument".to_string(),
        entry_va: 0x1d00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0x1d00,
            instrs: vec![
                LlirInstr {
                    va: 0x1d00,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[40]".to_string(),
                },
                LlirInstr {
                    va: 0x1d04,
                    op: IROp::Call,
                    src: "bl #0xc61608".to_string(),
                    target: "0xc61608".to_string(),
                },
                LlirInstr {
                    va: 0x1d08,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };
    let mut pool = HashMap::new();
    pool.insert(40u64, "contains".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &HashMap::new(), &pool);
    assert!(
        artifact
            .source
            .contains("fn_0xc61608(\"contains\" /* pool[40] */);"),
        "a selector-like argument must not rename the callee:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("stdlib:") && !artifact.source.contains("dart.core.contains("),
        "a selector-like argument must not tag the callee as stdlib:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("was: fn_0xc61608"),
        "nothing was renamed away from the recovered name:\n{}",
        artifact.source
    );
}

/// The callee's own symbol name is evidence about the callee, so a named direct
/// call still gets its intent rewrite even when an argument carries a
/// selector-shaped pool string.
#[test]
fn rewrites_named_direct_call_from_its_symbol_name() {
    let ir = FunctionIr {
        function_id: 514,
        name: "namedDirectCall".to_string(),
        entry_va: 0x1e00,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0x1e00,
            instrs: vec![
                LlirInstr {
                    va: 0x1e00,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[40]".to_string(),
                },
                LlirInstr {
                    va: 0x1e04,
                    op: IROp::Call,
                    src: "bl #0x616a00".to_string(),
                    target: "0x616a00".to_string(),
                },
                LlirInstr {
                    va: 0x1e08,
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
    symbols.insert(0x616a00u64, "dart_core_print".to_string());
    let mut pool = HashMap::new();
    pool.insert(40u64, "contains".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "dart.core.print(\"contains\" /* pool[40] */); // stdlib:dart.core.print, was: dart_core_print"
        ),
        "a recovered symbol name must still name the call; the argument must not:\n{}",
        artifact.source
    );
}

#[test]
fn ignores_long_sentence_like_owner_markers() {
    let ir = FunctionIr {
        function_id: 503,
        name: "ownerSentenceFilter".to_string(),
        entry_va: 0x1700,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0x1700,
            instrs: vec![
                LlirInstr {
                    va: 0x1700,
                    op: IROp::LoadPool,
                    src: "x3".to_string(),
                    target: "pool[2488]".to_string(),
                },
                LlirInstr {
                    va: 0x1704,
                    op: IROp::Call,
                    src: "bl #0x9001".to_string(),
                    target: "0x9001".to_string(),
                },
                LlirInstr {
                    va: 0x1708,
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
    symbols.insert(0x9001u64, "sub_9001".to_string());
    let mut pool = HashMap::new();
    pool.insert(
        2488u64,
        "To resolve this error, maintain at least one listener on the stream, or create an ImageStreamCompleterHandle from the keepAlive method, or create a new stream for the image.".to_string(),
    );
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("sub_9001("),
        "sentence-like marker should not become synthetic owner.invoke path:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains(".invoke("),
        "sentence-like marker should not produce owner invoke rewrite:\n{}",
        artifact.source
    );
}

#[test]
fn emits_callable_style_for_noncanonical_indirect_targets() {
    let ir = FunctionIr {
        function_id: 121,
        name: "indirectCallNoncanonical".to_string(),
        entry_va: 0xc020,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc020,
            instrs: vec![
                LlirInstr {
                    va: 0xc020,
                    op: IROp::Call,
                    src: "blr xzr".to_string(),
                    target: "xzr".to_string(),
                },
                LlirInstr {
                    va: 0xc024,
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
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("xzr(); // indirect via: xzr"),
        "noncanonical indirect targets should still prefer callable fallback style:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dynamicCall(xzr"),
        "noncanonical indirect targets should avoid dynamicCall when callable fallback is safe:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_an_unrecorded_dispatch_target_as_the_callee() {
    let ir = FunctionIr {
        function_id: 45,
        name: "dispatchInvokeFallback".to_string(),
        entry_va: 0xc100,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc100,
            instrs: vec![
                LlirInstr {
                    va: 0xc100,
                    op: IROp::Call,
                    src: "blr x30".to_string(),
                    target: "x30".to_string(),
                },
                LlirInstr {
                    va: 0xc104,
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
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("final t1 = dispatchTarget(); // indirect via: dispatchTarget"),
        "an unrecorded dispatch target should print its own alias as the callee:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.invoke("),
        "nothing in the binary names the callee invoke:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dynamicCall(dispatchTarget"),
        "dispatchTarget fallback should avoid dynamicCall form:\n{}",
        artifact.source
    );
}

#[test]
fn rewrites_dispatch_target_fallback_to_resolved_target_invoke() {
    let ir = FunctionIr {
        function_id: 453,
        name: "dispatchResolvedTargetInvokeFallback".to_string(),
        entry_va: 0xc108,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc108,
            instrs: vec![
                LlirInstr {
                    va: 0xc108,
                    op: IROp::Other,
                    src: "mov x30, x1".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc10c,
                    op: IROp::Call,
                    src: "blr x30".to_string(),
                    target: "x30".to_string(),
                },
                LlirInstr {
                    va: 0xc110,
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
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact
            .source
            .contains("slot0(); // indirect via: dispatchTarget"),
        "resolved dispatch target should render as target(...) fallback:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatchTarget("),
        "resolved dispatch target should avoid the unrecorded dispatchTarget fallback:\n{}",
        artifact.source
    );
}

/// A library URI in an argument register names a library the callee was passed,
/// not the library the callee lives in.
#[test]
fn does_not_rewrite_dispatch_target_fallback_from_a_library_uri_argument() {
    let cases: &[(u64, &str)] = &[
        (44, "package:flutter/src/widgets/heroes.dart"),
        (45, "package:spotube/models/connect/load.dart"),
    ];
    for (i, (pool_index, uri)) in cases.iter().enumerate() {
        let ir = FunctionIr {
            function_id: 550 + i as u64,
            name: "dispatchLibraryInvokeFallback".to_string(),
            entry_va: 0xc110,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: 0xc110,
                instrs: vec![
                    LlirInstr {
                        va: 0xc110,
                        op: IROp::LoadPool,
                        src: "x2".to_string(),
                        target: format!("pool[{pool_index}]"),
                    },
                    LlirInstr {
                        va: 0xc114,
                        op: IROp::Call,
                        src: "blr x30".to_string(),
                        target: "x30".to_string(),
                    },
                    LlirInstr {
                        va: 0xc118,
                        op: IROp::Return,
                        src: "ret".to_string(),
                        target: String::new(),
                    },
                ],
                succs: Vec::new(),
                preds: Vec::new(),
            }],
        };
        let mut pool = HashMap::new();
        pool.insert(*pool_index, uri.to_string());
        let artifact = emit_pseudocode_with_pool_hints(&ir, &HashMap::new(), &pool);
        let expected = format!(
            "final t1 = dispatchTarget(slot0, \"{uri}\" /* pool[{pool_index}] */);{}",
            " // indirect via: dispatchTarget"
        );
        assert!(
            artifact.source.contains(&expected),
            "a library URI in an argument must not rename the dispatch fallback:\n{}",
            artifact.source
        );
        assert!(
            !artifact.source.contains("[library]"),
            "a library URI in an argument must not be printed as a library claim:\n{}",
            artifact.source
        );
    }
}

fn field_pool_ir(name: &str, entry: u64, idx: u64) -> FunctionIr {
    FunctionIr {
        function_id: 460,
        name: name.to_string(),
        entry_va: entry,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: entry,
            instrs: vec![
                LlirInstr {
                    va: entry,
                    op: IROp::LoadPool,
                    src: "x2".to_string(),
                    target: format!("pool[{idx}]"),
                },
                LlirInstr {
                    va: entry + 4,
                    op: IROp::Call,
                    src: "bl #0x6141f8".to_string(),
                    target: "0x6141f8".to_string(),
                },
                LlirInstr {
                    va: entry + 8,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    }
}

fn pool_symbols() -> HashMap<u64, String> {
    HashMap::from([(0x6141f8u64, "sub_6141f8".to_string())])
}

fn field_hint(field: &str) -> HashMap<u64, PoolSemanticHint> {
    let mut semantic = HashMap::new();
    semantic.insert(
        7u64,
        PoolSemanticHint {
            field: Some(field.to_string()),
            ..PoolSemanticHint::default()
        },
    );
    semantic
}

#[test]
fn a_pool_field_entry_is_annotated_as_a_field_and_never_printed_as_a_string() {
    let ir = field_pool_ir("loadsField", 0xc200, 7);
    for field in [
        "LocaleSettings.instance",
        "AnimationController._value@287066280",
        "httpProvider",
    ] {
        let artifact = emit_pseudocode_with_pool_context(
            &ir,
            &pool_symbols(),
            &HashMap::new(),
            &field_hint(field),
        );
        assert!(
            artifact
                .source
                .contains(&format!("pool[7 /* field: {field} */]")),
            "the field name must reach the pseudocode as a field annotation:\n{}",
            artifact.source
        );
        assert!(
            !artifact.source.contains(&format!("\"{field}\"")),
            "a field name is not a string literal:\n{}",
            artifact.source
        );
        // Typed as an object reference, not as a string.
        assert!(
            !artifact.source.contains("String slot") && !artifact.source.contains("String x2"),
            "a field entry must not type its local as a string:\n{}",
            artifact.source
        );
    }
}

#[test]
fn a_field_annotation_that_could_close_the_comment_is_dropped() {
    let ir = field_pool_ir("loadsField", 0xc200, 7);
    for hostile in ["a*/b", "a/*b", "a\"b", "a\\b", "a\nb"] {
        let artifact = emit_pseudocode_with_pool_context(
            &ir,
            &pool_symbols(),
            &HashMap::new(),
            &field_hint(hostile),
        );
        assert!(
            !artifact.source.contains("field:"),
            "{hostile:?} must not be printed:\n{}",
            artifact.source
        );
    }
}

/// A register copy annotates the loaded operand, and the return that reads the
/// copy annotates it again. A field whose name reads like a pool reference must
/// not be annotated a second time inside its own comment.
#[test]
fn a_field_name_that_reads_like_a_pool_reference_is_annotated_once() {
    let mut ir = field_pool_ir("copiesField", 0xc200, 7);
    ir.blocks[0].instrs[1] = LlirInstr {
        va: 0xc204,
        op: IROp::Other,
        src: "mov x0, x2".to_string(),
        target: String::new(),
    };
    let artifact = emit_pseudocode_with_pool_context(
        &ir,
        &pool_symbols(),
        &HashMap::new(),
        &field_hint("pool[7]"),
    );
    assert!(
        artifact.source.contains("pool[7 /* field: pool[7] */]"),
        "{}",
        artifact.source
    );
    assert_eq!(
        artifact.source.matches("/* field:").count(),
        1,
        "the annotation is not annotated again:\n{}",
        artifact.source
    );
}

/// A register copy keeps the annotated text of the loaded entry. A field name or
/// a string in it that reads like a pool reference loads nothing, so the entry it
/// seems to name is no selector candidate.
#[test]
fn a_pool_reference_inside_recovered_text_is_no_selector_candidate() {
    let mut ir = field_pool_ir("passesText", 0xc200, 7);
    ir.blocks[0].instrs[1] = LlirInstr {
        va: 0xc204,
        op: IROp::Call,
        src: "blr x9".to_string(),
        target: "x9".to_string(),
    };
    ir.blocks[0].instrs.insert(1, stmt(0xc202, "mov x1, x2"));
    let selector = (8u64, "removeAt".to_string());
    let string = HashMap::from([(7u64, "pool[8]".to_string()), selector.clone()]);
    for (pool, fields, expected) in [
        (
            HashMap::from([selector]),
            field_hint("pool[8]"),
            "pool[7 /* field: pool[8] */]",
        ),
        (string, HashMap::new(), "\"pool[8]\" /* pool[7] */"),
    ] {
        let out = emit_pseudocode_with_pool_context(&ir, &HashMap::new(), &pool, &fields).source;
        assert!(out.contains(expected), "{expected} is an argument:\n{out}");
        assert!(!out.contains("removeAt"), "{out}");
    }
}

#[test]
fn a_string_pool_entry_still_prints_as_a_quoted_literal_beside_a_field_hint() {
    let ir = field_pool_ir("loadsString", 0xc300, 7);
    let mut pool = HashMap::new();
    pool.insert(7u64, "hello".to_string());
    let artifact =
        emit_pseudocode_with_pool_context(&ir, &pool_symbols(), &pool, &field_hint("ignored"));
    assert!(
        artifact.source.contains("\"hello\" /* pool[7] */"),
        "string behaviour is unchanged:\n{}",
        artifact.source
    );
    assert!(!artifact.source.contains("field:"), "{}", artifact.source);
}

/// A `Field` entry that a call branches through: `pool[7].f8` is a slot of the
/// field object, so the field's name annotates the operand and names no callee.
#[test]
fn a_field_entry_inside_a_larger_operand_is_annotated_once_and_names_no_callee() {
    let ir = FunctionIr {
        function_id: 461,
        name: "callsThroughField".to_string(),
        entry_va: 0xc400,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc400,
            instrs: vec![
                LlirInstr {
                    va: 0xc400,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[7]".to_string(),
                },
                LlirInstr {
                    va: 0xc404,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc408,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc40c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };
    let artifact = emit_pseudocode_with_pool_context(
        &ir,
        &HashMap::new(),
        &HashMap::new(),
        &field_hint("Router.onGenerateRoute"),
    );
    assert!(
        artifact.source.contains(
            "indirectTarget9(); // target: pool[7 /* field: Router.onGenerateRoute */].f8, indirect via: indirectTarget9"
        ),
        "the field annotates the operand it is part of, once:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("onGenerateRoute(") && !artifact.source.contains("selector"),
        "a field name is not a selector and names no callee:\n{}",
        artifact.source
    );
}

fn immediate_hint(idx: u64, text: &str) -> HashMap<u64, PoolSemanticHint> {
    HashMap::from([(
        idx,
        PoolSemanticHint {
            immediate: Some(text.to_string()),
            ..PoolSemanticHint::default()
        },
    )])
}

/// An integer slot keeps its reference: the annotation states the word, the
/// local it lands in keeps the name and type it gets today, and a dereference of
/// the slot carries the annotation exactly once.
#[test]
fn an_immediate_pool_entry_is_annotated_not_substituted_typed_or_hoisted() {
    // The slot is stored to the same frame local three times.
    let store_to_local = |va: u64| {
        [
            LlirInstr {
                va,
                op: IROp::LoadPool,
                src: "x1".to_string(),
                target: "pool[5]".to_string(),
            },
            LlirInstr {
                va: va + 4,
                op: IROp::Other,
                src: "stur x1, [x29, #-8]".to_string(),
                target: String::new(),
            },
        ]
    };
    let ir = FunctionIr {
        function_id: 462,
        name: "loadsImmediate".to_string(),
        entry_va: 0xc500,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc500,
            instrs: store_to_local(0xc500)
                .into_iter()
                .chain(store_to_local(0xc508))
                .chain(store_to_local(0xc510))
                .chain([
                LlirInstr {
                    va: 0xc518,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[5]".to_string(),
                },
                LlirInstr {
                    va: 0xc51c,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc520,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc524,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ]).collect(),
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };
    let note = "4607182418800017408 (0x3ff0000000000000)";
    let artifact = emit_pseudocode_with_pool_context(
        &ir,
        &pool_symbols(),
        &HashMap::new(),
        &immediate_hint(5, note),
    );
    let src = &artifact.source;
    let annotated = format!("pool[5 /* imm: {note} */]");
    assert!(src.contains(&annotated), "{src}");
    assert!(
        src.contains(&format!("{annotated}.f8")),
        "the dereference carries the annotation on the reference:\n{src}"
    );
    assert_eq!(
        src.matches("/* imm:").count(),
        src.matches(&annotated).count(),
        "an annotation is never nested or doubled:\n{src}"
    );
    let bare = emit_pseudocode_with_pool_context(
        &ir,
        &pool_symbols(),
        &HashMap::new(),
        &HashMap::new(),
    );
    assert!(
        src.contains("dynamic poolVal1;") && bare.source.contains("dynamic poolVal1;"),
        "the local keeps the name and type it gets without the annotation:\n{src}"
    );
    assert!(
        !src.contains("String ") && !src.contains("int ") && !src.contains("poolStr"),
        "an integer slot is not typed as String or int and is never hoisted:\n{src}"
    );
    assert!(
        !src.contains("= 4607182418800017408") && !src.contains("(4607182418800017408)"),
        "the slot is never replaced by its number:\n{src}"
    );
}

#[test]
fn does_not_rewrite_generic_direct_call_from_owner_and_library_arguments() {
    let ir = FunctionIr {
        function_id: 455,
        name: "directOwnerInvokeRewrite".to_string(),
        entry_va: 0xc113,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc113,
            instrs: vec![
                LlirInstr {
                    va: 0xc113,
                    op: IROp::LoadPool,
                    src: "x2".to_string(),
                    target: "pool[44]".to_string(),
                },
                LlirInstr {
                    va: 0xc117,
                    op: IROp::LoadPool,
                    src: "x3".to_string(),
                    target: "pool[45]".to_string(),
                },
                LlirInstr {
                    va: 0xc11b,
                    op: IROp::Call,
                    src: "bl #0x6141f8".to_string(),
                    target: "0x6141f8".to_string(),
                },
                LlirInstr {
                    va: 0xc11f,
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
    symbols.insert(0x6141f8u64, "sub_6141f8".to_string());
    let mut pool = HashMap::new();
    pool.insert(44u64, "package:flutter/src/widgets/heroes.dart".to_string());
    pool.insert(45u64, "RenderErrorBox.".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "sub_6141f8(slot0, \"package:flutter/src/widgets/heroes.dart\" /* pool[44] */, \"RenderErrorBox.\" /* pool[45] */);"
        ),
        "owner and library markers in arguments must not rename a direct call:\n{}",
        artifact.source
    );
    for tag in ["framework:", "stdlib:", "owner:", ".invoke("] {
        assert!(
            !artifact.source.contains(tag),
            "owner and library markers in arguments must not be printed as a {tag} claim:\n{}",
            artifact.source
        );
    }
}

#[test]
fn does_not_rewrite_generic_direct_call_from_a_library_uri_argument() {
    let ir = FunctionIr {
        function_id: 456,
        name: "directLibraryInvokeRewrite".to_string(),
        entry_va: 0xc130,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc130,
            instrs: vec![
                LlirInstr {
                    va: 0xc130,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[4656]".to_string(),
                },
                LlirInstr {
                    va: 0xc134,
                    op: IROp::Call,
                    src: "bl #0x9002".to_string(),
                    target: "0x9002".to_string(),
                },
                LlirInstr {
                    va: 0xc138,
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
    symbols.insert(0x9002u64, "sub_9002".to_string());
    let mut pool = HashMap::new();
    pool.insert(4656u64, "dart:core-patch/bool_patch.dart".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact
            .source
            .contains("sub_9002(\"dart:core-patch/bool_patch.dart\" /* pool[4656] */);"),
        "a library URI argument must not rename a direct call:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("stdlib:") && !artifact.source.contains("[library]"),
        "a library URI argument must not be printed as a claim about the callee:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_dispatch_target_slot_alias_with_a_library_uri_argument() {
    let ir = FunctionIr {
        function_id: 454,
        name: "dispatchLibraryTargetCommentAlias".to_string(),
        entry_va: 0xc112,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc112,
            instrs: vec![
                LlirInstr {
                    va: 0xc112,
                    op: IROp::Other,
                    src: "mov x30, x21".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc116,
                    op: IROp::Other,
                    src: "ldr x30, [x30, #0]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc11a,
                    op: IROp::LoadPool,
                    src: "x2".to_string(),
                    target: "pool[44]".to_string(),
                },
                LlirInstr {
                    va: 0xc11e,
                    op: IROp::Call,
                    src: "blr x30".to_string(),
                    target: "x30".to_string(),
                },
                LlirInstr {
                    va: 0xc122,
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
    pool.insert(44u64, "package:flutter/src/widgets/heroes.dart".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "dispatchTable.f0(slot0, \"package:flutter/src/widgets/heroes.dart\" /* pool[44] */); // indirect via: dispatchTarget"
        ),
        "the dispatch table register is named, so the slot reads directly:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("framework:") && !artifact.source.contains("[library]"),
        "a library URI argument must not be printed as a claim about the callee:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("target: reg21.f0"),
        "raw dispatch slot target comment should be hidden behind alias:\n{}",
        artifact.source
    );
}

/// A selector-shaped string in an argument register is reported as an unverified
/// candidate, never used as the callee's name.
///
/// Every value below is a selector-shaped string, and every one of them used to
/// rename the indirect call it was passed to (`dart.core.List.removeAt`,
/// `flutter.widgets.Navigator.pushNamed`, `flutter.widgets.KeyedSubtree.new`)
/// and tag it `[selector]`. A selector that arrives in an argument is a value the
/// callee receives.
#[test]
fn reports_selector_like_arguments_as_unverified_candidates() {
    let cases: &[(u64, &str, &str)] = &[
        (42, "setState", "setState"),
        (52, "removeAt", "removeAt"),
        (93, "match_end_index", "match_end_index"),
        (94, "_current", "current"),
        (96, "_equivalentYear", "equivalentYear"),
        (53, "pushNamed", "pushNamed"),
        (60, "KeyedSubtree", "KeyedSubtree"),
    ];
    for (i, (pool_index, pool_value, candidate)) in cases.iter().enumerate() {
        let ir = FunctionIr {
            function_id: 540 + i as u64,
            name: "selectorLikeArgumentIndirect".to_string(),
            entry_va: 0xc200,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: 0xc200,
                instrs: vec![
                    LlirInstr {
                        va: 0xc200,
                        op: IROp::LoadPool,
                        src: "x1".to_string(),
                        target: format!("pool[{pool_index}]"),
                    },
                    LlirInstr {
                        va: 0xc204,
                        op: IROp::Call,
                        src: "blr x9".to_string(),
                        target: "x9".to_string(),
                    },
                    LlirInstr {
                        va: 0xc208,
                        op: IROp::Return,
                        src: "ret".to_string(),
                        target: String::new(),
                    },
                ],
                succs: Vec::new(),
                preds: Vec::new(),
            }],
        };
        let mut pool = HashMap::new();
        pool.insert(*pool_index, pool_value.to_string());
        let artifact = emit_pseudocode_with_pool_hints(&ir, &HashMap::new(), &pool);
        assert!(
            artifact.source.contains(&format!(
                "indirectTarget9(\"{pool_value}\" /* pool[{pool_index}] */); // selector candidate, unverified: {candidate}, indirect via: indirectTarget9"
            )),
            "{pool_value} in an argument must stay an unverified candidate:\n{}",
            artifact.source
        );
        for tag in ["stdlib:", "framework:", "runtime:", "native:", "[selector]"] {
            assert!(
                !artifact.source.contains(tag),
                "{pool_value} in an argument must not be printed as a {tag} claim about the callee:\n{}",
                artifact.source
            );
        }
    }
}

/// No selector holds a blank or a character that needs escaping. Dropping it instead of
/// the string made `HelloWorld` out of `"Hello\nWorld"`.
#[test]
fn text_with_a_blank_or_an_escaped_character_is_no_selector_candidate() {
    // The value is read twice: from the hint, then from the literal in the argument.
    let candidate = |value: &str| {
        let literal = format!("\"{}\" /* pool[1] */", escape_pool_string_text(value));
        infer_selector_candidate_from_context(
            &[literal],
            &HashMap::from([(1, value.to_string())]),
        )
    };
    assert_eq!(candidate("setState").as_deref(), Some("setState"));
    for text in [
        "Hello World",
        "Hello\nWorld",
        "Hello\u{a0}World",
        "Hello\u{1b}World",
        "Hello\u{200f}World",
        "Hello\"World",
        "Hello\\World",
    ] {
        assert_eq!(candidate(text), None, "{text:?}");
    }
}

#[test]
fn keeps_dispatch_fallback_for_plain_current_selector_name() {
    let ir = FunctionIr {
        function_id: 474,
        name: "indirectPlainCurrentSelector".to_string(),
        entry_va: 0xc2e0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc2e0,
            instrs: vec![
                LlirInstr {
                    va: 0xc2e0,
                    op: IROp::Other,
                    src: "mov x0, #1".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc2e4,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[95]".to_string(),
                },
                LlirInstr {
                    va: 0xc2e8,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc2ec,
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
    pool.insert(95u64, "current".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("indirectTarget9(\"current\" /* pool[95] */); // selector candidate, unverified: current, indirect via: indirectTarget9"),
        "plain current pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dart.core.Iterator.current("),
        "plain current selector should not force stdlib Iterator.current mapping:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_dispatch_fallback_for_plain_equivalent_year_selector_name() {
    let ir = FunctionIr {
        function_id: 476,
        name: "indirectPlainEquivalentYearSelector".to_string(),
        entry_va: 0xc300,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc300,
            instrs: vec![
                LlirInstr {
                    va: 0xc300,
                    op: IROp::Other,
                    src: "mov x0, #1".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc304,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[97]".to_string(),
                },
                LlirInstr {
                    va: 0xc308,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc30c,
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
    pool.insert(97u64, "equivalentYear".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("indirectTarget9(\"equivalentYear\" /* pool[97] */); // selector candidate, unverified: equivalentYear, indirect via: indirectTarget9"),
        "plain equivalentYear pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dart.core.DateTime.equivalentYear("),
        "plain equivalentYear selector should not force stdlib DateTime.equivalentYear mapping:\n{}",
        artifact.source
    );
}

/// Pool metadata that marks an argument slot as a selector names nothing: the
/// owner class and library the adapter recovered belong to that selector
/// string, and an argument register holds a value the callee receives. The
/// string stays visible as an unverified candidate.
#[test]
fn does_not_name_a_call_from_argument_selector_metadata() {
    let cases: &[(u64, &str, &str, Option<&str>)] = &[
        (
            88,
            "didChangeMetrics",
            "WidgetsBindingObserver",
            Some("package:flutter/src/widgets/binding.dart"),
        ),
        (99, "didChangeMetrics", "WidgetsBindingObserver", None),
        (
            98,
            "executeCommandAsync",
            "ConnectService",
            Some("package:spotube/models/connect/load.dart"),
        ),
    ];
    for (i, (pool_index, selector, owner, library_uri)) in cases.iter().enumerate() {
        let ir = FunctionIr {
            function_id: 560 + i as u64,
            name: "indirectMetadataOwner".to_string(),
            entry_va: 0xc2b0,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: 0xc2b0,
                instrs: vec![
                    LlirInstr {
                        va: 0xc2b0,
                        op: IROp::LoadPool,
                        src: "x1".to_string(),
                        target: format!("pool[{pool_index}]"),
                    },
                    LlirInstr {
                        va: 0xc2b4,
                        op: IROp::Call,
                        src: "blr x9".to_string(),
                        target: "x9".to_string(),
                    },
                    LlirInstr {
                        va: 0xc2b8,
                        op: IROp::Return,
                        src: "ret".to_string(),
                        target: String::new(),
                    },
                ],
                succs: Vec::new(),
                preds: Vec::new(),
            }],
        };
        let mut pool = HashMap::new();
        pool.insert(*pool_index, "opaqueSelector".to_string());
        let mut metadata = HashMap::new();
        metadata.insert(
            *pool_index,
            PoolSemanticHint {
                selector: Some(selector.to_string()),
                owner_class: Some(owner.to_string()),
                library_uri: library_uri.map(str::to_string),
                target_va: None,
                field: None,
                immediate: None,
            },
        );
        let artifact = emit_pseudocode_with_pool_context(&ir, &HashMap::new(), &pool, &metadata);
        assert!(
            artifact.source.contains(&format!(
                "indirectTarget9(\"opaqueSelector\" /* pool[{pool_index}] */); // selector candidate, unverified: opaqueSelector, indirect via: indirectTarget9"
            )),
            "pool selector metadata on an argument must not name the callee or the call:\n{}",
            artifact.source
        );
        for tag in [
            "framework:",
            "stdlib:",
            "package:",
            "owner:",
            "[selector]",
            "dispatch.",
            "selector: ",
        ] {
            assert!(
                !artifact.source.contains(tag),
                "pool selector metadata on an argument must not be printed as a {tag} claim:\n{}",
                artifact.source
            );
        }
    }
}

#[test]
fn does_not_name_a_call_from_argument_selector_metadata_without_pool_string() {
    let ir = FunctionIr {
        function_id: 464,
        name: "indirectMetadataDispatch".to_string(),
        entry_va: 0xc250,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc250,
            instrs: vec![
                LlirInstr {
                    va: 0xc250,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[89]".to_string(),
                },
                LlirInstr {
                    va: 0xc254,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc258,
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
    let pool = HashMap::new();
    let mut metadata = HashMap::new();
    metadata.insert(
        89u64,
        PoolSemanticHint {
            selector: Some("customDispatch42".to_string()),
            owner_class: None,
            library_uri: None,
            target_va: None,
            field: None,
            immediate: None,
        },
    );

    let artifact = emit_pseudocode_with_pool_context(&ir, &symbols, &pool, &metadata);
    assert!(
        artifact.source.contains("indirectTarget9(pool[89]); // indirect via: indirectTarget9"),
        "selector metadata on an argument must not name the call:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.customDispatch42"),
        "selector metadata on an argument must not produce a dispatch fallback name:\n{}",
        artifact.source
    );
}

/// The same pool metadata on the slot the call branches through is evidence
/// about the callee, so the owner-qualified path still fires from there.
#[test]
fn names_the_callee_from_pool_selector_metadata_on_the_target_slot() {
    let ir = FunctionIr {
        function_id: 561,
        name: "indirectMetadataTargetOwner".to_string(),
        entry_va: 0xc320,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc320,
            instrs: vec![
                LlirInstr {
                    va: 0xc320,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[88]".to_string(),
                },
                LlirInstr {
                    va: 0xc324,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc328,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc32c,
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
    let pool = HashMap::new();
    let mut metadata = HashMap::new();
    metadata.insert(
        88u64,
        PoolSemanticHint {
            selector: Some("didChangeMetrics".to_string()),
            owner_class: Some("WidgetsBindingObserver".to_string()),
            library_uri: Some("package:flutter/src/widgets/binding.dart".to_string()),
            target_va: None,
            field: None,
            immediate: None,
        },
    );

    let artifact = emit_pseudocode_with_pool_context(&ir, &symbols, &pool, &metadata);
    assert!(
        artifact.source.contains(
            "// framework:flutter.widgets.WidgetsBindingObserver.didChangeMetrics [selector], indirect via: indirectTarget9, target: pool[88].f8"
        ),
        "pool selector metadata on the target slot must still name the callee:\n{}",
        artifact.source
    );
}

/// A selector name on its own says nothing about the class that declares it:
/// Serwalker's `Map._fromLiteral@0150898` has no class edge, and reading `map`
/// out of the name printed `dart.core.map()` at 52 `strings_*_g.dart` files on
/// LocalSend 1.17.0. The slot's `target_va` names the callee, so that is what
/// stays.
#[test]
fn does_not_name_a_call_from_a_bare_selector_name_on_the_target_slot() {
    let ir = FunctionIr {
        function_id: 562,
        name: "indirectBareSelectorTarget".to_string(),
        entry_va: 0xc360,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc360,
            instrs: vec![
                LlirInstr {
                    va: 0xc360,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[12]".to_string(),
                },
                LlirInstr {
                    va: 0xc364,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc368,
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
    symbols.insert(0x9000, "Map__fromLiteral_0150898".to_string());
    let pool = HashMap::new();
    let mut metadata = HashMap::new();
    metadata.insert(
        12u64,
        PoolSemanticHint {
            selector: Some("Map._fromLiteral@0150898".to_string()),
            owner_class: None,
            library_uri: None,
            target_va: Some(0x9000),
            field: None,
            immediate: None,
        },
    );

    let artifact = emit_pseudocode_with_pool_context(&ir, &symbols, &pool, &metadata);
    assert!(
        artifact.source.contains("= Map__fromLiteral_0150898();"),
        "a bare selector name must leave the target_va symbol as the callee name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dart.core.map"),
        "a bare selector name must not become a stdlib path through the table's token matcher:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch."),
        "a bare selector name must not become a dispatch method name:\n{}",
        artifact.source
    );
}

/// r2flutter marks any identifier-shaped pool string `kind: selector` and
/// gives it no `target_va`: a name with nothing about the declaring class.
#[test]
fn does_not_name_a_call_from_a_bare_pool_selector_without_a_target_va() {
    let ir = FunctionIr {
        function_id: 564,
        name: "indirectBareSelectorNoTargetVa".to_string(),
        entry_va: 0xc3c0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc3c0,
            instrs: vec![
                LlirInstr {
                    va: 0xc3c0,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[13]".to_string(),
                },
                LlirInstr {
                    va: 0xc3c4,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc3c8,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc3cc,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut metadata = HashMap::new();
    metadata.insert(
        13u64,
        PoolSemanticHint {
            selector: Some("veryCustomProjectSelector".to_string()),
            owner_class: None,
            library_uri: None,
            target_va: None,
            field: None,
            immediate: None,
        },
    );
    let artifact =
        emit_pseudocode_with_pool_context(&ir, &HashMap::new(), &HashMap::new(), &metadata);
    assert!(
        artifact.source.contains(
            "indirectTarget9(); // target: pool[13].f8, indirect via: indirectTarget9"
        ),
        "a bare pool selector with no target_va must keep the recovered target name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.veryCustomProjectSelector("),
        "a bare pool selector with no target_va must not become a dispatch method name:\n{}",
        artifact.source
    );
}

/// An indirect call through a pool slot whose metadata carries a selector.
///
/// The three tests below cover metadata shapes whose owner class says nothing:
/// two owners that sanitize to the empty token, and an owner dropped for length
/// while its library was kept. Each used to be read as a callee name anyway.
fn emitter_for_pool_metadata_hint(hint: PoolSemanticHint) -> PseudocodeArtifact {
    let ir = FunctionIr {
        function_id: 566,
        name: "indirectMetadataUnusableOwner".to_string(),
        entry_va: 0xc420,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc420,
            instrs: vec![
                LlirInstr {
                    va: 0xc420,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[77]".to_string(),
                },
                LlirInstr {
                    va: 0xc424,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc428,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc42c,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };
    let mut metadata = HashMap::new();
    metadata.insert(77u64, hint);
    emit_pseudocode_with_pool_context(&ir, &HashMap::new(), &HashMap::new(), &metadata)
}

/// A class name of only non-alphanumeric characters sanitizes to the empty
/// token, so the owner-qualified path has nothing to print. The deleted standard
/// table then named the callee from the method name alone: owner `_` with selector
/// `didPushRouteInformation` printed
/// `flutter.widgets.WidgetsBindingObserver.didPushRouteInformation [selector]`.
/// `_` is a legal Dart class name, so a producer can reach this shape.
#[test]
fn does_not_name_a_call_from_a_table_selector_under_an_owner_that_sanitizes_away() {
    let artifact = emitter_for_pool_metadata_hint(PoolSemanticHint {
        selector: Some("didPushRouteInformation".to_string()),
        owner_class: Some("_".to_string()),
        library_uri: None,
        target_va: None,
        field: None,
        immediate: None,
    });
    assert!(
        artifact.source.contains(
            "indirectTarget9(); // target: pool[77].f8, indirect via: indirectTarget9"
        ),
        "an owner that sanitizes away must leave the recovered target name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("flutter.widgets") && !artifact.source.contains("[selector]"),
        "a selector under an owner that sanitizes away must not name a framework class:\n{}",
        artifact.source
    );
}

/// `build_pool_semantic_hints` keeps a library URI up to 256 bytes but drops an
/// owner class over 128, so a long class name leaves metadata with a library
/// and no owner. That shape used to print `app.main.invoke() [library]`, a
/// method name nothing in the binary said: the URI says which library a value
/// came from, not which method the call reaches.
#[test]
fn does_not_name_a_call_from_a_library_uri_without_an_owner_class() {
    let artifact = emitter_for_pool_metadata_hint(PoolSemanticHint {
        selector: Some("customProbe".to_string()),
        owner_class: None,
        library_uri: Some("package:app/main.dart".to_string()),
        target_va: None,
        field: None,
        immediate: None,
    });
    assert!(
        artifact.source.contains(
            "indirectTarget9(); // target: pool[77].f8, indirect via: indirectTarget9"
        ),
        "a library URI without an owner class must leave the recovered target name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains(".invoke(") && !artifact.source.contains("[library]"),
        "a library URI without an owner class must not become an invented invoke name:\n{}",
        artifact.source
    );
}

/// The same empty-owner shape with a selector the table never knew printed
/// `dispatch.customProbe(...)`. A dispatch name built from the slot's selector
/// is still a callee named from a string that only says where the call branched.
#[test]
fn does_not_name_a_call_from_a_selector_under_an_owner_that_sanitizes_away() {
    let artifact = emitter_for_pool_metadata_hint(PoolSemanticHint {
        selector: Some("customProbe".to_string()),
        owner_class: Some("\u{65e5}\u{672c}".to_string()),
        library_uri: None,
        target_va: None,
        field: None,
        immediate: None,
    });
    assert!(
        artifact.source.contains(
            "indirectTarget9(); // target: pool[77].f8, indirect via: indirectTarget9"
        ),
        "a non-ascii owner that sanitizes away must leave the recovered target name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.") && !artifact.source.contains("selector: "),
        "a selector under an owner that sanitizes away must not become a dispatch name:\n{}",
        artifact.source
    );
    assert_eq!(
        artifact.dispatch_selector_calls, 0,
        "no call may be counted as a dispatch selector fallback:\n{}",
        artifact.source
    );
}

#[test]
fn rewrites_indirect_call_from_target_va_metadata_using_symbol_name() {
    let ir = FunctionIr {
        function_id: 465,
        name: "indirectMetadataTargetVa".to_string(),
        entry_va: 0xc260,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc260,
            instrs: vec![
                LlirInstr {
                    va: 0xc260,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[90]".to_string(),
                },
                LlirInstr {
                    va: 0xc264,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc268,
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
    symbols.insert(0x5000u64, "dart_core_print".to_string());
    let pool = HashMap::new();
    let mut metadata = HashMap::new();
    metadata.insert(
        90u64,
        PoolSemanticHint {
            selector: None,
            owner_class: None,
            library_uri: None,
            target_va: Some(0x5000),
            field: None,
            immediate: None,
        },
    );

    let artifact = emit_pseudocode_with_pool_context(&ir, &symbols, &pool, &metadata);
    assert!(
        artifact.source.contains(
            "dart.core.print(); // stdlib:dart.core.print, indirect via: indirectTarget9, target: pool[90], target_va: 0x5000, was: dart_core_print"
        ),
        "target_va metadata should rewrite indirect call using resolved symbol name:\n{}",
        artifact.source
    );
    assert_eq!(
        artifact.target_va_symbol_calls, 1,
        "target_va rewrite counter should increment for resolved symbol rewrites:\n{}",
        artifact.source
    );
}

#[test]
fn does_not_rewrite_indirect_call_from_target_va_when_symbol_is_generic() {
    let ir = FunctionIr {
        function_id: 466,
        name: "indirectMetadataTargetVaGeneric".to_string(),
        entry_va: 0xc270,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc270,
            instrs: vec![
                LlirInstr {
                    va: 0xc270,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[91]".to_string(),
                },
                LlirInstr {
                    va: 0xc274,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc278,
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
    symbols.insert(0x5001u64, "sub_5001".to_string());
    let pool = HashMap::new();
    let mut metadata = HashMap::new();
    metadata.insert(
        91u64,
        PoolSemanticHint {
            selector: None,
            owner_class: None,
            library_uri: None,
            target_va: Some(0x5001),
            field: None,
            immediate: None,
        },
    );

    let artifact = emit_pseudocode_with_pool_context(&ir, &symbols, &pool, &metadata);
    assert!(
        artifact
            .source
            .contains("indirectTarget9()"),
        "generic target symbols should not force semantic rewrite:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dart.core.print("),
        "generic target symbols should not invent semantic target names:\n{}",
        artifact.source
    );
    assert_eq!(
        artifact.target_va_symbol_calls, 0,
        "target_va rewrite counter should remain zero for generic symbols:\n{}",
        artifact.source
    );
}

#[test]
fn does_not_rewrite_indirect_call_from_target_va_when_symbol_is_tool_placeholder() {
    let ir = FunctionIr {
        function_id: 467,
        name: "indirectMetadataTargetVaToolPlaceholder".to_string(),
        entry_va: 0xc280,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc280,
            instrs: vec![
                LlirInstr {
                    va: 0xc280,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[92]".to_string(),
                },
                LlirInstr {
                    va: 0xc284,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc288,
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
    symbols.insert(0x5002u64, "FUN_0012ABCD".to_string());
    let pool = HashMap::new();
    let mut metadata = HashMap::new();
    metadata.insert(
        92u64,
        PoolSemanticHint {
            selector: None,
            owner_class: None,
            library_uri: None,
            target_va: Some(0x5002),
            field: None,
            immediate: None,
        },
    );

    let artifact = emit_pseudocode_with_pool_context(&ir, &symbols, &pool, &metadata);
    assert!(
        artifact
            .source
            .contains("indirectTarget9()"),
        "tool placeholder target symbols should not force semantic rewrite:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("FUN_0012ABCD("),
        "tool placeholder target symbols should not render as callable names:\n{}",
        artifact.source
    );
    assert_eq!(
        artifact.target_va_symbol_calls, 0,
        "target_va rewrite counter should remain zero for tool placeholder symbols:\n{}",
        artifact.source
    );
}

/// The pool mapping of the slot the call branches through belongs in the
/// comment and nowhere else. `pool[40 /* "_offsetInBytes" */].f8` is a field of
/// a String object, so the name the slot holds is a value some call receives,
/// not evidence that this call branches to `TypedData.offsetInBytes`.
#[test]
fn annotates_pool_mapping_in_indirect_target_comment() {
    let ir = FunctionIr {
        function_id: 47,
        name: "indirectTargetPoolHint".to_string(),
        entry_va: 0xc300,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc300,
            instrs: vec![
                LlirInstr {
                    va: 0xc300,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[40]".to_string(),
                },
                LlirInstr {
                    va: 0xc304,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc308,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc30c,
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
    pool.insert(40u64, "_offsetInBytes".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(); // target: pool[40 /* \"_offsetInBytes\" */].f8, indirect via: indirectTarget9"
        ),
        "pool mapping on the target slot should stay an annotation:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("TypedData.offsetInBytes"),
        "a pool string on the target slot must not name the callee:\n{}",
        artifact.source
    );
}

/// A library URI the target slot holds is a String object, not the library of
/// the code the call branches to.
#[test]
fn does_not_name_a_call_from_a_library_uri_string_on_the_target_slot() {
    let ir = FunctionIr {
        function_id: 565,
        name: "indirectTargetLibraryUri".to_string(),
        entry_va: 0xc3e0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc3e0,
            instrs: vec![
                LlirInstr {
                    va: 0xc3e0,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[44]".to_string(),
                },
                LlirInstr {
                    va: 0xc3e4,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc3e8,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc3ec,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut pool = HashMap::new();
    pool.insert(44u64, "package:flutter/src/widgets/heroes.dart".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &HashMap::new(), &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(); // target: pool[44 /* \"package:flutter/src/widgets/heroes.dart\" */].f8, indirect via: indirectTarget9"
        ),
        "a library URI on the target slot must not name the callee:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("[library]") && !artifact.source.contains(".invoke("),
        "a library URI on the target slot must not become a library invoke name:\n{}",
        artifact.source
    );
}

/// A selector stored into a field and loaded back as the call target is still
/// the value that was stored there, not the callee.
///
/// `str x1,[x0,#15]` then `ldr x9,[x0,#15]; blr x9` with "removeAt" in x1
/// printed `dart.core.List.removeAt(...)`: the target site read the stored
/// hint back as a quoted literal. The field held a string some other call
/// receives, and nothing says the callee is it.
#[test]
fn does_not_name_a_call_from_a_selector_stored_into_the_target_slot() {
    let ir = FunctionIr {
        function_id: 563,
        name: "indirectStoredSelectorTarget".to_string(),
        entry_va: 0xc3a0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc3a0,
            instrs: vec![
                LlirInstr {
                    va: 0xc3a0,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[52]".to_string(),
                },
                LlirInstr {
                    va: 0xc3a4,
                    op: IROp::Other,
                    src: "str x1, [x0, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc3a8,
                    op: IROp::Other,
                    src: "ldr x9, [x0, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc3ac,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc3b0,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let mut pool = HashMap::new();
    pool.insert(52u64, "removeAt".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &HashMap::new(), &pool);
    assert!(
        !artifact.source.contains("dart.core.List.removeAt"),
        "a selector stored into the target slot must not name the callee:\n{}",
        artifact.source
    );
    assert!(
        artifact.source.contains("indirectTarget9("),
        "without evidence about the callee the call keeps its recovered name:\n{}",
        artifact.source
    );
}

#[test]
fn reports_nonstandard_pool_string_as_unverified_candidate() {
    let ir = FunctionIr {
        function_id: 48,
        name: "indirectDispatchSelector".to_string(),
        entry_va: 0xc400,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc400,
            instrs: vec![
                LlirInstr {
                    va: 0xc400,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[12]".to_string(),
                },
                LlirInstr {
                    va: 0xc404,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc408,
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
    pool.insert(12u64, "customAction@12345".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"customAction@12345\" /* pool[12] */); // selector candidate, unverified: customAction, indirect via: indirectTarget9"
        ),
        "nonstandard pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dynamicCall(indirectTarget9"),
        "dispatch selector rewrite should avoid dynamicCall fallback:\n{}",
        artifact.source
    );
}

#[test]
fn reports_constructor_like_pool_string_as_unverified_candidate() {
    let ir = FunctionIr {
        function_id: 481,
        name: "indirectCtorLikeSelector".to_string(),
        entry_va: 0xc410,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc410,
            instrs: vec![
                LlirInstr {
                    va: 0xc410,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[13]".to_string(),
                },
                LlirInstr {
                    va: 0xc414,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc418,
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
    pool.insert(13u64, "AndroidPermission".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"AndroidPermission\" /* pool[13] */); // selector candidate, unverified: AndroidPermission, indirect via: indirectTarget9"
        ),
        "constructor-like pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("AndroidPermission.new("),
        "constructor-like pool string should not be rewritten as a constructor call:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_dispatch_fallback_for_single_word_titlecase_selector() {
    let ir = FunctionIr {
        function_id: 487,
        name: "indirectTitlecaseSelector".to_string(),
        entry_va: 0xc418,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc418,
            instrs: vec![
                LlirInstr {
                    va: 0xc418,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[19]".to_string(),
                },
                LlirInstr {
                    va: 0xc41c,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc420,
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
    pool.insert(19u64, "Omiljeno".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"Omiljeno\" /* pool[19] */); // selector candidate, unverified: Omiljeno, indirect via: indirectTarget9"
        ),
        "single-word titlecase pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("Omiljeno.new("),
        "single-word titlecase selectors should not be rewritten as constructors:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_dispatch_fallback_for_acronym_like_selector_names() {
    let ir = FunctionIr {
        function_id: 482,
        name: "indirectAcronymSelector".to_string(),
        entry_va: 0xc420,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc420,
            instrs: vec![
                LlirInstr {
                    va: 0xc420,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[14]".to_string(),
                },
                LlirInstr {
                    va: 0xc424,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc428,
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
    pool.insert(14u64, "TORRENT".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"TORRENT\" /* pool[14] */); // selector candidate, unverified: TORRENT, indirect via: indirectTarget9"
        ),
        "acronym-like pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("TORRENT.new("),
        "acronym-like selectors should not be rewritten as constructors:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_dispatch_fallback_for_builtin_type_selector_names() {
    let ir = FunctionIr {
        function_id: 483,
        name: "indirectBuiltinTypeSelector".to_string(),
        entry_va: 0xc430,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc430,
            instrs: vec![
                LlirInstr {
                    va: 0xc430,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[15]".to_string(),
                },
                LlirInstr {
                    va: 0xc434,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc438,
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
    pool.insert(15u64, "Function".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"Function\" /* pool[15] */); // selector candidate, unverified: Function, indirect via: indirectTarget9"
        ),
        "builtin type pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("Function.new("),
        "builtin type selectors should not be rewritten as constructors:\n{}",
        artifact.source
    );
}

#[test]
fn resolves_dispatch_selector_from_string_prefixed_pool_value() {
    let ir = FunctionIr {
        function_id: 484,
        name: "indirectStringPrefixedSelector".to_string(),
        entry_va: 0xc440,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc440,
            instrs: vec![
                LlirInstr {
                    va: 0xc440,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[16]".to_string(),
                },
                LlirInstr {
                    va: 0xc444,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc448,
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
    pool.insert(16u64, "String: \"icon\"".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"String: \\\"icon\\\"\" /* pool[16] */); // selector candidate, unverified: icon, indirect via: indirectTarget9"
        ),
        "string-prefixed pool string must be reported as an unverified candidate rather than used as a method name:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_callable_fallback_for_type_prefixed_pool_value() {
    let ir = FunctionIr {
        function_id: 485,
        name: "indirectTypePrefixedSelector".to_string(),
        entry_va: 0xc450,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc450,
            instrs: vec![
                LlirInstr {
                    va: 0xc450,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[17]".to_string(),
                },
                LlirInstr {
                    va: 0xc454,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc458,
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
    pool.insert(17u64, "Type: CloseMenuIntent".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"Type: CloseMenuIntent\" /* pool[17] */); // indirect via: indirectTarget9"
        ),
        "type-prefixed values should not be promoted to selector fallbacks:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.CloseMenuIntent("),
        "type-prefixed values should avoid selector-like dispatch rewrites:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_callable_fallback_for_null_pool_marker() {
    let ir = FunctionIr {
        function_id: 486,
        name: "indirectNullMarkerSelector".to_string(),
        entry_va: 0xc460,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc460,
            instrs: vec![
                LlirInstr {
                    va: 0xc460,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[18]".to_string(),
                },
                LlirInstr {
                    va: 0xc464,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc468,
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
    pool.insert(18u64, "Null".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains(
            "indirectTarget9(\"Null\" /* pool[18] */); // indirect via: indirectTarget9"
        ),
        "null marker should avoid selector-based dispatch rewrites:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.Null("),
        "null marker should not render dispatch.Null(...):\n{}",
        artifact.source
    );
}

#[test]
fn propagates_selector_hint_through_local_slot_assignment() {
    let ir = FunctionIr {
        function_id: 488,
        name: "indirectSelectorViaLocalSlot".to_string(),
        entry_va: 0xc470,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc470,
            instrs: vec![
                LlirInstr {
                    va: 0xc470,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[16]".to_string(),
                },
                LlirInstr {
                    va: 0xc474,
                    op: IROp::Other,
                    src: "stur x1, [x29, #-8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc478,
                    op: IROp::Other,
                    src: "ldur x2, [x29, #-8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc47c,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc480,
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
    pool.insert(16u64, "String: \"icon\"".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("selector candidate, unverified: icon"),
        "selector should survive local-slot temp traffic:\n{}",
        artifact.source
    );
    assert!(
        artifact
            .source
            .contains("// selector candidate, unverified: icon, indirect via: indirectTarget9"),
        "selector annotation should remain after local-slot load:\n{}",
        artifact.source
    );
}

#[test]
fn propagates_selector_hint_through_stack_slot_assignment() {
    let ir = FunctionIr {
        function_id: 489,
        name: "indirectSelectorViaStackSlot".to_string(),
        entry_va: 0xc490,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc490,
            instrs: vec![
                LlirInstr {
                    va: 0xc490,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[16]".to_string(),
                },
                LlirInstr {
                    va: 0xc494,
                    op: IROp::Other,
                    src: "stur x1, [x15, #-0x10]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc498,
                    op: IROp::Other,
                    src: "ldur x2, [x15, #-0x10]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc49c,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc4a0,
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
    pool.insert(16u64, "String: \"icon\"".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("selector candidate, unverified: icon"),
        "selector should survive stack-slot temp traffic:\n{}",
        artifact.source
    );
    assert!(
        artifact
            .source
            .contains("// selector candidate, unverified: icon, indirect via: indirectTarget9"),
        "selector annotation should remain after stack-slot load:\n{}",
        artifact.source
    );
}

/// A stored selector names the slot's contents, not the slot's address. Handing
/// the address to a call is a different value, and reading that call through the
/// stored string would claim the callee is the value that was written: Serwalker
/// `_nativeApiFunctionPointer` printed `selector candidate, unverified:
/// Dart_PostCObject` on an argument that is only where the string was copied.
#[test]
fn does_not_propagate_selector_hint_through_a_stack_slot_address() {
    let ir = FunctionIr {
        function_id: 512,
        name: "indirectSelectorViaStackSlotAddress".to_string(),
        entry_va: 0xc4f0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc4f0,
            instrs: vec![
                LlirInstr {
                    va: 0xc4f0,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[16]".to_string(),
                },
                LlirInstr {
                    va: 0xc4f4,
                    op: IROp::Other,
                    src: "stur x1, [x15, #-0x10]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4f8,
                    op: IROp::Other,
                    src: "mov x1, xzr".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4fc,
                    op: IROp::Other,
                    src: "sub x2, x15, #0x10".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc500,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc504,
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
    pool.insert(16u64, "String: \"icon\"".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("(sp - 0x10)"),
        "the call argument is the slot's address:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("selector candidate, unverified: icon"),
        "an address is not the value stored through it, so it carries no selector:\n{}",
        artifact.source
    );
}

#[test]
fn propagates_selector_hint_through_object_field_assignment() {
    let ir = FunctionIr {
        function_id: 490,
        name: "indirectSelectorViaObjectField".to_string(),
        entry_va: 0xc4b0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc4b0,
            instrs: vec![
                LlirInstr {
                    va: 0xc4b0,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[16]".to_string(),
                },
                LlirInstr {
                    va: 0xc4b4,
                    op: IROp::Other,
                    src: "str x1, [x0, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4b8,
                    op: IROp::Other,
                    src: "mov x1, x22".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4bc,
                    op: IROp::Other,
                    src: "ldr x2, [x0, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4c0,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc4c4,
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
    pool.insert(16u64, "String: \"icon\"".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("selector candidate, unverified: icon"),
        "selector should survive object-field temp traffic:\n{}",
        artifact.source
    );
    assert!(
        artifact
            .source
            .contains("// selector candidate, unverified: icon, indirect via: indirectTarget9"),
        "selector annotation should remain after object-field load:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dispatch.icon("),
        "object-field pool string should not be used as a method name:\n{}",
        artifact.source
    );
}

#[test]
fn propagates_selector_hint_through_object_base_alias() {
    let ir = FunctionIr {
        function_id: 491,
        name: "indirectSelectorViaObjectBaseAlias".to_string(),
        entry_va: 0xc4d0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc4d0,
            instrs: vec![
                LlirInstr {
                    va: 0xc4d0,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[16]".to_string(),
                },
                LlirInstr {
                    va: 0xc4d4,
                    op: IROp::Other,
                    src: "str x1, [x0, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4d8,
                    op: IROp::Other,
                    src: "mov x3, x0".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4dc,
                    op: IROp::Other,
                    src: "ldr x2, [x3, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4e0,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc4e4,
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
    pool.insert(16u64, "String: \"icon\"".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("selector candidate, unverified: icon"),
        "selector should survive object base aliasing:\n{}",
        artifact.source
    );
    assert!(
        artifact
            .source
            .contains("// selector candidate, unverified: icon, indirect via: indirectTarget9"),
        "selector annotation should remain after object base aliasing:\n{}",
        artifact.source
    );
}

#[test]
fn drops_stale_selector_hint_after_object_base_alias_reassignment() {
    let ir = FunctionIr {
        function_id: 492,
        name: "indirectSelectorDropsStaleObjectBaseAlias".to_string(),
        entry_va: 0xc4f0,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc4f0,
            instrs: vec![
                LlirInstr {
                    va: 0xc4f0,
                    op: IROp::LoadPool,
                    src: "x1".to_string(),
                    target: "pool[16]".to_string(),
                },
                LlirInstr {
                    va: 0xc4f4,
                    op: IROp::Other,
                    src: "str x1, [x0, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4f8,
                    op: IROp::Other,
                    src: "mov x3, x0".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc4fc,
                    op: IROp::Other,
                    src: "mov x3, x22".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc500,
                    op: IROp::Other,
                    src: "mov x1, x22".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc504,
                    op: IROp::Other,
                    src: "ldr x2, [x3, #15]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc508,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc50c,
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
    pool.insert(16u64, "String: \"icon\"".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        !artifact.source.contains("dispatch.icon("),
        "stale selector hint should be purged when object alias is reassigned:\n{}",
        artifact.source
    );
    assert!(
        artifact
            .source
            .contains("indirectTarget9(")
            && artifact.source.contains("// indirect via: indirectTarget9"),
        "without live selector hints, indirect call should fall back:\n{}",
        artifact.source
    );
}

#[test]
fn keeps_dynamic_call_when_target_selector_is_file_path_like() {
    let ir = FunctionIr {
        function_id: 49,
        name: "indirectFileLikeSelector".to_string(),
        entry_va: 0xc500,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xc500,
            instrs: vec![
                LlirInstr {
                    va: 0xc500,
                    op: IROp::LoadPool,
                    src: "x9".to_string(),
                    target: "pool[77]".to_string(),
                },
                LlirInstr {
                    va: 0xc504,
                    op: IROp::Other,
                    src: "ldr x9, [x9, #7]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xc508,
                    op: IROp::Call,
                    src: "blr x9".to_string(),
                    target: "x9".to_string(),
                },
                LlirInstr {
                    va: 0xc50c,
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
    pool.insert(77u64, "dart_mappablesrcmapper_utils.dart".to_string());
    let artifact = emit_pseudocode_with_pool_hints(&ir, &symbols, &pool);
    assert!(
        artifact.source.contains("indirectTarget9("),
        "file-like selector hints should not force semantic rewrite:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("dart.core.map(") && !artifact.source.contains("dispatch."),
        "file-like selector hints should avoid false positive standard/dispatch names:\n{}",
        artifact.source
    );
}

#[test]
fn names_direct_call_target_when_symbol_is_known() {
    let ir = FunctionIr {
        function_id: 44,
        name: "namedCall".to_string(),
        entry_va: 0x4010,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0x4010,
            instrs: vec![
                LlirInstr {
                    va: 0x4010,
                    op: IROp::Call,
                    src: "bl #0x5000".to_string(),
                    target: "#0x5000".to_string(),
                },
                LlirInstr {
                    va: 0x4014,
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
    symbols.insert(0x5000, "Flutter_Stdlib_Helper".to_string());
    let artifact = emit_pseudocode(&ir, &symbols);
    assert!(
        artifact.source.contains("Flutter_Stdlib_Helper("),
        "direct call should use resolved symbol name:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("fn_0x5000("),
        "fallback raw address name should not appear when symbol is known:\n{}",
        artifact.source
    );
}

#[test]
fn structures_simple_backedge_as_while_loop() {
    let ir = FunctionIr {
        function_id: 13,
        name: "simpleLoop".to_string(),
        entry_va: 0xd000,
        blocks: vec![
            BasicBlock {
                id: 0,
                start_va: 0xd000,
                instrs: vec![LlirInstr {
                    va: 0xd000,
                    op: IROp::Jump,
                    src: "b #0xd004".to_string(),
                    target: "#0xd004".to_string(),
                }],
                succs: vec![1],
                preds: Vec::new(),
            },
            BasicBlock {
                id: 1,
                start_va: 0xd004,
                instrs: vec![
                    LlirInstr {
                        va: 0xd004,
                        op: IROp::Other,
                        src: "add x0, x0, #1".to_string(),
                        target: String::new(),
                    },
                    LlirInstr {
                        va: 0xd008,
                        op: IROp::Branch,
                        src: "cbnz x0, #0xd010".to_string(),
                        target: "#0xd010".to_string(),
                    },
                ],
                succs: vec![2, 3],
                preds: vec![0, 2],
            },
            BasicBlock {
                id: 2,
                start_va: 0xd00c,
                instrs: vec![LlirInstr {
                    va: 0xd00c,
                    op: IROp::Jump,
                    src: "b #0xd004".to_string(),
                    target: "#0xd004".to_string(),
                }],
                succs: vec![1],
                preds: vec![1],
            },
            BasicBlock {
                id: 3,
                start_va: 0xd010,
                instrs: vec![LlirInstr {
                    va: 0xd010,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                }],
                succs: Vec::new(),
                preds: vec![1],
            },
        ],
    };

    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains("while (true) {"),
        "simple backedge should become loop:\n{}",
        artifact.source
    );
    assert!(
        artifact.source.contains("continue;"),
        "loop backedge inside loop should use continue:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("loop back-edges:"),
        "loop summary should not be needed for simple structured loop:\n{}",
        artifact.source
    );
}

#[test]
fn normalizes_zero_register_operands() {
    let ir = FunctionIr {
        function_id: 14,
        name: "zeroRegs".to_string(),
        entry_va: 0xe000,
        blocks: vec![BasicBlock {
            id: 0,
            start_va: 0xe000,
            instrs: vec![
                LlirInstr {
                    va: 0xe000,
                    op: IROp::Other,
                    src: "mov w1, wzr".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xe004,
                    op: IROp::Other,
                    src: "stur w1, [x29, #-8]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xe008,
                    op: IROp::Other,
                    src: "mov x2, xzr".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xe00c,
                    op: IROp::Other,
                    src: "stur x2, [x29, #-16]".to_string(),
                    target: String::new(),
                },
                LlirInstr {
                    va: 0xe010,
                    op: IROp::Return,
                    src: "ret".to_string(),
                    target: String::new(),
                },
            ],
            succs: Vec::new(),
            preds: Vec::new(),
        }],
    };

    let artifact = emit_pseudocode(&ir, &HashMap::new());
    assert!(
        artifact.source.contains("= 0;"),
        "zero register should normalize to 0:\n{}",
        artifact.source
    );
    assert!(
        !artifact.source.contains("xzr") && !artifact.source.contains("wzr"),
        "raw zero registers should not leak:\n{}",
        artifact.source
    );
}
