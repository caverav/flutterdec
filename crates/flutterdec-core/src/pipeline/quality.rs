/// `arg0`..`arg7` and `x0`..`x30` / `reg0`..`reg30` occurrences, counted in one
/// pass over `code`.
///
/// `count_ident_token` had to be asked 70 times per line, so every line of every
/// emitted function was scanned 70 times. A token bounded by non-identifier
/// characters on both sides can only be a whole run of identifier characters, so
/// splitting the line into those runs and classifying each gives the same counts
/// in one scan.
fn counted_identifier_refs(code: &str) -> (usize, usize) {
    // Byte-wise, and every byte of a non-ASCII character is 0x80 or above, so a
    // non-ASCII character is never an identifier byte and splits runs exactly
    // where `count_ident_token`'s per-byte test split them.
    let bytes = code.as_bytes();
    let mut arg_refs = 0usize;
    let mut register_refs = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        if !is_ident_char(bytes[index] as char) {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && is_ident_char(bytes[index] as char) {
            index += 1;
        }
        let run = &code[start..index];
        if let Some(suffix) = run.strip_prefix("arg") {
            if is_spelled_index(suffix, 7) {
                arg_refs += 1;
            }
            continue;
        }
        // `xN` is the disassembly spelling; the emitter renders an unresolved
        // register through `named_register_alias`, which yields `regN`. Counting
        // only `xN` reported zero on every real binary while thousands of `regN`
        // were being emitted.
        let register_suffix = run.strip_prefix('x').or_else(|| run.strip_prefix("reg"));
        if register_suffix.is_some_and(|suffix| is_spelled_index(suffix, 30)) {
            register_refs += 1;
        }
    }
    (arg_refs, register_refs)
}

/// Whether a spelling's suffix is exactly the decimal form of an index within `max`.
///
/// `x01` and `x1_` name nothing here, which is what comparing against the
/// rendered `x1` found: a leading zero makes the run a different identifier, not
/// a second spelling of the same one.
fn is_spelled_index(suffix: &str, max: usize) -> bool {
    !suffix.is_empty()
        && (suffix.len() == 1 || !suffix.starts_with('0'))
        && suffix.bytes().all(|byte| byte.is_ascii_digit())
        && suffix.parse::<usize>().is_ok_and(|index| index <= max)
}

/// The six counters read out of one line of emitted source, in the fixed order
/// `[block_helper_refs, raw_arg_name_refs, raw_register_name_refs,
/// placeholder_cond_markers, omitted_path_markers, loop_backedge_markers]`.
fn source_text_counters(line: &str) -> [usize; 6] {
    let (arg_refs, register_refs) = counted_identifier_refs(line);
    [
        line.matches("_block_").count(),
        arg_refs,
        register_refs,
        line.matches("/* cond */").count(),
        line.matches("omitted complex path").count(),
        line.matches("loop back-edges: ").count(),
    ]
}

fn add_counters(total: [usize; 6], more: [usize; 6]) -> [usize; 6] {
    std::array::from_fn(|index| total[index] + more[index])
}

struct TrippedGate {
    reason: &'static str,
    /// The limit that would have let this run pass, as the flag that sets it.
    measured_limit: String,
}

fn tripped_gates(report: &QualityReport, opt: &DecompileOptions) -> Vec<TrippedGate> {
    let mut tripped = Vec::new();
    if opt
        .max_placeholder_ifs
        .is_some_and(|max| report.placeholder_ifs > max)
    {
        tripped.push(TrippedGate {
            reason: "placeholder if-count exceeded threshold",
            measured_limit: format!("--max-placeholder-ifs {}", report.placeholder_ifs),
        });
    }
    if opt
        .max_unresolved_cf
        .is_some_and(|max| report.unresolved_cf > max)
    {
        tripped.push(TrippedGate {
            reason: "unresolved control-flow count exceeded threshold",
            measured_limit: format!("--max-unresolved-cf {}", report.unresolved_cf),
        });
    }
    if opt
        .max_indirect_call_ratio
        .is_some_and(|max| report.indirect_call_ratio > max)
    {
        tripped.push(TrippedGate {
            reason: "indirect call ratio exceeded threshold",
            measured_limit: format!("--max-indirect-call-ratio {}", report.indirect_call_ratio),
        });
    }
    if opt
        .min_disassembly_ratio
        .is_some_and(|min| report.disassembly_ratio < min)
    {
        tripped.push(TrippedGate {
            reason: "disassembly ratio below threshold",
            measured_limit: format!("--min-disassembly-ratio {}", report.disassembly_ratio),
        });
    }
    tripped
}

fn quality_from_artifacts(
    model: &ProgramModel,
    pseudo: &[PseudocodeArtifact],
    opt: &DecompileOptions,
    // Records decoded, before any record split. Both sides of the ratio count
    // pre-split records, so counting split pieces in the numerator would compare
    // unlike things and report a fraction above one.
    decoded_records: usize,
    // Functions handed to the decoder. Under `--max-functions` a function that
    // fails to decode is replaced by the next-ranked one, so dividing by the cap
    // would hide the failure, and dividing by the model would report the cap
    // itself as a miss.
    decode_attempted: usize,
) -> QualityReport {
    let function_count = model.functions.len();
    let disassembled_function_count = decoded_records;

    let mut total_calls = 0usize;
    let mut indirect_calls = 0usize;
    let mut placeholder_ifs = 0usize;
    let mut unresolved_cf = 0usize;
    let mut raw_register_calls = 0usize;
    let mut semantic_direct_calls = 0usize;
    let mut semantic_indirect_calls = 0usize;
    let mut dispatch_selector_calls = 0usize;
    let mut dispatch_table_calls = 0usize;
    let mut repeated_blocks = 0usize;
    let mut unlifted_instructions = 0usize;
    let mut target_va_symbol_calls = 0usize;

    for p in pseudo {
        total_calls += p.total_calls;
        indirect_calls += p.indirect_calls;
        placeholder_ifs += p.placeholder_ifs;
        unresolved_cf += p.unresolved_cf;
        raw_register_calls += p.raw_register_calls;
        semantic_direct_calls += p.semantic_direct_calls;
        semantic_indirect_calls += p.semantic_indirect_calls;
        dispatch_selector_calls += p.dispatch_selector_calls;
        dispatch_table_calls += p.dispatch_table_calls;
        repeated_blocks += p.repeated_blocks;
        unlifted_instructions += p.unlifted_instructions;
        target_va_symbol_calls += p.target_va_symbol_calls;
    }
    let text_counters = parallel_map(
        pseudo,
        default_workers(),
        || (),
        |_, p| {
            p.source
                .lines()
                .map(source_text_counters)
                .fold([0usize; 6], add_counters)
        },
    );
    let [block_helper_refs, raw_arg_name_refs, raw_register_name_refs, placeholder_cond_markers, omitted_path_markers, loop_backedge_markers] =
        text_counters.into_iter().fold([0usize; 6], add_counters);

    // Deliberately `decoded_records`, not `disasm.len()`: with a record split the
    // latter counts recovered functions the model never declared, which would push
    // this above 1.0 and turn a minimum gate into a meaningless one.
    let disassembly_ratio = if decode_attempted == 0 {
        0.0
    } else {
        disassembled_function_count as f64 / decode_attempted as f64
    };
    let indirect_call_ratio = if total_calls == 0 {
        0.0
    } else {
        indirect_calls as f64 / total_calls as f64
    };

    let mut report = QualityReport {
        schema_version: 1,
        mode: if opt.sets_a_quality_gate() {
            "strict"
        } else {
            "report-only"
        }
        .to_string(),
        passed: true,
        failures: Vec::new(),
        function_count,
        disassembled_function_count,
        disassembly_ratio,
        total_calls,
        indirect_calls,
        indirect_call_ratio,
        placeholder_ifs,
        unresolved_cf,
        raw_register_calls,
        semantic_direct_calls,
        semantic_indirect_calls,
        dispatch_selector_calls,
        dispatch_table_calls,
        repeated_blocks,
        unlifted_instructions,
        target_va_symbol_calls,
        block_helper_refs,
        raw_arg_name_refs,
        raw_register_name_refs,
        placeholder_cond_markers,
        omitted_path_markers,
        loop_backedge_markers,
    };
    report.failures = tripped_gates(&report, opt)
        .into_iter()
        .map(|gate| gate.reason.to_string())
        .collect();
    report.passed = report.failures.is_empty();
    report
}

#[cfg(test)]
mod quality_tests {
    use super::*;

    #[test]
    fn each_counter_reads_its_own_marker() {
        let line = [
            "_block_7 ".to_string(),
            "arg0 ".repeat(2),
            "x1 ".repeat(3),
            "/* cond */ ".repeat(4),
            "omitted complex path ".repeat(5),
            "loop back-edges: ".repeat(6),
        ]
        .concat();
        assert_eq!(source_text_counters(&line), [1, 2, 3, 4, 5, 6]);
    }

    /// The single-pass scan reproduces the token-by-token rule rather than
    /// replacing it: every line has to score the same both ways, or a counter
    /// that is identical to the byte would be identical to nothing in particular.
    ///
    /// The list is the shapes that discriminate - a register next to a hex
    /// literal, a field and a variable that merely end in a register name, a gap
    /// in the arg range, the top of each range, a leading zero, a spelling inside
    /// a string, non-ASCII text, an empty line.
    #[test]
    fn single_pass_counters_match_the_token_counter() {
        for line in [
            "x1 + 0x1f",
            "reg15.f8",
            "_x2",
            "x2_",
            "arg7 arg8",
            "x30 x31 reg31 reg0",
            "x01",
            r#"final s = "x3";"#,
            r#"local = "Možete" + x4;"#,
            "",
        ] {
            assert_single_pass_matches_the_token_counter(line);
        }
    }

    fn assert_single_pass_matches_the_token_counter(line: &str) {
        let expected_args = (0..=7)
            .map(|n| count_ident_token(line, &format!("arg{n}")))
            .sum::<usize>();
        let expected_registers = (0..=30)
            .map(|n| {
                count_ident_token(line, &format!("x{n}"))
                    + count_ident_token(line, &format!("reg{n}"))
            })
            .sum::<usize>();
        assert_eq!(
            counted_identifier_refs(line),
            (expected_args, expected_registers),
            "single-pass counters disagreed with the token counter on `{line}`"
        );
    }
}
