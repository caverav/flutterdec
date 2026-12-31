//! Adapter protocol v1 contract tests.
//!
//! Same rule as the model suite: everything goes through serialized bytes, so
//! what is under test is what an adapter can actually put on disk.

mod support;

use flutterdec_adapter::model::{InputRegionName, MODEL_VERSION};
use flutterdec_adapter::primitives::{RelativePath, Sha256Digest};
use flutterdec_adapter::protocol::{
    AdapterError, AdapterErrorCode, AdapterRequest, AdapterResult, AdapterStatus, BackendId,
    FallbackReason, InputHandle, ProtocolError, RequestedBackend, PROTOCOL_MAJOR,
};
use serde_json::{json, Value};
use support::{ISO_INSTR_VA, VM_INSTR_VA};

fn path(text: &str) -> RelativePath {
    RelativePath::parse(text).expect("fixture path is valid")
}

fn handle(region: InputRegionName, file: &str, size: u64, va: Option<u64>) -> InputHandle {
    InputHandle {
        region,
        path: path(file),
        size,
        sha256: Sha256Digest::of(file.as_bytes()),
        virtual_address: va,
        executable: region.is_executable(),
    }
}

fn request() -> AdapterRequest {
    AdapterRequest {
        protocol_major: PROTOCOL_MAJOR,
        model_major: MODEL_VERSION,
        compatibility: support::compatibility(),
        producer: support::producer(),
        identity: support::identity(),
        requested_backend: RequestedBackend::Auto,
        inputs: vec![
            handle(InputRegionName::VmData, "in/vm_data.bin", 64, None),
            handle(InputRegionName::IsolateData, "in/iso_data.bin", 128, None),
            handle(
                InputRegionName::VmInstructions,
                "in/vm_instr.bin",
                support::VM_INSTR_SIZE,
                Some(VM_INSTR_VA),
            ),
            handle(
                InputRegionName::IsolateInstructions,
                "in/iso_instr.bin",
                support::ISO_INSTR_SIZE,
                Some(ISO_INSTR_VA),
            ),
        ],
        output: path("out/model.json"),
    }
}

fn request_json() -> Value {
    serde_json::from_slice(&request().to_json()).expect("request serializes to json")
}

fn mutated(mut value: Value, mutate: impl FnOnce(&mut Value)) -> Vec<u8> {
    mutate(&mut value);
    serde_json::to_vec(&value).expect("mutated fixture serializes")
}

#[test]
fn a_request_round_trips_through_fresh_json() {
    let original = request();
    let parsed = AdapterRequest::from_json(&original.to_json()).expect("request is valid");
    assert_eq!(parsed, original);
    assert_eq!(parsed.to_json(), original.to_json());
    assert_eq!(
        parsed
            .input(InputRegionName::IsolateInstructions)
            .map(|i| i.virtual_address),
        Some(Some(ISO_INSTR_VA))
    );
}

#[test]
fn a_result_round_trips_in_both_its_shapes() {
    let ok = AdapterResult::ok(
        path("out/model.json"),
        BackendId::R2Flutter,
        None,
        Vec::new(),
    );
    assert_eq!(
        AdapterResult::from_json(&ok.to_json()).expect("ok result"),
        ok
    );

    let failed = AdapterResult::failed(AdapterErrorCode::ParseFailed, "isolate data truncated");
    let parsed = AdapterResult::from_json(&failed.to_json()).expect("failed result");
    assert_eq!(parsed, failed);
    assert_eq!(parsed.status, AdapterStatus::Failed);
    assert_eq!(
        parsed.error.as_ref().map(|e| e.code),
        Some(AdapterErrorCode::ParseFailed)
    );

    // `Unsupported` is a distinct outcome from `Failed`: retrying will not help.
    let unsupported =
        AdapterResult::unsupported(AdapterErrorCode::UnsupportedSnapshot, "no parser family");
    let parsed = AdapterResult::from_json(&unsupported.to_json()).expect("unsupported result");
    assert_eq!(parsed.status, AdapterStatus::Unsupported);
}

/// One backend has one name on the wire.
///
/// The request's `requested_backend` and the result's `resolved_backend` are
/// different Rust types over the same vocabulary, so a producer answers with the
/// token it was handed. When they disagreed, `requested_backend: "r2flutter"`
/// went out and every `resolved_backend: "r2flutter"` came back rejected, which
/// broke the r2flutter backend for real runs while every Rust-to-Rust round trip
/// still passed. Asserting on the JSON token is what catches that.
#[test]
fn a_backend_has_the_same_wire_token_on_both_documents() {
    for (backend, token) in [
        (BackendId::Internal, "internal"),
        (BackendId::Serwalker, "serwalker"),
        (BackendId::Blutter, "blutter"),
        (BackendId::R2Flutter, "r2flutter"),
    ] {
        assert_eq!(
            serde_json::to_value(backend).expect("backend serializes"),
            json!(token),
            "{backend} does not serialize as its own name"
        );
        assert_eq!(backend.as_str(), token);

        // The request writes the token, the result has to accept it back.
        let bytes = mutated(request_json(), |v| v["requested_backend"] = json!(token));
        let parsed = AdapterRequest::from_json(&bytes).expect("request accepts the token");
        assert_eq!(parsed.requested_backend, RequestedBackend::Fixed(backend));

        let result: Value = serde_json::from_slice(
            &AdapterResult::ok(path("out/model.json"), backend, None, Vec::new()).to_json(),
        )
        .expect("result parses as json");
        assert_eq!(result["resolved_backend"], json!(token));
        let bytes = mutated(result, |v| v["resolved_backend"] = json!(token));
        assert_eq!(
            AdapterResult::from_json(&bytes)
                .expect("result accepts the token")
                .resolved_backend,
            Some(backend)
        );
    }
}

/// Version negotiation is a rejection, not a translation. A document written for
/// another protocol or model major has to stop here rather than be interpreted
/// under this build's field meanings.
#[test]
fn unsupported_majors_are_rejected_on_both_documents() {
    let bytes = mutated(request_json(), |v| v["protocol_major"] = json!(2));
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::UnsupportedProtocolMajor(2))
    );

    let bytes = mutated(request_json(), |v| v["model_major"] = json!(3));
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::UnsupportedModelMajor(3))
    );

    let result = AdapterResult::ok(
        path("out/model.json"),
        BackendId::R2Flutter,
        None,
        Vec::new(),
    );
    let mut raw: Value = serde_json::from_slice(&result.to_json()).expect("json");
    raw["protocol_major"] = json!(99);
    let bytes = serde_json::to_vec(&raw).expect("serialize");
    assert_eq!(
        AdapterResult::from_json(&bytes),
        Err(ProtocolError::UnsupportedProtocolMajor(99))
    );
}

/// The legacy adapter interface is a pile of CLI flags: `--vm-data`, `--out`,
/// and a bare JSON blob with no version, no digests, and no identity. Feeding
/// that shape in has to fail, or "the adapter ran" would mean "some process
/// wrote some JSON".
#[test]
fn the_legacy_cli_shape_cannot_satisfy_the_protocol() {
    let legacy = json!({
        "vm_data": "/tmp/vm_data.bin",
        "isolate_data": "/tmp/iso_data.bin",
        "vm_instr": "/tmp/vm_instr.bin",
        "isolate_instr": "/tmp/iso_instr.bin",
        "vm_instr_va": 4096,
        "isolate_instr_va": 8192,
        "out": "/tmp/model.json",
        "backend": "blutter"
    });
    let bytes = serde_json::to_vec(&legacy).expect("legacy fixture serializes");
    let err = AdapterRequest::from_json(&bytes).expect_err("legacy shape is not a v1 request");
    assert!(
        matches!(err, ProtocolError::Malformed(ref detail) if detail.contains("protocol_major")),
        "expected a missing-version rejection, got {err}"
    );

    // Even with the versions bolted on, the legacy fields are undeclared and the
    // required ones are absent.
    let mut with_versions = legacy;
    with_versions["protocol_major"] = json!(PROTOCOL_MAJOR);
    with_versions["model_major"] = json!(MODEL_VERSION);
    let bytes = serde_json::to_vec(&with_versions).expect("serialize");
    assert!(matches!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::Malformed(_))
    ));
}

/// Snapshot bytes stay on disk. The request is a handle list, so its size is a
/// function of the number of regions and not of how big they are.
#[test]
fn a_request_stays_small_regardless_of_snapshot_size() {
    let mut huge = request();
    for input in &mut huge.inputs {
        input.size = 512 * 1024 * 1024;
    }
    let bytes = huge.to_json();
    assert!(
        bytes.len() < 2048,
        "a request for a half-gigabyte snapshot serialized to {} bytes",
        bytes.len()
    );

    // There is nowhere to put content: no field of any input accepts bytes, and
    // an attempt to add one is an undeclared field.
    let bytes = mutated(request_json(), |v| {
        v["inputs"][0]["contents_base64"] = json!("AAAA")
    });
    assert!(matches!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::Malformed(_))
    ));
}

/// Handles are contained by construction, so a traversal or absolute path
/// cannot survive deserialization into a value the host would later join onto a
/// working directory.
#[test]
fn path_handles_cannot_escape_the_working_directory() {
    for escape in [
        "../../etc/passwd",
        "/etc/passwd",
        "in/../../out",
        "",
        "in\\vm.bin",
    ] {
        let bytes = mutated(request_json(), |v| v["inputs"][0]["path"] = json!(escape));
        assert!(
            matches!(
                AdapterRequest::from_json(&bytes),
                Err(ProtocolError::Malformed(_))
            ),
            "path {escape:?} was accepted"
        );
        let bytes = mutated(request_json(), |v| v["output"] = json!(escape));
        assert!(
            matches!(
                AdapterRequest::from_json(&bytes),
                Err(ProtocolError::Malformed(_))
            ),
            "output {escape:?} was accepted"
        );
    }
}

#[test]
fn a_digest_that_is_not_a_digest_is_rejected() {
    for bad in ["", "deadbeef", "not-a-digest", &"F".repeat(64)] {
        let bytes = mutated(request_json(), |v| v["inputs"][0]["sha256"] = json!(bad));
        assert!(
            matches!(
                AdapterRequest::from_json(&bytes),
                Err(ProtocolError::Malformed(_))
            ),
            "digest {bad:?} was accepted"
        );
    }
}

/// A missing region means the adapter would read less than the host loaded; a
/// duplicate means two handles claim the same region and only one can be right.
#[test]
fn the_region_set_must_be_the_isolate_image_with_a_whole_vm_image_or_none() {
    let without = |omitted: &[&str]| {
        AdapterRequest::from_json(&mutated(request_json(), |v| {
            v["inputs"]
                .as_array_mut()
                .unwrap()
                .retain(|input| !omitted.contains(&input["region"].as_str().unwrap()));
        }))
        .map(|request| request.inputs.len())
    };
    assert_eq!(without(&[]), Ok(4));
    assert_eq!(without(&["vm_data", "vm_instructions"]), Ok(2));
    for (omitted, missing) in [
        (&["vm_data"][..], InputRegionName::VmData),
        (&["vm_instructions"], InputRegionName::VmInstructions),
        (&["isolate_data"], InputRegionName::IsolateData),
        (
            &["isolate_instructions"],
            InputRegionName::IsolateInstructions,
        ),
        (
            &["vm_data", "vm_instructions", "isolate_data"],
            InputRegionName::IsolateData,
        ),
    ] {
        assert_eq!(
            without(omitted),
            Err(ProtocolError::MissingRegion(missing)),
            "without {omitted:?}"
        );
    }

    let bytes = mutated(request_json(), |v| {
        v["inputs"][1]["region"] = json!("vm_data");
        v["inputs"][1]["path"] = json!("in/other.bin");
    });
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::DuplicateRegion(InputRegionName::VmData))
    );
}

#[test]
fn region_geometry_must_be_self_consistent() {
    let bytes = mutated(request_json(), |v| {
        v["inputs"][0]["executable"] = json!(true)
    });
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::RegionExecutabilityMismatch(
            InputRegionName::VmData
        ))
    );

    let bytes = mutated(request_json(), |v| {
        v["inputs"][2]["virtual_address"] = json!(Value::Null)
    });
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::RegionAddressMismatch(
            InputRegionName::VmInstructions
        ))
    );

    let bytes = mutated(request_json(), |v| v["inputs"][0]["size"] = json!(0));
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::EmptyRegion(InputRegionName::VmData))
    );

    // Checked arithmetic: a load address plus a size that leaves the address
    // space describes no memory.
    let bytes = mutated(request_json(), |v| {
        v["inputs"][2]["virtual_address"] = json!(u64::MAX);
        v["inputs"][2]["size"] = json!(2);
    });
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::RegionOverflows(
            InputRegionName::VmInstructions
        ))
    );
}

/// An output that aliases an input would let the adapter destroy the bytes it
/// was asked to read.
#[test]
fn handles_must_be_distinct() {
    for field in ["input", "output"] {
        let bytes = mutated(request_json(), |v| {
            if field == "input" {
                v["inputs"][0]["path"] = json!(flutterdec_adapter::protocol::PROFILE_PATH);
            } else {
                v["output"] = json!(flutterdec_adapter::protocol::PROFILE_PATH);
            }
        });
        assert_eq!(
            AdapterRequest::from_json(&bytes),
            Err(ProtocolError::AliasedPath(
                flutterdec_adapter::protocol::PROFILE_PATH.to_string()
            ))
        );
    }

    let bytes = mutated(request_json(), |v| v["output"] = json!("in/vm_data.bin"));
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::AliasedPath("in/vm_data.bin".to_string()))
    );

    let bytes = mutated(request_json(), |v| {
        v["inputs"][1]["path"] = json!("in/vm_data.bin")
    });
    assert_eq!(
        AdapterRequest::from_json(&bytes),
        Err(ProtocolError::AliasedPath("in/vm_data.bin".to_string()))
    );
}

/// A result has to be actionable: success names an artifact, failure names a
/// reason. Either without the other leaves the host with nothing to do.
#[test]
fn a_results_status_and_payload_must_agree() {
    let mut ok = AdapterResult::ok(
        path("out/model.json"),
        BackendId::R2Flutter,
        None,
        Vec::new(),
    );
    ok.model = None;
    assert_eq!(
        AdapterResult::from_json(&ok.to_json()),
        Err(ProtocolError::StatusPayloadMismatch)
    );

    let mut ok = AdapterResult::ok(
        path("out/model.json"),
        BackendId::R2Flutter,
        None,
        Vec::new(),
    );
    ok.error = Some(AdapterError {
        code: AdapterErrorCode::Internal,
        message: "but it worked".to_string(),
    });
    assert_eq!(
        AdapterResult::from_json(&ok.to_json()),
        Err(ProtocolError::StatusPayloadMismatch)
    );

    let mut failed = AdapterResult::failed(AdapterErrorCode::Internal, "boom");
    failed.error = None;
    assert_eq!(
        AdapterResult::from_json(&failed.to_json()),
        Err(ProtocolError::StatusPayloadMismatch)
    );

    let mut failed = AdapterResult::failed(AdapterErrorCode::Internal, "boom");
    failed.model = Some(path("out/model.json"));
    assert_eq!(
        AdapterResult::from_json(&failed.to_json()),
        Err(ProtocolError::StatusPayloadMismatch)
    );
}

/// Error codes are the stable part of a failure. They serialize as the snake
/// case names operators and tests match on, and a code this build does not know
/// is a rejection rather than a silent `Internal`.
#[test]
fn error_codes_are_stable_names() {
    let failed = AdapterResult::failed(AdapterErrorCode::InputDigestMismatch, "digest");
    let raw: Value = serde_json::from_slice(&failed.to_json()).expect("json");
    assert_eq!(raw["error"]["code"], json!("input_digest_mismatch"));
    assert_eq!(raw["status"], json!("failed"));

    let bytes = mutated(raw, |v| v["error"]["code"] = json!("something_new"));
    assert!(matches!(
        AdapterResult::from_json(&bytes),
        Err(ProtocolError::Malformed(_))
    ));
}

/// The request carries the host's identity verbatim, including the gate result,
/// so an adapter cannot be handed a snapshot the host has not cleared.
#[test]
fn the_request_carries_the_host_identity_unchanged() {
    let parsed = AdapterRequest::from_json(&request().to_json()).expect("valid");
    assert_eq!(parsed.identity, support::identity());
    assert!(parsed.identity.exact_selection_key().is_ok());
}

/// Which backend ran is a typed field on the result, not something to be read
/// out of a name. Success has to name one, and a run that produced nothing must
/// not: "some backend produced this" and "no backend produced anything, but
/// here is a backend name" are both unusable answers.
#[test]
fn a_result_must_name_the_backend_that_produced_the_model() {
    let mut ok = AdapterResult::ok(path("out/model.json"), BackendId::Blutter, None, Vec::new());
    ok.resolved_backend = None;
    assert_eq!(
        AdapterResult::from_json(&ok.to_json()),
        Err(ProtocolError::ResolvedBackendPayloadMismatch)
    );

    let mut failed = AdapterResult::failed(AdapterErrorCode::ParseFailed, "boom");
    failed.resolved_backend = Some(BackendId::Internal);
    assert_eq!(
        AdapterResult::from_json(&failed.to_json()),
        Err(ProtocolError::ResolvedBackendPayloadMismatch)
    );
}

/// A pinned backend may fail. It may not be quietly swapped for another one,
/// which is what `auto`'s fall-through would otherwise do to an operator who
/// asked for a specific parser.
#[test]
fn a_pinned_backend_cannot_be_substituted() {
    let mut pinned = request();
    pinned.requested_backend = RequestedBackend::Fixed(BackendId::R2Flutter);

    let substituted = AdapterResult::ok(
        path("out/model.json"),
        BackendId::Internal,
        None,
        Vec::new(),
    );
    assert_eq!(
        substituted.validate_against(&pinned),
        Err(ProtocolError::BackendSubstituted {
            requested: BackendId::R2Flutter,
            resolved: BackendId::Internal,
        })
    );

    let honored = AdapterResult::ok(
        path("out/model.json"),
        BackendId::R2Flutter,
        None,
        Vec::new(),
    );
    assert_eq!(honored.validate_against(&pinned), Ok(()));

    // Failing is always allowed; that is the whole point of pinning.
    let refused = AdapterResult::failed(AdapterErrorCode::UnsupportedSnapshot, "no r2flutter");
    assert_eq!(refused.validate_against(&pinned), Ok(()));
}

/// A fallback reason on a pinned request describes something that cannot have
/// happened, so it is a rejection rather than a curiosity.
#[test]
fn a_fallback_reason_only_makes_sense_under_auto() {
    let mut pinned = request();
    pinned.requested_backend = RequestedBackend::Fixed(BackendId::Blutter);
    let result = AdapterResult::ok(
        path("out/model.json"),
        BackendId::Blutter,
        Some(FallbackReason::BackendUnavailable),
        Vec::new(),
    );
    assert_eq!(
        result.validate_against(&pinned),
        Err(ProtocolError::FallbackWithoutAuto)
    );

    let auto = request();
    assert_eq!(auto.requested_backend, RequestedBackend::Auto);
    assert_eq!(result.validate_against(&auto), Ok(()));
}

/// The backend vocabulary is closed. A producer that calls itself `serwalker`,
/// `blutter_bridge_model_v1`, or anything else outside the enum cannot land in
/// the field at all, which is what stops a name from becoming an authority.
#[test]
fn backend_names_outside_the_closed_set_are_rejected() {
    let ok = AdapterResult::ok(
        path("out/model.json"),
        BackendId::Internal,
        None,
        Vec::new(),
    );
    let raw: Value = serde_json::from_slice(&ok.to_json()).expect("json");
    assert_eq!(raw["resolved_backend"], json!("internal"));

    for imposter in [
        "serwalker_unregistered_name",
        "r2flutter_snapshot_v1",
        "blutter_bridge_model_v1",
        "dynamic_snapshot_string_model_v1",
        "internal_but_actually_r2flutter",
    ] {
        let bytes = mutated(raw.clone(), |v| v["resolved_backend"] = json!(imposter));
        assert!(
            matches!(
                AdapterResult::from_json(&bytes),
                Err(ProtocolError::Malformed(_))
            ),
            "{imposter} was accepted as a backend id"
        );
    }
}
