//! What `info`, `decompile` and `diff` tell an operator, per scenario.
//!
//! Every case runs the packaged binary against a real snapshot fixture and a
//! real fixture producer, and reads the artifacts the command wrote. The
//! scenarios are the ones an operator actually hits: an exact match that runs,
//! an unknown snapshot that nothing is authorized to parse, an adapter that
//! answers about the wrong snapshot, one that never finishes, one that writes a
//! corrupt model, and a two-sided diff whose sides were not produced the same
//! way.
//!
//! The rig's producers all append to a spawn log, so "no adapter executed" is
//! backed by a count rather than by the absence of an assertion. Each
//! zero-spawn case has a sibling that shows the same rig producing spawns.

mod support;

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use support::*;

/// A snapshot whose header parses and whose hash no record covers.
const UNKNOWN_HASH: &str = "ace654289f5abc240509fc941453ebc5";

fn write_libapp(prefix: &Prefix, name: &str, hash: &str) -> String {
    let path = prefix.root().join(name);
    fs::write(&path, synthetic_libapp(hash, FEATURES)).expect("write libapp");
    path.to_str().expect("path").to_string()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).expect("read artifact")).expect("artifact JSON")
}

/// `decompile` with the gates relaxed, so the assertion is about what was
/// reported rather than about whether a heuristic model clears a quality bar.
fn decompile_args<'a>(input: &'a str, out: &'a str) -> Vec<&'a str> {
    vec![
        "decompile",
        input,
        "-o",
        out,
        "--function-scope",
        "all",
        "--min-disassembly-ratio",
        "0.0",
        "--max-placeholder-ifs",
        "999999",
        "--max-unresolved-cf",
        "999999",
        "--max-indirect-call-ratio",
        "1.0",
    ]
}

fn out_dir(prefix: &Prefix, name: &str) -> PathBuf {
    prefix.root().join(name)
}

fn count_dart_files(root: &Path) -> usize {
    let mut count = 0;
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            count += count_dart_files(&path);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("dart") {
            count += 1;
        }
    }
    count
}

/// Every domain a snapshot parser would supply, and none of which instruction
/// bytes can.
const SEMANTIC_DOMAINS: &[&str] = &[
    "libraries",
    "classes",
    "class_relationships",
    "function_names",
    "object_pool",
    "pool_index_space",
];

fn assert_core_recovery_is_honest(provider: &Value, capabilities: &Value, source: &str) {
    assert_eq!(
        provider["adapter_executed"],
        Value::Bool(false),
        "{source} claims an adapter ran"
    );
    assert_eq!(
        provider["resolved_backend"],
        Value::String("internal".to_string()),
        "{source} named a backend core cannot be"
    );
    assert_eq!(
        provider["adapter_exec_path"],
        Value::Null,
        "{source} names an executable for a run that had none"
    );
    assert_eq!(
        provider["containment"],
        Value::Null,
        "{source} reports containment for a child that never existed"
    );
    assert_eq!(
        provider["compatibility_record_sha256"],
        Value::Null,
        "{source} bound a core-recovered model to a compatibility record"
    );
    assert!(
        provider["core_fallback_effect"]
            .as_str()
            .is_some_and(|effect| effect.contains("no function names")
                && effect.contains("no authoritative ObjectPool index space")),
        "{source} does not say what the fallback costs: {provider}"
    );
    for domain in SEMANTIC_DOMAINS {
        assert_eq!(
            capabilities[*domain],
            Value::String("unavailable".to_string()),
            "{source} claims {domain} without a snapshot parser"
        );
    }
}

/// The honest-fallback case, end to end: an unknown snapshot still produces
/// useful code and refuses to produce meaning.
#[test]
fn an_unknown_snapshot_is_recovered_by_core_with_no_adapter_execution() {
    let prefix = Prefix::answering();
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let info = prefix.run(&["info", &input, "--json"]);
    assert_eq!(code(&info), 0, "{}", stderr(&info));
    let report = json(&info);
    assert_eq!(
        report["provider"]["core_fallback_reason"],
        text("no_compatibility_record")
    );
    assert_eq!(report["registry_record_present"], Value::Bool(false));
    assert_eq!(report["adapter_installed"], Value::Bool(false));
    assert_core_recovery_is_honest(
        &report["provider"],
        &report["provider"]["capabilities"],
        "flutterdec info",
    );
    assert_eq!(report["schema_version"], Value::from(1));

    let decompile = prefix.run(&decompile_args(&input, &out_arg));
    assert_eq!(code(&decompile), 0, "{}", stderr(&decompile));
    let summary = read_json(&out.join("report.json"));
    assert_eq!(summary["schema_version"], Value::from(1));
    let provider = &summary["adapter_selection"]["provider"];
    assert_eq!(
        provider["core_fallback_reason"],
        text("no_compatibility_record")
    );
    assert_core_recovery_is_honest(provider, &summary["model"]["capabilities"], "report.json");

    // Useful code output: candidates recovered, disassembled, and emitted.
    assert!(
        summary["counts"]["functions"].as_u64().unwrap_or(0) > 0,
        "core recovered no function candidates: {summary}"
    );
    assert!(
        summary["counts"]["disassembled_functions"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "no candidate reached the disassembler: {summary}"
    );
    let source_files = count_dart_files(&out);
    assert!(source_files > 0, "no source files were written");
    let index = read_json(&out.join("index.json"));
    assert_eq!(
        index["counts"]["source_files"].as_u64().unwrap_or(0),
        source_files as u64
    );
    for entry in index["entries"].as_array().expect("index entries") {
        let path = entry["path"].as_str().expect("entry path");
        assert!(
            out.join(path).is_file(),
            "index entry does not exist: {path}"
        );
    }

    // And no semantic record was fabricated to get there.
    assert_eq!(summary["counts"]["libraries"], Value::from(0));
    assert_eq!(summary["counts"]["classes"], Value::from(0));
    assert_eq!(summary["counts"]["object_pool"], Value::from(0));
    assert_eq!(
        summary["model"]["function_name_provenance"]["named"],
        Value::from(0),
        "core recovery named a function"
    );

    // One diagnostic per domain that stayed unavailable, plus the one that says
    // the code candidates are a scan.
    assert!(
        summary["model"]["diagnostics"].as_u64().unwrap_or(0) > SEMANTIC_DOMAINS.len() as u64,
        "the fallback left domains unavailable without saying why: {summary}"
    );
    // The quality artifact describes the same recovery, and no emitted name
    // claims to come from the snapshot.
    let quality = read_json(&out.join("quality.json"));
    assert_eq!(quality["schema_version"], Value::from(1));
    assert_eq!(
        quality["function_count"], summary["counts"]["functions"],
        "quality.json and report.json disagree about what was recovered"
    );
    assert!(quality["disassembled_function_count"].as_u64().unwrap_or(0) > 0);
    assert_eq!(
        summary["name_resolution"]["final_quality"]["exact"],
        Value::from(0),
        "core recovery produced an exact symbol name"
    );

    assert_eq!(
        prefix.spawns(),
        0,
        "an unknown snapshot executed an adapter {} times",
        prefix.spawns()
    );
    assert!(!prefix.marker.exists());

    // Deterministic: the same input through the same command twice reports the
    // same reason, the same counts and the same provider block.
    let second = out_dir(&prefix, "out-again");
    let second_arg = second.to_str().expect("path").to_string();
    let repeat = prefix.run(&decompile_args(&input, &second_arg));
    assert_eq!(code(&repeat), 0, "{}", stderr(&repeat));
    let repeated = read_json(&second.join("report.json"));
    assert_eq!(
        comparable_across_runs(&repeated["adapter_selection"]["provider"]),
        comparable_across_runs(&summary["adapter_selection"]["provider"]),
        "two identical runs described the provider differently"
    );
    assert_eq!(repeated["counts"], summary["counts"]);
    assert_eq!(prefix.spawns(), 0);
}

/// A gate that trips after the run finished is a measurement, not a crash: the
/// artifacts stay, and the failure carries a token a script can match on instead
/// of `unclassified`.
#[test]
fn a_failed_quality_gate_reports_its_own_error_category() {
    let prefix = Prefix::answering();
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "gated");
    let out_arg = out.to_str().expect("path").to_string();

    // No ratio can reach the threshold, so the condition under test is a gate
    // failure whatever the internal recovery happens to emit.
    let decompile = prefix.run(&[
        "decompile",
        &input,
        "-o",
        &out_arg,
        "--function-scope",
        "all",
        "--min-disassembly-ratio",
        "2.0",
        "--json",
    ]);

    assert_eq!(code(&decompile), 3, "{}", stderr(&decompile));
    assert_eq!(
        json(&decompile),
        read_json(&out.join("quality.json")),
        "a gate failure kept its measurements off stdout"
    );
    assert_eq!(
        category(&decompile),
        "quality_gate_failed",
        "{}",
        stderr(&decompile)
    );
    let failure = stderr(&decompile);
    assert!(
        failure.contains("quality gate failed after artifact generation"),
        "the message lost its summary: {failure}"
    );
    assert!(
        failure.contains("reasons: disassembly ratio below threshold"),
        "the failure does not name the gate: {failure}"
    );
    assert!(
        out.join("quality.json").is_file() && out.join("report.json").is_file(),
        "a gate failure discarded the artifacts it measured"
    );
}

/// The control for the case above: the same prefix, the same producer, a hash
/// the registry does cover. Without this, zero spawns could mean the fixture
/// producer never works.
#[test]
fn an_exact_snapshot_runs_the_authorized_adapter_and_reports_the_binding() {
    let prefix = Prefix::answering();
    let install = prefix.install();
    assert_eq!(code(&install), 0, "{}", stderr(&install));
    let input = write_libapp(&prefix, "exact.so", HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let info = prefix.run(&["info", &input, "--json"]);
    assert_eq!(code(&info), 0, "{}", stderr(&info));
    let provider = json(&info)["provider"].clone();
    assert_eq!(provider["adapter_executed"], Value::Bool(true));
    assert_eq!(provider["core_fallback_reason"], Value::Null);
    assert_eq!(provider["resolved_backend"], text("blutter"));
    assert_eq!(provider["requested_backend"], text("auto"));
    assert_eq!(provider["backend_mismatch"], Value::Bool(false));
    assert_eq!(provider["registry_record_present"], Value::Bool(true));
    assert_eq!(provider["parser_family_id"], text("fixture-family"));
    assert_eq!(provider["profile_id"], text("fixture-profile"));
    assert_eq!(provider["artifact_id"], text("fixture-artifact"));
    assert_eq!(provider["producer_trust"], text("registered"));
    assert_eq!(provider["target_arch"], text("arm64"));
    assert_eq!(provider["host_os"], text(std::env::consts::OS));
    assert_eq!(provider["host_arch"], text(std::env::consts::ARCH));
    assert_eq!(
        provider["snapshot_identity_is_exact"],
        Value::Bool(true),
        "an exact identity was not reported as header-derived"
    );

    // The digests are the ones the install reported, not restatements.
    let installed = json(&install);
    assert_eq!(
        provider["compatibility_record_sha256"],
        installed["record"]["compatibility_record_sha256"]
    );
    assert_eq!(provider["artifact_sha256"], installed["record"]["sha256"]);
    assert_eq!(
        provider["producer_artifact_sha256"], installed["record"]["sha256"],
        "the producer digest is not the digest of the bytes that ran"
    );
    assert_eq!(
        provider["adapter_exec_path"].as_str().map(PathBuf::from),
        Some(prefix.artifact())
    );

    let decompile = prefix.run(&decompile_args(&input, &out_arg));
    assert_eq!(code(&decompile), 0, "{}", stderr(&decompile));
    let summary = read_json(&out.join("report.json"));
    assert_eq!(
        comparable_across_runs(&summary["adapter_selection"]["provider"]),
        comparable_across_runs(&provider),
        "info and report.json describe the same run differently"
    );
    assert_eq!(
        summary["compatibility"]["core_fallback_reason"],
        Value::Null
    );

    assert_eq!(
        prefix.spawns(),
        2,
        "the two commands did not each run the adapter exactly once"
    );
}

/// A pinned external backend is refused by name rather than answered with
/// prologue scanning, and refused before anything is executed.
#[test]
fn a_pinned_external_backend_is_refused_instead_of_substituted() {
    let prefix = Prefix::answering();
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let mut args = decompile_args(&input, &out_arg);
    args.extend(["--adapter-backend", "r2flutter"]);
    let refused = prefix.run(&args);
    assert_ne!(code(&refused), 0, "a pinned backend was silently answered");
    let message = stderr(&refused);
    assert!(
        message.contains("--adapter-backend r2flutter")
            && message.contains("no_compatibility_record"),
        "the refusal does not name the deterministic reason: {message}"
    );
    assert!(
        !out.join("report.json").exists(),
        "a refused run still wrote a report"
    );
    assert_eq!(prefix.spawns(), 0);
}

/// Explicit internal mode only recovers machine code, even if a parser is installed.
#[test]
fn explicit_internal_mode_bypasses_an_adapter_that_would_have_run() {
    let prefix = Prefix::new();
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "exact.so", HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let mut args = decompile_args(&input, &out_arg);
    args.extend(["--adapter-backend", "internal"]);
    let decompile = prefix.run(&args);
    assert_eq!(code(&decompile), 0, "{}", stderr(&decompile));
    let summary = read_json(&out.join("report.json"));
    let provider = &summary["adapter_selection"]["provider"];
    assert_eq!(provider["core_fallback_reason"], text("internal_requested"));
    assert_eq!(provider["builtin_parser"], Value::Null);
    assert_core_recovery_is_honest(provider, &provider["capabilities"], "internal decompile");

    let info = prefix.run(&["info", &input, "--json", "--adapter-backend", "internal"]);
    assert_eq!(code(&info), 0, "{}", stderr(&info));
    assert_eq!(
        json(&info)["provider"]["core_fallback_reason"],
        text("internal_requested")
    );
    assert_eq!(
        prefix.spawns(),
        0,
        "an explicitly internal run executed an adapter"
    );
    assert!(!prefix.marker.exists());
}

#[test]
fn full_jit_identity_rejects_serwalker_before_lookup_but_allows_machine_code_recovery() {
    let prefix = Prefix::new();
    let mut bytes = synthetic_libapp(HASH, FEATURES);
    let header = bytes
        .windows(4)
        .position(|word| word == [0xf5, 0xf5, 0xdc, 0xdc])
        .unwrap();
    bytes[header + 12..header + 20].copy_from_slice(&2i64.to_le_bytes());
    let path = prefix.root().join("full-jit.so");
    fs::write(&path, bytes).unwrap();
    let input = path.to_str().unwrap();
    fs::write(prefix.share().join("adapters/registry.json"), b"not JSON").unwrap();

    for backend in ["internal", "auto", "serwalker"] {
        let info = prefix.run(&["info", input, "--json", "--adapter-backend", backend]);
        let out = out_dir(&prefix, backend);
        let mut args = decompile_args(input, out.to_str().unwrap());
        args.extend(["--adapter-backend", backend, "--max-functions", "1"]);
        let decompile = prefix.run(&args);
        if backend == "serwalker" {
            assert_ne!(code(&info), 0);
            assert_ne!(code(&decompile), 0);
            assert!(
                stderr(&decompile).contains("identity_rejected"),
                "{}",
                stderr(&decompile)
            );
            assert!(!stderr(&decompile).contains("registry_malformed"));
            assert!(!out.join("report.json").exists());
        } else {
            assert_eq!(code(&info), 0, "{}", stderr(&info));
            assert_eq!(code(&decompile), 0, "{}", stderr(&decompile));
            let expected = if backend == "internal" {
                "internal_requested"
            } else {
                "identity_rejected"
            };
            let provider = &json(&info)["provider"];
            assert_eq!(provider["core_fallback_reason"], text(expected));
            assert_eq!(provider["builtin_parser"], Value::Null);
            assert_core_recovery_is_honest(provider, &provider["capabilities"], backend);
            let report = read_json(&out.join("report.json"));
            assert_eq!(
                report["adapter_selection"]["provider"]["core_fallback_reason"],
                text(expected)
            );
        }
    }
    assert_eq!(prefix.spawns(), 0);
}

/// An adapter that answers about a snapshot it was not given is rejected, and
/// the rejection is not quietly turned into core recovery.
#[test]
fn an_adapter_that_reports_the_wrong_identity_fails_with_its_own_category() {
    let prefix = Prefix::with_producer(&wrong_identity_producer());
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "exact.so", HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let decompile = prefix.run(&decompile_args(&input, &out_arg));
    assert_ne!(code(&decompile), 0, "a wrong-identity model was accepted");
    let message = stderr(&decompile);
    assert!(
        message.contains("error category: adapter_model_rejected"),
        "the failure category is not the model rejection: {message}"
    );
    assert!(
        !out.join("report.json").exists(),
        "a rejected model still produced a report"
    );
    assert_eq!(prefix.spawns(), 1, "the producer did not run exactly once");

    // `info` reports the same failure rather than printing a report with the
    // model fields missing.
    let info = prefix.run(&["info", &input, "--json"]);
    assert_ne!(code(&info), 0);
    assert_eq!(
        json(&info)["adapter_error_category"],
        text("adapter_model_rejected")
    );
}

/// Two records claiming one snapshot fails both commands, before anything runs.
///
/// This is the registry refusal that must not look like the unknown-snapshot
/// case above. That one exits 0 with a heuristic model and says so; this one
/// means the operator's own registry cannot name a parser for a snapshot it may
/// well have one for, so answering it with heuristics would be a wrong answer
/// dressed up as an honest one.
///
/// The same prefix runs successfully first, so the zero exit code, the spawn and
/// the artifacts are all known to be reachable; the second half then asks for
/// exactly none of them.
#[test]
fn an_ambiguous_registry_fails_both_commands_before_any_adapter_runs() {
    let prefix = Prefix::answering();
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "exact.so", HASH);
    let control_out = out_dir(&prefix, "control");
    let control_arg = control_out.to_str().expect("path").to_string();

    // The control: this registry, this snapshot and this producer do work.
    let control = prefix.run(&decompile_args(&input, &control_arg));
    assert_eq!(code(&control), 0, "{}", stderr(&control));
    assert!(control_out.join("report.json").exists());
    assert_eq!(prefix.spawns(), 1);

    // Now the record is written twice, which is the only difference.
    let registry_path = prefix.share().join("adapters/registry.json");
    let mut registry: Value =
        serde_json::from_slice(&fs::read(&registry_path).expect("read registry"))
            .expect("registry JSON");
    let record = registry["records"][0].clone();
    registry["records"]
        .as_array_mut()
        .expect("records array")
        .push(record);
    fs::write(
        &registry_path,
        serde_json::to_vec_pretty(&registry).expect("serialize registry"),
    )
    .expect("write ambiguous registry");

    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();
    let decompile = prefix.run(&decompile_args(&input, &out_arg));
    assert_ne!(
        code(&decompile),
        0,
        "an ambiguous registry produced a decompile: {}",
        stderr(&decompile)
    );
    let message = stderr(&decompile);
    assert!(
        message.contains("error category: registry_ambiguous"),
        "the failure category is not the ambiguity: {message}"
    );
    assert!(
        !out.exists(),
        "an ambiguous registry still wrote decompile artifacts"
    );

    let info = prefix.run(&["info", &input, "--json"]);
    assert_ne!(code(&info), 0, "an ambiguous registry exited 0 from info");
    assert_eq!(
        json(&info)["adapter_error_category"],
        text("registry_ambiguous")
    );
    assert_eq!(
        json(&info)["provider"],
        Value::Null,
        "an ambiguous registry still reported a provider"
    );

    // Neither command reached a child, and neither of them fell back: the run
    // count is still the control's single spawn.
    assert_eq!(
        prefix.spawns(),
        1,
        "an ambiguous registry executed an adapter"
    );
}

/// A producer that never finishes is ended by the host deadline, and the
/// command says so rather than hanging or reporting an empty snapshot.
#[test]
fn an_adapter_that_never_finishes_times_out_with_its_own_category() {
    let prefix = Prefix::with_producer(&sleeping_producer());
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "exact.so", HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let started = std::time::Instant::now();
    let mut args = decompile_args(&input, &out_arg);
    args.extend(["--adapter-timeout", "2"]);
    let decompile = prefix.run(&args);
    let elapsed = started.elapsed();

    assert_ne!(code(&decompile), 0, "a run that never answered exited 0");
    let message = stderr(&decompile);
    assert!(
        message.contains("error category: adapter_timeout"),
        "the failure category is not the timeout: {message}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(60),
        "the deadline did not bound the run: {elapsed:?}"
    );
    assert!(
        !out.join("report.json").exists(),
        "a timed-out run still produced a report"
    );
    assert_eq!(prefix.spawns(), 1);
}

/// A model that is not JSON is a corrupt answer, not an absent one, and it gets
/// its own category rather than the generic failure.
#[test]
fn an_adapter_that_writes_a_corrupt_model_fails_with_its_own_category() {
    let prefix = Prefix::with_producer(&corrupt_model_producer());
    assert_eq!(code(&prefix.install()), 0);
    let input = write_libapp(&prefix, "exact.so", HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let decompile = prefix.run(&decompile_args(&input, &out_arg));
    assert_ne!(code(&decompile), 0, "a corrupt model was accepted");
    let message = stderr(&decompile);
    assert!(
        message.contains("error category: adapter_malformed_document"),
        "the failure category is not the malformed document: {message}"
    );
    assert!(
        !out.join("report.json").exists(),
        "a corrupt model still produced a report"
    );
    assert_eq!(prefix.spawns(), 1);
}

/// A two-sided diff reports each side separately, flags a run whose sides were
/// not produced the same way, and refuses to count address-only candidates as
/// functions that matched.
#[test]
fn a_two_sided_diff_reports_each_side_and_flags_a_mixed_run() {
    let prefix = Prefix::answering();
    assert_eq!(code(&prefix.install()), 0);
    let exact = write_libapp(&prefix, "exact.so", HASH);
    let unknown = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "diff-out");
    let out_arg = out.to_str().expect("path").to_string();

    let diff = prefix.run(&[
        "diff", "--old", &exact, "--new", &unknown, "-o", &out_arg, "--json",
    ]);
    assert_eq!(code(&diff), 0, "{}", stderr(&diff));
    let report = json(&diff);
    assert_eq!(report["schema_version"], Value::from(1));

    assert_eq!(
        report["provider_mismatch"],
        Value::Bool(true),
        "a diff between an adapter model and a core-recovered one was not flagged"
    );
    assert_eq!(
        report["old_provider"]["adapter_executed"],
        Value::Bool(true)
    );
    assert_eq!(report["old_provider"]["core_fallback_reason"], Value::Null);
    assert_eq!(
        report["new_provider"]["adapter_executed"],
        Value::Bool(false)
    );
    assert_eq!(
        report["new_provider"]["core_fallback_reason"],
        text("no_compatibility_record")
    );
    assert_eq!(
        report["old_provider"]["parser_family_id"],
        text("fixture-family")
    );
    assert_eq!(report["new_provider"]["parser_family_id"], Value::Null);

    // The core-recovered side is all address-only candidates, so none of them
    // is comparable. Counting them as one matching `::` descriptor would have
    // read as "one function, unchanged".
    assert!(
        report["new_uncomparable_function_count"]
            .as_u64()
            .unwrap_or(0)
            > 0,
        "the core-recovered side reported no uncomparable candidates: {report}"
    );
    assert_eq!(
        report["new_function_count"],
        Value::from(0),
        "an address-only candidate was counted as a comparable function"
    );

    let written = read_json(&out.join("diff_report.json"));
    assert_eq!(
        written["provider_mismatch"], report["provider_mismatch"],
        "the printed report and the written one disagree"
    );

    // Exactly one side ran an adapter.
    assert_eq!(prefix.spawns(), 1);
}

/// A diff whose old side fails names the side. Both sides are selected
/// independently, so "the old one" is information the operator does not have.
#[test]
fn a_diff_that_fails_on_one_side_says_which_side() {
    let prefix = Prefix::with_producer(&corrupt_model_producer());
    assert_eq!(code(&prefix.install()), 0);
    let exact = write_libapp(&prefix, "exact.so", HASH);
    let unknown = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "diff-out");
    let out_arg = out.to_str().expect("path").to_string();

    let diff = prefix.run(&[
        "diff", "--old", &exact, "--new", &unknown, "-o", &out_arg, "--json",
    ]);
    assert_ne!(code(&diff), 0);
    let message = stderr(&diff);
    assert!(
        message.contains("old input") && message.contains("exact.so"),
        "the failure does not name the failing side: {message}"
    );
    assert!(
        message.contains("error category: adapter_malformed_document"),
        "the failing side lost its category: {message}"
    );
    assert!(!out.join("diff_report.json").exists());

    // And the mirror image: the failing input on the new side, where the old
    // side succeeds first. One spawn on each run, and the second names the
    // other side.
    let mirrored = prefix.run(&[
        "diff", "--old", &unknown, "--new", &exact, "-o", &out_arg, "--json",
    ]);
    assert_ne!(code(&mirrored), 0);
    let message = stderr(&mirrored);
    assert!(
        message.contains("new input") && message.contains("exact.so"),
        "the mirrored failure does not name the failing side: {message}"
    );
    assert_eq!(
        prefix.spawns(),
        2,
        "the unknown side spawned an adapter, or a failing side spawned twice"
    );
}

#[test]
fn decompile_prints_a_summary_unless_json_is_requested() {
    let prefix = Prefix::answering();
    let input = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let plain = prefix.run(&decompile_args(&input, &out_arg));
    assert_eq!(code(&plain), 0, "{}", stderr(&plain));
    let summary = stdout(&plain);
    assert!(summary.contains("quality gates: passed"), "{summary}");
    assert!(
        summary.contains(&format!("index: {}", out.join("index.json").display())),
        "{summary}"
    );

    let mut args = decompile_args(&input, &out_arg);
    args.push("--json");
    let machine = prefix.run(&args);
    assert_eq!(code(&machine), 0, "{}", stderr(&machine));
    assert_eq!(json(&machine), read_json(&out.join("quality.json")));
    assert_eq!(json(&machine)["mode"], text("strict"));
}

#[test]
fn a_run_that_sets_no_limit_claims_no_gate_result() {
    let prefix = Prefix::answering();
    let input = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();

    let plain = prefix.run(&[
        "decompile",
        &input,
        "-o",
        &out_arg,
        "--function-scope",
        "all",
    ]);

    assert_eq!(code(&plain), 0, "{}", stderr(&plain));
    let summary = stdout(&plain);
    assert!(summary.contains("quality gates: none set"), "{summary}");
    assert_eq!(
        read_json(&out.join("quality.json"))["mode"],
        text("report-only")
    );
}

#[test]
fn an_unreadable_input_has_its_own_category_in_text_and_json() {
    let prefix = Prefix::new();
    for name in ["absent.so", "absent.apk"] {
        let missing = prefix.root().join(name);
        let input = missing.to_str().expect("path");
        let out = out_dir(&prefix, "out");
        let out_arg = out.to_str().expect("path");
        for args in [
            vec!["info", input],
            vec!["decompile", input, "-o", out_arg],
            vec!["diff", "--old", input, "--new", input, "-o", out_arg],
            vec!["engine-fingerprint", input],
            vec![
                "map-symbols",
                "--stripped",
                input,
                "--unstripped",
                input,
                "-o",
                out_arg,
            ],
        ] {
            let plain = prefix.run(&args);
            assert_eq!(code(&plain), 1, "{args:?}: {}", stderr(&plain));
            assert_eq!(category(&plain), "input_unreadable", "{args:?}");
            assert_eq!(stdout(&plain), "", "{args:?}");

            let mut json_args = args.clone();
            json_args.push("--json");
            let machine = prefix.run(&json_args);
            assert_eq!(code(&machine), 1, "{json_args:?}");
            assert_eq!(category(&machine), "input_unreadable", "{json_args:?}");
            let failure = &json(&machine)["error"];
            assert_eq!(failure["category"], text("input_unreadable"));
            assert!(
                failure["message"]
                    .as_str()
                    .is_some_and(|message| message.contains(name)),
                "the failure does not name the input: {failure}"
            );
        }
    }
}

#[test]
fn an_input_that_cannot_be_analyzed_says_which_problem_it_has() {
    let prefix = Prefix::new();
    let libapp = synthetic_libapp(UNKNOWN_HASH, FEATURES);
    let mut x86_64 = libapp.clone();
    x86_64[18..20].copy_from_slice(&62u16.to_le_bytes());
    let mut no_snapshot = libapp;
    let symbol = b"_kDartVmSnapshotData\0";
    let at = no_snapshot
        .windows(symbol.len())
        .position(|window| window == symbol)
        .expect("symbol name");
    no_snapshot[at] = b'x';
    let mut empty_zip = b"PK\x05\x06".to_vec();
    empty_zip.resize(22, 0);

    for (name, bytes, expected) in [
        ("text.so", b"hello".to_vec(), "input_malformed"),
        ("text.apk", b"hello".to_vec(), "input_malformed"),
        ("empty.apk", empty_zip, "input_no_libapp"),
        ("x86_64.so", x86_64, "input_unsupported_arch"),
        ("libflutter.so", no_snapshot, "input_no_snapshot"),
    ] {
        let path = prefix.root().join(name);
        fs::write(&path, bytes).expect("write input");
        let output = prefix.run(&["info", path.to_str().expect("path"), "--json"]);
        assert_eq!(code(&output), 1, "{name}: {}", stderr(&output));
        assert_eq!(category(&output), expected, "{name}");
        let failure = &json(&output)["error"];
        assert_eq!(failure["category"], text(expected));
        assert!(
            failure["message"]
                .as_str()
                .is_some_and(|message| message.contains(name)),
            "the failure does not name the input: {failure}"
        );
    }

    let text_file = prefix.root().join("text.so");
    let text_file = text_file.to_str().expect("path");
    for args in [
        vec!["engine-fingerprint", text_file],
        vec![
            "map-symbols",
            "--stripped",
            text_file,
            "--unstripped",
            text_file,
            "-o",
            text_file,
        ],
    ] {
        assert_eq!(category(&prefix.run(&args)), "input_malformed", "{args:?}");
    }
}

#[test]
fn invalid_arguments_do_not_share_an_exit_status_with_any_outcome() {
    let prefix = Prefix::new();
    for args in [
        vec!["adapter", "list", "--bogus"],
        vec!["decompile", "x", "-o", "out", "--target", "bogus"],
        vec!["decompile", "x", "-o", "out", "--emit-asm-opcodes"],
    ] {
        assert_eq!(code(&prefix.run(&args)), 2, "{args:?}");
    }
}

/// A decompile output with one library file and names chosen by the case.
fn write_output(prefix: &Prefix, names: &[&str]) -> String {
    let out = out_dir(prefix, "written");
    fs::create_dir_all(out.join("lib")).expect("mkdir lib");
    let mut source = String::new();
    let mut entries = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let id = index + 1;
        source.push_str(&format!(
            "// function_id: {id} | class: Page\ndynamic body_{id}() {{}}\n"
        ));
        entries.push(serde_json::json!({
            "function_id": id,
            "path": "lib/main.dart",
            "name": name,
            "model_name": name,
            "name_provenance": "heuristic",
            "class": "Page",
            "library": "package:app/main.dart",
            "entry_va": "0x10",
            "function_provenance": "exact",
            "class_provenance": "exact",
            "library_provenance": "exact",
            "placement": "model",
            "collision": false,
            "line_start": id * 2,
            "line_end": id * 2,
        }));
    }
    fs::write(out.join("lib/main.dart"), source).expect("write source");
    let index = serde_json::json!({ "schema_version": 2, "entries": entries });
    fs::write(out.join("index.json"), index.to_string()).expect("write index");
    out.to_str().expect("path").to_string()
}

#[test]
fn a_decompiled_function_is_found_and_shown() {
    let prefix = Prefix::answering();
    let input = write_libapp(&prefix, "unknown.so", UNKNOWN_HASH);
    let out = out_dir(&prefix, "out");
    let out_arg = out.to_str().expect("path").to_string();
    let decompile = prefix.run(&decompile_args(&input, &out_arg));
    assert_eq!(code(&decompile), 0, "{}", stderr(&decompile));
    let index = read_json(&out.join("index.json"));
    let entry = &index["entries"][0];

    let functions = prefix.run(&["functions", &out_arg, "--json"]);
    assert_eq!(code(&functions), 0, "{}", stderr(&functions));
    let functions = json(&functions);
    assert_eq!(functions["schema_version"], Value::from(1));
    assert_eq!(functions["total"], index["counts"]["functions"]);
    assert_eq!(functions["matched"], functions["total"]);
    assert_eq!(&functions["functions"][0], entry);

    let target = format!("id:{}", entry["function_id"]);
    let show = prefix.run(&["show", &out_arg, &target, "--json"]);
    assert_eq!(code(&show), 0, "{}", stderr(&show));
    let show = json(&show);
    assert_eq!(show["schema_version"], Value::from(1));
    assert_eq!(&show["function"], entry);
    let file = out.join(entry["path"].as_str().expect("path"));
    let written = fs::read_to_string(file).expect("source");
    assert_eq!(show["source"], text(&written));

    let plain = prefix.run(&["show", &out_arg, &target]);
    assert!(stdout(&plain).ends_with(&written), "{}", stdout(&plain));
}

#[test]
fn a_function_listing_always_states_how_many_match() {
    let prefix = Prefix::new();
    let out = write_output(&prefix, &["send", "resend", "close"]);

    let some = prefix.run(&["functions", &out, "--name", "send", "--limit", "1"]);
    assert_eq!(code(&some), 0, "{}", stderr(&some));
    assert_eq!(
        stdout(&some),
        "2 of 3 functions match, showing 1; narrow the filters or pass --limit 2\n\
         ID    NAME  NAME FROM  CLASS  LOCATION\n\
         id:1  send  heuristic  Page   lib/main.dart:2-2\n"
    );

    let none = prefix.run(&["functions", &out, "--name", "absent"]);
    assert_eq!(code(&none), 0, "{}", stderr(&none));
    assert_eq!(stdout(&none), "0 of 3 functions match\n");
}

#[test]
fn a_recovered_name_cannot_forge_a_line_or_reach_the_terminal() {
    let prefix = Prefix::new();
    let out = write_output(&prefix, &["a\nid:9  forged\u{1b}[2J"]);

    let functions = prefix.run(&["functions", &out]);
    assert_eq!(stdout(&functions).lines().count(), 3);
    let show = prefix.run(&["show", &out, "id:1"]);
    for output in [functions, show] {
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        assert!(!stdout(&output).contains('\u{1b}'), "{}", stdout(&output));
        assert!(!stdout(&output).contains("\nid:9"), "{}", stdout(&output));
    }
}

#[test]
fn a_query_that_cannot_be_answered_says_why() {
    let prefix = Prefix::new();
    let out = write_output(&prefix, &["a", "b"]);
    let malformed = out_dir(&prefix, "malformed");
    fs::create_dir_all(&malformed).expect("mkdir");
    fs::write(malformed.join("index.json"), "{}").expect("write index");
    let malformed = malformed.to_str().expect("path");
    let newer = out_dir(&prefix, "newer");
    fs::create_dir_all(&newer).expect("mkdir");
    fs::write(
        newer.join("index.json"),
        r#"{"schema_version": 3, "entries": []}"#,
    )
    .expect("write index");
    let newer = newer.to_str().expect("path");

    for (args, expected) in [
        (vec!["show", &out, "id:9"], "function_not_found"),
        (vec!["show", &out, "0x10"], "function_ambiguous"),
        (vec!["functions", malformed], "output_index_invalid"),
        (vec!["functions", newer], "output_index_invalid"),
        (vec!["functions", "/nonexistent"], "input_unreadable"),
    ] {
        let output = prefix.run(&args);
        assert_eq!(code(&output), 1, "{args:?}: {}", stderr(&output));
        assert_eq!(category(&output), expected, "{args:?}");
    }
    let ambiguous = prefix.run(&["show", &out, "0x10"]);
    assert!(
        stderr(&ambiguous).contains("id:1 id:2"),
        "{}",
        stderr(&ambiguous)
    );
    assert_eq!(code(&prefix.run(&["show", &out, "send"])), 2);
}

#[test]
fn a_query_needs_no_packaged_data_and_survives_a_closed_pipe() {
    let prefix = Prefix::new();
    let names = vec!["a_function_with_a_long_name"; 5_000];
    let out = write_output(&prefix, &names);
    let empty = out_dir(&prefix, "empty");
    fs::create_dir_all(&empty).expect("mkdir");

    let mut child = prefix
        .cmd()
        .env("FLUTTERDEC_DATA_DIR", &empty)
        .args(["functions", &out, "--limit", "5000"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn");
    drop(child.stdout.take());
    let output = child.wait_with_output().expect("wait");

    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(stderr(&output), "");
}

/// The model has no function where the tail call goes: that code is the end of another
/// record, which only `--split-records` takes apart.
#[test]
fn a_call_into_a_split_record_passes_the_same_arguments_in_every_scope() {
    let prefix = Prefix::new();
    let code_words = [
        0xD280_0081, // mov x1, #4
        0x1400_0003, // b, to the push of x30
        0xA9BF_79FD, // stp x29, x30, [x15, #-0x10]!
        RET,
        0xF81F_8DFE, // str x30, [x15, #-8]!
        0xAA01_03E0, // mov x0, x1
        RET,
    ];
    let input = prefix.root().join("app.so");
    let libapp = synthetic_libapp_with_code(HASH, FEATURES, &code_words);
    fs::write(&input, libapp).expect("write libapp");
    let input = input.to_str().expect("path");
    for (name, scope) in [("all", &[][..]), ("caller", &["--target", "id:0"])] {
        let out = out_dir(&prefix, name);
        let mut args = decompile_args(input, out.to_str().expect("path"));
        args.extend(["--adapter-backend", "internal", "--split-records"]);
        args.extend(scope);
        let decompile = prefix.run(&args);
        assert_eq!(code(&decompile), 0, "{}", stderr(&decompile));
        let index = read_json(&out.join("index.json"));
        let path = index["entries"][0]["path"].as_str().expect("path");
        let source = fs::read_to_string(out.join(path)).expect("source");
        assert!(source.contains("(4);"), "{name}: {source}");
    }
}
