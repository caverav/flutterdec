/// Selector intent from pool metadata on the slot the call branches through.
///
/// Callers pass the call's target expression and nothing else. An argument
/// register holds a value the callee receives, so a selector in one names
/// nothing, and a pool string on the target slot without metadata that says
/// what it is names nothing either: `pool[40 /* "_offsetInBytes" */].f8` is a
/// field of a String, not a selector.
pub(super) fn infer_selector_intent_from_context(
    target_exprs: &[String],
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, crate::PoolSemanticHint>,
) -> Option<String> {
    infer_selector_intent_from_pool_metadata(target_exprs, pool_value_hints, pool_semantic_hints)
}

/// Selector name from pool metadata on the slot itself. Callers apply it only
/// to the call's own target expression.
pub(super) fn infer_selector_name_from_context(
    target_exprs: &[String],
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, crate::PoolSemanticHint>,
) -> Option<String> {
    infer_selector_name_from_pool_metadata(target_exprs, pool_value_hints, pool_semantic_hints)
}

/// Identifier-shaped string reachable from an argument register.
///
/// Not a selector. Dart AOT passes arguments in
/// `DartCallingConvention::kCpuRegistersForArgs` starting at x1 and keeps the
/// selector inside the object in `IC_DATA_REG` for switchable calls, or encodes
/// it as a dispatch-table offset. An argument's contents carry no evidence about
/// the callee. Naming calls from these produced, on a real binary,
/// `dispatch.torstai` ("Thursday", Finnish), `LoadingUnit.new` beside
/// `"Til baka"` (Icelandic) and `dispatch.jz` beside a date pattern. Kept as a
/// reported candidate, because a wrong method name costs a reverser more than an
/// honest unknown.
pub(super) fn infer_selector_candidate_from_context(
    args: &[String],
    pool_value_hints: &HashMap<u64, String>,
) -> Option<String> {
    for arg in args {
        for idx in extract_pool_indices(arg) {
            let Some(v) = pool_value_hints.get(&idx) else {
                continue;
            };
            if let Some(sel) = extract_selector_name(v) {
                return Some(sel);
            }
        }
        for lit in extract_string_literals(arg) {
            if let Some(sel) = extract_selector_name(&lit) {
                return Some(sel);
            }
        }
    }
    None
}

fn infer_selector_name_from_pool_metadata(
    target_exprs: &[String],
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, crate::PoolSemanticHint>,
) -> Option<String> {
    for expr in target_exprs {
        for idx in extract_pool_indices(expr) {
            let Some(hint) = pool_semantic_hints.get(&idx) else {
                continue;
            };
            // The same bar the intent path applies, for the same reason: a
            // bare selector name would come back out as `dispatch.<name>`,
            // which is still a callee named from a string that only says
            // where the call branched.
            if !hint_names_owner_or_library(hint) {
                continue;
            }
            if let Some(sel) = selector_from_pool_hint(hint, pool_value_hints.get(&idx)) {
                return Some(sel);
            }
        }
    }
    None
}

fn infer_selector_intent_from_pool_metadata(
    target_exprs: &[String],
    pool_value_hints: &HashMap<u64, String>,
    pool_semantic_hints: &HashMap<u64, crate::PoolSemanticHint>,
) -> Option<String> {
    for expr in target_exprs {
        for idx in extract_pool_indices(expr) {
            let Some(hint) = pool_semantic_hints.get(&idx) else {
                continue;
            };
            let Some(sel) = selector_from_pool_hint(hint, pool_value_hints.get(&idx)) else {
                continue;
            };
            if let Some(tag) = semantic_intent_from_pool_hint(hint, &sel) {
                return Some(format!("{} [selector]", tag));
            }
            // The standard table tries every token of a name, so Serwalker's
            // `Map._fromLiteral@0150898`, a function with no class edge,
            // matched `map` and printed `dart.core.map()` (52
            // `strings_*_g.dart` files on LocalSend 1.17.0). A name alone does
            // not say which class declares it, so the slot names a callee only
            // when the metadata also carries the owner class or the library.
            if !hint_names_owner_or_library(hint) {
                continue;
            }
            if let Some(tag) = classify_standard_selector(&sel) {
                return Some(tag);
            }
        }
    }
    None
}

fn hint_names_owner_or_library(hint: &crate::PoolSemanticHint) -> bool {
    hint.owner_class
        .as_deref()
        .is_some_and(|owner| !owner.trim().is_empty())
        || hint
            .library_uri
            .as_deref()
            .is_some_and(|uri| !uri.trim().is_empty())
}

fn selector_from_pool_hint(
    hint: &crate::PoolSemanticHint,
    fallback_value: Option<&String>,
) -> Option<String> {
    if let Some(sel) = hint.selector.as_deref().and_then(extract_selector_name) {
        return Some(sel);
    }
    fallback_value.map(String::as_str).and_then(extract_selector_name)
}

fn semantic_intent_from_pool_hint(hint: &crate::PoolSemanticHint, selector: &str) -> Option<String> {
    let owner = sanitize_semantic_token(hint.owner_class.as_deref()?);
    if owner.is_empty() {
        return None;
    }
    let method = semantic_method_from_selector(selector, &owner);
    if method.is_empty() {
        return None;
    }

    if let Some(lib_uri) = hint.library_uri.as_deref().map(str::trim) {
        if let Some(seg) = dart_library_segment(lib_uri) {
            return Some(format!("stdlib:dart.{}.{}.{}", seg, owner, method));
        }
        if let Some(seg) = flutter_library_segment(lib_uri) {
            return Some(format!("framework:flutter.{}.{}.{}", seg, owner, method));
        }
        if let Some(seg) = package_library_segment(lib_uri) {
            return Some(format!("package:{}.{}.{}", seg, owner, method));
        }
    }

    Some(format!("owner:{}.{}", owner, method))
}

fn semantic_method_from_selector(selector: &str, owner_class: &str) -> String {
    let method = sanitize_semantic_token(selector);
    if method.is_empty() {
        return String::new();
    }
    if constructor_like_selector(&method, owner_class) {
        return "new".to_string();
    }
    method
}

fn constructor_like_selector(selector: &str, owner_class: &str) -> bool {
    let normalize = |s: &str| {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let sel = normalize(selector);
    let owner = normalize(owner_class);
    !sel.is_empty() && sel == owner
}

fn looks_constructor_like_selector(selector: &str) -> bool {
    let token = sanitize_semantic_token(selector);
    if token.is_empty() {
        return false;
    }
    let lower = token.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "function" | "object" | "type" | "dynamic" | "null" | "never"
    ) {
        return false;
    }
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    let has_upper_after_first = chars.any(|c| c.is_ascii_uppercase());
    if !has_upper_after_first {
        return false;
    }
    if token
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return false;
    }
    true
}

fn sanitize_semantic_token(input: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for c in input.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
            out.push(c);
            prev_sep = false;
        } else if !prev_sep {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    while out.starts_with('_') {
        out.remove(0);
    }
    out
}

fn dart_library_segment(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("dart:")?;
    let mut head_tail = rest.splitn(2, '/');
    let head_raw = head_tail.next().unwrap_or("");
    let seg = head_raw.split('.').next().unwrap_or("");
    let seg = sanitize_semantic_token(seg).to_ascii_lowercase();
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
            let stem = sanitize_semantic_token(stem).to_ascii_lowercase();
            if !stem.is_empty() && stem != out {
                out.push('.');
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
    let seg = sanitize_semantic_token(seg).to_ascii_lowercase();
    if seg.is_empty() {
        None
    } else {
        Some(seg)
    }
}
