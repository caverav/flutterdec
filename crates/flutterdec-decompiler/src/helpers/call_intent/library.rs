/// The `package:` segments of a library URI, joined with dots.
///
/// Only a caller that already knows the slot names a callee reads this: the URI
/// alone says which library a value came from, never which method a call reaches.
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
