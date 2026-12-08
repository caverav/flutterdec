/// Library intent from pool metadata on the slot the call branches through.
/// A `dart:`/`package:` string the slot merely holds is a String object and
/// names nothing.
pub(super) fn infer_library_intent_from_context(
    target_exprs: &[String],
    pool_semantic_hints: &HashMap<u64, crate::PoolSemanticHint>,
) -> Option<String> {
    for expr in target_exprs {
        for idx in extract_pool_indices(expr) {
            if let Some(uri) = pool_semantic_hints
                .get(&idx)
                .and_then(|hint| hint.library_uri.as_deref())
                .map(str::trim)
            {
                if let Some(tag) = library_intent_from_uri(uri) {
                    return Some(tag);
                }
            }
        }
    }
    None
}

fn library_intent_from_uri(uri: &str) -> Option<String> {
    if let Some(seg) = dart_library_segment(uri) {
        return Some(format!("stdlib:dart.{}.invoke [library]", seg));
    }
    if let Some(seg) = flutter_library_segment(uri) {
        return Some(format!("framework:flutter.{}.invoke [library]", seg));
    }
    if let Some(seg) = package_library_segment(uri) {
        return Some(format!("package:{}.invoke [library]", seg));
    }
    None
}

fn package_library_segment(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("package:")?;
    let mut parts = Vec::new();
    for raw_part in rest.split('/') {
        let trimmed = raw_part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let base = trimmed.strip_suffix(".dart").unwrap_or(trimmed);
        let token = sanitize_semantic_token(base).to_ascii_lowercase();
        if !token.is_empty() {
            parts.push(token);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("."))
    }
}
