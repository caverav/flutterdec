/// Every `bl` and `b` in `code`, loaded at `base_va`, as address, mnemonic and
/// target. Words are read one by one: a `libapp.so` text section starts with
/// snapshot headers, and Capstone stops at the first word that is no
/// instruction.
fn direct_branches(
    code: &[u8],
    base_va: u64,
) -> impl Iterator<Item = (u64, &'static str, u64)> + '_ {
    code.chunks_exact(4)
        .zip(0u64..)
        .filter_map(move |(word, idx)| {
            let word = u32::from_le_bytes(word.try_into().ok()?);
            let mnemonic = match word >> 26 {
                0b10_0101 => "bl",
                0b00_0101 => "b",
                _ => return None,
            };
            let va = base_va.wrapping_add(idx * 4);
            let offset = i64::from((word << 6) as i32 >> 4);
            Some((va, mnemonic, va.wrapping_add_signed(offset)))
        })
}

fn resolve_target(
    symbols: &BTreeMap<u64, String>,
    target_va: u64,
    nearest_max_distance: u64,
) -> ResolvedTarget {
    if let Some(name) = symbols.get(&target_va) {
        return ResolvedTarget {
            kind: MatchKind::Exact,
            symbol_name: Some(name.clone()),
            symbol_va: Some(target_va),
            symbol_offset: Some(0),
        };
    }

    if let Some((sym_va, sym_name)) = symbols.range(..=target_va).next_back() {
        let delta = target_va - *sym_va;
        if delta <= nearest_max_distance {
            return ResolvedTarget {
                kind: MatchKind::Nearest,
                symbol_name: Some(sym_name.clone()),
                symbol_va: Some(*sym_va),
                symbol_offset: Some(delta as i64),
            };
        }
    }

    ResolvedTarget {
        kind: MatchKind::Unresolved,
        symbol_name: None,
        symbol_va: None,
        symbol_offset: None,
    }
}

fn write_callsites_tsv(path: &Path, callsites: &[CallSite]) -> Result<()> {
    let mut out = String::new();
    out.push_str(
        "call_va\tsection\tmnemonic\ttarget_va\tmatch\tsymbol\tsymbol_va\tsymbol_offset\n",
    );

    for c in callsites {
        let symbol = c.symbol_name.as_deref().unwrap_or("-");
        let symbol_va = c
            .symbol_va
            .map(|v| format!("0x{v:x}"))
            .unwrap_or_else(|| "-".to_string());
        let symbol_off = c
            .symbol_offset
            .map(|v| format!("{v}"))
            .unwrap_or_else(|| "-".to_string());

        out.push_str(&format!(
            "0x{:x}\t{}\t{}\t0x{:x}\t{}\t{}\t{}\t{}\n",
            c.call_va,
            c.section,
            c.mnemonic,
            c.target_va,
            c.match_kind.as_str(),
            symbol,
            symbol_va,
            symbol_off
        ));
    }

    fs::write(path, out).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}
