fn extract_pool_indices(s: &str) -> Vec<u64> {
    collect_pool_indices(s)
}

fn extract_string_literals(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        let mut cur: Vec<u8> = Vec::new();
        while j < bytes.len() {
            let b = bytes[j];
            if b == b'\\' && j + 1 < bytes.len() {
                let next = bytes[j + 1];
                let decoded = match next {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'"' => b'"',
                    b'\\' => b'\\',
                    // Not decoded, so the backslash stays: `\u{1b}` is not `u{1b}`.
                    _ => {
                        cur.push(b'\\');
                        next
                    }
                };
                cur.push(decoded);
                j += 2;
                continue;
            }
            if b == b'"' {
                out.push(String::from_utf8_lossy(&cur).into_owned());
                i = j + 1;
                break;
            }
            cur.push(b);
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
    }
    out
}

fn extract_selector_name(raw: &str) -> Option<String> {
    fn strip_pool_comment_token(input: &str) -> &str {
        if let Some((prefix, _)) = input.split_once("/* pool[") {
            prefix.trim()
        } else {
            input.trim()
        }
    }

    fn strip_wrapped_quotes(input: &str) -> &str {
        if let Some(inner) = input.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            inner.trim()
        } else {
            input.trim()
        }
    }

    fn normalize_selector_candidate(raw: &str) -> Option<String> {
        let mut t = strip_pool_comment_token(raw);
        if t.is_empty() {
            return None;
        }

        t = strip_wrapped_quotes(t);
        if t.is_empty() {
            return None;
        }

        if let Some(rest) = t.strip_prefix("String:") {
            t = strip_wrapped_quotes(rest.trim());
        } else if t.starts_with("Type:") || t.starts_with("Obj!") || t.starts_with("Field <") {
            return None;
        }

        if let Some((before, _)) = t.split_once('@') {
            t = before.trim();
        }
        if let Some((_, after)) = t.split_once(':') {
            t = after.trim();
        }

        while let Some(rest) = t.strip_prefix('_') {
            t = rest;
        }
        if let Some(rest) = t.strip_prefix("init") {
            t = rest.trim();
        }
        if t.is_empty() {
            return None;
        }

        Some(t.to_string())
    }

    let candidate = normalize_selector_candidate(raw)?;
    let raw_lower = candidate.to_ascii_lowercase();
    if raw_lower.contains(".dart") || raw_lower.contains('/') {
        return None;
    }
    if candidate.contains("://") {
        return None;
    }
    // Text with a blank or a character that needs escaping is not a name, and
    // dropping the character would make one up.
    if candidate.contains(char::is_whitespace) || escape_pool_string_text(&candidate) != candidate {
        return None;
    }

    let t = candidate.as_str();
    if t.len() > 96 {
        return None;
    }
    let t_lower = t.to_ascii_lowercase();
    if matches!(
        t_lower.as_str(),
        "null" | "type" | "object" | "dynamic" | "never" | "void"
    ) {
        return None;
    }

    let mut out = String::new();
    for c in t.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
            out.push(c);
        } else if (c == '.' || c == '-' || c == '/' || c == ' ') && !out.ends_with('_') {
            out.push('_');
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        return None;
    }
    let first = out.chars().next().unwrap_or('_');
    if (!first.is_ascii_alphabetic() && first != '_') || out.starts_with("dart_") {
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod extract_string_literals_utf8_tests {
    use super::*;

    /// The literal scanner copied each kept byte of the source line, so a
    /// recovered literal with non-ASCII text came back re-encoded as Latin-1.
    #[test]
    fn extract_string_literals_keeps_non_ascii_text() {
        assert_eq!(extract_string_literals(r#"f("Možete")"#), vec!["Možete"]);
    }
}
