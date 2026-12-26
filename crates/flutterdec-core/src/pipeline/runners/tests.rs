    use super::*;
    use flutterdec_adapter::model::{
        Capabilities, CapabilityLevel, Class, ClassId, Code, CodeEntryPoint, CodeEntryPointKind, CodeId, CodeRange, CompatibilityBinding, Function,
        Diagnostic, Domain, FunctionId, InputRegion, InputRegionName, Library, LibraryId, Name,
        ObjectPool, ObservedInput, PoolEntry, PoolEntryKind, PoolGeometry, PoolIndexSpace,
        Producer, ProducerTrust, Provenance, MODEL_VERSION,
    };
    use flutterdec_adapter::primitives::Sha256Digest;
    use flutterdec_adapter::validate::{validate, HostSelectedContext};
    use flutterdec_disasm_arm64::{
        AsmInstruction, FunctionDisassembly, FunctionPriorityComponent, Hint, HintKind, HintOrigin,
        HintProvenance, ProgramHints,
    };
    use flutterdec_ir::{BasicBlock, IROp, LlirInstr};
    use flutterdec_loader::identity::{SnapshotIdentity, SnapshotKind, TargetArch};
    use tempfile::tempdir;

    const ARM64_POOL_GEOMETRY: PoolGeometry = PoolGeometry {
        entries_offset: 0x10,
        word_size: 8,
    };

    /// Fixture builders for v5 models.
    ///
    /// Nothing here can produce a named function without being told the name, or
    /// a class without a library id that resolves, which is the point: the cases
    /// these tests cover include "the producer recovered nothing".
    fn lib(id: u32, uri: &str) -> Library {
        Library {
            id: LibraryId(id),
            uri: uri.to_string(),
            display_name: None,
            provenance: Provenance::Exact,
        }
    }

    fn cls(id: u32, name: &str, library: Option<u32>) -> Class {
        Class {
            id: ClassId(id),
            name: name.to_string(),
            library: library.map(LibraryId),
            super_class: None,
            provenance: Provenance::Exact,
        }
    }

    pub(super) fn fun(
        id: u32,
        name: Option<Name>,
        owner: Option<u32>,
        start_va: u64,
        size: u64,
    ) -> (Function, Code) {
        let function = Function {
            id: FunctionId(id),
            name,
            owner: owner.map(ClassId),
            code_id: CodeId(id),
        };
        let code = Code {
            id: function.code_id,
            range: CodeRange { start_va, size },
            code_section_va: start_va,
            provenance: Provenance::Exact,
            entry_points: vec![CodeEntryPoint::new(start_va, CodeEntryPointKind::Entry)],
        };
        (function, code)
    }

    fn named(text: &str) -> Option<Name> {
        Some(Name::exact(text))
    }

    fn pool_string(index: u64, value: &str) -> PoolEntry {
        PoolEntry {
            index,
            kind: PoolEntryKind::String,
            value: Some(value.to_string()),
            target_va: None,
            provenance: Provenance::Exact,
            confidence: None,
        }
    }

    fn pool_selector(index: u64, selector: &str, target_va: u64) -> PoolEntry {
        PoolEntry {
            index,
            kind: PoolEntryKind::Selector,
            value: Some(selector.to_string()),
            target_va: Some(target_va),
            provenance: Provenance::Exact,
            confidence: None,
        }
    }

    pub(super) fn ordinal_pool(entries: Vec<PoolEntry>) -> ObjectPool {
        ObjectPool {
            index_space: PoolIndexSpace::Ordinal,
            geometry: None,
            entries,
        }
    }

    fn hardware_pool(entries: Vec<PoolEntry>) -> ObjectPool {
        ObjectPool {
            index_space: PoolIndexSpace::Hardware,
            geometry: Some(ARM64_POOL_GEOMETRY),
            entries,
        }
    }

    fn hint(
        kind: HintKind,
        origin: HintOrigin,
        selector: &str,
        target_va: Option<u64>,
        owner_class: Option<&str>,
        library_uri: Option<&str>,
    ) -> Hint {
        Hint {
            kind,
            origin,
            provenance: HintProvenance::Derived,
            selector: selector.to_string(),
            target_va,
            owner_class: owner_class.map(str::to_string),
            library_uri: library_uri.map(str::to_string),
            detail: String::new(),
        }
    }

    fn program_hints(entries: Vec<Hint>) -> ProgramHints {
        let mut hints = ProgramHints::new();
        for entry in entries {
            hints.push(entry);
        }
        hints
    }

    pub(super) fn test_model(
        libraries: Vec<Library>,
        classes: Vec<Class>,
        functions_with_codes: Vec<(Function, Code)>,
        object_pool: ObjectPool,
    ) -> ProgramModel {
        let digest = Sha256Digest::of(b"core fixture");
        let (functions, mut codes): (Vec<_>, Vec<_>) = functions_with_codes.into_iter().unzip();
        codes.sort_by_key(|code| code.id);
        ProgramModel {
            model_version: MODEL_VERSION,
            producer: Producer {
                id: "core-fixture".to_string(),
                version: "0".to_string(),
                artifact_sha256: digest.clone(),
                trust: ProducerTrust::Untrusted,
            },
            input: ObservedInput {
                identity: SnapshotIdentity::from_header(
                    TargetArch::Arm64,
                    "80a49c7111088100a233b2ae788e1f48",
                    SnapshotKind::FullAot,
                    "product arm64 compressed-pointers",
                ),
                regions: vec![InputRegion {
                    region: InputRegionName::IsolateInstructions,
                    size: u64::MAX / 2,
                    sha256: digest.clone(),
                    virtual_address: Some(0),
                    executable: true,
                }],
            },
            compatibility: Some(CompatibilityBinding {
                record_sha256: digest.clone(),
                parser_family_id: "fixture".to_string(),
                profile_id: "fixture".to_string(),
                profile_sha256: digest,
            }),
            capabilities: Capabilities {
                libraries: CapabilityLevel::Partial,
                classes: CapabilityLevel::Partial,
                class_relationships: CapabilityLevel::Unavailable,
                functions: CapabilityLevel::Partial,
                function_names: CapabilityLevel::Partial,
                object_pool: CapabilityLevel::Partial,
                pool_index_space: CapabilityLevel::Unavailable,
            },
            libraries,
            classes,
            functions,
            codes,
            object_pool,
            diagnostics: Vec::new(),
            extensions: Default::default(),
        }
    }

    #[test]
    fn the_dispatch_table_file_lists_only_its_targets_and_goes_when_the_table_does() {
        let mut model = test_model(
            Vec::new(),
            vec![cls(212, "Circle", None)],
            vec![
                fun(7, named("area"), Some(212), 0x1000, 0x20),
                fun(8, named("main"), None, 0x2000, 0x20),
            ],
            ordinal_pool(Vec::new()),
        );
        model.extensions.insert(
            "serwalker.dispatch_table".into(),
            json!({"length": 600, "runs": [[512, 1, 7]]}),
        );
        let out = tempfile::tempdir().unwrap();
        let path = out.path().join("dispatch_table.json");

        write_dispatch_table(out.path(), &model).unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["length"], 600);
        assert_eq!(written["runs"], json!([[512, 1, 7]]));
        assert_eq!(written["classes"], json!({"212": "Circle"}));
        assert_eq!(
            written["codes"],
            json!({"7": {
                "va": "0x1000",
                "functions": [{"id": 7, "class": "Circle", "name": "area"}],
            }})
        );

        model.extensions.clear();
        write_dispatch_table(out.path(), &model).unwrap();
        assert!(!path.exists());
    }

    /// One function whose only body is a direct call to `callee_va`, followed by
    /// the return the emitted call has to sit in.
    fn caller_ir(entry_va: u64, callee_va: u64) -> FunctionIr {
        FunctionIr {
            function_id: 1,
            name: "build".to_string(),
            entry_va,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: entry_va,
                instrs: vec![
                    LlirInstr {
                        va: entry_va,
                        op: IROp::Call,
                        src: format!("bl #{callee_va:#x}"),
                        target: format!("{callee_va:#x}"),
                    },
                    LlirInstr {
                        va: entry_va + 4,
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

    fn emit_source(ir: &[FunctionIr], symbol_names: &HashMap<u64, String>) -> String {
        emit_program_with_callees(
            ir,
            &[],
            symbol_names,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
        )
        .into_iter()
        .map(|artifact| artifact.source)
        .collect::<Vec<_>>()
        .join("\n")
    }

    // Compose the production builder and disassembly merge for integration regressions.
    fn merge_model_function_symbols(
        full: &ProgramModel,
        selected: &ProgramModel,
        disasm: &[FunctionDisassembly],
        canonical: bool,
        names: &mut HashMap<u64, String>,
        qualities: &mut HashMap<u64, SymbolNameQuality>,
    ) -> usize {
        let mut table = build_model_symbol_table(full, selected, canonical);
        runners_symbols::merge_disassembly_symbols(
            &mut table.names,
            &mut table.quality,
            &table.ambiguous,
            disasm,
        );
        *names = table.names;
        *qualities = table.quality;
        table.canonical_standard_count
    }

    #[test]
    fn formats_asm_instruction_without_opcode_word() {
        let ins = AsmInstruction {
            va: 0x613468,
            word: 0x9400_0001,
            mnemonic: "bl".to_string(),
            op_str: "0x61346c".to_string(),
            annotation: "call".to_string(),
        };
        let line = format_asm_instruction_line(&ins, &ins.annotation, false);
        assert_eq!(line, "0x613468: bl 0x61346c ; call");
    }

    #[test]
    fn formats_asm_instruction_with_opcode_word() {
        let ins = AsmInstruction {
            va: 0x613468,
            word: 0x9400_0001,
            mnemonic: "bl".to_string(),
            op_str: "0x61346c".to_string(),
            annotation: "call".to_string(),
        };
        let line = format_asm_instruction_line(&ins, &ins.annotation, true);
        assert_eq!(line, "0x613468: 94000001 bl 0x61346c ; call");
    }

    #[test]
    fn quality_gate_failure_message_explains_strict_placeholder_rejection() {
        let report = QualityReport {
            mode: "strict".to_string(),
            passed: false,
            failures: vec!["placeholder if-count exceeded threshold".to_string()],
            function_count: 5394,
            disassembled_function_count: 5394,
            disassembly_ratio: 1.0,
            total_calls: 77037,
            indirect_calls: 9674,
            indirect_call_ratio: 0.12557602191154899,
            placeholder_ifs: 1691,
            unresolved_cf: 0,
            raw_register_calls: 9674,
            semantic_direct_calls: 37,
            semantic_indirect_calls: 10,
            dispatch_selector_calls: 1132,
            dispatch_table_calls: 1132,
            repeated_blocks: 0,
            unlifted_instructions: 0,
            target_va_symbol_calls: 0,
            block_helper_refs: 0,
            raw_arg_name_refs: 0,
            raw_register_name_refs: 0,
            placeholder_cond_markers: 1618,
            omitted_path_markers: 827,
            loop_backedge_markers: 1,
        };
        let symbol_quality_counts = SymbolQualityCounts {
            placeholder: 5394,
            heuristic: 0,
            external: 0,
            exact: 0,
        };

        let opt = DecompileOptions {
            max_placeholder_ifs: Some(0),
            ..ratio_gated_options(0.80)
        };

        let msg = format_quality_gate_failure_message(
            &report,
            &opt,
            std::path::Path::new("libapp.so"),
            Some(CoreFallbackReason::InternalRequested),
            &symbol_quality_counts,
        );

        assert!(msg.contains("quality gate failed after artifact generation"));
        assert!(msg.contains("out/quality.json"));
        assert!(msg.contains("out/report.json"));
        assert!(msg.contains("placeholder if-count exceeded threshold"));
        assert!(msg.contains("input is not an APK"));
        assert!(msg.contains("no adapter model (internal_requested)"));
        assert!(msg.contains("all recovered function names are still placeholders"));
        assert!(msg.contains("--max-placeholder-ifs 1691"));
        assert!(msg.contains("artifacts were still written"));
        assert!(
            !msg.contains("--max-unresolved-cf"),
            "a gate that passed was offered a new limit: {msg}"
        );
    }

    #[test]
    fn the_limits_offered_after_a_gate_failure_let_the_same_run_pass() {
        let functions = (0..7u32)
            .map(|index| {
                fun(
                    index,
                    named(&format!("fn_{index}")),
                    None,
                    0x1000 * (u64::from(index) + 1),
                    4,
                )
            })
            .collect();
        let model = test_model(Vec::new(), Vec::new(), functions, ordinal_pool(Vec::new()));
        let mut report = quality_from_artifacts(&model, &[], &ratio_gated_options(1.0), 2, 3);
        report.placeholder_ifs = 3;
        report.unresolved_cf = 7;
        report.indirect_call_ratio = 2.0 / 3.0;
        let strict = DecompileOptions {
            max_placeholder_ifs: Some(0),
            max_unresolved_cf: Some(0),
            max_indirect_call_ratio: Some(0.3),
            ..ratio_gated_options(1.0)
        };

        let offered: Vec<String> = tripped_gates(&report, &strict)
            .into_iter()
            .map(|gate| gate.measured_limit)
            .collect();

        assert_eq!(
            offered,
            [
                "--max-placeholder-ifs 3",
                "--max-unresolved-cf 7",
                "--max-indirect-call-ratio 0.6666666666666666",
                "--min-disassembly-ratio 0.6666666666666666",
            ]
        );
        let accepted = DecompileOptions {
            max_placeholder_ifs: Some(3),
            max_unresolved_cf: Some(7),
            max_indirect_call_ratio: Some(0.6666666666666666),
            ..ratio_gated_options(0.6666666666666666)
        };
        assert!(tripped_gates(&report, &accepted).is_empty());

        let no_limits = DecompileOptions {
            min_disassembly_ratio: None,
            ..ratio_gated_options(1.0)
        };
        assert!(
            tripped_gates(&report, &no_limits).is_empty(),
            "a gate nobody set failed the run"
        );
    }

    #[test]
    fn the_disassembly_ratio_divides_by_the_functions_handed_to_the_decoder() {
        let functions = (0..100u32)
            .map(|index| {
                fun(
                    index,
                    named(&format!("fn_{index}")),
                    None,
                    0x1000 * (u64::from(index) + 1),
                    4,
                )
            })
            .collect();
        let model = test_model(Vec::new(), Vec::new(), functions, ordinal_pool(Vec::new()));
        let opt = ratio_gated_options(0.80);

        let capped = quality_from_artifacts(&model, &[], &opt, 10, 10);

        assert_eq!(capped.function_count, 100, "the reported count is the model's");
        assert_eq!(capped.disassembled_function_count, 10);
        assert_eq!(
            capped.disassembly_ratio, 1.0,
            "every function handed to the decoder was decoded"
        );
        assert!(capped.passed, "the gate rejects a capped run that decoded everything");

        let uncapped = quality_from_artifacts(&model, &[], &opt, 10, 100);

        assert_eq!(uncapped.disassembly_ratio, 0.1);
        assert!(!uncapped.passed, "a 10 of 100 miss must still fail the gate");
    }

    /// Only the disassembly ratio gate is set, so a case asserts one thing.
    fn ratio_gated_options(min_disassembly_ratio: f64) -> DecompileOptions {
        DecompileOptions {
            out_dir: std::path::PathBuf::from("out"),
            emit_asm: false,
            emit_asm_opcodes: false,
            emit_ghidra_script: false,
            emit_ida_script: false,
            emit_ir: false,
            output_layout: OutputLayout::Library,
            split_records: false,
            extra_symbol_elfs: Vec::new(),
            extra_symbol_map_targets: Vec::new(),
            include_nearest_symbol_map: false,
            focus: None,
            function_target: None,
            max_functions: None,
            max_placeholder_ifs: None,
            max_unresolved_cf: None,
            max_indirect_call_ratio: None,
            min_disassembly_ratio: Some(min_disassembly_ratio),
            function_scope: FunctionScope::All,
            app_packages: Vec::new(),
            adapter_backend: AdapterBackend::Internal,
            adapter_timeout_seconds: None,
            require_snapshot_hash_match: false,
            analysis_profile: DecompileAnalysisProfile::Balanced,
            engine_options: DecompileEngineOptions::for_profile(DecompileAnalysisProfile::Balanced),
        }
    }

    #[test]
    fn a_quality_gate_failure_keeps_its_own_error_category() {
        let model = test_model(Vec::new(), Vec::new(), Vec::new(), ordinal_pool(Vec::new()));
        let report = quality_from_artifacts(&model, &[], &ratio_gated_options(1.0), 0, 0);
        let err = quality_gate_failed(
            report,
            "quality gate failed after artifact generation".to_string(),
        );

        assert_eq!(err.to_string(), "quality gate failed after artifact generation");
        assert_eq!(error_category(&err), "quality_gate_failed", "{err:#}");
        // The CLI sees the failure through the context it wraps the run in, so
        // the category has to survive that chain.
        assert_eq!(
            error_category(&err.context("decompile")),
            "quality_gate_failed"
        );
    }

    #[test]
    fn builds_ghidra_symbol_script_with_sorted_entries_and_escaped_names() {
        let mut symbols = HashMap::new();
        symbols.insert(0x2000, "sub_2000".to_string());
        symbols.insert(0x1000, "RenderErrorBox.\"main\"".to_string());

        let script = build_ghidra_symbol_script(&symbols, &[]).expect("script");
        let first = script.find("(0x1000,").expect("0x1000");
        let second = script.find("(0x2000,").expect("0x2000");
        assert!(first < second, "entries should be sorted by VA");
        assert!(script.contains("RenderErrorBox.\\\"main\\\""));
        assert!(script.contains("createLabel(addr, name, True)"));
    }

    #[test]
    fn builds_ida_symbol_script_with_sorted_entries_and_pool_comments() {
        let mut symbols = HashMap::new();
        symbols.insert(0x2000, "sub_2000".to_string());
        symbols.insert(0x1000, "RenderErrorBox.\"main\"".to_string());
        symbols.insert(0x1010, "RenderErrorBox.\"main\"".to_string());
        let pool_comments = vec![(0x1004, "pool[4584] = surface".to_string())];

        let script = build_ida_symbol_script(&symbols, &std::collections::BTreeSet::new(), &pool_comments).expect("script");
        let first = script.find("(0x1000,").expect("0x1000");
        let second = script.find("(0x2000,").expect("0x2000");
        assert!(first < second, "entries should be sorted by VA");
        assert!(script.contains("RenderErrorBox.\\\"main\\\""));
        assert!(script.contains("ida_name.set_name"));
        assert!(script.contains(r#"name = f"{base_name}_{va:x}""#));
        assert!(script.contains("if va in BODY_ONLY_LABELS or ida_funcs.get_func(va) is not None:"));
        assert!(script.contains("idc.set_cmt(va, text, 0)"));
    }

    #[test]
    fn parses_pool_annotation_indexes() {
        assert_eq!(parse_pool_annotation_index("pool[4584]"), Some(4584));
        assert_eq!(parse_pool_annotation_index(" pool[0] "), Some(0));
        assert_eq!(parse_pool_annotation_index("call"), None);
    }

    #[test]
    fn collects_ghidra_pool_comments_from_disassembly() {
        let disasm = vec![FunctionDisassembly {
            function_id: 1,
            function_name: Some("main".to_string()),
            owner_class: None,
            entry_va: 0x1000,
            size: 8,
            instructions: vec![
                AsmInstruction {
                    va: 0x1000,
                    word: 0,
                    mnemonic: "ldr".to_string(),
                    op_str: "x1, [x27, #4584]".to_string(),
                    annotation: "pool[4584]".to_string(),
                },
                AsmInstruction {
                    va: 0x1004,
                    word: 0,
                    mnemonic: "ldr".to_string(),
                    op_str: "x2, [x27, #4592]".to_string(),
                    annotation: "pool[4592]".to_string(),
                },
            ],
        }];
        let mut pool_hints = HashMap::new();
        pool_hints.insert(4584, "surface".to_string());

        let comments = collect_ghidra_pool_comments(&disasm, &pool_hints, &HashMap::new());
        assert_eq!(
            comments,
            vec![
                (0x1000, "pool[4584] = \"surface\"".to_string()),
                (0x1004, "pool[4592]".to_string()),
            ]
        );
    }

    /// A String value is the string's own text, so a comment has to show the
    /// ones bare text cannot: empty, blanks only, a control character. A cut
    /// string says that it was cut.
    #[test]
    fn a_string_pool_comment_is_the_quoted_literal() {
        let long = "x".repeat(200);
        let values = ["", " ", " - ", "a\u{0}b\u{1b}[0m\nc", "say \"hi\"", long.as_str()];
        let disasm = vec![FunctionDisassembly {
            function_id: 1,
            function_name: Some("main".to_string()),
            owner_class: None,
            entry_va: 0x1000,
            size: 4 * values.len() as u64,
            instructions: (0..values.len() as u64)
                .map(|i| AsmInstruction {
                    va: 0x1000 + 4 * i,
                    word: 0,
                    mnemonic: "ldr".to_string(),
                    op_str: format!("x1, [x27, #{}]", 8 * i),
                    annotation: format!("pool[{i}]"),
                })
                .collect(),
        }];
        let model = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(
                values
                    .iter()
                    .enumerate()
                    .map(|(i, value)| pool_string(i as u64, value))
                    .collect(),
            ),
        );
        let comments = collect_ghidra_pool_comments(
            &disasm,
            &build_pool_value_hints(&model),
            &build_pool_semantic_hints(&model, &program_hints(vec![])),
        );
        let texts: Vec<&str> = comments.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                r#"pool[0] = """#.to_string(),
                r#"pool[1] = " ""#.to_string(),
                r#"pool[2] = " - ""#.to_string(),
                r#"pool[3] = "a\u{0}b\u{1b}[0m\nc""#.to_string(),
                r#"pool[4] = "say \"hi\"""#.to_string(),
                format!("pool[5] = \"{}\"...", "x".repeat(160)),
            ]
        );
        assert!(
            texts.iter().all(|text| !text.chars().any(char::is_control)),
            "no control character reaches a disassembler comment: {texts:?}"
        );
    }

    #[test]
    fn merge_symbol_name_replaces_generic_only() {
        let mut map = HashMap::new();
        map.insert(0x1000, "sub_1000".to_string());
        map.insert(0x2000, "StrongName".to_string());
        let mut quality = HashMap::new();
        quality.insert(0x1000, SymbolNameQuality::Placeholder);
        quality.insert(0x2000, SymbolNameQuality::External);

        let mut stats = SymbolMergeStats::default();

        merge_symbol_name(
            &mut map,
            &mut quality,
            0x1000,
            "RealSymbol".to_string(),
            Some(SymbolNameQuality::External),
            &mut stats,
        );
        merge_symbol_name(
            &mut map,
            &mut quality,
            0x2000,
            "OtherSymbol".to_string(),
            Some(SymbolNameQuality::External),
            &mut stats,
        );
        merge_symbol_name(
            &mut map,
            &mut quality,
            0x3000,
            "InsertedSymbol".to_string(),
            Some(SymbolNameQuality::Heuristic),
            &mut stats,
        );

        assert_eq!(map.get(&0x1000).map(String::as_str), Some("RealSymbol"));
        assert_eq!(map.get(&0x2000).map(String::as_str), Some("StrongName"));
        assert_eq!(map.get(&0x3000).map(String::as_str), Some("InsertedSymbol"));
        assert_eq!(stats.inserted, 1);
        assert_eq!(stats.replaced, 1);
        assert_eq!(stats.skipped, 1);
        assert_eq!(stats.replaced_to_external, 1);
    }

    #[test]
    fn merge_symbol_name_replaces_heuristic_with_stronger_symbol() {
        let mut map = HashMap::new();
        map.insert(0x1000, "package_spotube_Global_main".to_string());
        let mut quality = HashMap::new();
        quality.insert(0x1000, SymbolNameQuality::Heuristic);
        let mut stats = SymbolMergeStats::default();

        merge_symbol_name(
            &mut map,
            &mut quality,
            0x1000,
            "RealMainEntry".to_string(),
            Some(SymbolNameQuality::External),
            &mut stats,
        );
        assert_eq!(map.get(&0x1000).map(String::as_str), Some("RealMainEntry"));
        assert_eq!(stats.inserted, 0);
        assert_eq!(stats.replaced, 1);
        assert_eq!(stats.skipped, 0);
        assert_eq!(stats.replaced_to_external, 1);

        merge_symbol_name(
            &mut map,
            &mut quality,
            0x1000,
            "package_spotube_Global_main".to_string(),
            Some(SymbolNameQuality::Heuristic),
            &mut stats,
        );
        assert_eq!(map.get(&0x1000).map(String::as_str), Some("RealMainEntry"));
        assert_eq!(stats.inserted, 0);
        assert_eq!(stats.replaced, 1);
        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn merge_symbol_name_prefers_exact_over_external_heuristic_and_placeholder() {
        let mut map = HashMap::new();
        map.insert(0x1000, "sub_1000".to_string());
        let mut quality = HashMap::new();
        quality.insert(0x1000, SymbolNameQuality::Placeholder);
        let mut stats = SymbolMergeStats::default();

        merge_symbol_name(
            &mut map,
            &mut quality,
            0x1000,
            "package_spotube_Global_main".to_string(),
            Some(SymbolNameQuality::Heuristic),
            &mut stats,
        );
        merge_symbol_name(
            &mut map,
            &mut quality,
            0x1000,
            "RealMainEntry".to_string(),
            Some(SymbolNameQuality::External),
            &mut stats,
        );
        merge_symbol_name(
            &mut map,
            &mut quality,
            0x1000,
            "SpotubeMain".to_string(),
            Some(SymbolNameQuality::Exact),
            &mut stats,
        );
        merge_symbol_name(
            &mut map,
            &mut quality,
            0x1000,
            "native_libc_printf".to_string(),
            Some(SymbolNameQuality::External),
            &mut stats,
        );

        assert_eq!(map.get(&0x1000).map(String::as_str), Some("SpotubeMain"));
        assert_eq!(quality.get(&0x1000), Some(&SymbolNameQuality::Exact));
        assert_eq!(stats.replaced, 3);
        assert_eq!(stats.replaced_to_heuristic, 1);
        assert_eq!(stats.replaced_to_external, 1);
        assert_eq!(stats.replaced_to_exact, 1);
        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn symbol_quality_follows_the_models_name_provenance() {
        assert_eq!(
            symbol_name_quality_from_provenance(Provenance::Exact),
            SymbolNameQuality::Exact
        );
        assert_eq!(
            symbol_name_quality_from_provenance(Provenance::Derived),
            SymbolNameQuality::External
        );
        assert_eq!(
            symbol_name_quality_from_provenance(Provenance::Heuristic),
            SymbolNameQuality::Heuristic
        );
    }

    /// A function with no name is counted as unnamed, not as a
    /// placeholder-named one.
    #[test]
    fn counts_function_name_provenance_including_unnamed() {
        let functions = vec![
            fun(1, named("main"), None, 0x1000, 16),
            fun(
                2,
                Some(Name {
                    text: "native_libc_printf".to_string(),
                    provenance: Provenance::Derived,
                    confidence: None,
                }),
                None,
                0x1010,
                16,
            ),
            fun(
                3,
                Some(Name {
                    text: "build".to_string(),
                    provenance: Provenance::Heuristic,
                    confidence: None,
                }),
                None,
                0x1020,
                16,
            ),
            fun(4, None, None, 0x1030, 16),
            fun(5, None, None, 0x1040, 16),
        ];
        let functions = functions.into_iter().map(|(function, _)| function).collect::<Vec<_>>();
        let stats = collect_function_name_provenance_stats(&functions);
        assert_eq!(stats.exact, 1);
        assert_eq!(stats.derived, 1);
        assert_eq!(stats.heuristic, 1);
        assert_eq!(stats.unnamed, 2);
        assert_eq!(stats.named(), 3);
    }

    #[test]
    fn collects_function_descriptors_with_library_context() {
        let model = test_model(
            vec![lib(0, "package:spotube/main.dart")],
            vec![cls(0, "AppRoot", Some(0))],
            vec![
                fun(0, named("main"), Some(0), 0x1000, 16),
                // No library, no owner, no name: nothing that survives a
                // rebuild, so it is counted as uncomparable rather than folded
                // into a `::` descriptor that reads as one unchanged function.
                fun(1, None, None, 0x2000, 16),
            ],
            ordinal_pool(Vec::new()),
        );

        let (descriptors, uncomparable) = collect_function_descriptors(&model);
        assert!(descriptors.contains("package:spotube/main.dart::AppRoot::main"));
        assert!(!descriptors.contains("::"));
        assert_eq!(uncomparable, 1);
    }

    /// A class whose library did not parse is a supported v5 state, and the
    /// owner is not a library URI. Dropping the empty library segment would
    /// leave `AppRoot::main`, which reads back as the library `AppRoot` and
    /// files the function under a package derived from the class name.
    #[test]
    fn an_unrecovered_library_is_an_empty_segment_not_the_owner() {
        let model = test_model(
            Vec::new(),
            vec![cls(0, "AppRoot", None)],
            vec![fun(0, named("main"), Some(0), 0x1000, 16)],
            ordinal_pool(Vec::new()),
        );

        let (descriptors, uncomparable) = collect_function_descriptors(&model);
        assert!(descriptors.contains("::AppRoot::main"));
        assert_eq!(uncomparable, 0);

        let counts = collect_diff_package_counts(&descriptors.iter().cloned().collect::<Vec<_>>());
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].package, "unknown");
        assert_eq!(counts[0].functions, 1);
    }

    #[test]
    fn canonicalizes_flutter_build_file_uri_in_descriptors() {
        let model = test_model(
            vec![lib(
                0,
                "file:///tmp/build/app/.dart_tool/flutter_build/dart_plugin_registrant.dart",
            )],
            vec![cls(0, "_PluginRegistrant", Some(0))],
            vec![fun(0, named("register"), Some(0), 0x3000, 16)],
            ordinal_pool(Vec::new()),
        );

        let (descriptors, uncomparable) = collect_function_descriptors(&model);
        assert!(descriptors.contains(
            "file:///.dart_tool/flutter_build/dart_plugin_registrant.dart::_PluginRegistrant::register"
        ));
        assert_eq!(uncomparable, 0);
    }

    /// The two models are one app built before and after it gained a library,
    /// which is all it takes to change the key in every private name.
    #[test]
    fn a_private_name_keeps_its_descriptor_when_its_library_key_changes() {
        let build = |key: &str, mixin_key: &str| {
            let state = format!("_HomeState@{key}");
            let mixin = format!("_HomeState@{key}&State&_Ticker@{mixin_key}");
            let model = test_model(
                vec![lib(0, "package:app/home.dart")],
                vec![cls(0, &state, Some(0)), cls(1, &mixin, Some(0))],
                vec![
                    fun(0, named(&format!("_load@{key}")), Some(0), 0x1000, 16),
                    fun(1, named(&format!("get:_items@{key}")), Some(0), 0x1010, 16),
                    fun(2, named(&format!("{state}._from@{key}")), Some(0), 0x1020, 16),
                    fun(3, named("build"), Some(0), 0x1030, 16),
                    fun(4, named("dispose"), Some(1), 0x1040, 16),
                ],
                ordinal_pool(Vec::new()),
            );
            collect_function_descriptors(&model).0
        };

        let old = build("636496269", "15216871");
        assert_eq!(old, build("641496269", "16216871"));
        assert_eq!(
            old.iter().map(String::as_str).collect::<Vec<_>>(),
            [
                "package:app/home.dart::_HomeState&State&_Ticker::dispose",
                "package:app/home.dart::_HomeState::_HomeState._from",
                "package:app/home.dart::_HomeState::_load",
                "package:app/home.dart::_HomeState::build",
                "package:app/home.dart::_HomeState::get:_items",
            ]
        );
    }

    #[test]
    fn collects_diff_package_counts_for_added_removed_sets() {
        let descriptors = vec![
            "package:spotube/main.dart::Global::main".to_string(),
            "package:spotube/router.dart::Global::route".to_string(),
            "dart:core/bool.dart::bool::operator ==".to_string(),
            "file:///.dart_tool/flutter_build/dart_plugin_registrant.dart::_PluginRegistrant::register".to_string(),
            "UnknownOwner::sub_1000".to_string(),
        ];

        let counts = collect_diff_package_counts(&descriptors);
        assert_eq!(counts.first().map(|p| p.package.as_str()), Some("spotube"));
        assert_eq!(counts.first().map(|p| p.functions), Some(2));
        assert!(counts.iter().any(|p| p.package == "dart" && p.functions == 1));
        assert!(counts.iter().any(|p| p.package == "file" && p.functions == 1));
        assert!(counts.iter().any(|p| p.package == "unknown" && p.functions == 1));
    }

    #[test]
    fn collects_compatibility_warnings_from_flags() {
        let warnings = collect_compatibility_warnings(false, false, true, None);
        assert_eq!(warnings.len(), 3);
        assert!(warnings
            .iter()
            .any(|w| w.contains("compatibility registry record missing")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("not header-derived")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("backend differs")));

        let warnings = collect_compatibility_warnings(true, true, false, None);
        assert!(warnings.is_empty());

        // A core fallback is the loudest of the four: it says nothing parsed
        // the snapshot, and what that costs.
        let warnings = collect_compatibility_warnings(
            true,
            true,
            false,
            Some(CoreFallbackReason::NoCompatibilityRecord),
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("no compatibility record matches"));
        assert!(warnings[0].contains("no authoritative ObjectPool index space"));
    }

    /// The resolved backend is whatever the protocol result named, mapped
    /// through a closed enum. No string is consulted, which is what makes a
    /// producer calling itself `serwalker` or `r2flutter_snapshot_v1` inert.
    #[test]
    fn resolved_backend_comes_from_the_typed_protocol_result() {
        assert_eq!(backend_from_id(BackendId::Serwalker), AdapterBackend::Serwalker);
        assert_eq!(
            backend_from_id(BackendId::Blutter),
            AdapterBackend::Blutter
        );
        assert_eq!(
            backend_from_id(BackendId::R2Flutter),
            AdapterBackend::R2Flutter
        );
        assert_eq!(
            backend_from_id(BackendId::Internal),
            AdapterBackend::Internal
        );
    }

    /// A pinned backend maps to a `Fixed` request, which the protocol refuses to
    /// let a producer substitute. `auto` is the only request that may fall back.
    #[test]
    fn requested_backend_pins_everything_except_auto() {
        assert_eq!(
            requested_backend(AdapterBackend::Serwalker),
            RequestedBackend::Fixed(BackendId::Serwalker)
        );
        assert_eq!(
            requested_backend(AdapterBackend::Auto),
            RequestedBackend::Auto
        );
        assert_eq!(
            requested_backend(AdapterBackend::Blutter),
            RequestedBackend::Fixed(BackendId::Blutter)
        );
        assert_eq!(
            requested_backend(AdapterBackend::R2Flutter),
            RequestedBackend::Fixed(BackendId::R2Flutter)
        );
        assert_eq!(
            requested_backend(AdapterBackend::Internal),
            RequestedBackend::Fixed(BackendId::Internal)
        );
    }

    #[test]
    fn engine_fingerprint_context_reports_missing_engine_binary() {
        let td = tempdir().expect("tempdir");
        let input = td.path().join("libapp.so");
        std::fs::write(&input, b"dummy").expect("write dummy input");
        let ctx = try_collect_engine_fingerprint(&input, "arm64");
        assert!(!ctx.detected);
        assert!(ctx.source.is_none());
        assert!(ctx.error.is_some());
    }

    #[test]
    fn resolves_local_symbol_targets_by_the_build_id_of_libapp() {
        let td = tempdir().expect("tempdir");
        let repo_root = td.path();
        let build_id_path = repo_root.join("symbols/by-build-id/abc123/symbol_target_summary.json");
        std::fs::create_dir_all(build_id_path.parent().expect("parent")).expect("mkdir cache");
        std::fs::write(&build_id_path, "[]").expect("write target summary");
        let manifest = LocalSymbolCacheManifest {
            entries: vec![LocalSymbolCacheEntry {
                arch: "arm64".to_string(),
                build_id: Some("abc123".to_string()),
                flutter_version: Some("3.24.0".to_string()),
                dart_version: Some("3.5.0".to_string()),
                build_id_target_summary_path: Some(
                    "symbols/by-build-id/abc123/symbol_target_summary.json".to_string(),
                ),
                report_path: None,
            }],
        };
        write_local_symbol_cache_manifest(&repo_root.join("symbols"), &manifest)
            .expect("write manifest");
        let symbols_dir = repo_root.join("symbols");

        let hit = resolve_local_symbol_targets(&symbols_dir, "arm64", Some("abc123"));
        assert!(hit.enabled);
        assert_eq!(hit.match_kind.as_deref(), Some("build_id"));
        assert_eq!(hit.loaded_paths, vec![build_id_path]);

        let without_build_id = resolve_local_symbol_targets(&symbols_dir, "arm64", None);
        assert!(!without_build_id.enabled);
        assert!(without_build_id.loaded_paths.is_empty());
    }

    #[test]
    fn generic_name_detection_is_strict() {
        assert!(is_generic_symbol_name("sub_1234"));
        assert!(is_generic_symbol_name("fn_0x55"));
        assert!(is_generic_symbol_name("unknown"));
        assert!(is_generic_symbol_name("FUN_0012ABCD"));
        assert!(is_generic_symbol_name("nullsub_12"));
        assert!(is_generic_symbol_name("loc_10"));
        assert!(is_generic_symbol_name("off_20"));
        assert!(!is_generic_symbol_name("Dart_Invoke"));
        assert!(!is_generic_symbol_name("fun_processData"));
    }

    #[test]
    fn classifies_function_scope_from_library_uri() {
        assert_eq!(
            classify_library_uri("package:flutter/src/widgets/framework.dart"),
            ScopedFunctionKind::Framework
        );
        assert_eq!(classify_library_uri("dart:core"), ScopedFunctionKind::Stdlib);
        assert_eq!(
            classify_library_uri("package:spotube/models/connect/load.dart"),
            ScopedFunctionKind::App
        );
        assert_eq!(classify_library_uri(""), ScopedFunctionKind::Unknown);
    }

    #[test]
    fn normalizes_package_names_and_library_uris() {
        assert_eq!(
            normalize_package_name(" package:Spotube/models/connect.dart "),
            Some("spotube".to_string())
        );
        assert_eq!(
            normalize_package_name("provider"),
            Some("provider".to_string())
        );
        assert_eq!(
            package_name_from_library_uri("package:spotube/models/connect/load.dart"),
            Some("spotube".to_string())
        );
        assert_eq!(package_name_from_library_uri("dart:core"), None);
    }

    #[test]
    fn derives_manifest_priority_package_hints() {
        assert_eq!(
            derive_manifest_package_hints(Some("oss.krtirtho.spotube")),
            vec!["spotube".to_string()]
        );
        assert_eq!(
            derive_manifest_package_hints(Some("org.localsend.localsend_app")),
            vec!["localsend".to_string(), "localsend_app".to_string()]
        );
        assert_eq!(
            derive_manifest_package_hints(Some("dev.foo.mobile_flutter")),
            vec!["mobile".to_string(), "mobile_flutter".to_string()]
        );
        assert_eq!(
            derive_manifest_package_hints(Some("com.acme.app")),
            vec!["acme".to_string()]
        );
        assert_eq!(derive_manifest_package_hints(None), Vec::<String>::new());
    }

    #[test]
    fn classifies_priority_package_from_library_uri() {
        assert_eq!(
            priority_package_from_library_uri("package:spotube/main.dart"),
            "spotube".to_string()
        );
        assert_eq!(
            priority_package_from_library_uri("dart:core-patch/core_patch.dart"),
            "dart".to_string()
        );
        assert_eq!(priority_package_from_library_uri(""), "unknown".to_string());
    }

    #[test]
    fn collects_selected_priority_package_counts() {
        let selected = vec![
            FunctionPriorityBreakdown {
                function_id: 1,
                function_name: Some("main".to_string()),
                owner_class: None,
                library_uri: Some("package:spotube/main.dart".to_string()),
                entry_va: 0x1000,
                total_score: 100,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 2,
                function_name: Some("init".to_string()),
                owner_class: None,
                library_uri: Some("package:spotube/services/init.dart".to_string()),
                entry_va: 0x1010,
                total_score: 90,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 3,
                function_name: Some("watch".to_string()),
                owner_class: Some("Provider".to_string()),
                library_uri: Some("package:provider/src/provider.dart".to_string()),
                entry_va: 0x1020,
                total_score: 80,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 4,
                function_name: Some("toString".to_string()),
                owner_class: Some("Object".to_string()),
                library_uri: Some("dart:core".to_string()),
                entry_va: 0x1030,
                total_score: 70,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 5,
                function_name: Some("sub_1040".to_string()),
                owner_class: Some("Unknown".to_string()),
                library_uri: None,
                entry_va: 0x1040,
                total_score: 60,
                components: Vec::new(),
            },
        ];
        let counts = collect_selected_priority_package_counts(&selected);
        assert_eq!(
            counts,
            vec![
                ("spotube".to_string(), 2),
                ("dart".to_string(), 1),
                ("provider".to_string(), 1),
                ("unknown".to_string(), 1),
            ]
        );
    }

    #[test]
    fn collects_selected_priority_scope_mix() {
        let selected = vec![
            FunctionPriorityBreakdown {
                function_id: 1,
                function_name: Some("main".to_string()),
                owner_class: None,
                library_uri: Some("package:spotube/main.dart".to_string()),
                entry_va: 0x1000,
                total_score: 100,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 2,
                function_name: Some("setState".to_string()),
                owner_class: Some("State".to_string()),
                library_uri: Some("package:flutter/src/widgets/framework.dart".to_string()),
                entry_va: 0x1010,
                total_score: 90,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 3,
                function_name: Some("toString".to_string()),
                owner_class: Some("Object".to_string()),
                library_uri: Some("dart:core".to_string()),
                entry_va: 0x1020,
                total_score: 80,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 4,
                function_name: Some("sub_1030".to_string()),
                owner_class: Some("Unknown".to_string()),
                library_uri: None,
                entry_va: 0x1030,
                total_score: 70,
                components: Vec::new(),
            },
        ];
        let mix = collect_selected_priority_scope_mix(&selected);
        assert_eq!(mix.app, 1);
        assert_eq!(mix.framework, 1);
        assert_eq!(mix.stdlib, 1);
        assert_eq!(mix.unknown, 1);
    }

    #[test]
    fn collects_selected_preferred_package_stats() {
        let selected = vec![
            FunctionPriorityBreakdown {
                function_id: 1,
                function_name: Some("main".to_string()),
                owner_class: None,
                library_uri: Some("package:app/main.dart".to_string()),
                entry_va: 0x1000,
                total_score: 100,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 2,
                function_name: Some("init".to_string()),
                owner_class: None,
                library_uri: Some("package:spotube/main.dart".to_string()),
                entry_va: 0x1010,
                total_score: 90,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 3,
                function_name: Some("watch".to_string()),
                owner_class: Some("Provider".to_string()),
                library_uri: Some("package:provider/src/provider.dart".to_string()),
                entry_va: 0x1020,
                total_score: 80,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 4,
                function_name: Some("toString".to_string()),
                owner_class: Some("Object".to_string()),
                library_uri: Some("dart:core".to_string()),
                entry_va: 0x1030,
                total_score: 70,
                components: Vec::new(),
            },
        ];
        let preferred = HashSet::from(["app".to_string(), "spotube".to_string()]);
        let stats = collect_selected_preferred_package_stats(&selected, &preferred);
        assert_eq!(stats.preferred_app, 2);
        assert_eq!(stats.other_app, 1);
    }

    #[test]
    fn collects_selected_priority_component_totals() {
        let selected = vec![
            FunctionPriorityBreakdown {
                function_id: 1,
                function_name: Some("main".to_string()),
                owner_class: None,
                library_uri: Some("package:app/main.dart".to_string()),
                entry_va: 0x1000,
                total_score: 100,
                components: vec![
                    FunctionPriorityComponent {
                        name: "main_name_bonus".to_string(),
                        score: 900,
                    },
                    FunctionPriorityComponent {
                        name: "package_library_bonus".to_string(),
                        score: 220,
                    },
                ],
            },
            FunctionPriorityBreakdown {
                function_id: 2,
                function_name: Some("sub_1010".to_string()),
                owner_class: Some("Provider".to_string()),
                library_uri: Some("package:provider/src/provider.dart".to_string()),
                entry_va: 0x1010,
                total_score: 90,
                components: vec![
                    FunctionPriorityComponent {
                        name: "main_name_bonus".to_string(),
                        score: 900,
                    },
                    FunctionPriorityComponent {
                        name: "non_preferred_package_penalty:provider".to_string(),
                        score: -220,
                    },
                ],
            },
        ];
        let totals = collect_selected_priority_component_totals(&selected);
        assert_eq!(
            totals.first(),
            Some(&("main_name_bonus".to_string(), 2, 1800))
        );
        assert!(totals.contains(&("package_library_bonus".to_string(), 1, 220)));
        assert!(totals.contains(&(
            "non_preferred_package_penalty:provider".to_string(),
            1,
            -220,
        )));
    }

    #[test]
    fn collects_selected_bootflow_hits_and_coverage() {
        let selected = vec![
            FunctionPriorityBreakdown {
                function_id: 1,
                function_name: Some("main".to_string()),
                owner_class: None,
                library_uri: Some("package:app/main.dart".to_string()),
                entry_va: 0x1000,
                total_score: 100,
                components: Vec::new(),
            },
            FunctionPriorityBreakdown {
                function_id: 2,
                function_name: Some("runApp".to_string()),
                owner_class: None,
                library_uri: Some("package:app/main.dart".to_string()),
                entry_va: 0x1010,
                total_score: 90,
                components: Vec::new(),
            },
        ];
        let bootflow = BootflowDiscoverySummary {
            main: vec![
                BootflowDiscoveryEntry {
                    kind: "pool".to_string(),
                    provenance: "derived".to_string(),
                    source: "adapter".to_string(),
                    selector: "main".to_string(),
                    target_va: Some(0x1000),
                    owner_class: None,
                    library_uri: Some("package:app/main.dart".to_string()),
                    detail: "bootflow:main:main".to_string(),
                },
                BootflowDiscoveryEntry {
                    kind: "pool".to_string(),
                    provenance: "derived".to_string(),
                    source: "adapter".to_string(),
                    selector: "main".to_string(),
                    target_va: Some(0x2000),
                    owner_class: None,
                    library_uri: Some("package:app/main.dart".to_string()),
                    detail: "bootflow:main:main".to_string(),
                },
            ],
            runapp: vec![BootflowDiscoveryEntry {
                kind: "pool".to_string(),
                    provenance: "derived".to_string(),
                source: "adapter".to_string(),
                selector: "runApp".to_string(),
                target_va: Some(0x1010),
                owner_class: None,
                library_uri: Some("package:app/main.dart".to_string()),
                detail: "bootflow:runapp:runApp".to_string(),
            }],
            deeplink: vec![BootflowDiscoveryEntry {
                kind: "pool".to_string(),
                    provenance: "derived".to_string(),
                source: "adapter".to_string(),
                selector: "onNewIntent".to_string(),
                target_va: Some(0x3000),
                owner_class: Some("MainActivity".to_string()),
                library_uri: Some("package:app/main.dart".to_string()),
                detail: "bootflow:deeplink:onNewIntent".to_string(),
            }],
            activity: Vec::new(),
            bootstrap: vec![BootflowDiscoveryEntry {
                kind: "pool".to_string(),
                    provenance: "derived".to_string(),
                source: "adapter".to_string(),
                selector: "ensureInitialized".to_string(),
                target_va: Some(0x1000),
                owner_class: Some("WidgetsFlutterBinding".to_string()),
                library_uri: Some("package:flutter/src/widgets/binding.dart".to_string()),
                detail: "bootflow:init:ensureInitialized".to_string(),
            }],
        };

        let (stats, hits) = collect_selected_bootflow_hits(&test_model(vec![], vec![], vec![], ordinal_pool(vec![])), &selected, &bootflow);
        assert_eq!(stats.main.discovered, 2);
        assert_eq!(stats.main.selected, 1);
        assert_eq!(stats.runapp.discovered, 1);
        assert_eq!(stats.runapp.selected, 1);
        assert_eq!(stats.deeplink.discovered, 1);
        assert_eq!(stats.deeplink.selected, 0);
        assert_eq!(stats.bootstrap.discovered, 1);
        assert_eq!(stats.bootstrap.selected, 1);
        assert_eq!(stats.any.discovered, 4);
        assert_eq!(stats.any.selected, 2);
        assert!((selected_bootflow_coverage_ratio(stats.any) - 0.5).abs() < f64::EPSILON);

        assert!(hits.iter().any(|hit| {
            hit.category == "main" && hit.target_va == 0x1000 && hit.function_name.as_deref() == Some("main")
        }));
        assert!(hits.iter().any(|hit| {
            hit.category == "runapp"
                && hit.target_va == 0x1010
                && hit.function_name.as_deref() == Some("runApp")
        }));
        assert!(hits.iter().any(|hit| {
            hit.category == "bootstrap"
                && hit.target_va == 0x1000
                && hit.function_name.as_deref() == Some("main")
        }));
    }

    #[test]
    fn applies_app_unknown_scope_filter() {
        let model = test_model(
            vec![
                lib(0, "package:flutter/src/widgets/framework.dart"),
                lib(1, "dart:core"),
                lib(2, "package:spotube/models/connect/load.dart"),
            ],
            vec![
                cls(1, "State", Some(0)),
                cls(2, "_StringBase", Some(1)),
                cls(3, "ConnectService", Some(2)),
            ],
            vec![
                fun(10, named("setState"), Some(1), 0x1000, 4),
                fun(11, named("toString"), Some(2), 0x1100, 4),
                fun(12, named("executeCommandAsync"), Some(3), 0x1200, 4),
                fun(13, None, None, 0x1300, 4),
            ],
            ordinal_pool(Vec::new()),
        );

        let (scoped, stats) = apply_function_scope_filter(&model, FunctionScope::AppUnknown, &[]);
        let ids = scoped.functions.iter().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(ids, vec![FunctionId(12), FunctionId(13)]);
        assert_eq!(stats.total_before_filter, 4);
        assert_eq!(stats.total_after_filter, 2);
        assert_eq!(stats.excluded, 2);
        assert_eq!(stats.app, 1);
        assert_eq!(stats.framework, 1);
        assert_eq!(stats.stdlib, 1);
        assert_eq!(stats.unknown, 1);
    }

    #[test]
    fn applies_app_scope_filter() {
        let model = test_model(
            vec![lib(0, "package:spotube/models/connect/load.dart")],
            vec![cls(3, "ConnectService", Some(0))],
            vec![
                fun(12, named("executeCommandAsync"), Some(3), 0x1200, 4),
                fun(13, None, None, 0x1300, 4),
            ],
            ordinal_pool(Vec::new()),
        );

        let (scoped, stats) = apply_function_scope_filter(&model, FunctionScope::App, &[]);
        let ids = scoped.functions.iter().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(ids, vec![FunctionId(12)]);
        assert_eq!(stats.total_before_filter, 2);
        assert_eq!(stats.total_after_filter, 1);
        assert_eq!(stats.excluded, 1);
    }

    #[test]
    fn applies_app_package_filter_to_scoped_functions() {
        let model = test_model(
            vec![
                lib(0, "package:spotube/models/connect/load.dart"),
                lib(1, "package:provider/src/provider.dart"),
                lib(2, "package:flutter/src/widgets/framework.dart"),
            ],
            vec![
                cls(3, "ConnectService", Some(0)),
                cls(4, "ProviderCore", Some(1)),
                cls(5, "State", Some(2)),
            ],
            vec![
                fun(12, named("executeCommandAsync"), Some(3), 0x1200, 4),
                fun(13, named("watch"), Some(4), 0x1300, 4),
                fun(14, named("setState"), Some(5), 0x1400, 4),
                fun(15, None, None, 0x1500, 4),
            ],
            ordinal_pool(Vec::new()),
        );

        let app_packages = vec!["spotube".to_string()];
        let (scoped, stats) =
            apply_function_scope_filter(&model, FunctionScope::AppUnknown, &app_packages);
        let ids = scoped.functions.iter().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(ids, vec![FunctionId(12)]);
        assert_eq!(stats.total_before_filter, 4);
        assert_eq!(stats.total_after_filter, 1);
        assert_eq!(stats.excluded, 3);
        assert_eq!(stats.excluded_by_app_package, 2);
    }

    #[test]
    fn collects_app_package_function_counts() {
        let model = test_model(
            vec![
                lib(0, "package:spotube/a.dart"),
                lib(1, "package:provider/b.dart"),
                lib(2, "package:flutter/src/widgets/framework.dart"),
            ],
            vec![
                cls(1, "AppA", Some(0)),
                cls(2, "AppB", Some(1)),
                cls(3, "State", Some(2)),
            ],
            vec![
                fun(10, named("f10"), Some(1), 0x1000, 4),
                fun(11, named("f11"), Some(1), 0x1100, 4),
                fun(12, named("f12"), Some(2), 0x1200, 4),
                fun(13, named("setState"), Some(3), 0x1300, 4),
            ],
            ordinal_pool(Vec::new()),
        );

        let counts = collect_app_package_counts(&model);
        assert_eq!(
            counts,
            vec![("spotube".to_string(), 2), ("provider".to_string(), 1)]
        );
    }

    #[test]
    fn normalizes_known_external_symbols() {
        assert_eq!(
            normalize_external_symbol_name("Dart_Invoke"),
            "vm_runtime_Invoke"
        );
        assert_eq!(
            normalize_external_symbol_name("memcpy@LIBC"),
            "native_libc_memcpy"
        );
        assert_eq!(
            normalize_external_symbol_name("__android_log_print"),
            "native_android_log_print"
        );
        assert_eq!(
            normalize_external_symbol_name("dart:core::print"),
            "dart_core_print"
        );
    }

    #[test]
    fn canonicalizes_standard_model_function_names() {
        let model = test_model(
            vec![
                lib(0, "dart:core"),
                lib(1, "dart:core-patch/bool_patch.dart"),
                lib(2, "package:flutter/src/widgets/framework.dart"),
                lib(3, "package:flutter/src/rendering/object.dart"),
            ],
            vec![
                cls(0, "_StringBase", Some(0)),
                cls(1, "_BoolPatch", Some(1)),
                cls(2, "State", Some(2)),
                cls(3, "RenderObject", Some(3)),
            ],
            vec![
                fun(1, named("toString"), Some(0), 0x1000, 4),
                fun(5, named("fromEnvironment"), Some(1), 0x1800, 4),
                fun(2, named("setState"), Some(2), 0x2000, 4),
                fun(3, named("layout"), Some(3), 0x3000, 4),
                // No name at all: there is nothing to canonicalize.
                fun(4, None, Some(2), 0x4000, 4),
            ],
            ordinal_pool(Vec::new()),
        );
        let canonical = |id: u32| {
            let f = model
                .functions
                .iter()
                .find(|f| f.id == FunctionId(id))
                .expect("fixture function");
            canonical_standard_model_name(&model, f)
        };

        assert_eq!(canonical(1).as_deref(), Some("dart_core_toString"));
        assert_eq!(
            canonical(5).as_deref(),
            Some("dart_core_patch_bool_patch_fromEnvironment")
        );
        assert_eq!(canonical(2).as_deref(), Some("flutter_widgets_State_setState"));
        assert_eq!(
            canonical(3).as_deref(),
            Some("flutter_rendering_RenderObject_layout")
        );
        assert!(canonical(4).is_none());
    }

    #[test]
    fn names_call_targets_outside_the_selected_scope() {
        let mut model = test_model(
            vec![
                lib(0, "package:localsend/settings.dart"),
                lib(1, "package:flutter/src/rendering/object.dart"),
            ],
            vec![
                cls(1, "SettingsView", Some(0)),
                cls(2, "RenderObject", Some(1)),
            ],
            vec![
                fun(1, named("build"), Some(1), 0x1000, 4),
                fun(2, named("performLayout"), Some(2), 0x2000, 0x20),
            ],
            ordinal_pool(Vec::new()),
        );
        model.codes[1].entry_points = vec![CodeEntryPoint::new(0x2008, CodeEntryPointKind::Entry)];
        // App scope emits `build` only. `performLayout` is a framework target it
        // calls, and the model recovered that name.
        let (selection, _) = apply_function_scope_filter(&model, FunctionScope::App, &[]);
        assert_eq!(selection.functions.len(), 1);

        let table = build_model_symbol_table(&model, &selection, false);

        let (call_symbols, body_only_labels) = call_target_symbols(&model, &table.names);
        assert_eq!(body_only_labels, std::collections::BTreeSet::from([0x2000]));
        let body_call = emit_source(&[caller_ir(0x1000, 0x2000)], &call_symbols);
        assert!(body_call.contains("fn_0x2000("));
        let source = emit_source(&[caller_ir(0x1000, 0x2008)], &call_symbols);
        assert!(
            source.contains("performLayout("),
            "out-of-scope call target should carry the model's name:\n{source}"
        );
        assert!(
            !source.contains("fn_0x2000"),
            "out-of-scope call target should not read as unnamed:\n{source}"
        );
        assert_eq!(
            table.names.get(&0x2000).map(String::as_str),
            Some("performLayout")
        );
        assert_eq!(table.canonical_standard_count, 0);
    }

    #[test]
    fn leaves_an_unnamed_out_of_scope_callee_as_a_placeholder() {
        let model = test_model(
            vec![
                lib(0, "package:localsend/settings.dart"),
                lib(1, "package:flutter/src/rendering/object.dart"),
            ],
            vec![
                cls(1, "SettingsView", Some(0)),
                cls(2, "RenderObject", Some(1)),
            ],
            vec![
                fun(1, named("build"), Some(1), 0x1000, 4),
                fun(2, None, Some(2), 0x2000, 4),
            ],
            ordinal_pool(Vec::new()),
        );
        let (selection, _) = apply_function_scope_filter(&model, FunctionScope::App, &[]);

        let table = build_model_symbol_table(&model, &selection, false);
        assert!(!table.names.contains_key(&0x2000));
        assert!(!table.quality.contains_key(&0x2000));

        let source = emit_source(&[caller_ir(0x1000, 0x2000)], &table.names);
        assert!(
            source.contains("fn_0x2000("),
            "an unrecovered call target should stay an address label:\n{source}"
        );
    }

    #[test]
    fn shared_addresses_remain_unnamed_after_selection() {
        // Selecting one declaration must not hide full-model ambiguity.
        let model = test_model(
            vec![
                lib(0, "package:localsend/settings.dart"),
                lib(1, "package:flutter/src/widgets/framework.dart"),
            ],
            vec![
                cls(1, "SettingsView", Some(0)),
                cls(2, "State", Some(1)),
            ],
            vec![
                fun(2, named("setState"), Some(2), 0x1000, 4),
                fun(1, named("build"), Some(1), 0x1000, 4),
            ],
            ordinal_pool(Vec::new()),
        );
        let (selection, _) = apply_function_scope_filter(&model, FunctionScope::App, &[]);
        assert_eq!(selection.functions.len(), 1);

        let table = build_model_symbol_table(&model, &selection, false);
        assert!(!table.names.contains_key(&0x1000));
        assert_eq!(
            table.quality.get(&0x1000),
            Some(&SymbolNameQuality::Placeholder)
        );
    }

    #[test]
    fn leaves_an_unnamed_selections_address_unnamed() {
        // An unnamed declaration still makes the address shared. Selecting it
        // cannot borrow a sibling declaration's name from the whole model.
        let model = test_model(
            vec![
                lib(0, "package:localsend/settings.dart"),
                lib(1, "package:flutter/src/widgets/framework.dart"),
            ],
            vec![
                cls(1, "SettingsView", Some(0)),
                cls(2, "State", Some(1)),
            ],
            vec![
                fun(1, None, Some(1), 0x1000, 4),
                fun(2, named("setState"), Some(2), 0x1000, 4),
            ],
            ordinal_pool(Vec::new()),
        );
        let (selection, _) = apply_function_scope_filter(&model, FunctionScope::App, &[]);
        assert_eq!(selection.functions.len(), 1);

        let table = build_model_symbol_table(&model, &selection, false);
        assert!(!table.names.contains_key(&0x1000));
        assert_eq!(
            table.quality.get(&0x1000),
            Some(&SymbolNameQuality::Placeholder)
        );
    }

    #[test]
    fn counts_canonical_names_and_quality_over_the_selection_only() {
        let model = test_model(
            vec![lib(0, "dart:core")],
            vec![cls(1, "_StringBase", Some(0))],
            vec![
                fun(1, named("toString"), Some(1), 0x1000, 4),
                fun(2, named("hashCode"), Some(1), 0x2000, 4),
            ],
            ordinal_pool(Vec::new()),
        );
        let mut selection = model.clone();
        selection.functions.retain(|f| f.id == FunctionId(1));

        let table = build_model_symbol_table(&model, &selection, true);
        assert_eq!(
            table.names.get(&0x2000).map(String::as_str),
            Some("dart_core_hashCode")
        );
        assert_eq!(
            table.canonical_standard_count, 1,
            "only the selected function's canonical name is counted"
        );
        let counts = collect_selected_symbol_quality_counts(&table.quality, &table.selection_vas);
        assert_eq!(counts.heuristic, 1);
        assert_eq!(counts.placeholder, 0);
    }

    #[test]
    fn symbol_counts_include_unnamed_and_shared_bodies_once_in_either_order() {
        let mut model = test_model(
            vec![],
            vec![],
            vec![
                fun(1, named("shared"), None, 0x1000, 0x40),
                fun(2, None, None, 0x2000, 0x40),
                fun(3, named("unique"), None, 0x3000, 0x40),
            ],
            ordinal_pool(vec![]),
        );
        for code in &mut model.codes {
            code.entry_points = vec![CodeEntryPoint::new(
                code.range.start_va + 8,
                CodeEntryPointKind::Entry,
            )];
        }
        let mut alias = model.functions[0].clone();
        alias.id = FunctionId(4);
        model.functions.push(alias);
        for reverse in [false, true] {
            if reverse {
                model.functions.reverse();
            }
            let table = build_model_symbol_table(&model, &model, false);
            assert_eq!(
                table.selection_vas,
                std::collections::HashSet::from([0x1000, 0x2000, 0x3000])
            );
            assert_eq!(table.names.len(), 2);
            assert_eq!(table.names[&0x3000], "unique");
            assert_eq!(table.names[&0x3008], "unique");
            let counts = collect_selected_symbol_quality_counts(&table.quality, &table.selection_vas);
            assert_eq!(counts.placeholder, 2);
            assert_eq!(counts.exact, 1);
        }
    }

    #[test]
    fn missing_code_does_not_create_a_symbol_at_zero() {
        let mut model = test_model(
            vec![],
            vec![],
            vec![fun(1, named("missing"), None, 0x1000, 4)],
            ordinal_pool(vec![]),
        );
        model.codes.clear();
        let table = build_model_symbol_table(&model, &model, false);
        assert!(table.names.is_empty());
        assert!(table.quality.is_empty());
        assert!(table.selection_vas.is_empty());

        let (other, code) = fun(2, named("present"), None, 1, 4);
        model.functions.push(other);
        model.codes.push(code);
        let error = apply_target_function_filter(&model, &model, FunctionTarget::Any(1))
            .unwrap_err().to_string();
        assert!(error.contains("id=1 body_va=<missing>"), "{error}");
        assert!(!error.contains("body_va=0x0"));
    }

    #[test]
    fn aggregates_semantic_intent_counts_from_pseudocode() {
        let pseudo = vec![
            PseudocodeArtifact {
                function_id: 1,
                function_name: "f1".to_string(),
                source: r#"dynamic f1(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {
  final t1 = flutter.widgets.KeyedSubtree.new(arg0, arg1, arg2, arg3); // framework:flutter.widgets.KeyedSubtree.new [selector]
  final t2 = dart.core.List.removeAt(arg0, arg1, arg2, arg3); // stdlib:dart.core.List.removeAt [selector]
  final t3 = vm_runtime_Invoke(arg0, arg1, arg2, arg3); // runtime:dart_vm.invoke
  final t4 = native_libc_memcpy(arg0, arg1, arg2, arg3); // native:libc.memcpy
  dart.core.StateError.new(t4);
}"#
                .to_string(),
                placeholder_ifs: 0,
                unresolved_cf: 0,
                raw_register_calls: 0,
                total_calls: 4,
                indirect_calls: 0,
                semantic_direct_calls: 0,
                semantic_indirect_calls: 0,
                dispatch_selector_calls: 0,
                dispatch_table_calls: 0,
                repeated_blocks: 0,
                unlifted_instructions: 0,
                target_va_symbol_calls: 0,
            },
            PseudocodeArtifact {
                function_id: 2,
                function_name: "f2".to_string(),
                source: r#"dynamic f2(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {
  final t1 = dispatchTarget(arg0, arg1, arg2, arg3); // indirect via: dispatchTarget
  return t1;
}"#
                .to_string(),
                placeholder_ifs: 0,
                unresolved_cf: 0,
                raw_register_calls: 0,
                total_calls: 1,
                indirect_calls: 1,
                semantic_direct_calls: 0,
                semantic_indirect_calls: 0,
                dispatch_selector_calls: 0,
                dispatch_table_calls: 0,
                repeated_blocks: 0,
                unlifted_instructions: 0,
                target_va_symbol_calls: 0,
            },
        ];

        let summary = collect_semantic_intent_summary(&pseudo);
        assert_eq!(summary.framework, 1);
        assert_eq!(summary.stdlib, 1);
        assert_eq!(summary.runtime, 1);
        assert_eq!(summary.native, 1);
        assert_eq!(summary.selector_tagged, 2);
        assert_eq!(summary.constructor_calls, 2);
    }

    #[test]
    fn summarizes_selector_fallback_counts_from_pseudocode() {
        let pseudo = vec![
            PseudocodeArtifact {
                function_id: 1,
                function_name: "f1".to_string(),
                source: r#"dynamic f1(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {
  final t1 = dispatch.current(arg0, arg1, arg2, arg3); // selector: current, indirect via: dispatchTarget
  final t2 = dispatch.current(arg0, arg1, arg2, arg3); // selector: current, indirect via: dispatchTarget
  return t2;
}"#
                .to_string(),
                placeholder_ifs: 0,
                unresolved_cf: 0,
                raw_register_calls: 0,
                total_calls: 2,
                indirect_calls: 2,
                semantic_direct_calls: 0,
                semantic_indirect_calls: 0,
                dispatch_selector_calls: 2,
                dispatch_table_calls: 2,
                repeated_blocks: 0,
                unlifted_instructions: 0,
                target_va_symbol_calls: 0,
            },
            PseudocodeArtifact {
                function_id: 2,
                function_name: "f2".to_string(),
                source: r#"dynamic f2(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {
  final t1 = dispatch.customAction(arg0, arg1, arg2, arg3); // selector: customAction, indirect via: indirectTarget9
  return t1;
}"#
                .to_string(),
                placeholder_ifs: 0,
                unresolved_cf: 0,
                raw_register_calls: 0,
                total_calls: 1,
                indirect_calls: 1,
                semantic_direct_calls: 0,
                semantic_indirect_calls: 0,
                dispatch_selector_calls: 1,
                dispatch_table_calls: 1,
                repeated_blocks: 0,
                unlifted_instructions: 0,
                target_va_symbol_calls: 0,
            },
        ];

        let summary = collect_selector_fallback_summary(&pseudo);
        assert_eq!(summary.total, 3);
        assert_eq!(summary.unique, 2);
        assert_eq!(summary.top.first().map(|v| v.selector.as_str()), Some("current"));
        assert_eq!(summary.top.first().map(|v| v.count), Some(2));
        assert!(
            summary
                .top
                .first()
                .map(|v| v.sample.contains("dispatch.current("))
                .unwrap_or(false)
        );
        assert_eq!(
            summary.top.get(1).map(|v| v.selector.as_str()),
            Some("customAction")
        );
        assert_eq!(summary.top.get(1).map(|v| v.count), Some(1));
    }

    #[test]
    fn summarizes_call_fallback_counts_from_pseudocode() {
        let pseudo = vec![PseudocodeArtifact {
            function_id: 1,
            function_name: "f1".to_string(),
            source: r#"dynamic f1(dynamic arg0, dynamic arg1, dynamic arg2, dynamic arg3, dynamic arg4, dynamic arg5, dynamic arg6, dynamic arg7) {
  final t1 = dispatchTarget(arg0, arg1, arg2, arg3); // indirect via: dispatchTarget
  final t0 = dispatch.icon(arg0, arg1, arg2, arg3); // selector: icon, indirect via: dispatchTarget, target: dispatchTargetFn
  final t11 = dispatchTargetFn(arg0, arg1, arg2, arg3); // indirect via: dispatchTarget
  final t2 = indirectTarget9(arg0, arg1, arg2, arg3); // indirect via: indirectTarget9
  final t3 = dynamicCall(opaqueTarget, [arg0, arg1, arg2, arg3]); // target: opaqueTarget
  dispatchTarget(t3 /* = other(arg0) */); // indirect via: dispatchTarget
}"#
            .to_string(),
            placeholder_ifs: 0,
            unresolved_cf: 0,
            raw_register_calls: 0,
            total_calls: 5,
            indirect_calls: 5,
            semantic_direct_calls: 0,
            semantic_indirect_calls: 0,
            dispatch_selector_calls: 0,
            dispatch_table_calls: 0,
            repeated_blocks: 0,
            unlifted_instructions: 0,
            target_va_symbol_calls: 0,
        }];

        let summary = collect_call_fallback_summary(&pseudo);
        assert_eq!(summary.dynamic_call, 1);
        assert_eq!(summary.dispatch_invoke, 2);
        assert_eq!(summary.dispatch_target_invoke, 1);
        assert_eq!(summary.generic_invoke, 1);
    }

    #[test]
    fn discovers_bootflow_candidates_from_pool_metadata() {
        let hints = program_hints(vec![hint(HintKind::BootMain, HintOrigin::ModelNamePattern, "main", Some(0x1000), Some("AppRoot"), Some("package:app/main.dart")), hint(HintKind::DeepLinkHandler, HintOrigin::ModelNamePattern, "onNewIntent", Some(0x1010), Some("RouterHost"), Some("package:app/router.dart")), hint(HintKind::ActivityHandler, HintOrigin::ModelNamePattern, "onResume", Some(0x1020), Some("MainActivityHost"), Some("package:app/main.dart")), hint(HintKind::BootstrapInit, HintOrigin::ModelNamePattern, "ensureInitialized", Some(0x1030), Some("AppRoot"), Some("package:app/main.dart"))]);

        let summary = collect_bootflow_discovery(&hints);
        assert_eq!(summary.main.len(), 1);
        assert_eq!(summary.runapp.len(), 0);
        assert_eq!(summary.deeplink.len(), 1);
        assert_eq!(summary.activity.len(), 1);
        assert_eq!(summary.bootstrap.len(), 1);
        assert_eq!(summary.main[0].target_va, Some(0x1000));
        assert_eq!(summary.main[0].source, "model_name_pattern");
        // Provenance rides along on every reported entry: nothing here is exact.
        assert_eq!(summary.main[0].provenance, "derived");
        assert_eq!(summary.deeplink[0].selector, "onNewIntent");
        assert_eq!(summary.activity[0].selector, "onResume");
        assert_eq!(summary.bootstrap[0].selector, "ensureInitialized");
    }

    #[test]
    fn dedupes_bootflow_entries_with_same_target_and_selector() {
        let hints = program_hints(vec![hint(HintKind::EntryPoint, HintOrigin::ModelNamePattern, "main", Some(0x2000), Some("AppRoot"), Some("package:app/main.dart")), hint(HintKind::BootMain, HintOrigin::ModelNamePattern, "main", Some(0x2000), Some("AppRoot"), Some("package:app/main.dart"))]);

        let summary = collect_bootflow_discovery(&hints);
        assert_eq!(summary.main.len(), 1);
        assert_eq!(summary.main[0].target_va, Some(0x2000));
        assert_eq!(summary.main[0].selector, "main");
    }

    #[test]
    fn keeps_bootflow_entries_with_same_target_and_selector_when_source_differs() {
        let hints = program_hints(vec![hint(HintKind::BootMain, HintOrigin::AndroidManifest, "main", Some(0x2000), Some("AppRoot"), Some("package:app/main.dart")), hint(HintKind::BootMain, HintOrigin::ApkStartup, "main", Some(0x2000), Some("AppRoot"), Some("package:app/main.dart"))]);

        let summary = collect_bootflow_discovery(&hints);
        assert_eq!(summary.main.len(), 2);
        assert!(summary
            .main
            .iter()
            .any(|entry| entry.source == "android_manifest"));
        assert!(summary.main.iter().any(|entry| entry.source == "apk_startup"));
    }

    /// A model that both parses and passes semantic validation, so enrichment
    /// can be checked against the real invariant rather than against a fixture
    /// that was never valid to begin with.
    fn validatable_model(
        libraries: Vec<Library>,
        classes: Vec<Class>,
        functions_with_codes: Vec<(Function, Code)>,
        object_pool: ObjectPool,
        capabilities: Capabilities,
        diagnostics: Vec<Diagnostic>,
    ) -> (ProgramModel, HostSelectedContext) {
        let digest = Sha256Digest::of(b"enrichment fixture");
        let identity = SnapshotIdentity::from_header(
            TargetArch::Arm64,
            "80a49c7111088100a233b2ae788e1f48",
            SnapshotKind::FullAot,
            "product arm64 compressed-pointers",
        );
        let producer = Producer {
            id: "enrichment-fixture".to_string(),
            version: "0".to_string(),
            artifact_sha256: digest.clone(),
            trust: ProducerTrust::Untrusted,
        };
        let compatibility = CompatibilityBinding {
            record_sha256: digest.clone(),
            parser_family_id: "fixture".to_string(),
            profile_id: "fixture".to_string(),
            profile_sha256: digest.clone(),
        };
        // Region order is the enum's declaration order, which is the canonical
        // order validation requires.
        let regions = vec![
            InputRegion {
                region: InputRegionName::VmData,
                size: 64,
                sha256: digest.clone(),
                virtual_address: None,
                executable: false,
            },
            InputRegion {
                region: InputRegionName::IsolateData,
                size: 64,
                sha256: digest.clone(),
                virtual_address: None,
                executable: false,
            },
            InputRegion {
                region: InputRegionName::VmInstructions,
                size: 0x100,
                sha256: digest.clone(),
                virtual_address: Some(0x1000),
                executable: true,
            },
            InputRegion {
                region: InputRegionName::IsolateInstructions,
                size: 0x100,
                sha256: digest,
                virtual_address: Some(0x2000),
                executable: true,
            },
        ];
        let (functions, mut codes): (Vec<_>, Vec<_>) = functions_with_codes.into_iter().unzip();
        codes.sort_by_key(|code| code.id);
        let model = ProgramModel {
            model_version: MODEL_VERSION,
            producer: producer.clone(),
            input: ObservedInput {
                identity: identity.clone(),
                regions: regions.clone(),
            },
            compatibility: Some(compatibility.clone()),
            capabilities,
            libraries,
            classes,
            functions,
            codes,
            object_pool,
            diagnostics,
            extensions: Default::default(),
        };
        let host = HostSelectedContext {
            identity,
            producer,
            compatibility: Some(compatibility),
            regions,
        };
        (model, host)
    }

    fn manifest_signals() -> AndroidManifestSignals {
        AndroidManifestSignals {
            package_name: Some("com.example.app".to_string()),
            application_name: Some("com.example.app.App".to_string()),
            has_main_launcher: true,
            has_view_browsable: true,
            activities: vec!["com.example.app.MainActivity".to_string()],
            launcher_activities: vec!["com.example.app.MainActivity".to_string()],
            deeplink_activities: vec!["com.example.app.MainActivity".to_string()],
            deeplink_entries: vec!["myapp://open".to_string()],
        }
    }

    fn startup_evidence() -> AndroidStartupEvidence {
        AndroidStartupEvidence {
            present: true,
            confidence: "high".to_string(),
            dex_files: vec!["classes.dex".to_string()],
            dart_entrypoints: vec![DartEntrypointEvidence {
                source_dex: "classes.dex".to_string(),
                class_descriptor: "Lcom/example/MainActivity;".to_string(),
                class_name: "com.example.MainActivity".to_string(),
                method_name: "configureFlutterEngine".to_string(),
                target_method: "executeDartEntrypoint".to_string(),
                function_name: Some("main".to_string()),
                library_uri: Some("package:app/main.dart".to_string()),
                initial_route: None,
                app_bundle_path: Some("flutter_assets".to_string()),
                confidence: "high".to_string(),
            }],
            ..AndroidStartupEvidence::default()
        }
    }

    /// Run every enrichment pass and prove the model came out the other side
    /// byte-identical and still valid.
    ///
    /// This is the invariant that matters: no synthetic pool entry, no invented
    /// class or function, no index collision, no capability contradiction, and
    /// no authority upgrade. Checking it by re-validating rather than by
    /// eyeballing fields means a future pass that writes into the model fails
    /// here even if nobody thought to assert on the field it touched.
    fn assert_enrichment_preserves(model: &ProgramModel, host: &HostSelectedContext) {
        validate(model, host).expect("fixture must be valid before enrichment");
        let before = model.to_canonical_json();

        let mut hints = ProgramHints::new();
        collect_model_name_hints(model, &mut hints);
        collect_manifest_bootflow_hints(model, &manifest_signals(), &mut hints);
        collect_apk_startup_bootflow_hints(model, &startup_evidence(), &mut hints);

        assert_eq!(
            before,
            model.to_canonical_json(),
            "enrichment mutated the model"
        );
        validate(model, host).expect("model must still be valid after enrichment");

        // Whatever the passes produced, none of it can claim to be exact.
        assert!(hints
            .iter()
            .all(|h| h.provenance != HintProvenance::Derived
                || h.origin != HintOrigin::ModelNamePattern));
        for hint in hints.iter() {
            if let Some(va) = hint.target_va {
                assert!(
                    model.functions.iter().any(|f| model.code(f.code_id).is_some_and(|code| code.range.start_va == va)),
                    "a hint points at {va:#x}, which is not a recovered code range"
                );
            }
        }
    }

    #[test]
    fn enrichment_preserves_an_authoritative_model() {
        let (model, host) = validatable_model(
            vec![lib(0, "package:app/main.dart")],
            vec![cls(0, "MainActivity", Some(0))],
            vec![
                fun(0, named("main"), Some(0), 0x2000, 0x10),
                (Function {
                    id: FunctionId(1),
                    name: named("onNewIntent"),
                    owner: Some(ClassId(0)),
                    code_id: CodeId(1),
                }, Code {
                    id: CodeId(1), range: CodeRange { start_va: 0x2010, size: 0x10 },
                    // The section base is the region's, not the function's.
                    code_section_va: 0x2000, provenance: Provenance::Exact,
                    entry_points: vec![CodeEntryPoint::new(0x2010, CodeEntryPointKind::Entry)],
                }),
            ],
            ObjectPool {
                index_space: PoolIndexSpace::Hardware,
                geometry: Some(ARM64_POOL_GEOMETRY),
                entries: vec![pool_selector(3, "build", 0x2000)],
            },
            Capabilities {
                libraries: CapabilityLevel::Complete,
                classes: CapabilityLevel::Complete,
                class_relationships: CapabilityLevel::Unavailable,
                functions: CapabilityLevel::Complete,
                function_names: CapabilityLevel::Complete,
                object_pool: CapabilityLevel::Complete,
                pool_index_space: CapabilityLevel::Complete,
            },
            vec![Diagnostic::unavailable(
                Domain::ClassRelationships,
                "no superclass edges in this snapshot",
            )],
        );
        assert_enrichment_preserves(&model, &host);
    }

    #[test]
    fn enrichment_preserves_a_model_that_recovered_nothing() {
        let (model, host) = validatable_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            ObjectPool::unavailable(),
            Capabilities::all_unavailable(),
            Domain::ALL
                .iter()
                .map(|domain| Diagnostic::unavailable(*domain, "no parser for this identity"))
                .collect(),
        );
        assert_enrichment_preserves(&model, &host);
    }

    #[test]
    fn enrichment_preserves_a_heuristic_only_model() {
        let (model, host) = validatable_model(
            vec![Library {
                id: LibraryId(0),
                uri: "package:app/main.dart".to_string(),
                display_name: None,
                provenance: Provenance::Heuristic,
            }],
            Vec::new(),
            vec![(Function {
                id: FunctionId(0),
                name: None,
                owner: None,
                code_id: CodeId(0),
            }, Code {
                id: CodeId(0),
                range: CodeRange { start_va: 0x2000, size: 0x10 },
                code_section_va: 0x2000,
                provenance: Provenance::Heuristic,
                entry_points: vec![CodeEntryPoint::new(0x2000, CodeEntryPointKind::Entry)],
            })],
            ObjectPool {
                index_space: PoolIndexSpace::Ordinal,
                geometry: None,
                entries: vec![PoolEntry {
                    index: 0,
                    kind: PoolEntryKind::String,
                    value: Some("a carved string".to_string()),
                    target_va: None,
                    provenance: Provenance::Heuristic,
                    confidence: None,
                }],
            },
            Capabilities {
                libraries: CapabilityLevel::Partial,
                classes: CapabilityLevel::Unavailable,
                class_relationships: CapabilityLevel::Unavailable,
                functions: CapabilityLevel::Partial,
                function_names: CapabilityLevel::Unavailable,
                object_pool: CapabilityLevel::Partial,
                pool_index_space: CapabilityLevel::Unavailable,
            },
            vec![
                Diagnostic::unavailable(Domain::Classes, "no class table"),
                Diagnostic::unavailable(Domain::ClassRelationships, "no class table"),
                Diagnostic::unavailable(Domain::FunctionNames, "no names in instruction bytes"),
                Diagnostic::unavailable(Domain::PoolIndexSpace, "carve order is not an index space"),
            ],
        );
        assert_enrichment_preserves(&model, &host);
    }

    /// Manifest enrichment produces hints and leaves the model alone: pushing
    /// records into the object pool would invent slots and grow its index
    /// space.
    #[test]
    fn manifest_enrichment_produces_hints_and_leaves_the_model_untouched() {
        let model = test_model(
            vec![lib(1, "package:app/main.dart")],
            vec![
                cls(1, "AppRoot", Some(1)),
                cls(2, "MainActivity", Some(1)),
                cls(3, "SettingsMapper", None),
            ],
            vec![
                fun(1, named("main"), Some(1), 0x1000, 4),
                fun(2, named("runApp"), Some(1), 0x1004, 4),
                fun(3, named("onNewIntent"), Some(2), 0x1008, 4),
                fun(4, named("onResume"), Some(2), 0x100c, 4),
                fun(5, named("ensureInitialized"), Some(3), 0x1010, 4),
            ],
            ordinal_pool(vec![pool_string(0, "an adapter-authored value")]),
        );
        let before = model.clone();
        let signals = AndroidManifestSignals {
            package_name: Some("com.example.app".to_string()),
            application_name: Some("com.example.app.App".to_string()),
            has_main_launcher: true,
            has_view_browsable: true,
            activities: vec!["com.example.app.MainActivity".to_string()],
            launcher_activities: vec!["com.example.app.MainActivity".to_string()],
            deeplink_activities: vec!["com.example.app.MainActivity".to_string()],
            deeplink_entries: vec!["myapp://open".to_string()],
        };

        let mut hints = ProgramHints::new();
        let inserted = collect_manifest_bootflow_hints(&model, &signals, &mut hints);
        assert!(inserted >= 4, "expected at least four hints, got {inserted}");

        // No new pool entry, no new class, no new function, no index collision.
        assert_eq!(model, before);
        assert_eq!(model.object_pool.entries.len(), 1);
        assert_eq!(model.object_pool.entries[0].index, 0);

        let kinds = hints.iter().map(|h| h.kind).collect::<Vec<_>>();
        assert!(kinds.contains(&HintKind::BootMain));
        assert!(kinds.contains(&HintKind::BootRunApp));
        assert!(kinds.contains(&HintKind::DeepLinkHandler));
        assert!(kinds.contains(&HintKind::ActivityHandler));
        // `SettingsMapper.ensureInitialized` is not in a bootstrap context, so
        // the selector shape alone does not license the hint.
        assert!(!kinds.contains(&HintKind::BootstrapInit));
        assert!(hints
            .iter()
            .all(|h| h.origin == HintOrigin::AndroidManifest));
        assert!(hints
            .iter()
            .all(|h| h.provenance == HintProvenance::Derived));
    }

    #[test]
    fn decompile_engine_profile_light_is_minimal() {
        let cfg = DecompileEngineOptions::for_profile(DecompileAnalysisProfile::Light);
        assert!(!cfg.canonical_model_symbols);
        assert!(!cfg.pool_value_hints);
        assert!(!cfg.pool_semantic_hints);
        assert!(!cfg.semantic_reporting);
        assert!(!cfg.bootflow_category_seeds);
        assert!(!cfg.apk_startup_analysis);
    }

    #[test]
    fn decompile_engine_overrides_can_disable_balanced_defaults() {
        let base = DecompileEngineOptions::for_profile(DecompileAnalysisProfile::Balanced);
        assert!(base.bootflow_category_seeds);
        assert!(base.apk_startup_analysis);
        let overrides = DecompileEngineOptionOverrides {
            canonical_model_symbols: Some(false),
            pool_value_hints: None,
            pool_semantic_hints: Some(false),
            semantic_reporting: Some(false),
            bootflow_category_seeds: Some(false),
            apk_startup_analysis: Some(false),
        };
        let cfg = base.with_overrides(&overrides);
        assert!(!cfg.canonical_model_symbols);
        assert!(cfg.pool_value_hints);
        assert!(!cfg.pool_semantic_hints);
        assert!(!cfg.semantic_reporting);
        assert!(!cfg.bootflow_category_seeds);
        assert!(!cfg.apk_startup_analysis);
    }

    /// Pool semantic metadata comes from the function an entry points at, plus
    /// host hints. Reading an owner off the pool entry itself would let a
    /// producer attach any class to any slot.
    #[test]
    fn builds_pool_semantic_hints_from_the_function_an_entry_points_at() {
        let model = test_model(
            vec![lib(0, "package:flutter/src/widgets/binding.dart")],
            vec![cls(0, "WidgetsBindingObserver", Some(0))],
            vec![fun(0, named("didChangeMetrics"), Some(0), 0x1234, 4)],
            hardware_pool(vec![
                pool_selector(7, "didChangeMetrics", 0x1234),
                pool_string(8, "42"),
            ]),
        );
        let hints = program_hints(vec![]);

        let semantic = build_pool_semantic_hints(&model, &hints);
        let h = semantic.get(&7).expect("missing semantic hint entry");
        assert_eq!(h.selector.as_deref(), Some("didChangeMetrics"));
        assert_eq!(h.owner_class.as_deref(), Some("WidgetsBindingObserver"));
        assert_eq!(
            h.library_uri.as_deref(),
            Some("package:flutter/src/widgets/binding.dart")
        );
        assert_eq!(h.target_va, Some(0x1234));
    }

    #[test]
    fn homonymous_declarations_do_not_give_shared_entries_a_unique_owner() {
        for shared_body in [true, false] {
            for same_owner in [true, false] {
                for reverse in [false, true] {
                    let mut second = fun(1, named("main"), Some(if same_owner { 0 } else { 1 }), 0x1010, 0x40);
                    if shared_body {
                        second.0.code_id = CodeId(0);
                    }
                    let mut model = test_model(
                        vec![lib(0, "package:app/binding.dart")],
                        vec![cls(0, "Observer", Some(0)), cls(1, "Observer", Some(0))],
                        vec![fun(0, named("main"), Some(0), 0x1010, 0x40), second],
                        hardware_pool(vec![
                            pool_selector(7, "poolSelector", 0x1010),
                            pool_selector(8, "poolSelector", 0x1028),
                        ]),
                    );
                    for code in &mut model.codes {
                        code.entry_points.push(CodeEntryPoint::new(0x1028, CodeEntryPointKind::Monomorphic));
                    }
                    if reverse {
                        model.functions.reverse();
                    }
                    let mut hints = ProgramHints::default();
                    collect_model_name_hints(&model, &mut hints);
                    assert!(hints.iter().any(|hint| hint.target_va == Some(0x1010) && hint.owner_class.is_some()));

                    let semantic = build_pool_semantic_hints(&model, &hints);
                    for index in [7, 8] {
                        let hint = semantic.get(&index).expect("pool selector remains available");
                        assert_eq!(hint.selector.as_deref(), Some("poolSelector"));
                        assert_eq!(hint.owner_class, None, "shared_body={shared_body}, same_owner={same_owner}, reverse={reverse}, index={index}");
                        assert_eq!(hint.library_uri, None);
                    }
                }
            }
        }
    }

    #[test]
    fn body_start_metadata_does_not_make_it_callable_or_resolve_ambiguous_aliases() {
        for shared in [true, false] {
            for reverse in [false, true] {
                let mut second = fun(1, named("main"), Some(1), 0x1010, 0x40);
                second.0.code_id = CodeId(0);
                let mut functions = vec![fun(0, named("main"), Some(0), 0x1010, 0x40)];
                if shared {
                    functions.push(second);
                }
                if reverse {
                    functions.reverse();
                }
                let mut model = test_model(
                    vec![lib(0, "package:one/main.dart"), lib(1, "package:two/main.dart")],
                    vec![cls(0, "FirstOwner", Some(0)), cls(1, "SecondOwner", Some(1))],
                    functions,
                    hardware_pool(vec![
                        pool_selector(7, "poolSelector", 0x1010),
                        pool_selector(8, "poolSelector", 0x1028),
                    ]),
                );
                model.codes[0].entry_points = vec![CodeEntryPoint::new(0x1028, CodeEntryPointKind::Monomorphic)];
                let mut hints = ProgramHints::default();
                collect_model_name_hints(&model, &mut hints);
                assert!(hints.iter().any(|hint| hint.target_va == Some(0x1010) && hint.owner_class.is_some() && hint.library_uri.is_some()));

                let semantic = build_pool_semantic_hints(&model, &hints);
                for index in [7, 8] {
                    let hint = semantic.get(&index).unwrap();
                    assert_eq!(hint.selector.as_deref(), Some("poolSelector"));
                    assert_eq!(hint.owner_class.as_deref(), if shared { None } else { Some("FirstOwner") }, "shared={shared}, reverse={reverse}, index={index}");
                    assert_eq!(hint.library_uri.as_deref(), if shared { None } else { Some("package:one/main.dart") });
                }

                // A body start is a valid selection address, while its
                // descriptive label still does not make it callable for calls.
                let without_hints = build_pool_semantic_hints(&model, &ProgramHints::default());
                assert_eq!(
                    without_hints[&7].owner_class.as_deref(),
                    if shared { None } else { Some("FirstOwner") }
                );
                assert_eq!(
                    without_hints[&7].library_uri.as_deref(),
                    if shared {
                        None
                    } else {
                        Some("package:one/main.dart")
                    }
                );
                let body_selection = apply_target_function_filter(
                    &model, &model, FunctionTarget::EntryVa(0x1010),
                );
                if shared {
                    assert!(body_selection.unwrap_err().to_string().contains("is ambiguous"));
                } else {
                    assert_eq!(body_selection.unwrap().1.matched_count, 1);
                }
                let result = apply_target_function_filter(
                    &model, &model, FunctionTarget::EntryVa(0x1028),
                );
                if shared {
                    assert!(result.unwrap_err().to_string().contains("is ambiguous"));
                } else {
                    assert_eq!(result.unwrap().1.matched_count, 1);
                }
            }
        }
    }

    #[test]
    fn unique_declaration_retains_metadata_and_selection_at_interior_entry() {
        let mut model = test_model(
            vec![lib(0, "package:app/binding.dart")],
            vec![cls(0, "Observer", Some(0))],
            vec![fun(7, named("didChangeMetrics"), Some(0), 0x1010, 0x40)],
            hardware_pool(vec![PoolEntry {
                index: 7,
                kind: PoolEntryKind::Code,
                value: None,
                target_va: Some(0x1028),
                provenance: Provenance::Exact,
                confidence: None,
            }]),
        );
        // Multiple entry kinds at one address still refer to a single declaration.
        for kind in [CodeEntryPointKind::Monomorphic, CodeEntryPointKind::Unchecked] {
            if let Some(entry) = model.codes[0].entry_points.iter_mut().find(|entry| entry.va == 0x1028) {
                entry.add_kind(kind);
            } else {
                model.codes[0].entry_points.push(CodeEntryPoint::new(0x1028, kind));
                model.codes[0].entry_points.sort_by_key(|entry| entry.va);
            }
        }

        let semantic = build_pool_semantic_hints(&model, &ProgramHints::default());
        let hint = semantic.get(&7).unwrap();
        assert_eq!(hint.selector.as_deref(), Some("didChangeMetrics"));
        assert_eq!(hint.owner_class.as_deref(), Some("Observer"));
        assert_eq!(hint.library_uri.as_deref(), Some("package:app/binding.dart"));

        let (selected, stats) = apply_target_function_filter(&model, &model, FunctionTarget::EntryVa(0x1028)).unwrap();
        assert_eq!(stats.matched_count, 1);
        assert_eq!(selected.functions[0].id, FunctionId(7));
        assert_eq!(selected.code(selected.functions[0].code_id).unwrap().range.start_va, 0x1010);
        assert_eq!(selected.code(selected.functions[0].code_id).unwrap().range.size, 0x40);
    }

    #[test]
    fn shared_code_with_an_unrecovered_declaration_has_no_unique_owner_hint() {
        let mut unknown_declaration = fun(1, None, None, 0x1234, 16);
        unknown_declaration.0.code_id = CodeId(0);
        let mut model = test_model(
            vec![lib(0, "package:flutter/src/widgets/binding.dart")],
            vec![cls(0, "WidgetsBindingObserver", Some(0))],
            vec![
                fun(0, named("didChangeMetrics"), Some(0), 0x1234, 16),
                unknown_declaration,
            ],
            hardware_pool(vec![pool_selector(7, "didChangeMetrics", 0x1234)]),
        );
        model.codes[0].entry_points.push(CodeEntryPoint::new(0x1238, CodeEntryPointKind::Monomorphic));

        let mut hints = ProgramHints::default();
        collect_model_name_hints(&model, &mut hints);

        let semantic = build_pool_semantic_hints(&model, &hints);
        let hint = semantic.get(&7).expect("selector should retain its evidence");
        assert_eq!(hint.selector.as_deref(), Some("didChangeMetrics"));
        assert_eq!(hint.owner_class, None);
        assert_eq!(hint.library_uri, None);
    }

    /// An ordinal pool index is a position in the producer's list. Joining
    /// disassembly against it would attach unrelated strings, so the join is
    /// refused outright rather than filtered.
    #[test]
    fn ordinal_pool_indexes_produce_no_hints_at_all() {
        let model = test_model(
            vec![lib(0, "package:app/main.dart")],
            vec![cls(0, "AppRoot", Some(0))],
            vec![fun(0, named("didChangeMetrics"), Some(0), 0x1234, 4)],
            ordinal_pool(vec![pool_selector(7, "didChangeMetrics", 0x1234)]),
        );
        let hints = program_hints(vec![]);

        assert!(build_pool_semantic_hints(&model, &hints).is_empty());
        assert!(build_pool_value_hints(&model).is_empty());
        assert!(!collect_pool_metadata_stats(&model).addressable);
    }

    #[test]
    fn collects_pool_metadata_coverage_stats() {
        let model = test_model(
            vec![],
            vec![],
            vec![],
            hardware_pool(vec![
                pool_selector(1, "setState", 0x1000),
                pool_string(2, "42"),
            ]),
        );

        let stats = collect_pool_metadata_stats(&model);
        assert_eq!(stats.total_entries, 2);
        assert!(stats.addressable);
        assert_eq!(stats.with_target_va, 1);
        assert_eq!(stats.with_selector, 1);
        assert_eq!(stats.with_value, 2);
        assert_eq!(stats.heuristic, 0);
    }

    #[test]
    fn builds_pool_target_symbols_from_metadata() {
        let model = test_model(
            vec![
                lib(0, "package:flutter/src/widgets/binding.dart"),
                lib(1, "dart:typed_data"),
                lib(2, "package:spotube/services/connect.dart"),
            ],
            vec![
                cls(0, "WidgetsBindingObserver", Some(0)),
                cls(1, "Int64List", Some(1)),
                cls(2, "ConnectService", Some(2)),
            ],
            vec![
                fun(0, named("didChangeMetrics"), Some(0), 0x1234, 4),
                fun(1, named("Int64List"), Some(1), 0x2234, 4),
                fun(2, named("executeCommandAsync"), Some(2), 0x3234, 4),
            ],
            hardware_pool(vec![
                pool_selector(7, "didChangeMetrics", 0x1234),
                pool_selector(8, "Int64List", 0x2234),
                pool_selector(9, "executeCommandAsync", 0x3234),
            ]),
        );
        let hints = program_hints(vec![]);

        let semantic = build_pool_semantic_hints(&model, &hints);
        let values = build_pool_value_hints(&model);
        let map = build_pool_target_symbols(&semantic, &values);
        assert_eq!(
            map.get(&0x1234).map(String::as_str),
            Some("flutter_widgets_WidgetsBindingObserver_didChangeMetrics")
        );
        assert_eq!(
            map.get(&0x2234).map(String::as_str),
            Some("dart_typed_data_Int64List_new")
        );
        assert_eq!(
            map.get(&0x3234).map(String::as_str),
            Some("package_spotube_ConnectService_executeCommandAsync")
        );
    }

    /// A host hint fills in a selector the model never had, and only that: it
    /// cannot displace an owner or library the model did recover.
    #[test]
    fn host_hints_fill_gaps_without_overriding_model_facts() {
        let model = test_model(
            vec![lib(0, "package:flutter/src/widgets/framework.dart")],
            vec![cls(1, "State", Some(0))],
            vec![fun(11, named("setState"), Some(1), 0x4000, 4)],
            hardware_pool(vec![pool_string(21, "opaque")]),
        );
        let hints = program_hints(vec![hint(
            HintKind::ActivityHandler,
            HintOrigin::AndroidManifest,
            "onNewIntent",
            Some(0x4000),
            Some("ManifestActivity"),
            Some("apk:classes.dex"),
        )]);

        // Nothing points at 0x4000 from the pool, so the entry has no target and
        // no fallback: the hint has nothing to attach to and does not invent one.
        assert!(build_pool_semantic_hints(&model, &hints).is_empty());

        let anchored = test_model(
            vec![lib(0, "package:flutter/src/widgets/framework.dart")],
            vec![cls(1, "State", Some(0))],
            vec![fun(11, named("setState"), Some(1), 0x4000, 4)],
            hardware_pool(vec![pool_selector(21, "opaque", 0x4000)]),
        );
        let semantic = build_pool_semantic_hints(&anchored, &hints);
        let h = semantic.get(&21).expect("missing enriched semantic hint");
        assert_eq!(h.selector.as_deref(), Some("opaque"));
        // Owner and library come from the model's own function, not the hint.
        assert_eq!(h.owner_class.as_deref(), Some("State"));
        assert_eq!(
            h.library_uri.as_deref(),
            Some("package:flutter/src/widgets/framework.dart")
        );
        assert_eq!(h.target_va, Some(0x4000));
    }

    #[test]
    fn target_filter_matches_function_id_without_scope_override() {
        let full_model = test_model(vec![], vec![cls(1, "AppRoot", None)], vec![fun(42, Some(Name { text: "main".to_string(), provenance: Provenance::Heuristic, confidence: None }), Some(1), 0x1000, 4)], ordinal_pool(vec![]));
        let scoped_model = full_model.clone();
        let (selected, stats) = apply_target_function_filter(
            &full_model,
            &scoped_model,
            FunctionTarget::FunctionId(42),
        )
        .expect("target filter");

        assert!(stats.enabled);
        assert!(!stats.scope_overridden);
        assert_eq!(stats.matched_count, 1);
        assert_eq!(selected.functions.len(), 1);
        assert_eq!(selected.functions[0].id, FunctionId(42));
    }

    #[test]
    fn target_filter_can_override_scope_for_entry_va() {
        let full_model = test_model(
            vec![lib(0, "package:app/main.dart"), lib(1, "dart:core")],
            vec![cls(1, "AppClass", Some(0)), cls(2, "CoreClass", Some(1))],
            vec![
                fun(1, named("main"), Some(1), 0x1000, 4),
                fun(2, named("coreFn"), Some(2), 0x2000, 4),
            ],
            ordinal_pool(Vec::new()),
        );
        let (scoped_model, _) = apply_function_scope_filter(&full_model, FunctionScope::App, &[]);
        assert_eq!(scoped_model.functions.len(), 1);

        let (selected, stats) =
            apply_target_function_filter(&full_model, &scoped_model, FunctionTarget::EntryVa(0x2000))
                .expect("target filter");

        assert!(stats.enabled);
        assert!(stats.scope_overridden);
        assert_eq!(stats.matched_count, 1);
        assert_eq!(selected.functions.len(), 1);
        assert_eq!(selected.code(selected.functions[0].code_id).unwrap().range.start_va, 0x2000);
    }

    #[test]
    fn target_filter_matches_callable_entry_distinct_from_code_start() {
        let mut function = fun(7, named("monomorphic"), Some(1), 0x1010, 0x40);
        // The callable entry is inside the full code body, after its prologue.
        // This is the shape emitted by Dart AOT for a monomorphic call target.
        function.1.range.start_va = 0x1010;
        let mut full_model = test_model(
            vec![lib(0, "package:app/main.dart")],
            vec![cls(1, "AppClass", Some(0))],
            vec![function],
            ordinal_pool(Vec::new()),
        );
        full_model.codes[0].entry_points[0].va = 0x1018;

        let (selected, stats) = apply_target_function_filter(
            &full_model,
            &full_model,
            FunctionTarget::EntryVa(0x1018),
        )
        .expect("entry target filter");

        assert_eq!(stats.matched_count, 1);
        assert_eq!(selected.functions[0].id, FunctionId(7));
    }

    #[test]
    fn target_filter_rejects_ambiguous_any_selector() {
        let full_model = test_model(vec![], vec![cls(1, "AppRoot", None)], vec![fun(42, Some(Name { text: "fnA".to_string(), provenance: Provenance::Heuristic, confidence: None }), Some(1), 0x1000, 4), fun(7, Some(Name { text: "fnB".to_string(), provenance: Provenance::Heuristic, confidence: None }), Some(1), 42, 4)], ordinal_pool(vec![]));
        let scoped_model = full_model.clone();

        let err = apply_target_function_filter(&full_model, &scoped_model, FunctionTarget::Any(42))
            .expect_err("ambiguous");
        assert!(err.to_string().contains("ambiguous"));
    }

    fn pool_field(index: u64, value: &str) -> PoolEntry {
        PoolEntry {
            index,
            kind: PoolEntryKind::Field,
            value: Some(value.to_string()),
            target_va: None,
            provenance: Provenance::Exact,
            confidence: None,
        }
    }

    #[test]
    fn a_field_pool_entry_is_not_a_string_value_hint_but_keeps_its_field_name() {
        let model = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(vec![
                pool_string(1, "hello"),
                pool_selector(2, "build", 0x1000),
                pool_field(3, "LocaleSettings.instance"),
                pool_field(4, "AnimationController._value@287066280"),
                pool_field(5, "httpProvider"),
            ]),
        );
        let values = build_pool_value_hints(&model);
        let mut keys: Vec<_> = values.keys().copied().collect();
        keys.sort();
        assert_eq!(keys, vec![1, 2], "only String and Selector are string-like");
        let semantic = build_pool_semantic_hints(&model, &program_hints(vec![]));
        assert_eq!(
            semantic.get(&3).and_then(|h| h.field.as_deref()),
            Some("LocaleSettings.instance")
        );
        assert_eq!(
            semantic.get(&5).and_then(|h| h.field.as_deref()),
            Some("httpProvider")
        );
        // A field never becomes a selector, an owner or a target.
        let hint = semantic.get(&4).expect("field hint");
        assert!(hint.selector.is_none() && hint.owner_class.is_none() && hint.target_va.is_none());
        assert!(semantic.get(&1).is_none_or(|h| h.field.is_none()));
        // With semantic hints off, the field names still travel alone.
        let alone = build_pool_non_string_hints(&model);
        assert_eq!(alone.len(), 3);
        assert!(alone
            .values()
            .all(|h| h.field.is_some() && h.selector.is_none()));
    }

    #[test]
    fn string_pool_values_are_kept_verbatim_and_selectors_are_trimmed() {
        let strings = ["SHA-256", "\"quoted\"", "", " ", " - "];
        let mut entries: Vec<_> = strings
            .iter()
            .enumerate()
            .map(|(i, text)| pool_string(i as u64, text))
            .collect();
        entries.push(pool_selector(10, "  build  ", 0x1000));
        entries.push(pool_selector(11, "", 0x2000));
        let model = test_model(Vec::new(), Vec::new(), Vec::new(), hardware_pool(entries));
        let values = build_pool_value_hints(&model);
        for (i, text) in strings.iter().enumerate() {
            assert_eq!(values.get(&(i as u64)).map(String::as_str), Some(*text));
        }
        assert_eq!(values.get(&10).map(String::as_str), Some("build"));
        assert!(!values.contains_key(&11), "an empty selector is dropped");
        assert_eq!(values.len(), 6);
    }

    #[test]
    fn script_pool_comments_label_a_field_as_a_field() {
        let disasm = vec![FunctionDisassembly {
            function_id: 1,
            function_name: None,
            owner_class: None,
            entry_va: 0x1000,
            size: 8,
            instructions: vec![
                AsmInstruction {
                    va: 0x1000,
                    word: 0,
                    mnemonic: "ldr".to_string(),
                    op_str: "x1, [x27, #24]".to_string(),
                    annotation: "pool[3]".to_string(),
                },
                AsmInstruction {
                    va: 0x1004,
                    word: 0,
                    mnemonic: "ldr".to_string(),
                    op_str: "x1, [x27, #32]".to_string(),
                    annotation: "pool[1]".to_string(),
                },
            ],
        }];
        let model = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(vec![pool_string(1, "hello"), pool_field(3, "httpProvider")]),
        );
        let comments = collect_ghidra_pool_comments(
            &disasm,
            &build_pool_value_hints(&model),
            &build_pool_semantic_hints(&model, &program_hints(vec![])),
        );
        assert_eq!(
            comments,
            vec![
                (0x1000, "pool[3] (field: httpProvider)".to_string()),
                (0x1004, "pool[1] = \"hello\"".to_string()),
            ]
        );
    }

    fn pool_immediate(index: u64, value: &str) -> PoolEntry {
        PoolEntry {
            index,
            kind: PoolEntryKind::Immediate,
            value: Some(value.to_string()),
            target_va: None,
            provenance: Provenance::Exact,
            confidence: None,
        }
    }

    #[test]
    fn an_immediate_pool_entry_is_annotated_and_never_a_string_value_hint() {
        let model = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(vec![
                pool_string(1, "hello"),
                pool_immediate(2, "1779033703"),
                pool_immediate(3, "not a number"),
                pool_immediate(4, " 42 "),
            ]),
        );
        let values = build_pool_value_hints(&model);
        let mut keys: Vec<_> = values.keys().copied().collect();
        keys.sort();
        assert_eq!(keys, vec![1], "an integer is not string-like");
        let semantic = build_pool_semantic_hints(&model, &program_hints(vec![]));
        let imm = |hints: &HashMap<u64, PoolSemanticHint>, i: u64| {
            hints.get(&i).and_then(|h| h.immediate.clone())
        };
        assert_eq!(imm(&semantic, 2).as_deref(), Some("1779033703 (0x6a09e667)"));
        assert_eq!(imm(&semantic, 4).as_deref(), Some("42"));
        assert!(!semantic.contains_key(&3), "a non-numeric value says nothing");
        assert!(semantic.get(&1).is_none_or(|h| h.immediate.is_none()));
        // An immediate is never a selector, an owner, a field or a target.
        let hint = semantic.get(&2).expect("immediate hint");
        assert!(
            hint.selector.is_none()
                && hint.owner_class.is_none()
                && hint.target_va.is_none()
                && hint.field.is_none()
        );
        // With semantic hints off, the integers still travel alone.
        let alone = build_pool_non_string_hints(&model);
        assert_eq!(imm(&alone, 2).as_deref(), Some("1779033703 (0x6a09e667)"));
        assert_eq!(imm(&alone, 4).as_deref(), Some("42"));
        assert!(!alone.contains_key(&3) && !alone.contains_key(&1));
    }

    #[test]
    fn an_immediate_is_formatted_in_decimal_and_64_bit_hex() {
        for (value, expected) in [
            ("0", "0"),
            ("42", "42"),
            ("65535", "65535"),
            ("65536", "65536 (0x10000)"),
            ("1779033703", "1779033703 (0x6a09e667)"),
            ("-1", "-1 (0xffffffffffffffff)"),
            (
                "4607182418800017408",
                "4607182418800017408 (0x3ff0000000000000)",
            ),
            (
                "-9223372036854775808",
                "-9223372036854775808 (0x8000000000000000)",
            ),
            (
                "18446744073709551615",
                "18446744073709551615 (0xffffffffffffffff)",
            ),
        ] {
            let model = test_model(
                Vec::new(),
                Vec::new(),
                Vec::new(),
                hardware_pool(vec![pool_immediate(9, value)]),
            );
            let hints = build_pool_non_string_hints(&model);
            assert_eq!(
                hints.get(&9).and_then(|h| h.immediate.as_deref()),
                Some(expected),
                "{value}"
            );
        }
        let beyond = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(vec![pool_immediate(9, "18446744073709551616")]),
        );
        assert!(build_pool_non_string_hints(&beyond).is_empty());
    }

    #[test]
    fn script_pool_comments_label_an_immediate_as_an_integer() {
        let disasm = vec![FunctionDisassembly {
            function_id: 1,
            function_name: None,
            owner_class: None,
            entry_va: 0x1000,
            size: 4,
            instructions: vec![AsmInstruction {
                va: 0x1000,
                word: 0,
                mnemonic: "ldr".to_string(),
                op_str: "x1, [x27, #24]".to_string(),
                annotation: "pool[3]".to_string(),
            }],
        }];
        let model = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(vec![pool_immediate(3, "1779033703")]),
        );
        let comments = collect_ghidra_pool_comments(
            &disasm,
            &build_pool_value_hints(&model),
            &build_pool_semantic_hints(&model, &program_hints(vec![])),
        );
        assert_eq!(
            comments,
            vec![(0x1000, "pool[3] (imm: 1779033703 (0x6a09e667))".to_string())]
        );
    }

    #[test]
    fn a_pool_comment_reads_the_bits_a_d_register_loads_as_a_double() {
        let bits = 2.5f64.to_bits().to_string();
        let model = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(vec![pool_immediate(3, &bits)]),
        );
        let semantic = build_pool_semantic_hints(&model, &program_hints(vec![]));
        for (dst, expected) in [
            ("d0", "pool[3] (double: 2.5)"),
            ("x0", "pool[3] (imm: 4612811918334230528 (0x4004000000000000))"),
        ] {
            let ins = AsmInstruction {
                va: 0x1000,
                word: 0,
                mnemonic: "ldr".to_string(),
                op_str: format!("{dst}, [x27, #24]"),
                annotation: "pool[3]".to_string(),
            };
            assert_eq!(
                pool_load_comment(&ins, &HashMap::new(), &semantic).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn a_pool_comment_keeps_a_field_name_on_one_line_and_out_of_the_terminal() {
        let long = "f".repeat(200);
        let model = test_model(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            hardware_pool(vec![
                pool_field(1, "a\u{2028}b"),
                pool_field(2, "a\u{1b}[2Jb"),
                pool_field(3, "a\nb"),
                pool_field(4, "AnimationController._value"),
                pool_field(5, &long),
            ]),
        );
        let semantic = build_pool_semantic_hints(&model, &program_hints(vec![]));
        for (index, name) in [
            (1, "a\\u{2028}b"),
            (2, "a\\u{1b}[2Jb"),
            (3, "a b"),
            (4, "AnimationController._value"),
            (5, &long[..160]),
        ] {
            let ins = AsmInstruction {
                va: 0x1000,
                word: 0,
                mnemonic: "ldr".to_string(),
                op_str: "x0, [x27, #24]".to_string(),
                annotation: format!("pool[{index}]"),
            };
            assert_eq!(
                pool_load_comment(&ins, &HashMap::new(), &semantic),
                Some(format!("pool[{index}] (field: {name})"))
            );
        }
    }

    #[test]
    fn a_library_top_level_class_gets_no_canonical_or_pool_target_name() {
        let model = test_model(
            vec![lib(0, "package:flutter/src/widgets/framework.dart")],
            vec![cls(0, "::", Some(0))],
            vec![fun(1, named("runApp"), Some(0), 0x1000, 4)],
            hardware_pool(vec![pool_selector(7, "runApp", 0x1000)]),
        );
        let f = &model.functions[0];
        assert_eq!(canonical_standard_model_name(&model, f), None);
        let semantic = build_pool_semantic_hints(&model, &program_hints(vec![]));
        assert_eq!(
            semantic.get(&7).and_then(|h| h.owner_class.as_deref()),
            Some("::")
        );
        let values = build_pool_value_hints(&model);
        assert!(build_pool_target_symbols(&semantic, &values).is_empty());
    }

    /// Both functions belong to `Page`; only the one the snapshot names is its member.
    #[test]
    fn a_composed_name_is_declared_without_its_class() {
        let composed = Name {
            text: "allocate_Page".to_string(),
            provenance: Provenance::Derived,
            confidence: None,
        };
        let model = test_model(
            vec![lib(0, "package:app/page.dart")],
            vec![cls(0, "Page", Some(0))],
            vec![
                fun(1, named("build"), Some(0), 0x1000, 4),
                fun(2, Some(composed), Some(0), 0x2000, 4),
            ],
            ordinal_pool(vec![]),
        );
        let pseudo = model
            .functions
            .iter()
            .map(|f| {
                let ir = FunctionIr {
                    function_id: u64::from(f.id.0),
                    name: f.name_text().unwrap().to_string(),
                    entry_va: 0x1000,
                    blocks: vec![],
                };
                flutterdec_decompiler::emit_pseudocode(&ir, &HashMap::new())
            })
            .collect::<Vec<_>>();
        let functions =
            build_layout_functions(&model, &pseudo, &[], &program_hints(vec![]), Some("app"));
        let plan = plan_layout(&functions, Some("app"), "flag");
        let mut used = HashSet::new();
        let declared = plan
            .entries
            .iter()
            .map(|entry| (entry.path.as_str(), composed_declaration_name(entry, &mut used)))
            .collect::<Vec<_>>();
        assert_eq!(
            declared,
            [
                ("lib/page/Page.build.dart", "Page_build".to_string()),
                ("lib/page/allocate_Page.dart", "allocate_Page".to_string()),
            ]
        );
        assert!(plan.entries.iter().all(|e| e.class.as_deref() == Some("Page")));
    }

    #[test]
    fn filtered_shared_declarations_cannot_gain_unique_symbols() {
        let mut full = test_model(
            vec![],
            vec![],
            vec![fun(7, named("first"), None, 0x1010, 0x40)],
            ordinal_pool(vec![]),
        );
        full.codes[0].entry_points = vec![CodeEntryPoint::new(0x1028, CodeEntryPointKind::Entry)];
        let mut alias = full.functions[0].clone();
        alias.id = FunctionId(8);
        alias.name = named("second");
        full.functions.push(alias);
        for reverse in [false, true] {
            if reverse {
                full.functions.reverse();
            }
            for scoped in [false, true] {
                let mut scope = full.clone();
                if scoped {
                    scope.functions.retain(|f| f.id == FunctionId(7));
                }
                let (selected, _) =
                    apply_target_function_filter(&full, &scope, FunctionTarget::FunctionId(7)).unwrap();
                let disasm = vec![FunctionDisassembly {
                    function_id: 7,
                    function_name: Some("first".into()),
                    owner_class: None,
                    entry_va: 0x1010,
                    size: 0x40,
                    instructions: vec![],
                }];
                let mut names = HashMap::new();
                let mut qualities = HashMap::new();
                merge_model_function_symbols(
                    &full,
                    &selected,
                    &disasm,
                    false,
                    &mut names,
                    &mut qualities,
                );
                for va in [0x1010, 0x1028] {
                    assert!(
                        !names.contains_key(&va),
                        "scope={scoped}, reverse={reverse}"
                    );
                    assert_eq!(
                        qualities.get(&va),
                        if va == 0x1010 {
                            Some(&SymbolNameQuality::Placeholder)
                        } else {
                            None
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn body_symbols_preserve_names_and_quality_without_becoming_callable() {
        for canonical in [false, true] {
            let mut model = test_model(
                vec![lib(0, "dart:core")],
                vec![cls(0, "Object", Some(0))],
                vec![fun(7, named("print"), Some(0), 0x1010, 0x40)],
                ordinal_pool(vec![]),
            );
            model.codes[0].entry_points = vec![CodeEntryPoint::new(0x1028, CodeEntryPointKind::Entry)];
            let disasm = vec![FunctionDisassembly {
                function_id: 7,
                function_name: Some("print".into()),
                owner_class: Some("Object".into()),
                entry_va: 0x1010,
                size: 0x40,
                instructions: vec![],
            }];
            let mut names = HashMap::new();
            let mut qualities = HashMap::new();
            let count = merge_model_function_symbols(
                &model,
                &model,
                &disasm,
                canonical,
                &mut names,
                &mut qualities,
            );
            assert_eq!(count, usize::from(canonical));
            assert_eq!(
                names[&0x1010],
                if canonical {
                    "dart_core_print"
                } else {
                    "print"
                }
            );
            assert_eq!(
                qualities[&0x1010],
                if canonical {
                    SymbolNameQuality::Heuristic
                } else {
                    SymbolNameQuality::Exact
                }
            );
            let body_selection =
                apply_target_function_filter(&model, &model, FunctionTarget::EntryVa(0x1010));
            assert_eq!(body_selection.unwrap().1.matched_count, 1);
            assert_eq!(names[&0x1028], names[&0x1010]);
            assert_eq!(qualities[&0x1028], qualities[&0x1010]);
            assert!(
                apply_target_function_filter(&model, &model, FunctionTarget::EntryVa(0x1028)).is_ok()
            );
        }
    }

    #[test]
    fn ambiguous_target_preview_labels_body_addresses() {
        let mut model = test_model(vec![], vec![], vec![fun(7, named("first"), None, 0x1010, 0x40)], ordinal_pool(vec![]));
        model.codes[0].entry_points = vec![CodeEntryPoint::new(0x1028, CodeEntryPointKind::Entry)];
        let mut alias = model.functions[0].clone();
        alias.id = FunctionId(8);
        model.functions.push(alias);
        let error = apply_target_function_filter(&model, &model, FunctionTarget::Any(0x1028)).unwrap_err().to_string();
        assert!(error.contains("id=7 body_va=0x1010"));
        assert!(error.contains("id=8 body_va=0x1010"));
        assert!(error.contains("use id:<n> to select a declaration"));
        assert!(apply_target_function_filter(&model, &model, FunctionTarget::FunctionId(7)).is_ok());
    }

    #[test]
    fn ida_script_executes_aliases_and_respects_existing_function_bodies() {
        let symbols = HashMap::from([(0x0800, "same_name_1010".into()), (0x1000, "same-name".into()), (0x1010, "same_name".into()), (0x2000, "new_function".into()), (0x9000, "body_only".into())]);
        let script = build_ida_symbol_script(&symbols, &std::collections::BTreeSet::from([0x9000]), &[]).unwrap();
        let setup = r#"
import sys, types
calls, added, instructions = [], [], []
def set_name(va, name, flags):
    calls.append((va, name))
    if va in (0x1010, 0x9000):
        return False
    return va != 0x2000 or sum(addr == va for addr, _ in calls) > 1
sys.modules['ida_name'] = types.SimpleNamespace(SN_NOWARN=1, SN_NOCHECK=2, set_name=set_name)
sys.modules['ida_funcs'] = types.SimpleNamespace(get_func=lambda va: object() if va == 0x1010 else None, add_func=added.append)
sys.modules['idc'] = types.SimpleNamespace(create_insn=instructions.append, set_cmt=lambda *args: None)
"#;
        let assertions = r#"
assert calls == [(0x0800, 'same_name_1010'), (0x1000, 'same_name'), (0x1010, 'same_name_1010_2'), (0x2000, 'new_function'), (0x2000, 'new_function'), (0x9000, 'body_only')], calls
assert added == [0x2000], added
assert instructions == [0x2000], instructions
"#;
        let dir = tempdir().unwrap();
        let path = dir.path().join("ida_test.py");
        std::fs::write(&path, format!("{setup}\n{script}\n{assertions}")).unwrap();
        let result = std::process::Command::new("python3").arg(path).output().expect("python3 for generated IDA script test");
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    }

    #[test]
    fn an_unshared_sibling_entry_retains_its_symbol_in_either_order() {
        for reverse in [false, true] {
            let mut model = test_model(
                vec![],
                vec![],
                vec![
                    fun(1, named("first"), None, 0x1010, 0x40),
                    fun(2, named("second"), None, 0x1020, 0x40),
                ],
                ordinal_pool(vec![]),
            );
            model.codes[0].entry_points = vec![
                CodeEntryPoint::new(0x1028, CodeEntryPointKind::Entry),
                CodeEntryPoint::new(0x1030, CodeEntryPointKind::Unchecked),
            ];
            model.codes[1].entry_points =
                vec![CodeEntryPoint::new(0x1028, CodeEntryPointKind::Entry)];
            if reverse {
                model.functions.reverse();
            }
            let mut names = HashMap::new();
            let mut quality = HashMap::new();
            merge_model_function_symbols(&model, &model, &[], false, &mut names, &mut quality);
            assert_eq!(names[&0x1030], "first");
            assert_eq!(quality[&0x1030], SymbolNameQuality::Exact);
            for va in [0x1010, 0x1020, 0x1028] {
                assert!(!names.contains_key(&va));
            }
        }
    }

    #[test]
    fn explicit_shared_entry_requires_an_id_selector() {
        let mut model = test_model(
            vec![],
            vec![],
            vec![fun(7, named("first"), None, 0x1010, 0x40)],
            ordinal_pool(vec![]),
        );
        model.codes[0].entry_points = vec![CodeEntryPoint::new(0x1028, CodeEntryPointKind::Entry)];
        let mut alias = model.functions[0].clone();
        alias.id = FunctionId(8);
        model.functions.push(alias);
        let err = apply_target_function_filter(&model, &model, FunctionTarget::EntryVa(0x1028))
            .unwrap_err()
            .to_string();
        assert!(err.contains("target va:0x1028 is ambiguous"));
        assert!(err.contains("id=7 body_va=0x1010"));
        assert!(
            apply_target_function_filter(&model, &model, FunctionTarget::FunctionId(7)).is_ok()
        );
    }

    #[test]
    fn bootflow_coverage_normalizes_entries_without_double_counting_bodies() {
        for shared in [false, true] {
            let mut model = test_model(
                vec![],
                vec![],
                vec![fun(1, named("handler"), None, 0x6000, 0x40)],
                ordinal_pool(vec![]),
            );
            model.codes[0].entry_points = vec![CodeEntryPoint::new(0x6008, CodeEntryPointKind::Entry)];
            if shared {
                let mut alias = model.functions[0].clone();
                alias.id = FunctionId(2);
                model.functions.push(alias);
            }
            let entry = |va| BootflowDiscoveryEntry {
                kind: "pool".into(),
                provenance: "derived".into(),
                source: "adapter".into(),
                selector: "onNewIntent".into(),
                target_va: Some(va),
                owner_class: None,
                library_uri: None,
                detail: String::new(),
            };
            let discovery = BootflowDiscoverySummary {
                main: vec![],
                runapp: vec![],
                deeplink: vec![entry(0x6008), entry(0x6000), entry(0x9000)],
                activity: vec![],
                bootstrap: vec![],
            };
            let selected = [FunctionPriorityBreakdown {
                function_id: 1,
                function_name: Some("handler".into()),
                owner_class: None,
                library_uri: None,
                entry_va: 0x6000,
                total_score: 1,
                components: vec![],
            }];
            let (stats, hits) = collect_selected_bootflow_hits(&model, &selected, &discovery);
            assert_eq!(stats.deeplink.discovered, 2);
            assert_eq!(stats.deeplink.selected, 1);
            assert_eq!(stats.any.discovered, 2);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].target_va, 0x6000);
        }
    }

    #[test]
    fn body_labels_do_not_resolve_calls_but_explicit_entries_and_external_symbols_do() {
        use flutterdec_ir::{BasicBlock, FunctionIr, IROp, LlirInstr};
        let mut model = test_model(
            vec![],
            vec![],
            vec![fun(1, named("bodyLabel"), None, 0x1010, 0x40)],
            ordinal_pool(vec![]),
        );
        model.codes[0].entry_points = vec![CodeEntryPoint::new(0x1028, CodeEntryPointKind::Entry)];
        let labels = HashMap::from([
            (0x1010, "bodyLabel".into()),
            (0x1028, "callableName".into()),
            (0x9000, "externalStub".into()),
        ]);
        let (targets, _) = call_target_symbols(&model, &labels);
        assert_eq!(labels[&0x1010], "bodyLabel");
        let ir = FunctionIr {
            function_id: 2,
            name: "displayName".into(),
            entry_va: 0x2000,
            blocks: vec![BasicBlock {
                id: 0,
                start_va: 0x2000,
                instrs: vec![
                    LlirInstr {
                        va: 0x2000,
                        op: IROp::Call,
                        src: "bl #0x1010".into(),
                        target: "0x1010".into(),
                    },
                    LlirInstr {
                        va: 0x2004,
                        op: IROp::Call,
                        src: "bl #0x1028".into(),
                        target: "0x1028".into(),
                    },
                    LlirInstr {
                        va: 0x2008,
                        op: IROp::Call,
                        src: "bl #0x9000".into(),
                        target: "0x9000".into(),
                    },
                    LlirInstr {
                        va: 0x200c,
                        op: IROp::Return,
                        src: "ret".into(),
                        target: String::new(),
                    },
                ],
                preds: vec![],
                succs: vec![],
            }],
        };
        let artifacts = emit_program_with_callees(
            &[ir],
            &[],
            &targets,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
        );
        let out = &artifacts[0];
        assert!(out.source.contains("dynamic displayName("));
        assert!(!out.source.contains("bodyLabel("));
        assert!(out.source.contains("callableName("), "{}", out.source);
        assert!(out.source.contains("externalStub("));
    }

    /// A function whose name its producer composed, as the serwalker reports the
    /// allocation stub of a class.
    fn composed(id: u32, text: &str, owner: Option<u32>, start_va: u64) -> (Function, Code) {
        let name = Name {
            text: text.to_string(),
            provenance: Provenance::Derived,
            confidence: None,
        };
        fun(id, Some(name), owner, start_va, 4)
    }

    #[test]
    fn a_name_the_producer_composed_is_never_read_as_a_dart_member() {
        let model = test_model(
            vec![
                lib(0, "package:flutter/src/widgets/text.dart"),
                lib(1, "dart:core"),
                lib(2, "package:app/main.dart"),
            ],
            vec![
                cls(0, "Text", Some(0)),
                cls(1, "StateError", Some(1)),
                cls(2, "Main", Some(2)),
            ],
            vec![
                composed(1, "allocate_Text", Some(0), 0x1000),
                composed(2, "allocate_StateError", Some(1), 0x2000),
                composed(3, "allocate_Main", Some(2), 0x3000),
                // The same shapes read from the snapshot are Dart members.
                fun(4, named("build"), Some(0), 0x4000, 4),
                fun(5, named("_main"), Some(2), 0x5000, 4),
                // Every name the blutter backend recovers is heuristic.
                fun(6, Some(Name { provenance: Provenance::Heuristic, ..Name::exact("main") }), None, 0x6000, 4),
            ],
            hardware_pool(vec![PoolEntry {
                index: 9,
                kind: PoolEntryKind::Code,
                value: None,
                target_va: Some(0x1000),
                provenance: Provenance::Exact,
                confidence: None,
            }]),
        );

        // Not `flutter_widgets_Text_allocate_Text` and not `dart_core_allocate_StateError`.
        for stub in &model.functions[..3] {
            assert_eq!(canonical_standard_model_name(&model, stub), None);
        }
        assert_eq!(
            canonical_standard_model_name(&model, &model.functions[3]).as_deref(),
            Some("flutter_widgets_Text_build")
        );
        let table = build_model_symbol_table(&model, &model, true);
        assert_eq!(table.names.get(&0x1000).map(String::as_str), Some("allocate_Text"));
        assert_eq!(
            table.names.get(&0x2000).map(String::as_str),
            Some("allocate_StateError")
        );
        let (calls, _) = call_target_symbols(&model, &table.names);
        assert_eq!(calls.get(&0x1000).map(String::as_str), Some("allocate_Text"));

        // `allocate_Main` ends in `_main`, which is the shape of an entry point.
        let mut hints = ProgramHints::new();
        collect_model_name_hints(&model, &mut hints);
        collect_manifest_bootflow_hints(&model, &manifest_signals(), &mut hints);
        collect_apk_startup_bootflow_hints(&model, &startup_evidence(), &mut hints);
        assert!(hints.iter().all(|h| h.target_va != Some(0x3000)));
        assert!(hints.iter().any(|h| h.target_va == Some(0x5000)));
        assert!(hints.iter().any(|h| h.target_va == Some(0x6000)));

        // A pool entry that points at the stub says nothing about `Text`.
        let semantic = build_pool_semantic_hints(&model, &hints);
        let stub_hint = semantic.get(&9).expect("the code entry keeps its target");
        assert_eq!(stub_hint.target_va, Some(0x1000));
        assert_eq!(stub_hint.selector, None);
        assert_eq!(stub_hint.owner_class, None);
        assert_eq!(stub_hint.library_uri, None);
    }
