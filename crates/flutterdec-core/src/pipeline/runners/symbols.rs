use flutterdec_adapter::model::{Function, PoolEntryKind, PoolIndexSpace, ProgramModel, Provenance};
use flutterdec_decompiler::{is_library_top_level_class, PoolSemanticHint};
use flutterdec_disasm_arm64::ProgramHints;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct PoolMetadataStats {
    pub(super) total_entries: usize,
    /// Whether the indexes mean hardware slots. `false` makes every count below
    /// a description of the producer's list, not of the snapshot's pool.
    pub(super) addressable: bool,
    pub(super) with_target_va: usize,
    pub(super) with_selector: usize,
    pub(super) with_value: usize,
    pub(super) heuristic: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SymbolNameQuality {
    Placeholder,
    Heuristic,
    External,
    Exact,
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct SymbolMergeStats {
    pub(super) inserted: usize,
    pub(super) replaced: usize,
    pub(super) skipped: usize,
    pub(super) replaced_to_placeholder: usize,
    pub(super) replaced_to_heuristic: usize,
    pub(super) replaced_to_external: usize,
    pub(super) replaced_to_exact: usize,
}

impl SymbolMergeStats {
    fn record_replacement(&mut self, quality: SymbolNameQuality) {
        self.replaced += 1;
        match quality {
            SymbolNameQuality::Placeholder => self.replaced_to_placeholder += 1,
            SymbolNameQuality::Heuristic => self.replaced_to_heuristic += 1,
            SymbolNameQuality::External => self.replaced_to_external += 1,
            SymbolNameQuality::Exact => self.replaced_to_exact += 1,
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct SymbolQualityCounts {
    pub(super) placeholder: usize,
    pub(super) heuristic: usize,
    pub(super) external: usize,
    pub(super) exact: usize,
}

impl SymbolQualityCounts {
    fn bump(&mut self, quality: SymbolNameQuality) {
        match quality {
            SymbolNameQuality::Placeholder => self.placeholder += 1,
            SymbolNameQuality::Heuristic => self.heuristic += 1,
            SymbolNameQuality::External => self.external += 1,
            SymbolNameQuality::Exact => self.exact += 1,
        }
    }
}

/// Map a v4 name's provenance onto the symbol-quality lattice.
///
/// v3 carried a free-text `name_kind` that a producer could set to `"exact"`
/// for a guess. Provenance is a closed enum the model's own validation checks,
/// so the quality a name gets is now a consequence of how it was recovered.
pub(super) fn symbol_name_quality_from_provenance(provenance: Provenance) -> SymbolNameQuality {
    match provenance {
        Provenance::Exact => SymbolNameQuality::Exact,
        Provenance::Derived => SymbolNameQuality::External,
        Provenance::Heuristic => SymbolNameQuality::Heuristic,
    }
}

pub(super) fn infer_symbol_name_quality(name: &str) -> SymbolNameQuality {
    if is_generic_symbol_name(name) {
        SymbolNameQuality::Placeholder
    } else if is_heuristic_canonical_symbol_name(name) {
        SymbolNameQuality::Heuristic
    } else {
        SymbolNameQuality::External
    }
}

/// Names recovered for the model's functions, before any external merge.
///
/// Built from the whole model, not from the run's selection: a function inside
/// the selection can call one the model named outside it, and dropping that name
/// printed `fn_0x...` for a function whose Dart name was in hand. The selection's
/// own records own their addresses, named or not, so widening the table cannot
/// rename a function the run already reports on, and the counters below stay
/// over the selection.
#[derive(Debug, Default)]
pub(super) struct ModelSymbolTable {
    pub(super) names: HashMap<u64, String>,
    /// Quality of `names`, keyed the same way.
    pub(super) quality: HashMap<u64, SymbolNameQuality>,
    /// Entry addresses of the run's selection, which is what the counters below
    /// describe.
    pub(super) selection_vas: HashSet<u64>,
    /// Selection functions renamed to a canonical `dart_*`/`flutter_*` form.
    pub(super) canonical_standard_count: usize,
}

pub(super) fn build_model_symbol_table(
    model: &ProgramModel,
    selection: &ProgramModel,
    canonical_model_symbols: bool,
) -> ModelSymbolTable {
    let selection_vas: HashSet<u64> = selection
        .functions
        .iter()
        .map(|f| f.code.start_va)
        .collect();
    let mut table = ModelSymbolTable::default();
    // The selection's records go first and own their addresses, named or not. The
    // rest of the model only names addresses outside it; at a shared one the first
    // record wins.
    let rest = model
        .functions
        .iter()
        .filter(|f| !selection_vas.contains(&f.code.start_va))
        .map(|f| (f, false));
    for (f, owns_address) in selection
        .functions
        .iter()
        .map(|f| (f, true))
        .chain(rest)
    {
        let va = f.code.start_va;
        // A function with no recovered name contributes no symbol. It gets an
        // address-derived label at emit time instead, so nothing downstream can
        // mistake `fn_0x1000` for something the snapshot said.
        let Some(model_name) = f.name_text() else {
            if owns_address {
                table.quality.insert(va, SymbolNameQuality::Placeholder);
            }
            continue;
        };
        let model_quality = f
            .name
            .as_ref()
            .map(|name| symbol_name_quality_from_provenance(name.provenance))
            .unwrap_or(SymbolNameQuality::Placeholder);
        let (resolved, resolved_quality) = if canonical_model_symbols {
            match canonical_standard_model_name(model, f) {
                Some(canonical) if canonical != model_name => {
                    if owns_address {
                        table.canonical_standard_count += 1;
                    }
                    (canonical, SymbolNameQuality::Heuristic)
                }
                _ => (model_name.to_string(), model_quality),
            }
        } else {
            (model_name.to_string(), model_quality)
        };
        if owns_address {
            table.names.insert(va, resolved);
            table.quality.insert(va, resolved_quality);
        } else {
            table.names.entry(va).or_insert(resolved);
            table.quality.entry(va).or_insert(resolved_quality);
        }
    }
    table.selection_vas = selection_vas;
    table
}

/// Name-quality mix of the functions the run reports on.
///
/// The count describes the run, not the whole table, so it is taken over the
/// addresses the run selected plus the disassembly entries it decoded, which is
/// what `counted_vas` holds.
pub(super) fn collect_selected_symbol_quality_counts(
    symbol_quality: &HashMap<u64, SymbolNameQuality>,
    counted_vas: &HashSet<u64>,
) -> SymbolQualityCounts {
    let mut counts = SymbolQualityCounts::default();
    for va in counted_vas {
        if let Some(quality) = symbol_quality.get(va) {
            counts.bump(*quality);
        }
    }
    counts
}

pub(super) fn merge_symbol_name(
    symbol_names: &mut HashMap<u64, String>,
    symbol_quality: &mut HashMap<u64, SymbolNameQuality>,
    va: u64,
    candidate: String,
    candidate_quality: Option<SymbolNameQuality>,
    stats: &mut SymbolMergeStats,
) {
    let candidate = normalize_external_symbol_name(&candidate);
    if candidate.is_empty() {
        return;
    }
    let candidate_quality =
        candidate_quality.unwrap_or_else(|| infer_symbol_name_quality(&candidate));

    match symbol_names.get(&va).cloned() {
        None => {
            symbol_names.insert(va, candidate);
            symbol_quality.insert(va, candidate_quality);
            stats.inserted += 1;
        }
        Some(existing_name) => {
            let existing_quality = symbol_quality
                .get(&va)
                .copied()
                .unwrap_or_else(|| infer_symbol_name_quality(&existing_name));
            symbol_quality.entry(va).or_insert(existing_quality);
            if candidate_quality > existing_quality {
                symbol_names.insert(va, candidate);
                symbol_quality.insert(va, candidate_quality);
                stats.record_replacement(candidate_quality);
            } else {
                stats.skipped += 1;
            }
        }
    }
}

pub(super) fn is_generic_symbol_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lowered = trimmed.to_ascii_lowercase();
    if lowered == "unknown"
        || lowered.starts_with("sub_")
        || lowered.starts_with("fn_0x")
        || lowered.starts_with("nullsub_")
        || lowered.starts_with("loc_")
        || lowered.starts_with("off_")
    {
        return true;
    }
    if let Some(rest) = lowered.strip_prefix("fun_") {
        let token = rest.strip_prefix("0x").unwrap_or(rest).trim_matches('_');
        if !token.is_empty() && token.chars().all(|c| c.is_ascii_hexdigit()) {
            return true;
        }
    }
    false
}

fn is_heuristic_canonical_symbol_name(name: &str) -> bool {
    name.starts_with("dart_") || name.starts_with("flutter_") || name.starts_with("package_")
}

/// Whether pool indexes can be joined against disassembly at all.
///
/// An ordinal pool's index is a position in the producer's own list, so joining
/// `pool[N]` from a `ldr` against it attaches an unrelated string. The whole
/// hint map is skipped rather than filtered, because the join key itself is the
/// thing that is meaningless.
fn pool_is_addressable(model: &ProgramModel) -> bool {
    model.object_pool.index_space == PoolIndexSpace::Hardware
}

/// Pool values the emitter may print as quoted literals.
///
/// Only `String` and `Selector` entries qualify. A `Field` entry's value is the
/// name of a field (the object pool holds the field itself, used for static and
/// late-field access), not a string a program loads, so it is kept out of this
/// map: everything that reads the map (the quoted `"..." /* pool[N] */` render,
/// string typing of the loaded local, selector inference) would otherwise treat
/// a field name as program text. Field names travel in
/// `PoolSemanticHint::field` instead and render as an annotation.
///
/// A `String` value is the string's own text and is kept verbatim: no trimming
/// and an empty string is allowed, because `""`, `" "` and `" - "` are distinct
/// constants and trimming would print a different one. A `Selector` value is a
/// name, so it is trimmed and must not be empty. Values over 256 bytes are
/// skipped for both.
pub(super) fn build_pool_value_hints(model: &ProgramModel) -> HashMap<u64, String> {
    let mut out = HashMap::new();
    if !pool_is_addressable(model) {
        return out;
    }
    for e in &model.object_pool.entries {
        if !matches!(e.kind, PoolEntryKind::String | PoolEntryKind::Selector) {
            continue;
        }
        let Some(value) = e.value.as_deref() else {
            continue;
        };
        let value = if e.kind == PoolEntryKind::Selector {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            value
        } else {
            value
        };
        if value.len() > 256 {
            continue;
        }
        out.insert(e.index, value.to_string());
    }
    out
}

/// The field name of a `Field` pool entry.
fn pool_field_name(e: &flutterdec_adapter::model::PoolEntry) -> Option<String> {
    e.value
        .as_deref()
        .map(str::trim)
        .filter(|_| e.kind == PoolEntryKind::Field)
        .filter(|v| !v.is_empty() && v.len() <= 256)
        .map(str::to_string)
}

/// The annotation text of an `Immediate` pool entry: the integer the model
/// reports, in decimal and, beyond 16 bits, in 64-bit hex.
///
/// The model cannot say whether the slot holds a boxed integer or a raw 64-bit
/// word (double bit patterns and bit masks are raw words), so the text states
/// the word and nothing about its type. Hex makes constants such as hash seeds
/// and masks recognisable; small values stay decimal because hex adds nothing.
/// A value that is not an integer gives no annotation. This is the only place
/// the text is formatted.
fn pool_immediate_annotation(e: &flutterdec_adapter::model::PoolEntry) -> Option<String> {
    if e.kind != PoolEntryKind::Immediate {
        return None;
    }
    let text = e.value.as_deref()?.trim();
    // The two's-complement bits of a negative value are what a raw word shows.
    let bits = match text.parse::<i64>() {
        Ok(v) => v as u64,
        Err(_) => text.parse::<u64>().ok()?,
    };
    if bits < 0x10000 {
        return Some(bits.to_string());
    }
    // `i64` first: a negative value prints its sign, a large one its unsigned form.
    match text.parse::<i64>() {
        Ok(v) => Some(format!("{v} (0x{bits:x})")),
        Err(_) => Some(format!("{bits} (0x{bits:x})")),
    }
}

/// Hints for a run that enabled value hints but not semantic hints: only what
/// is a pool value but not a string, the field names and the integer words. A
/// run that asked to see pool values sees them even though they are not in the
/// string map.
pub(super) fn build_pool_non_string_hints(model: &ProgramModel) -> HashMap<u64, PoolSemanticHint> {
    let mut out = HashMap::new();
    if !pool_is_addressable(model) {
        return out;
    }
    for e in &model.object_pool.entries {
        let field = pool_field_name(e);
        let immediate = pool_immediate_annotation(e);
        if field.is_some() || immediate.is_some() {
            out.insert(
                e.index,
                PoolSemanticHint {
                    field,
                    immediate,
                    ..PoolSemanticHint::default()
                },
            );
        }
    }
    out
}

pub(super) fn collect_pool_metadata_stats(model: &ProgramModel) -> PoolMetadataStats {
    let mut out = PoolMetadataStats {
        total_entries: model.object_pool.entries.len(),
        addressable: pool_is_addressable(model),
        ..PoolMetadataStats::default()
    };
    for e in &model.object_pool.entries {
        if e.target_va.is_some() {
            out.with_target_va += 1;
        }
        if e.kind == PoolEntryKind::Selector {
            out.with_selector += 1;
        }
        if e.value.is_some() {
            out.with_value += 1;
        }
        if e.provenance == Provenance::Heuristic {
            out.heuristic += 1;
        }
    }
    out
}

/// Semantic metadata per pool index, for the decompiler's call-intent pass.
///
/// Two sources feed it, in priority order, and neither can write into the
/// other: the function the entry points at, which is adapter-authored and
/// therefore authoritative, and the host's own hints, which fill in a selector
/// or owner the model never had. A hint never overrides a model fact.
pub(super) fn build_pool_semantic_hints(
    model: &ProgramModel,
    hints: &ProgramHints,
) -> HashMap<u64, PoolSemanticHint> {
    let mut out = HashMap::new();
    if !pool_is_addressable(model) {
        return out;
    }
    let function_meta = build_function_metadata_lookup(model);
    for e in &model.object_pool.entries {
        let fallback = e.target_va.and_then(|va| function_meta.get(&va)).cloned();
        let hint = e
            .target_va
            .and_then(|va| hints.iter().find(|h| h.target_va == Some(va)));

        let selector = e
            .value
            .as_deref()
            .map(str::trim)
            .filter(|_| e.kind == PoolEntryKind::Selector)
            .filter(|v| !v.is_empty() && v.len() <= 128)
            .map(str::to_string)
            .or_else(|| {
                fallback
                    .as_ref()
                    .and_then(|(name, _, _)| name.clone())
                    .filter(|name| !is_generic_symbol_name(name))
            })
            .or_else(|| {
                hint.map(|h| h.selector.clone())
                    .filter(|v| !v.is_empty() && v.len() <= 128)
            });
        let owner_class = fallback
            .as_ref()
            .and_then(|(_, owner, _)| owner.clone())
            .or_else(|| hint.and_then(|h| h.owner_class.clone()))
            .filter(|v| !v.is_empty() && v.len() <= 128);
        let library_uri = fallback
            .as_ref()
            .and_then(|(_, _, lib)| lib.clone())
            .or_else(|| hint.and_then(|h| h.library_uri.clone()))
            .filter(|v| !v.is_empty() && v.len() <= 256);
        let target_va = e.target_va;
        let field = pool_field_name(e);
        let immediate = pool_immediate_annotation(e);

        if selector.is_none()
            && owner_class.is_none()
            && library_uri.is_none()
            && target_va.is_none()
            && field.is_none()
            && immediate.is_none()
        {
            continue;
        }

        out.insert(
            e.index,
            PoolSemanticHint {
                selector,
                owner_class,
                library_uri,
                target_va,
                field,
                immediate,
            },
        );
    }
    out
}

pub(super) fn build_pool_target_symbols(
    pool_semantic_hints: &HashMap<u64, PoolSemanticHint>,
    pool_value_hints: &HashMap<u64, String>,
) -> HashMap<u64, String> {
    let mut out = HashMap::new();
    for (idx, hint) in pool_semantic_hints {
        let Some(target_va) = hint.target_va else {
            continue;
        };
        let Some(owner_raw) = hint
            .owner_class
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let Some(lib_uri) = hint
            .library_uri
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let selector_raw = hint
            .selector
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .or_else(|| pool_value_hints.get(idx).map(String::as_str))
            .unwrap_or("");
        if selector_raw.is_empty() {
            continue;
        }

        // A library's top-level class (`::`) has no name to put between the
        // library segment and the method: `<lib>_::_main` would parse as owner
        // `main`, and an owner-less form is not the `<lib>_<Owner>_<method>`
        // shape the machine-name readers accept. No name is better than that.
        // (`sanitize_symbol_token_stream("::")` is empty, so this was already
        // skipped; the explicit test keeps it so if the sanitiser changes.)
        if is_library_top_level_class(owner_raw) {
            continue;
        }
        let owner = sanitize_symbol_token_stream(owner_raw);
        if owner.is_empty() {
            continue;
        }
        let selector = sanitize_symbol_token_stream(selector_raw);
        if selector.is_empty() {
            continue;
        }
        let method = if semantic_token_eq(&selector, &owner) {
            "new".to_string()
        } else {
            selector
        };

        let canonical = if let Some(seg) = dart_library_segment(lib_uri) {
            format!("dart_{}_{}_{}", seg, owner, method)
        } else if let Some(seg) = flutter_library_segment(lib_uri) {
            format!("flutter_{}_{}_{}", seg, owner, method)
        } else if let Some(pkg) = package_library_segment(lib_uri) {
            format!("package_{}_{}_{}", pkg, owner, method)
        } else {
            continue;
        };
        out.entry(target_va).or_insert(canonical);
    }
    out
}

/// Per-entry-address `(name, owner, library)`, each independently optional.
///
/// v3 required all three and skipped a function whose owner was empty, which
/// dropped every top-level function. Here a function with a name and no owner
/// still contributes its name.
type FunctionMetadata = (Option<String>, Option<String>, Option<String>);

fn build_function_metadata_lookup(model: &ProgramModel) -> HashMap<u64, FunctionMetadata> {
    let mut out = HashMap::new();
    for f in &model.functions {
        // A pool entry that points at code whose name the producer composed (a
        // runtime stub) gets no selector, owner or library from it: those would
        // describe a call to a member of the stub's class.
        if f.name.is_some() && crate::dart_selector_of(f).is_none() {
            continue;
        }
        let meta = (
            f.name_text().map(str::to_string),
            model.owner_name(f).map(str::to_string),
            model.owner_library_uri(f).map(str::to_string),
        );
        if meta.0.is_none() && meta.1.is_none() && meta.2.is_none() {
            continue;
        }
        out.entry(f.code.start_va).or_insert(meta);
    }
    out
}

fn semantic_token_eq(lhs: &str, rhs: &str) -> bool {
    let normalize = |s: &str| {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase()
    };
    normalize(lhs) == normalize(rhs)
}

pub(super) fn canonical_standard_model_name(model: &ProgramModel, f: &Function) -> Option<String> {
    // `dart_<lib>_<method>` and `flutter_<seg>_<Class>_<method>` name a member of
    // a Dart library. A name its producer composed is not one: the allocation
    // stub of `Text` stays `allocate_Text`, not `flutter_widgets_Text_allocate_Text`.
    let name = crate::dart_selector_of(f)?;
    if is_generic_symbol_name(name) {
        return None;
    }
    let method = sanitize_symbol_token_stream(name);
    if method.is_empty() || is_generic_symbol_name(&method) {
        return None;
    }

    let lib_uri = model.owner_library_uri(f)?;
    if let Some(dart_lib) = dart_library_segment(lib_uri) {
        return Some(format!("dart_{}_{}", dart_lib, method));
    }
    if let Some(flutter_seg) = flutter_library_segment(lib_uri) {
        let owner_raw = model.owner_name(f)?;
        // Top-level functions have no class to name; see `build_pool_target_symbols`.
        if is_library_top_level_class(owner_raw.trim()) {
            return None;
        }
        let class_name = sanitize_symbol_token_stream(owner_raw);
        if class_name.is_empty() {
            return None;
        }
        return Some(format!("flutter_{}_{}_{}", flutter_seg, class_name, method));
    }
    None
}

fn dart_library_segment(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("dart:")?;
    let mut head_tail = rest.splitn(2, '/');
    let head_raw = head_tail.next().unwrap_or("");
    let seg = head_raw.split('.').next().unwrap_or("");
    let seg = sanitize_symbol_token_stream(seg);
    if seg.is_empty() {
        return None;
    }

    let mut out = seg;
    let patch_like = head_raw.to_ascii_lowercase().contains("patch");
    if patch_like {
        if let Some(tail) = head_tail.next() {
            let stem = tail
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim()
                .trim_end_matches(".dart");
            let stem = sanitize_symbol_token_stream(stem);
            if !stem.is_empty() && stem != out {
                out.push('_');
                out.push_str(&stem);
            }
        }
    }

    Some(out)
}

fn flutter_library_segment(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("package:flutter/")?;
    let rest = rest.strip_prefix("src/").unwrap_or(rest);
    let seg = rest.split('/').next().unwrap_or("").trim_end_matches(".dart");
    let seg = sanitize_symbol_token_stream(seg);
    if seg.is_empty() { None } else { Some(seg) }
}

fn package_library_segment(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("package:")?;
    let pkg = rest.split('/').next().unwrap_or("").trim();
    if pkg.is_empty() || pkg.eq_ignore_ascii_case("flutter") {
        return None;
    }
    let seg = sanitize_symbol_token_stream(pkg);
    if seg.is_empty() {
        None
    } else {
        Some(seg.to_ascii_lowercase())
    }
}

pub(super) fn normalize_external_symbol_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return s;
    }
    if is_generic_symbol_name(&s) {
        return s;
    }

    if let Some((base, _)) = s.split_once('@') {
        s = base.to_string();
    }
    if let Some(demangled) = try_demangle_cpp(&s) {
        s = demangled;
    }

    if let Some(name) = canonicalize_known_symbol(&s) {
        return name;
    }

    sanitize_symbol_token_stream(&s)
}

fn try_demangle_cpp(name: &str) -> Option<String> {
    if !name.starts_with("_Z") {
        return None;
    }
    let symbol = cpp_demangle::Symbol::new(name).ok()?;
    symbol.demangle().ok()
}

fn canonicalize_known_symbol(symbol: &str) -> Option<String> {
    let lower = symbol.to_ascii_lowercase();

    if let Some(lib) = extract_dart_library(symbol) {
        let ids = extract_symbol_identifiers(symbol);
        let mut out = vec!["dart".to_string(), lib.clone()];
        if let Some(class) = ids
            .iter()
            .rev()
            .nth(1)
            .and_then(|v| normalize_symbol_piece(v))
            .filter(|v| !v.is_empty() && *v != lib && *v != "dart")
        {
            out.push(class);
        }
        if let Some(method) = ids
            .last()
            .and_then(|v| normalize_symbol_piece(v))
            .filter(|v| !v.is_empty())
        {
            out.push(method);
        }
        return Some(out.join("_"));
    }

    if let Some(rest) = symbol.strip_prefix("Dart_") {
        return Some(format!("vm_runtime_{}", sanitize_symbol_token_stream(rest)));
    }

    if let Some(rest) = symbol.strip_prefix("__android_log_") {
        return Some(format!(
            "native_android_log_{}",
            sanitize_symbol_token_stream(rest)
        ));
    }

    let libc_funcs = [
        "printf", "puts", "putchar", "write", "fwrite", "memcpy", "memmove", "memcmp", "memchr",
        "strlen", "strcpy", "strcmp", "strstr", "snprintf", "open", "close", "read", "abort",
        "malloc", "calloc", "realloc", "free",
    ];
    if libc_funcs.iter().any(|f| *f == lower) {
        return Some(format!("native_libc_{}", lower));
    }

    None
}

fn extract_dart_library(symbol: &str) -> Option<String> {
    let lower = symbol.to_ascii_lowercase();
    if let Some(pos) = lower.find("dart:") {
        let mut lib = String::new();
        for c in lower[pos + 5..].chars() {
            if c.is_ascii_alphanumeric() || c == '_' {
                lib.push(c);
            } else {
                break;
            }
        }
        if !lib.is_empty() {
            return Some(lib);
        }
    }

    if let Some(pos) = lower.find("dart::") {
        let mut lib = String::new();
        for c in lower[pos + 6..].chars() {
            if c.is_ascii_alphanumeric() || c == '_' {
                lib.push(c);
            } else {
                break;
            }
        }
        if !lib.is_empty() {
            return Some(lib);
        }
    }

    None
}

fn extract_symbol_identifiers(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in input.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(cur.clone());
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn normalize_symbol_piece(piece: &str) -> Option<String> {
    let cleaned = sanitize_symbol_token_stream(piece);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn sanitize_symbol_token_stream(input: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for c in input.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            prev_us = false;
        } else if !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    out.trim_matches('_').to_string()
}
