use super::*;
use goblin::elf::header::EM_AARCH64;

#[test]
fn resolves_exact_before_nearest() {
    let mut syms = BTreeMap::new();
    syms.insert(0x1000, "foo".to_string());
    syms.insert(0x1100, "bar".to_string());

    let exact = resolve_target(&syms, 0x1100, 0x200);
    assert!(matches!(exact.kind, MatchKind::Exact));
    assert_eq!(exact.symbol_name.as_deref(), Some("bar"));

    let near = resolve_target(&syms, 0x1120, 0x40);
    assert!(matches!(near.kind, MatchKind::Nearest));
    assert_eq!(near.symbol_name.as_deref(), Some("bar"));
    assert_eq!(near.symbol_offset, Some(0x20));

    let far = resolve_target(&syms, 0x2000, 0x10);
    assert!(matches!(far.kind, MatchKind::Unresolved));
}

#[test]
fn loads_symbol_target_symbols_and_filters_match_kind() {
    let tmp = std::env::temp_dir().join(format!(
        "flutterdec_symbol_map_test_{}_{}.json",
        std::process::id(),
        std::thread::current().name().unwrap_or("t")
    ));

    let data = serde_json::json!([
        {
            "target_va": 4096,
            "call_count": 1,
            "match_kind": "exact",
            "symbol_name": "ExactFn",
            "symbol_va": 4096,
            "symbol_offset": 0
        },
        {
            "target_va": 8192,
            "call_count": 1,
            "match_kind": "nearest",
            "symbol_name": "NearFn",
            "symbol_va": 8160,
            "symbol_offset": 32
        },
        {
            "target_va": 12288,
            "call_count": 1,
            "match_kind": "unresolved",
            "symbol_name": null,
            "symbol_va": null,
            "symbol_offset": null
        }
    ]);
    fs::write(&tmp, serde_json::to_vec(&data).expect("json")).expect("write symbol map fixture");

    let targets = HashSet::from([0x1000, 0x2000, 0x3000, 0x4000]);
    let exact_only =
        load_symbol_target_symbols(&tmp, false, &targets).expect("load exact symbols");
    assert_eq!(exact_only.get(&0x1000).map(String::as_str), Some("ExactFn"));
    assert!(!exact_only.contains_key(&0x2000));

    let with_near = load_symbol_target_symbols(&tmp, true, &targets).expect("load near symbols");
    assert_eq!(with_near.get(&0x1000).map(String::as_str), Some("ExactFn"));
    assert_eq!(with_near.get(&0x2000).map(String::as_str), Some("NearFn"));
    assert!(!with_near.contains_key(&0x3000));

    // One target the binary never calls is enough: the map is of another library.
    let other_library = HashSet::from([0x1000, 0x2000]);
    let err = load_symbol_target_symbols(&tmp, false, &other_library).expect_err("other library");
    assert!(err.to_string().contains("0x3000"), "{err}");

    let _ = fs::remove_file(tmp);
}

#[test]
fn reads_direct_branches_past_words_that_are_no_instruction() {
    let code: Vec<u8> = [
        0xffff_ffff_u32, // no instruction
        0x9400_0004,     // bl +0x10
        0x17ff_ffff,     // b -4
        0x5400_0040,     // b.eq +8, no direct call
        0xd65f_03c0,     // ret
    ]
    .iter()
    .flat_map(|word| word.to_le_bytes())
    .collect();
    let branches: Vec<_> = direct_branches(&code, 0x1000).collect();
    assert_eq!(branches, [(0x1004, "bl", 0x1014), (0x1008, "b", 0x1004)]);
}

/// An ARM64 ELF with one function symbol, one `bl` to it and a build id.
fn elf_with_symbol(build_id: Option<[u8; 4]>, name: &str) -> Vec<u8> {
    let mut note: Vec<u8> = Vec::new();
    if let Some(id) = build_id {
        for word in [4u32, 4, 3] {
            note.extend(word.to_le_bytes());
        }
        note.extend(b"GNU\0");
        note.extend(id);
    }
    let text = [0x9400_0001u32, 0xd65f_03c0].map(u32::to_le_bytes).concat();
    let mut symtab = vec![0u8; 24];
    symtab.extend(1u32.to_le_bytes());
    symtab.extend([STT_FUNC, 0, 2, 0]);
    symtab.extend(0x1004u64.to_le_bytes());
    symtab.extend(4u64.to_le_bytes());
    let strtab = format!("\0{name}\0").into_bytes();
    let shstrtab = b"\0.note.gnu.build-id\0.text\0.symtab\0.strtab\0".to_vec();

    // (name, type, flags, address, content, link, entry size)
    let sections = [
        (1u32, 7u32, 2u64, 0u64, note.as_slice(), 0u32, 0u64),
        (20, 1, 6, 0x1000, text.as_slice(), 0, 0),
        (26, 2, 0, 0, symtab.as_slice(), 4, 24),
        (34, 3, 0, 0, strtab.as_slice(), 0, 0),
        (34, 3, 0, 0, shstrtab.as_slice(), 0, 0),
    ];
    let mut body: Vec<u8> = Vec::new();
    let mut headers = vec![0u8; 64];
    for (name, kind, flags, addr, content, link, entry_size) in sections {
        headers.extend(name.to_le_bytes());
        headers.extend(kind.to_le_bytes());
        for word in [flags, addr, 64 + body.len() as u64, content.len() as u64] {
            headers.extend(word.to_le_bytes());
        }
        headers.extend(link.to_le_bytes());
        headers.extend(0u32.to_le_bytes());
        headers.extend(1u64.to_le_bytes());
        headers.extend(entry_size.to_le_bytes());
        body.extend(content);
    }

    let mut elf = b"\x7fELF\x02\x01\x01".to_vec();
    elf.resize(16, 0);
    elf.extend(3u16.to_le_bytes());
    elf.extend(EM_AARCH64.to_le_bytes());
    elf.extend(1u32.to_le_bytes());
    for word in [0, 0, 64 + body.len() as u64] {
        elf.extend(word.to_le_bytes());
    }
    elf.extend(0u32.to_le_bytes());
    for half in [64u16, 0, 0, 64, 6, 5] {
        elf.extend(half.to_le_bytes());
    }
    elf.extend(body);
    elf.extend(headers);
    elf
}

#[test]
fn symbols_are_loaded_only_from_the_build_they_describe() {
    let td = tempfile::tempdir().expect("tempdir");
    let path = td.path().join("unstripped.so");
    fs::write(&path, elf_with_symbol(Some([0xab, 0xcd, 0, 1]), "Foo_bar")).expect("write elf");

    let symbols = load_elf_function_symbols(&path, Some("abcd0001")).expect("same build");
    assert_eq!(symbols, BTreeMap::from([(0x1004, "Foo_bar".to_string())]));
    load_elf_function_symbols(&path, Some("abcd0002")).expect_err("another build");
    load_elf_function_symbols(&path, None).expect_err("libapp.so without a build id");

    fs::write(&path, elf_with_symbol(None, "Foo_bar")).expect("write elf");
    load_elf_function_symbols(&path, None).expect_err("no build id on either side");
}

#[test]
fn only_a_matching_pair_is_mapped_and_registered() {
    let td = tempfile::tempdir().expect("tempdir");
    let stripped = td.path().join("stripped.so");
    let unstripped = td.path().join("unstripped.so");
    let cache_root = td.path().join("symbols");
    fs::write(&stripped, elf_with_symbol(Some([1; 4]), "")).expect("write stripped");
    let opt = SymbolMapOptions {
        out_dir: td.path().join("out"),
        include_branches: false,
        nearest_max_distance: 0,
        require_exec_match: false,
        local_cache_root: Some(cache_root.clone()),
    };

    fs::write(&unstripped, elf_with_symbol(Some([2; 4]), "Foo_bar")).expect("write unstripped");
    run_symbol_map(&stripped, &unstripped, &opt).expect_err("another build");
    assert!(!opt.out_dir.exists() && !cache_root.exists());

    fs::write(&unstripped, elf_with_symbol(Some([1; 4]), "Foo_bar")).expect("write unstripped");
    let report = run_symbol_map(&stripped, &unstripped, &opt).expect("map");
    assert_eq!(report.exact_symbol_hits, 1);
    let resolution =
        resolve_local_symbol_cache_paths(&cache_root, "arm64", "01010101").expect("resolve");
    assert_eq!(resolution.paths.len(), 1);

    // A split symbol file in place of the binary: its .text is SHT_NOBITS.
    let mut split = elf_with_symbol(Some([1; 4]), "Foo_bar");
    let text_type = split.len() - 4 * 64 + 4;
    split[text_type] = 8;
    fs::write(&stripped, split).expect("write split");
    run_symbol_map(&stripped, &unstripped, &opt).expect_err("no code to scan");
}

#[test]
fn resolves_local_symbol_cache_by_build_id() {
    let td = tempfile::tempdir().expect("tempdir");
    let repo_root = td.path();
    let build_id_path = repo_root.join("symbols/by-build-id/abc123/symbol_target_summary.json");
    fs::create_dir_all(build_id_path.parent().expect("build-id dir")).expect("mkdir build-id");
    fs::write(&build_id_path, "[]").expect("write build-id target summary");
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
    let cache_root = repo_root.join("symbols");
    write_local_symbol_cache_manifest(&cache_root, &manifest).expect("manifest");

    let hit = resolve_local_symbol_cache_paths(&cache_root, "arm64", "ABC123").expect("resolve");
    assert_eq!(hit.match_kind.as_deref(), Some("build_id"));
    assert_eq!(hit.paths, vec![build_id_path]);

    let miss = resolve_local_symbol_cache_paths(&cache_root, "arm64", "other").expect("resolve");
    assert!(miss.paths.is_empty());
    assert!(miss.match_kind.is_none());
}
