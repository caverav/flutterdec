use super::*;
use crate::cluster::_StringCluster;
use crate::cluster::{
    FieldCluster, FunctionCluster, LibraryCluster, MintCluster, ObjectPoolCluster,
    PatchClassCluster, TypeCluster,
};
use crate::info_producer::{
    finish_model, observed_regions, produce_model_object_info, produce_model_object_pool,
};
use crate::profile_reader::profile_json_dictionary::{
    CODE, FOR_EACH, GLOBAL_OBJECT_POOL, HANDLER, OBJECT_STORE, READ_ALLOC, READ_FILL,
};
use crate::program_roots::structs::{DispatchTable, FieldTable, ObjectStore};
use crate::raw_object::_String;
use crate::raw_object::{
    Class, Field, Function, Library, Mint, ObjectPool, ObjectPoolEntry, ObjectPoolEntryValue,
    PatchClass, Type,
};
use flutterdec_adapter::model::{
    Capabilities, CapabilityLevel, ClassId, CodeEntryPointKind, CodeId, FunctionAddressIndex,
    FunctionId, InputRegionName, LibraryId, Name, ObjectPool as ModelObjectPool, ObservedInput,
    PoolEntryKind, PoolIndexSpace, Producer, ProducerTrust, ProgramModel, Provenance,
    MODEL_VERSION,
};
use flutterdec_adapter::primitives::Sha256Digest;
use flutterdec_adapter::validate::{validate, HostSelectedContext};
use flutterdec_adapter::AdapterRegionInput;
use flutterdec_loader::identity::{
    SnapshotIdentity, SnapshotKind as LoaderSnapshotKind, TargetArch,
};
use serde_json::json;

use crate::snapshot::tests::{
    encoded_roots, vm_data_bytes, vm_header, vm_profile, Header, VM_BASE_OBJECTS,
};
use flutterdec_adapter::model::{DiagnosticCode, DiagnosticSeverity, InputRegion};

fn empty_model() -> ProgramModel {
    empty_model_with_image(32)
}

/// A model whose instruction region is `image_size` bytes at 0x1000.
fn empty_model_with_image(image_size: u64) -> ProgramModel {
    let image = vec![0; usize::try_from(image_size).unwrap()];
    let regions = [AdapterRegionInput {
        region: InputRegionName::IsolateInstructions,
        bytes: &image,
        virtual_address: Some(0x1000),
    }];
    ProgramModel {
        model_version: MODEL_VERSION,
        producer: Producer {
            id: "serwalker".into(),
            version: "test".into(),
            artifact_sha256: Sha256Digest::of(b"fixture"),
            trust: ProducerTrust::Untrusted,
        },
        input: ObservedInput {
            identity: SnapshotIdentity::from_header(
                TargetArch::Arm64,
                constants::DART_3_11_1_SNAPSHOT_HASH,
                LoaderSnapshotKind::FullAot,
                "product arm64 compressed-pointers",
            ),
            regions: observed_regions(&regions).unwrap(),
        },
        compatibility: None,
        capabilities: Capabilities::all_unavailable(),
        libraries: Vec::new(),
        classes: Vec::new(),
        functions: Vec::new(),
        codes: Vec::new(),
        object_pool: ModelObjectPool::unavailable(),
        diagnostics: Vec::new(),
        extensions: Default::default(),
    }
}

fn validate_model(model: &ProgramModel) {
    validate(
        model,
        &HostSelectedContext {
            identity: model.input.identity.clone(),
            producer: model.producer.clone(),
            compatibility: model.compatibility.clone(),
            regions: model.input.regions.clone(),
        },
    )
    .unwrap();
    let json = serde_json::to_vec(model).unwrap();
    assert_eq!(*model, ProgramModel::from_json(&json).unwrap());
}

fn fixture() -> (DataSnapshot, InstructionsSnapshot) {
    fixture_with(&[0], &[0], &[], false, 0)
}

/// The fixture with its own Code objects: `owners` are the owner reference IDs of
/// the non-deferred Code objects (reference IDs 70, 71, ...), `deferred_owners`
/// those of the deferred ones after them, each below 128. Non-deferred Code `i`
/// starts at offset `16 + 16 * i` of the instruction image and is 16 bytes long.
/// `slots` are ObjectStore fields after the global pool, with the reference they
/// hold. The Functions take the Code of instruction-table entries 1, 1 and 2.
/// `monomorphic` gives the non-deferred Code a monomorphic entry, and the image
/// room for the entries after the payload start.
fn fixture_with(
    owners: &[u8],
    deferred_owners: &[u8],
    slots: &[(&str, u8)],
    monomorphic: bool,
    discarded: usize,
) -> (DataSnapshot, InstructionsSnapshot) {
    let table_len = discarded + owners.len();
    let mut profile = DataProfile::default();
    for kind in [
        ClassKind::_String,
        ClassKind::Library,
        ClassKind::Class,
        ClassKind::Type,
        ClassKind::Code,
        ClassKind::Function,
        ClassKind::Field,
        ClassKind::ObjectPool,
    ] {
        profile.class_kind_to_cid.insert(kind, kind as u32);
        profile.cid_map.insert(kind as u32, kind);
    }
    profile.parsing_operations.insert(
        CODE.into(),
        json!({
            (READ_ALLOC): { (HANDLER): CODE, (FOR_EACH): [] },
            (READ_FILL): { (HANDLER): CODE, (FOR_EACH): [
                {"operation": "core", "target": "owner", "codec": "ref_id"}
            ] }
        }),
    );
    let object_store_fields: Vec<&str> = [GLOBAL_OBJECT_POOL]
        .into_iter()
        .chain(slots.iter().map(|(name, _)| *name))
        .collect();
    profile.parsing_operations.insert(
        OBJECT_STORE.into(),
        json!({
            (READ_FILL): { (FOR_EACH): object_store_fields }
        }),
    );
    let mut snapshot = DataSnapshot {
        data_profile: profile,
        instr_table_len: owners.len(),
        ..Default::default()
    };
    let mut insert = |kind: ClassKind, mut cluster: Box<dyn Cluster>| {
        cluster.set_metadata(0, kind as u32, false, false);
        snapshot.clusters.insert((kind as u32) << 2, cluster);
    };
    let mut strings = _StringCluster::default();
    strings.first_ref_id = 10;
    strings.objs = [
        "package:one/a.dart",
        "one",
        "Parent",
        "Child",
        "run",
        "",
        "unknown",
    ]
    .into_iter()
    .map(|text| {
        Box::new(_String {
            code_units: text.encode_utf16().collect(),
            internal_str: text.into(),
            ..Default::default()
        })
    })
    .collect();
    insert(ClassKind::_String, Box::new(strings));
    let mut libraries = LibraryCluster::default();
    libraries.first_ref_id = 30;
    libraries.objs = [10, 1, 10]
        .into_iter()
        .map(|url| {
            Box::new(Library {
                url,
                name: 11,
                ..Default::default()
            })
        })
        .collect();
    insert(ClassKind::Library, Box::new(libraries));
    let mut classes = ClassCluster::default();
    classes.first_ref_id = 40;
    classes.objs = vec![
        Box::new(Class {
            id: 301,
            name: 13,
            library: 32,
            super_type: 60,
            ..Default::default()
        }),
        Box::new(Class {
            id: 300,
            name: 12,
            library: 30,
            super_type: 1,
            ..Default::default()
        }),
        Box::new(Class {
            id: 302,
            name: 1,
            library: 30,
            super_type: 60,
            ..Default::default()
        }),
    ];
    insert(ClassKind::Class, Box::new(classes));
    let mut types = TypeCluster::default();
    types.first_ref_id = 60;
    types.objs.push(Box::new(Type {
        flags: 300 << 3,
        ..Default::default()
    }));
    insert(ClassKind::Type, Box::new(types));
    let mut code = CodeCluster::default();
    // counts, then the payload info and owner of each non-deferred Code, then the
    // owner of each deferred one
    let mut bytes = vec![
        0x80 | owners.len() as u8,
        0x80 | deferred_owners.len() as u8,
    ];
    for owner in owners {
        bytes.extend([0x80 | u8::from(monomorphic), 0x80 | owner]);
    }
    bytes.extend(deferred_owners.iter().map(|owner| 0x80 | owner));
    let mut code_bytes = Stream::new(&bytes);
    code.read_alloc(&mut 70, &mut code_bytes, &snapshot.data_profile)
        .unwrap();
    code.read_fill(&mut code_bytes, &snapshot.data_profile)
        .unwrap();
    insert(ClassKind::Code, Box::new(code));
    let mut functions = FunctionCluster::default();
    functions.first_ref_id = 80;
    functions.objs = vec![
        Box::new(Function {
            name: 14,
            owner: 40,
            code_index: 1,
            ..Default::default()
        }),
        Box::new(Function {
            name: 1,
            owner: 1,
            code_index: 1,
            ..Default::default()
        }),
        Box::new(Function {
            name: 14,
            owner: 40,
            code_index: 2,
            ..Default::default()
        }),
    ];
    for function in &mut functions.objs {
        function.entry_point = u64::MAX;
        function.unchecked_entry_point = u64::MAX;
    }
    insert(ClassKind::Function, Box::new(functions));
    let values = vec![
        ObjectPoolEntryValue::TaggedObjectRef(15),
        ObjectPoolEntryValue::TaggedObjectRef(1),
        ObjectPoolEntryValue::Immediate(-7),
        ObjectPoolEntryValue::TaggedObjectRef(70),
        ObjectPoolEntryValue::TaggedObjectRef(71),
        ObjectPoolEntryValue::TaggedObjectRef(40),
        ObjectPoolEntryValue::TaggedObjectRef(16),
    ];
    let mut pool = ObjectPoolCluster::default();
    pool.first_ref_id = 90;
    pool.objs.push(Box::new(ObjectPool {
        length: values.len(),
        entries: values
            .into_iter()
            .map(|value| ObjectPoolEntry {
                entry_bits: 0,
                value,
                extra_properties: Default::default(),
            })
            .collect(),
        ..Default::default()
    }));
    insert(ClassKind::ObjectPool, Box::new(pool));
    snapshot.cluster_order = snapshot.clusters.keys().copied().collect();
    snapshot
        .cluster_order
        .sort_by_key(|key| snapshot.clusters[key].first_ref_id());
    snapshot.build_class_table().unwrap();
    let mut object_store_bytes = vec![0xda];
    object_store_bytes.extend(slots.iter().map(|(_, reference)| 0x80 | reference));
    let object_store = ObjectStore::read(
        &mut Stream::new(&object_store_bytes),
        &snapshot.data_profile,
    )
    .unwrap();
    snapshot.roots = ProgramRoots::new(
        object_store,
        FieldTable::default(),
        FieldTable::default(),
        DispatchTable::default(),
    );
    let mut table = Vec::new();
    table.extend_from_slice(&0u64.to_le_bytes()); // OneByteString tags
    table.extend_from_slice(&(16 + 8 * table_len as u64).to_le_bytes()); // header + entries
    let mut words = vec![0u32, table_len as u32, discarded as u32, 0];
    for index in 0..table_len as u32 {
        words.extend([16 + 16 * index, 0]);
    }
    for word in words {
        table.extend_from_slice(&word.to_le_bytes());
    }
    snapshot.instruction_table = parse_instr_table_from_rodata(&mut Stream::new(&table)).unwrap();
    snapshot.resolve_entrypoints().unwrap();
    let image_size = 16 + 16 * table_len as u64 + if monomorphic { 16 } else { 0 };
    let mut instructions =
        parse_instr_snapshot(&mut Stream::new(&image_size.to_le_bytes()), &mut snapshot).unwrap();
    instructions.image_va = 0x1000;
    (snapshot, instructions)
}

#[test]
fn v4_relationships_use_object_ids_instead_of_display_name_matches() {
    let (snapshot, instructions) = fixture();
    let mut model = empty_model();
    produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);
    assert_eq!(
        model
            .libraries
            .iter()
            .map(|library| library.id)
            .collect::<Vec<_>>(),
        [LibraryId(30), LibraryId(32)]
    );
    assert_eq!(
        model
            .classes
            .iter()
            .map(|class| class.id)
            .collect::<Vec<_>>(),
        [ClassId(300), ClassId(301)]
    );
    assert_eq!(
        model.class(ClassId(301)).unwrap().library,
        Some(LibraryId(32))
    );
    assert_eq!(
        model.class(ClassId(301)).unwrap().super_class,
        Some(ClassId(300))
    );
    assert_eq!(model.functions[0].owner, Some(ClassId(301)));
    assert_eq!(model.code(CodeId(1)).unwrap().range.start_va, 0x1010);
    assert_eq!(model.code(CodeId(1)).unwrap().range.size, 16);
    assert_eq!(model.functions[0].name_text(), Some("run"));
    assert_eq!(model.functions[0].code_id, CodeId(1));
    assert_eq!(model.functions[1].code_id, CodeId(1));
    assert_eq!(model.codes.len(), 1);
    assert!(
        model
            .code(CodeId(1))
            .unwrap()
            .entry_points
            .iter()
            .any(|point| { point.has_kind(CodeEntryPointKind::Monomorphic) && point.va == 0x1010 }),
        "{:?}",
        model.code(CodeId(1)).unwrap().entry_points
    );
    validate_model(&model);
}

#[test]
fn monomorphic_code_keeps_non_callable_body_start_out_of_entry_points() {
    let (snapshot, instructions) = fixture_with(&[0], &[0], &[], true, 0);
    let mut model = empty_model_with_image(instructions.image_size);
    produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);

    let code = model.code(CodeId(1)).unwrap();
    assert!(!code
        .entry_points
        .iter()
        .any(|point| point.va == code.range.start_va));
    assert!(code
        .entry_points
        .windows(2)
        .all(|pair| pair[0].va < pair[1].va));
    validate_model(&model);
}

#[test]
fn v4_patch_class_owner_resolves_to_the_wrapped_class() {
    let (mut snapshot, instructions) = fixture();
    let patch_cid: u32 = 600;
    snapshot
        .data_profile
        .class_kind_to_cid
        .insert(ClassKind::PatchClass, patch_cid);
    snapshot
        .data_profile
        .cid_map
        .insert(patch_cid, ClassKind::PatchClass);

    let mut patch_classes = PatchClassCluster::default();
    patch_classes.first_ref_id = 100;
    patch_classes.objs = vec![Box::new(PatchClass {
        wrapped_class: 40,
        ..Default::default()
    })];
    patch_classes.set_metadata(0, patch_cid, false, false);
    snapshot
        .clusters
        .insert(patch_cid << 2, Box::new(patch_classes));

    let functions = snapshot
        .get_cluster_mut::<FunctionCluster>(ClassKind::Function)
        .unwrap();
    functions.objs.push(Box::new(Function {
        name: 14,
        owner: 100,
        code_index: 1,
        entry_point: u64::MAX,
        unchecked_entry_point: u64::MAX,
        ..Default::default()
    }));

    let mut model = empty_model();
    produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);

    let function = model
        .function(FunctionId(83))
        .expect("the function with a PatchClass owner was dropped");
    assert_eq!(function.owner, Some(ClassId(301)));
    assert_eq!(function.name_text(), Some("run"));
    validate_model(&model);
}

#[test]
fn v4_unknowns_are_absent_or_preserved_in_extensions_and_deferred_code_is_skipped() {
    let (snapshot, instructions) = fixture();
    let mut model = empty_model();
    produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);
    let function = model.function(FunctionId(81)).unwrap();
    assert!(function.name.is_none());
    assert!(function.owner.is_none());
    assert!(model.function(FunctionId(82)).is_none());
    assert!(model.class(ClassId(302)).is_none());
    assert_eq!(model.extensions["serwalker.class.302"]["name_ref_id"], 1);
    assert_eq!(model.extensions["serwalker.function.81"]["owner_ref_id"], 1);
    assert_eq!(model.extensions["serwalker.library.31"]["uri_ref_id"], 1);
    assert_eq!(model.capabilities.function_names, CapabilityLevel::Partial);
    validate_model(&model);
}

#[test]
fn v4_pool_keeps_hardware_indexes_and_distinguishes_undecoded_values() {
    let (snapshot, instructions) = fixture();
    let mut model = empty_model();
    produce_model_object_pool(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);
    let pool = &model.object_pool;
    assert_eq!(pool.index_space, PoolIndexSpace::Hardware);
    assert_eq!(pool.geometry.unwrap().index_for_displacement(16), Some(0));
    assert_eq!(pool.entries[0].kind, PoolEntryKind::String);
    assert_eq!(pool.entries[0].value.as_deref(), Some(""));
    assert_eq!(pool.entries[1].kind, PoolEntryKind::Undecoded);
    assert!(pool.entries[1].value.is_none());
    assert_eq!(pool.entries[2].value.as_deref(), Some("-7"));
    assert_eq!(pool.entries[3].kind, PoolEntryKind::Code);
    assert_eq!(pool.entries[3].target_va, Some(0x1010));
    assert_eq!(pool.entries[4].kind, PoolEntryKind::Undecoded);
    assert_eq!(pool.entries[5].kind, PoolEntryKind::Class);
    assert_eq!(pool.entries[6].value.as_deref(), Some("unknown"));
    assert!(pool.entries.iter().all(|entry| entry.confidence.is_none()));
    assert_eq!(
        model.extensions["serwalker.pool.1"]["serialized_value"],
        "TaggedObjectRef(1)"
    );
    validate_model(&model);
}

#[test]
fn shipped_profiles_export_lossless_utf16_pool_constants() {
    let code_units: [Vec<u16>; 10] = [
        vec![0xd800],
        vec![0xdc00],
        vec![0xfffd],
        vec![0xd83d, 0xde00],
        r"\uD800".encode_utf16().collect(),
        "\"\\\0\u{8}\u{c}\n\r\t\u{1f}caf\u{e9}"
            .encode_utf16()
            .collect(),
        Vec::new(),
        vec![0xd800, 0xd801, 0x61, 0xdc00, 0xdc01],
        vec![0xdc00, 0xd800],
        vec![0x20],
    ];
    // `None`: not representable as a `String`, so the entry stays undecoded.
    let expected = [
        None,
        None,
        Some("\u{fffd}".to_owned()),
        Some("\u{1f600}".to_owned()),
        Some(r"\uD800".to_owned()),
        Some("\"\\\0\u{8}\u{c}\n\r\t\u{1f}caf\u{e9}".to_owned()),
        Some(String::new()),
        None,
        None,
        Some(" ".to_owned()),
    ];
    let single_byte_unsigned = |value: usize| {
        u8::try_from(value)
            .unwrap()
            .checked_add(constants::UNSIGNED_M)
            .unwrap()
    };
    let mut bytes = vec![single_byte_unsigned(code_units.len())];
    bytes.extend(
        code_units
            .iter()
            .map(|units| single_byte_unsigned((units.len() << 1) | 1)),
    );
    for units in &code_units {
        bytes.push(single_byte_unsigned((units.len() << 1) | 1));
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }

    for hash in [
        "80a49c7111088100a233b2ae788e1f48",
        constants::DART_3_11_1_SNAPSHOT_HASH,
    ] {
        let profile = crate::profile_reader::select_data_profile(
            hash,
            &[
                "product".into(),
                "arm64".into(),
                "compressed-pointers".into(),
            ],
        )
        .unwrap();
        let cid = profile.class_kind_to_cid[&ClassKind::_String];
        let mut strings = _StringCluster::default();
        strings.set_metadata(0, cid, false, false);
        let mut stream = Stream::new(&bytes);
        let mut next_ref_id = 10;
        strings
            .read_alloc(&mut next_ref_id, &mut stream, &profile)
            .unwrap();
        strings.read_fill(&mut stream, &profile).unwrap();
        assert_eq!(stream.get_current_pos(), bytes.len());
        for (string, units) in strings.objs.iter().zip(&code_units) {
            assert_eq!(&string.code_units, units, "{hash}");
        }
        let key = cid << 2;
        let mut snapshot = DataSnapshot {
            data_profile: profile,
            clusters: [(key, Box::new(strings) as Box<dyn Cluster>)].into(),
            cluster_order: vec![key],
            ..Default::default()
        };
        let pool = ObjectPool {
            length: code_units.len(),
            entries: (10..u32::try_from(next_ref_id).unwrap())
                .map(|reference_id| ObjectPoolEntry {
                    entry_bits: 0,
                    value: ObjectPoolEntryValue::TaggedObjectRef(reference_id),
                    extra_properties: Default::default(),
                })
                .collect(),
            ..Default::default()
        };
        let pool_cid = snapshot.cid_for_class_kind(ClassKind::ObjectPool).unwrap();
        let pool_key = pool_cid << 2;
        let mut pools = ObjectPoolCluster::default();
        pools.set_metadata(0, pool_cid, false, false);
        pools.first_ref_id = 30;
        pools.objs.push(Box::new(pool));
        snapshot.clusters.insert(pool_key, Box::new(pools));
        snapshot.cluster_order.push(pool_key);
        let object_store_bytes: Vec<_> = snapshot.data_profile.parsing_operations[OBJECT_STORE]
            [READ_FILL][FOR_EACH]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| {
                single_byte_unsigned(if field.as_str() == Some(GLOBAL_OBJECT_POOL) {
                    30
                } else {
                    0
                })
            })
            .collect();
        let object_store = ObjectStore::read(
            &mut Stream::new(&object_store_bytes),
            &snapshot.data_profile,
        )
        .unwrap();
        snapshot.roots = ProgramRoots::new(
            object_store,
            FieldTable::default(),
            FieldTable::default(),
            DispatchTable::default(),
        );
        let mut model = empty_model();
        model.input.identity = SnapshotIdentity::from_header(
            TargetArch::Arm64,
            hash,
            LoaderSnapshotKind::FullAot,
            "product arm64 compressed-pointers",
        );
        produce_model_object_pool(&mut model, &snapshot, &InstructionsSnapshot::default()).unwrap();
        finish_model(&mut model);
        validate_model(&model);
        let exported = serde_json::to_vec(&model).unwrap();
        let restored = ProgramModel::from_json(&exported).unwrap();
        let mut distinct = std::collections::HashSet::new();
        for (index, (entry, expected_value)) in restored
            .object_pool
            .entries
            .iter()
            .zip(&expected)
            .enumerate()
        {
            assert_eq!(
                entry.provenance,
                flutterdec_adapter::model::Provenance::Exact
            );
            match expected_value {
                Some(text) => {
                    assert_eq!(entry.kind, PoolEntryKind::String);
                    assert_eq!(entry.value.as_ref(), Some(text), "{hash}");
                    assert!(distinct.insert(text), "{hash}");
                    assert!(
                        !restored
                            .extensions
                            .contains_key(&format!("serwalker.pool.{index}")),
                        "{hash}"
                    );
                }
                None => {
                    assert_eq!(entry.kind, PoolEntryKind::Undecoded);
                    assert!(entry.value.is_none(), "{hash}");
                    let extension = &restored.extensions[&format!("serwalker.pool.{index}")];
                    assert_eq!(extension["reference_id"], 10 + index);
                    assert_eq!(extension["string_code_units"], json!(code_units[index]));
                    // The usual undecoded fields survive next to the code units.
                    assert!(extension.get("serialized_value").is_some(), "{hash}");
                    assert!(extension.get("entry_bits").is_some(), "{hash}");
                    assert!(extension.get("string_value_encoding").is_none(), "{hash}");
                }
            }
        }
    }
}

#[test]
fn unpaired_surrogates_are_not_exported_as_exact_replacement_character_names() {
    for (code_unit, expected_name) in [(0xd800, None), (0xdc00, None), (0xfffd, Some("\u{fffd}"))] {
        let (mut snapshot, instructions) = fixture();
        let strings = snapshot
            .clusters
            .get_mut(&((ClassKind::_String as u32) << 2))
            .unwrap()
            .as_any_mut()
            .downcast_mut::<_StringCluster>()
            .unwrap();
        let name = &mut strings.objs[4];
        name.code_units = vec![code_unit];
        name.internal_str = String::from_utf16_lossy(&name.code_units);
        let mut model = empty_model();
        produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
        finish_model(&mut model);
        assert_eq!(model.functions[0].name_text(), expected_name);
        validate_model(&model);
    }
}

#[test]
fn v4_empty_domains_have_diagnostics_and_validate() {
    let mut model = empty_model();
    finish_model(&mut model);
    assert_eq!(model.capabilities, Capabilities::all_unavailable());
    assert_eq!(model.diagnostics.len(), 7);
    validate_model(&model);
}

#[test]
fn built_in_input_needs_no_external_authorization_and_records_its_profile() {
    let seed = empty_model();
    let regions = [AdapterRegionInput {
        region: InputRegionName::IsolateInstructions,
        bytes: &[0; 32],
        virtual_address: Some(0x1000),
    }];
    let digest = Sha256Digest::of(b"profile");
    let input = crate::SnapshotInput {
        identity: &seed.input.identity,
        regions: &regions,
        producer: &seed.producer,
        compatibility: None,
        profile_path: std::path::Path::new("profile.json"),
        profile_sha256: &digest,
    };
    let mut model = crate::info_producer::produce_model_headers(&input).unwrap();
    assert!(model.compatibility.is_none());
    assert_eq!(
        model.extensions["serwalker.profile"]["file_name"],
        "profile.json"
    );
    assert_eq!(
        model.extensions["serwalker.profile"]["sha256"],
        digest.as_str()
    );
    finish_model(&mut model);
    validate_model(&model);
}

#[test]
fn public_input_checks_matching_conflicting_and_absent_profile_bindings() {
    use flutterdec_adapter::model::CompatibilityBinding;

    let seed = empty_model();
    let profile_dir = std::env::var_os("FLUTTERDEC_PROFILES_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../data/serwalker_profiles")
        });
    let profile_path = profile_dir.join(
        crate::profile_file_name(
            constants::DART_3_11_1_SNAPSHOT_HASH,
            &seed.input.identity.features.normalized,
        )
        .unwrap(),
    );
    let digest = Sha256Digest::of(&std::fs::read(&profile_path).unwrap());
    let matching = CompatibilityBinding {
        record_sha256: Sha256Digest::of(b"record"),
        parser_family_id: "serwalker".into(),
        profile_id: "test-profile".into(),
        profile_sha256: digest.clone(),
    };
    let conflicting = CompatibilityBinding {
        profile_sha256: Sha256Digest::of(b"different-profile"),
        ..matching.clone()
    };
    let missing_region = format!("The {} stream was not found!", InputRegionName::IsolateData);
    for (binding, expected_error) in [
        (Some(&matching), missing_region.as_str()),
        (None, missing_region.as_str()),
        (
            Some(&conflicting),
            "Serwalker profile digest does not match the compatibility binding",
        ),
    ] {
        let input = crate::SnapshotInput {
            identity: &seed.input.identity,
            regions: &[],
            producer: &seed.producer,
            compatibility: binding,
            profile_path: &profile_path,
            profile_sha256: &digest,
        };
        assert_eq!(
            crate::walk_snapshot(&input).unwrap_err().to_string(),
            expected_error
        );
    }
}

#[test]
fn v4_region_lookup_hashing_and_address_checks() {
    let mut regions = vec![
        AdapterRegionInput {
            region: InputRegionName::IsolateInstructions,
            bytes: b"instructions",
            virtual_address: Some(0x1000),
        },
        AdapterRegionInput {
            region: InputRegionName::IsolateData,
            bytes: b"data",
            virtual_address: None,
        },
    ];
    assert!(std::ptr::eq(
        crate::utils::get_snapshot_region(&regions, InputRegionName::IsolateData).unwrap(),
        &regions[1]
    ));
    let observed = observed_regions(&regions).unwrap();
    assert_eq!(observed[0].region, InputRegionName::IsolateData);
    assert_eq!(observed[0].sha256, Sha256Digest::of(b"data"));
    assert!(crate::utils::get_snapshot_region(&regions, InputRegionName::VmData).is_err());
    regions[0].virtual_address = None;
    assert!(observed_regions(&regions).is_err());
    regions[0] = regions[1];
    assert!(observed_regions(&regions).is_err());
}

#[test]
fn v4_supplied_profile_is_used_without_an_independent_filename_lookup() {
    let bytes = serde_json::to_vec(
        &json!({"parsing_operations": {}, "num_predefined_cids": 700,
        "class_tag_kind": "object_header", "cid_map": {"123": "class"}}),
    )
    .unwrap();
    let features = vec![
        "product".into(),
        "arm64".into(),
        "compressed-pointers".into(),
    ];
    let profile = crate::profile_reader::data_profile_from_bytes(&bytes, &features).unwrap();
    let mut header = constants::MAGIC_BYTES.to_le_bytes().to_vec();
    header.extend_from_slice(&0u64.to_le_bytes());
    header.extend_from_slice(&3u64.to_le_bytes());
    header.extend_from_slice(constants::DART_3_11_1_SNAPSHOT_HASH.as_bytes());
    header.extend_from_slice(b"product arm64 compressed-pointers\0");
    header.extend_from_slice(&[0x80; 5]);
    let mut snapshot = DataSnapshot::default();
    snapshot
        .parse_header(&mut Stream::new(&header), Some(profile))
        .unwrap();
    assert_eq!(snapshot.cid_for_class_kind(ClassKind::Class).unwrap(), 123);
    assert_eq!(snapshot.data_profile.num_predefined_cids, 700);
}

#[test]
#[ignore = "requires SERWALKER_TEST_LIBAPP and SERWALKER_TEST_PROFILE"]
fn v5_real_snapshot_round_trips_and_passes_host_validation() {
    use flutterdec_adapter::model::CompatibilityBinding;
    use flutterdec_adapter::registry::CompatibilityRecord;
    use flutterdec_adapter::{AdapterInput, HostAuthorization, Limits};
    use std::path::PathBuf;

    let libapp_path = PathBuf::from(std::env::var_os("SERWALKER_TEST_LIBAPP").unwrap());
    let profile_path = PathBuf::from(std::env::var_os("SERWALKER_TEST_PROFILE").unwrap());
    let bundle = flutterdec_loader::load_snapshot_bundle(&libapp_path).unwrap();
    let profile_digest = Sha256Digest::of(&std::fs::read(&profile_path).unwrap());
    let artifact_digest = Sha256Digest::of(b"serwalker-test");
    let record: CompatibilityRecord = serde_json::from_value(json!({
        "snapshot_hash": bundle.snapshot_hash,
        "snapshot_kind": bundle.identity.kind,
        "target_arch": bundle.identity.target_arch,
        "features": bundle.identity.features.normalized,
        "feature_fingerprint": Sha256Digest::of(b"test-features"),
        "parser_family": {"id": "serwalker"},
        "backends": ["serwalker"],
        "profile": {"id": "test-profile", "path": "profile.json", "sha256": profile_digest},
        "artifact": {"id": "serwalker-test", "variants": [{"host_os": "linux", "host_arch": "x86_64",
            "path": "serwalker-test", "size": 14, "sha256": artifact_digest, "provenance": "test"}]},
        "evidence": {"source": "test", "provenance": "test"},
        "trust_tier": "experimental", "protocol_major": 1, "model_major": 5
    })).unwrap();
    let input = AdapterInput {
        identity: &bundle.identity,
        authorization: HostAuthorization {
            record: &record,
            variant: &record.artifact.variants[0],
            store_root: libapp_path.parent().unwrap(),
            profile_path: &profile_path,
        },
        producer: Producer {
            id: "serwalker-test".into(),
            version: "test".into(),
            artifact_sha256: artifact_digest,
            trust: ProducerTrust::Untrusted,
        },
        compatibility: CompatibilityBinding {
            record_sha256: Sha256Digest::of(&serde_json::to_vec(&record).unwrap()),
            parser_family_id: "serwalker".into(),
            profile_id: "test-profile".into(),
            profile_sha256: profile_digest,
        },
        regions: vec![
            AdapterRegionInput {
                region: InputRegionName::VmData,
                bytes: &bundle.vm_data,
                virtual_address: None,
            },
            AdapterRegionInput {
                region: InputRegionName::IsolateData,
                bytes: &bundle.isolate_data,
                virtual_address: None,
            },
            AdapterRegionInput {
                region: InputRegionName::VmInstructions,
                bytes: &bundle.vm_instr,
                virtual_address: Some(bundle.vm_instr_va),
            },
            AdapterRegionInput {
                region: InputRegionName::IsolateInstructions,
                bytes: &bundle.isolate_instr,
                virtual_address: Some(bundle.isolate_instr_va),
            },
        ],
        input_path: Some(&libapp_path),
        libapp: None,
        requested_backend: flutterdec_adapter::protocol::RequestedBackend::Auto,
        limits: Limits::default(),
    };
    let mut invalid = input.clone();
    invalid.compatibility.profile_sha256 = Sha256Digest::of(b"wrong-profile");
    assert!(crate::walk_snapshot_and_produce_model(&invalid)
        .unwrap_err()
        .to_string()
        .contains("authorized profile digest"));
    let model = crate::walk_snapshot_and_produce_model(&input).unwrap();
    assert!(!model.functions.is_empty());
    assert_eq!(model.producer, input.producer);
    assert_eq!(model.compatibility.as_ref(), Some(&input.compatibility));
    assert_eq!(model.input.identity, bundle.identity);
    validate_model(&model);
    let verified_digest = input.compatibility.profile_sha256.clone();
    let conflicting = CompatibilityBinding {
        profile_sha256: Sha256Digest::of(b"different-profile"),
        ..input.compatibility.clone()
    };
    let mut direct_input = crate::SnapshotInput {
        identity: input.identity,
        regions: &input.regions,
        producer: &input.producer,
        compatibility: Some(&conflicting),
        profile_path: &profile_path,
        profile_sha256: &verified_digest,
    };
    assert!(crate::walk_snapshot(&direct_input)
        .unwrap_err()
        .to_string()
        .contains("compatibility binding"));
    direct_input.compatibility = Some(&input.compatibility);
    assert_eq!(crate::walk_snapshot(&direct_input).unwrap(), model);
    direct_input.compatibility = None;
    let native_model = crate::walk_snapshot(&direct_input).unwrap();
    let mut expected_native = model.clone();
    expected_native.compatibility = None;
    assert_eq!(native_model, expected_native);
    validate_model(&native_model);
    eprintln!(
        "v4 real snapshot: {} libraries, {} classes, {} functions, {} pool entries",
        model.libraries.len(),
        model.classes.len(),
        model.functions.len(),
        model.object_pool.entries.len()
    );
}

// Code bodies that no Function owns

/// Code reference IDs 70..=78 are non-deferred, 79 is deferred. Strings, classes
/// and functions are the default fixture's: class 40 is `Child` (CID 301), 41 is
/// `Parent` (CID 300) and 42 has a name that does not resolve (CID 302).
fn stub_fixture() -> (DataSnapshot, InstructionsSnapshot) {
    stub_fixture_with_slots(&[
        ("claimed_stub", 70),
        ("alpha_stub", 72),
        ("beta_stub", 73),
        ("gamma_stub", 73),
        ("null_stub", 1),
        ("class_slot", 40),
        ("dispatch_thunk", 77),
        ("shared_slot", 78),
        ("deferred_stub", 79),
    ])
}

/// The Code objects of [`stub_fixture`] under other ObjectStore slots.
fn stub_fixture_with_slots(slots: &[(&str, u8)]) -> (DataSnapshot, InstructionsSnapshot) {
    fixture_with(
        &[
            80, // 70: the code of Functions 80 and 81
            80, // 71: the code of Function 82
            1,  // 72: null owner, named by one slot
            1,  // 73: null owner, named by two slots
            40, // 74: allocation stub of Child
            42, // 75: allocation stub of a class the model does not have
            60, // 76: owned by a Type
            1,  // 77: null owner, named by a slot that is not called *_stub
            41, // 78: allocation stub of Parent that a slot names too
        ],
        &[40], // 79: deferred, owned by Child
        slots,
        false,
        0,
    )
}

fn stub_model() -> ProgramModel {
    let (snapshot, instructions) = stub_fixture();
    let mut model = empty_model_with_image(instructions.image_size);
    produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);
    validate_model(&model);
    model
}

#[test]
fn code_that_no_function_owns_is_reported_only_when_the_snapshot_names_it() {
    let model = stub_model();
    let ids: Vec<u32> = model
        .functions
        .iter()
        .map(|function| function.id.0)
        .collect();
    // 70 and 71 are the code of Functions, 76 is a Type's, 79 is deferred
    assert_eq!(ids, [72, 73, 74, 75, 77, 78, 80, 81, 82]);
}

#[test]
fn an_object_store_slot_names_the_code_it_references_whatever_the_slot_is_called() {
    let model = stub_model();
    for (id, slot) in [(72, "alpha_stub"), (77, "dispatch_thunk")] {
        let stub = model.function(FunctionId(id)).unwrap();
        // the label is the profile's, not a string of the snapshot
        assert_eq!(
            stub.name,
            Some(Name {
                text: slot.into(),
                provenance: Provenance::Derived,
                confidence: None
            })
        );
        assert_eq!(stub.owner, None);
        assert!(!model
            .extensions
            .contains_key(&format!("serwalker.function.{id}")));
    }
    let stub = model.function(FunctionId(72)).unwrap();
    // its body is a Code record numbered as a Function's `code_index` would be
    assert_eq!(stub.code_id, CodeId(3));
    let code = model.code(stub.code_id).unwrap();
    assert_eq!(code.range.start_va, 0x1000 + 16 + 16 * 2);
    assert_eq!(code.range.size, 16);
    assert_eq!(code.code_section_va, 0x1000);
    assert_eq!(code.provenance, Provenance::Derived);
    // call sites are named only at a listed entry
    assert_eq!(code.entry_points.len(), 1);
    assert_eq!(code.entry_points[0].va, code.range.start_va);
    assert!(code.entry_points[0].has_kind(CodeEntryPointKind::Entry));
}

#[test]
fn a_code_that_two_object_store_slots_reference_has_no_name_and_lists_both() {
    let model = stub_model();
    let stub = model.function(FunctionId(73)).unwrap();
    assert!(stub.name.is_none());
    assert!(stub.owner.is_none());
    assert_eq!(
        model.extensions["serwalker.function.73"]["object_store_slots"],
        json!(["beta_stub", "gamma_stub"])
    );
}

#[test]
fn a_code_owned_by_a_class_is_that_classs_allocation_stub() {
    let model = stub_model();
    let stub = model.function(FunctionId(74)).unwrap();
    assert_eq!(stub.name_text(), Some("allocate_Child"));
    assert_eq!(stub.name.as_ref().unwrap().provenance, Provenance::Derived);
    assert_eq!(stub.name.as_ref().unwrap().confidence, None);
    assert_eq!(stub.owner, Some(ClassId(301)));
    let code = model.code(stub.code_id).unwrap();
    assert_eq!(code.range.start_va, 0x1000 + 16 + 16 * 4);
    assert_eq!(code.range.size, 16);
}

#[test]
fn an_allocation_stub_of_a_class_the_model_does_not_have_has_no_name_and_no_owner() {
    let model = stub_model();
    assert!(model.class(ClassId(302)).is_none());
    let stub = model.function(FunctionId(75)).unwrap();
    assert!(stub.name.is_none());
    assert!(stub.owner.is_none());
    let extension = &model.extensions["serwalker.function.75"];
    assert_eq!(extension["owner_ref_id"], 42);
    assert_eq!(extension["owner_class_cid"], 302);
}

#[test]
fn a_code_that_a_slot_and_a_class_both_name_has_no_name() {
    let model = stub_model();
    let stub = model.function(FunctionId(78)).unwrap();
    assert!(stub.name.is_none());
    // the class is evidence for the owner, not for the name
    assert_eq!(stub.owner, Some(ClassId(300)));
    assert_eq!(
        model.extensions["serwalker.function.78"]["object_store_slots"],
        json!(["shared_slot"])
    );
}

#[test]
fn a_class_owned_code_that_any_slot_references_has_no_name() {
    let (snapshot, instructions) =
        stub_fixture_with_slots(&[("first_slot", 74), ("second_slot", 74), ("lone_slot", 75)]);
    let mut model = empty_model_with_image(instructions.image_size);
    produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);
    validate_model(&model);

    // two slots do not cancel out and leave the class to name it
    let stub = model.function(FunctionId(74)).unwrap();
    assert!(stub.name.is_none());
    assert_eq!(stub.owner, Some(ClassId(301)));
    assert_eq!(
        model.extensions["serwalker.function.74"]["object_store_slots"],
        json!(["first_slot", "second_slot"])
    );

    // a class the model does not have still disputes the slot's name
    let stub = model.function(FunctionId(75)).unwrap();
    assert!(stub.name.is_none());
    assert!(stub.owner.is_none());
    let extension = &model.extensions["serwalker.function.75"];
    assert_eq!(extension["owner_class_cid"], 302);
    assert_eq!(extension["object_store_slots"], json!(["lone_slot"]));
}

#[test]
fn a_code_that_a_function_claims_is_not_reported_a_second_time() {
    let model = stub_model();
    // Code 70 is also referenced by the slot `claimed_stub`; Function 80 owns it
    assert!(model.function(FunctionId(70)).is_none());
    assert!(model.function(FunctionId(71)).is_none());
    assert_eq!(
        model.function(FunctionId(80)).unwrap().name_text(),
        Some("run")
    );
    let claimed: Vec<_> = model
        .functions
        .iter()
        .filter(|function| function.code_id == CodeId(1))
        .collect();
    assert_eq!(claimed.len(), 2, "only Functions 80 and 81 report Code 70");
    assert_eq!(
        model
            .codes
            .iter()
            .filter(|code| code.range.start_va == 0x1000 + 16)
            .count(),
        1
    );
    assert!(model
        .functions
        .iter()
        .all(|function| function.name_text() != Some("claimed_stub")));
}

#[test]
fn a_function_the_compiler_dropped_is_reported_without_a_name() {
    // Code indices 1..=3 are discarded and Functions 80..=82 use 1 and 2
    let (mut snapshot, instructions) = fixture_with(
        &[
            100, // 70: the class id of a dropped Function
            101, // 71: another class id
            60,  // 72: owned by a Type
        ],
        &[],
        &[],
        false,
        3,
    );
    let mint_cid = ClassKind::Mint as u32;
    snapshot
        .data_profile
        .class_kind_to_cid
        .insert(ClassKind::Mint, mint_cid);
    let mut mints = MintCluster::default();
    mints.first_ref_id = 100;
    mints.objs = [ClassKind::Function, ClassKind::Type]
        .into_iter()
        .map(|kind| {
            Box::new(Mint {
                value: kind as i64,
                ..Default::default()
            })
        })
        .collect();
    mints.set_metadata(0, mint_cid, false, false);
    snapshot.clusters.insert(mint_cid << 2, Box::new(mints));
    snapshot.num_objects = 101;

    let mut model = empty_model_with_image(instructions.image_size);
    produce_model_object_info(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);
    validate_model(&model);

    let ids: Vec<u32> = model
        .functions
        .iter()
        .map(|function| function.id.0)
        .collect();
    assert_eq!(ids, [70, 80, 81, 82, 104]);
    for (id, start_va) in [(70, 0x1000 + 64), (104, 0x1000 + 48)] {
        let function = model.function(FunctionId(id)).unwrap();
        assert!(function.name.is_none());
        assert!(function.owner.is_none());
        let range = &model.code(function.code_id).unwrap().range;
        assert_eq!((range.start_va, range.size), (start_va, 16));
    }
}

#[test]
fn a_code_that_collides_with_a_function_reference_id_is_rejected() {
    let (mut snapshot, instructions) = stub_fixture();
    // Function 80 now sits where the Code object 72 is numbered
    snapshot
        .get_cluster_mut::<FunctionCluster>(ClassKind::Function)
        .unwrap()
        .first_ref_id = 72;
    let mut model = empty_model_with_image(instructions.image_size);
    let error = produce_model_object_info(&mut model, &snapshot, &instructions)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("is also a Function object reference ID"),
        "unexpected error {error}"
    );
}

// Field pool entries

/// Adds `cluster` for `kind` to the snapshot and keeps the clusters in numbering order.
fn add_cluster(snapshot: &mut DataSnapshot, kind: ClassKind, mut cluster: Box<dyn Cluster>) {
    cluster.set_metadata(0, kind as u32, false, false);
    snapshot.clusters.insert((kind as u32) << 2, cluster);
    snapshot.cluster_order = snapshot.clusters.keys().copied().collect();
    snapshot
        .cluster_order
        .sort_by_key(|key| snapshot.clusters[key].first_ref_id());
}

/// The default fixture plus the top-level class `::` (CID 303, reference ID 43),
/// a PatchClass (reference ID 100) that wraps Child, and six Fields (110..=115),
/// as the six entries of its object pool.
fn field_pool_model() -> ProgramModel {
    let (mut snapshot, instructions) = fixture();
    snapshot
        .get_cluster_mut::<_StringCluster>(ClassKind::_String)
        .unwrap()
        .objs
        .push(Box::new(_String {
            code_units: "::".encode_utf16().collect(),
            internal_str: "::".into(),
            ..Default::default()
        }));
    snapshot
        .get_cluster_mut::<ClassCluster>(ClassKind::Class)
        .unwrap()
        .objs
        .push(Box::new(Class {
            id: 303,
            name: 17,
            library: 30,
            super_type: 1,
            ..Default::default()
        }));
    let patch_cid: u32 = 600;
    snapshot
        .data_profile
        .class_kind_to_cid
        .insert(ClassKind::PatchClass, patch_cid);
    snapshot
        .data_profile
        .cid_map
        .insert(patch_cid, ClassKind::PatchClass);
    let mut patch_classes = PatchClassCluster::default();
    patch_classes.first_ref_id = 100;
    patch_classes.objs = vec![Box::new(PatchClass {
        wrapped_class: 40,
        ..Default::default()
    })];
    patch_classes.set_metadata(0, patch_cid, false, false);
    snapshot
        .clusters
        .insert(patch_cid << 2, Box::new(patch_classes));
    let mut fields = FieldCluster::default();
    fields.first_ref_id = 110;
    // (name, owner): `run` in Child, in `::`, in a PatchClass of Child, with a null
    // owner and with an owner whose name does not resolve; then a name that
    // does not resolve
    fields.objs = [(14, 40), (14, 43), (14, 100), (14, 1), (14, 42), (1, 40)]
        .into_iter()
        .map(|(name, owner)| {
            Box::new(Field {
                name,
                owner,
                ..Default::default()
            })
        })
        .collect();
    add_cluster(&mut snapshot, ClassKind::Field, Box::new(fields));
    snapshot.cluster_order.push(patch_cid << 2);
    snapshot
        .cluster_order
        .sort_by_key(|key| snapshot.clusters[key].first_ref_id());
    snapshot.build_class_table().unwrap();
    let pool = snapshot
        .get_cluster_mut::<ObjectPoolCluster>(ClassKind::ObjectPool)
        .unwrap();
    let references: Vec<u32> = (110..=115).collect();
    pool.objs[0].length = references.len();
    pool.objs[0].entries = references
        .into_iter()
        .map(|reference_id| ObjectPoolEntry {
            entry_bits: 0,
            value: ObjectPoolEntryValue::TaggedObjectRef(reference_id),
            extra_properties: Default::default(),
        })
        .collect();

    let mut model = empty_model();
    produce_model_object_pool(&mut model, &snapshot, &instructions).unwrap();
    finish_model(&mut model);
    validate_model(&model);
    model
}

#[test]
fn a_field_pool_entry_shows_its_class_and_name_not_its_reference_id() {
    let model = field_pool_model();
    let entries = &model.object_pool.entries;
    for (index, value) in [(0, "Child.run"), (2, "Child.run")] {
        assert_eq!(entries[index].kind, PoolEntryKind::Field, "entry {index}");
        assert_eq!(
            entries[index].value.as_deref(),
            Some(value),
            "entry {index}"
        );
        assert_eq!(entries[index].provenance, Provenance::Exact);
        assert_eq!(entries[index].target_va, None);
    }
}

#[test]
fn a_top_level_field_or_one_with_an_unresolved_owner_shows_its_bare_name() {
    let model = field_pool_model();
    let entries = &model.object_pool.entries;
    // the owner is `::`, a null, and a class whose name does not resolve
    for index in [1, 3, 4] {
        assert_eq!(entries[index].kind, PoolEntryKind::Field, "entry {index}");
        assert_eq!(
            entries[index].value.as_deref(),
            Some("run"),
            "entry {index}"
        );
    }
}

#[test]
fn a_field_whose_name_does_not_resolve_is_undecoded() {
    let model = field_pool_model();
    let entry = &model.object_pool.entries[5];
    assert_eq!(entry.kind, PoolEntryKind::Undecoded);
    assert!(entry.value.is_none());
    assert_eq!(
        model.extensions["serwalker.pool.5"]["cid"],
        ClassKind::Field as u32
    );
}

// VM data snapshot as the source of the isolate's base objects

fn isolate_on_vm_of_two_strings() -> DataSnapshot {
    DataSnapshot::synthetic_with_strings(SnapshotScope::Isolate, VM_BASE_OBJECTS + 2, &["own"])
}

fn vm_region(bytes: &[u8]) -> [AdapterRegionInput<'_>; 1] {
    [AdapterRegionInput {
        region: InputRegionName::VmData,
        bytes,
        virtual_address: None,
    }]
}

/// Runs the base-object resolution the way `walk_snapshot` does and returns the
/// whole error chain, which must name the failed invariant. The isolate snapshot
/// must stay as it was.
fn rejection(regions: &[AdapterRegionInput<'_>], mut isolate: DataSnapshot) -> String {
    let own_ref_id = u32::try_from(isolate.num_base_objects + 1).unwrap();
    let error = crate::resolve_base_objects(regions, vm_profile(), &mut isolate)
        .expect_err("the VM data snapshot must be rejected");
    assert!(isolate.snapshot_for_ref_id(4).is_none());
    assert_eq!(
        isolate
            .cluster_by_ref_id(own_ref_id)
            .unwrap()
            .map(|cluster| cluster.first_ref_id()),
        Some(own_ref_id),
        "the isolate's own objects must keep resolving"
    );
    format!("{error:#}")
}

#[test]
fn a_valid_vm_region_resolves_base_objects() {
    let bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &encoded_roots(&[4, 5, 3]));
    let mut isolate = isolate_on_vm_of_two_strings();
    crate::resolve_base_objects(&vm_region(&bytes), vm_profile(), &mut isolate).unwrap();
    let owner = isolate.snapshot_for_ref_id(5).unwrap();
    assert!(
        !std::ptr::eq(owner, &isolate),
        "base reference 5 is the VM's"
    );
}

#[test]
fn an_absent_vm_region_is_rejected() {
    let error = rejection(&[], isolate_on_vm_of_two_strings());
    assert!(
        error.contains("the VM data region is required")
            && error.contains("The vm_data stream was not found!"),
        "unexpected error {error}"
    );
}

#[test]
fn an_undecodable_vm_region_is_rejected() {
    let mut bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &encoded_roots(&[4]));
    bytes.truncate(bytes.len() - 6);
    let error = rejection(&vm_region(&bytes), isolate_on_vm_of_two_strings());
    assert!(
        error.contains("parse the VM data snapshot"),
        "unexpected error {error}"
    );
}

#[test]
fn a_vm_region_with_roots_outside_the_object_range_is_rejected() {
    let bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &encoded_roots(&[4, 6]));
    let error = rejection(&vm_region(&bytes), isolate_on_vm_of_two_strings());
    assert!(
        error.contains("VM root reference 6 is outside 1..=5"),
        "unexpected error {error}"
    );
}

#[test]
fn a_vm_region_that_does_not_match_the_isolate_base_count_is_rejected() {
    let bytes = vm_data_bytes(&vm_header(2), &["==", "add"], &encoded_roots(&[4]));
    let isolate =
        DataSnapshot::synthetic_with_strings(SnapshotScope::Isolate, VM_BASE_OBJECTS + 3, &["own"]);
    let error = rejection(&vm_region(&bytes), isolate);
    assert!(
        error.contains("isolate snapshot declares 6 base objects, but the VM snapshot has 5"),
        "unexpected error {error}"
    );
}

#[test]
fn a_vm_region_from_another_build_is_rejected() {
    let header = Header {
        version: "0".repeat(constants::VERSION_HASH_LENGTH),
        ..vm_header(2)
    };
    let bytes = vm_data_bytes(&header, &["==", "add"], &encoded_roots(&[4]));
    let error = rejection(&vm_region(&bytes), isolate_on_vm_of_two_strings());
    assert!(error.contains("version hash"), "unexpected error {error}");
}

#[test]
fn the_partial_domain_note_says_which_references_stay_unresolved() {
    let mut split = empty_model();
    let vm_data = InputRegion {
        region: InputRegionName::VmData,
        size: 1,
        sha256: Sha256Digest::of(b"v"),
        virtual_address: None,
        executable: false,
    };
    split.input.regions.insert(0, vm_data);
    for (mut model, unresolved) in [
        (split, "those to VM code and deferred units are not"),
        (
            empty_model(),
            "deferred units and to the objects the Dart runtime creates are not resolved",
        ),
    ] {
        model.libraries.push(flutterdec_adapter::model::Library {
            id: LibraryId(1),
            uri: "package:one/a.dart".into(),
            display_name: None,
            provenance: flutterdec_adapter::model::Provenance::Exact,
        });
        finish_model(&mut model);
        let notes: Vec<_> = model
            .diagnostics
            .iter()
            .filter(|d| d.code == DiagnosticCode::DomainPartiallyRecovered)
            .collect();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].severity, DiagnosticSeverity::Info);
        assert!(notes[0].message.contains(unresolved));
        validate_model(&model);
    }
}

/// Walks the pinned LocalSend 1.17.0 fixture (Dart 3.5), with or without its VM
/// data region, and checks that a model that is returned passes host validation.
fn walk_real_snapshot(with_vm_data: bool) -> anyhow::Result<ProgramModel> {
    use std::path::PathBuf;

    let libapp_path = PathBuf::from(std::env::var_os("SERWALKER_TEST_LIBAPP").unwrap());
    let profile_path = PathBuf::from(std::env::var_os("SERWALKER_TEST_PROFILE").unwrap());
    let bundle = flutterdec_loader::load_snapshot_bundle(&libapp_path).unwrap();
    let digest = Sha256Digest::of(&std::fs::read(&profile_path).unwrap());
    let producer = Producer {
        id: "serwalker-test".into(),
        version: "test".into(),
        artifact_sha256: Sha256Digest::of(b"serwalker-test"),
        trust: ProducerTrust::Untrusted,
    };
    let all_regions = [
        (InputRegionName::VmData, &bundle.vm_data[..], None),
        (InputRegionName::IsolateData, &bundle.isolate_data[..], None),
        (
            InputRegionName::VmInstructions,
            &bundle.vm_instr[..],
            Some(bundle.vm_instr_va),
        ),
        (
            InputRegionName::IsolateInstructions,
            &bundle.isolate_instr[..],
            Some(bundle.isolate_instr_va),
        ),
    ];
    let regions: Vec<_> = all_regions
        .iter()
        .filter(|(region, bytes, _)| {
            !bytes.is_empty() && (with_vm_data || *region != InputRegionName::VmData)
        })
        .map(|&(region, bytes, virtual_address)| AdapterRegionInput {
            region,
            bytes,
            virtual_address,
        })
        .collect();
    let model = crate::walk_snapshot(&crate::SnapshotInput {
        identity: &bundle.identity,
        regions: &regions,
        producer: &producer,
        compatibility: None,
        profile_path: &profile_path,
        profile_sha256: &digest,
    })?;
    validate_model(&model);
    Ok(model)
}

/// Counts measured on the pinned LocalSend 1.17.0 fixture (Dart 3.5).
#[test]
#[ignore = "requires SERWALKER_TEST_LIBAPP and SERWALKER_TEST_PROFILE"]
fn v5_real_snapshot_resolves_base_objects_through_the_vm_snapshot() {
    let model = walk_real_snapshot(true).unwrap();
    let classes_named = |name: &str| {
        model
            .classes
            .iter()
            .filter(|class| class.name == name)
            .count()
    };

    assert_eq!(model.libraries.len(), 1447);
    assert_eq!(model.classes.len(), 10048);
    assert_eq!(classes_named("Object"), 1);
    // ref 551 names 1447 top-level classes, one per library
    assert_eq!(classes_named("::"), 1447);
    assert_eq!(
        model
            .classes
            .iter()
            .filter(|class| class.super_class.is_some())
            .count(),
        8599
    );
    // The Dart functions are the records with an exact name: the names of the
    // stubs are derived, or absent.
    let dart_functions: Vec<_> = model
        .functions
        .iter()
        .filter(|function| {
            function.name.as_ref().map(|name| name.provenance) != Some(Provenance::Derived)
                && function.owner.is_some()
        })
        .collect();
    assert_eq!(dart_functions.len(), 44991);
    assert!(
        dart_functions
            .iter()
            .all(|function| function.name.is_some()),
        "no function may stay unnamed because of a base reference"
    );
    let function_named = |name: &str| {
        dart_functions
            .iter()
            .filter(|function| function.name_text() == Some(name))
            .count()
    };
    assert_eq!(function_named("<anonymous closure>"), 3081);
    assert_eq!(function_named("=="), 356);
    assert_eq!(
        model
            .object_pool
            .entries
            .iter()
            .filter(|entry| entry.kind == PoolEntryKind::String)
            .count(),
        25067
    );
}

/// A run without the VM data region is an error, not a model with unresolved names.
#[test]
#[ignore = "requires SERWALKER_TEST_LIBAPP and SERWALKER_TEST_PROFILE"]
fn v5_real_snapshot_without_the_vm_region_is_rejected() {
    let error = walk_real_snapshot(false).expect_err("a model was returned");
    let error = format!("{error:#}");
    assert!(
        error.contains("the VM data region is required")
            && error.contains("The vm_data stream was not found!"),
        "unexpected error {error}"
    );
}

/// Counts measured on the pinned LocalSend 1.17.0 fixture (Dart 3.5).
#[test]
#[ignore = "requires SERWALKER_TEST_LIBAPP and SERWALKER_TEST_PROFILE"]
fn v5_real_snapshot_reports_code_stubs_and_names_field_pool_entries() {
    let model = walk_real_snapshot(true).unwrap();
    let body = |function: &flutterdec_adapter::model::Function| {
        model
            .code(function.code_id)
            .expect("a function without code")
    };
    let at = |va: u64| {
        let mut found = model
            .functions
            .iter()
            .filter(|function| body(function).range.start_va == va);
        let function = found
            .next()
            .unwrap_or_else(|| panic!("no record at {va:#x}"));
        assert!(found.next().is_none(), "two records at {va:#x}");
        function
    };

    // Dart functions have an exact name and an owner. The other records are the
    // code that no Function owns: 74 ObjectStore stubs (no owner) and 6,374
    // allocation stubs (an owner). 964 Type-owned, 5 cid-50-owned and 13 more
    // null-owner Code objects that no slot references have no name in the
    // snapshot and are not reported.
    let is_derived = |function: &&flutterdec_adapter::model::Function| {
        function.name.as_ref().map(|name| name.provenance) == Some(Provenance::Derived)
    };
    let derived: Vec<_> = model.functions.iter().filter(is_derived).collect();
    let object_store_stubs: Vec<_> = derived.iter().filter(|f| f.owner.is_none()).collect();
    let allocation_stubs: Vec<_> = derived.iter().filter(|f| f.owner.is_some()).collect();
    assert_eq!(object_store_stubs.len(), 74);
    assert_eq!(allocation_stubs.len(), 6374);
    assert_eq!(model.functions.len(), 44991 + 74 + 6374);
    assert!(model
        .functions
        .iter()
        .all(|function| function.name.is_some()));
    assert!(allocation_stubs
        .iter()
        .all(|stub| stub.name_text().unwrap().starts_with("allocate_")));
    // A call site gets the stub's name only if the start is a listed entry that no
    // other record reaches.
    let shared = FunctionAddressIndex::new(&model, &model.functions).ambiguous_addresses();
    for stub in &derived {
        let code = body(stub);
        let start = code.range.start_va;
        assert!(code
            .entry_points
            .iter()
            .any(|point| point.va == start && point.has_kind(CodeEntryPointKind::Entry)));
        assert!(!shared.contains(&start), "{start:#x} is shared");
    }
    assert!(
        !model
            .extensions
            .keys()
            .any(|key| key.starts_with("serwalker.function.")),
        "every record resolved its name and owner"
    );

    let array_stub = at(0xd51b44);
    assert_eq!(array_stub.name_text(), Some("allocate_array_stub"));
    assert_eq!(array_stub.owner, None);

    let sized_box = at(0x65d2c4);
    assert_eq!(sized_box.name_text(), Some("allocate_SizedBox"));
    assert_eq!(
        sized_box.name.as_ref().unwrap().provenance,
        Provenance::Derived
    );
    assert_eq!(
        model.class(sized_box.owner.unwrap()).unwrap().name,
        "SizedBox"
    );

    let barrier = at(0xd50244);
    assert_eq!(barrier.name_text(), Some("write_barrier_wrappers_stub"));
    assert_eq!(body(barrier).range.size, 0x280);
    assert_eq!(barrier.owner, None);

    // Field pool entries name the field, not its reference ID.
    let fields: Vec<_> = model
        .object_pool
        .entries
        .iter()
        .filter(|entry| entry.kind == PoolEntryKind::Field)
        .collect();
    assert_eq!(fields.len(), 4620);
    assert_eq!(
        fields
            .iter()
            .filter(|entry| entry.value.as_ref().unwrap().contains('.'))
            .count(),
        4413,
        "qualified `<class>.<field>` names; the other 207 are bare"
    );
    assert!(fields.iter().all(|entry| {
        let value = entry.value.as_deref().unwrap();
        !value.is_empty() && !value.bytes().all(|byte| byte.is_ascii_digit())
    }));
    assert!(model
        .object_pool
        .entries
        .iter()
        .all(|entry| entry.kind != PoolEntryKind::Undecoded
            || model.extensions[&format!("serwalker.pool.{}", entry.index)]["cid"]
                != ClassKind::Field as u32));
    let entry = &model.object_pool.entries[1101];
    assert_eq!(entry.kind, PoolEntryKind::Field);
    assert_eq!(entry.value.as_deref(), Some("LocaleSettings.instance"));
    assert_eq!(entry.provenance, Provenance::Exact);
}

/// The offset 25768 comes from the call sites that print as `sel25768`, not from the
/// table, so a table read wrong would not lead to a `toString` of the right class.
#[test]
#[ignore = "requires SERWALKER_TEST_LIBAPP and SERWALKER_TEST_PROFILE"]
fn v5_real_snapshot_dispatch_table_leads_to_named_functions() {
    let model = walk_real_snapshot(true).unwrap();
    let table = &model.extensions["serwalker.dispatch_table"];
    assert_eq!(table["length"], 118_395);
    let runs: Vec<(u32, u32, u32)> = serde_json::from_value(table["runs"].clone()).unwrap();
    assert_eq!(runs.iter().map(|(_, count, _)| count).sum::<u32>(), 89_474);

    let mut functions = std::collections::HashMap::<u32, Vec<_>>::new();
    for function in &model.functions {
        functions
            .entry(function.code_id.0)
            .or_default()
            .push(function);
    }
    assert!(runs.iter().all(|(_, _, code)| functions.contains_key(code)));

    let duration = model.classes.iter().find(|c| c.name == "Duration").unwrap();
    let slot = 25_768 + duration.id.0;
    let (_, _, code) = runs
        .iter()
        .find(|(first, count, _)| (*first..first + count).contains(&slot))
        .unwrap();
    let [target] = functions[code][..] else {
        panic!("Duration.toString shares its code");
    };
    assert_eq!(target.name_text(), Some("toString"));
    assert_eq!(target.owner, Some(duration.id));
}
