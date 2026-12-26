/// Identifiers the emitter renders that are not locals and never get renamed.
///
/// One definition, because two consumers need it and a duplicated list is the
/// drift hazard `VAL-BOUNDARY-005` exists to prevent: the naming pass seeds its
/// used-name set from this so a local can never collide with one, and the
/// annotation filter treats them as always in scope so a candidate naming
/// `thread` or `pool` is not mistaken for one naming a dead local.
pub(crate) const RESERVED_EMITTER_IDENTIFIERS: [&str; 8] = [
    "thread",
    "pool",
    "sp",
    "null",
    "flags",
    "dynamic",
    HANDLER_EXCEPTION,
    HANDLER_STACK_TRACE,
];

pub(super) fn sanitize_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "function".to_string()
    } else {
        out
    }
}

/// The text of a pool string between the quotes of a one-line literal.
///
/// The string comes from the binary, so whatever could end the literal or the line,
/// drive a terminal or reorder the text around it is escaped: the quote, the
/// backslash, control characters, line separators and bidirectional controls.
pub fn escape_pool_string_text(value: &str) -> String {
    let mut escaped = String::new();
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => escaped.extend(c.escape_unicode()),
            c if c.is_control() => escaped.extend(c.escape_unicode()),
            _ => escaped.push(c),
        }
    }
    escaped
}

pub(super) fn named_indirect_target(token: &str) -> String {
    if let Some(reg) = canonical_reg(token) {
        if let Some(id) = reg.strip_prefix('x') {
            if let Ok(n) = id.parse::<usize>() {
                return match n {
                    30 => "dispatchTarget".to_string(),
                    2 => "cachedTarget".to_string(),
                    _ => format!("indirectTarget{n}"),
                };
            }
        }
    }
    token.to_string()
}

/// Every spelling that denotes a register whose value was not recovered. The
/// order is fixed and this list is for membership checks, never emitted directly.
pub(super) fn unrecovered_value_spellings(canonical: &str) -> Vec<String> {
    let Some(reg) = canonical_reg(canonical) else {
        return Vec::new();
    };
    let Some(id) = reg
        .strip_prefix('x')
        .and_then(|id| id.parse::<usize>().ok())
    else {
        return Vec::new();
    };
    if id > 30 {
        return Vec::new();
    }
    let mut spellings = vec![
        reg,
        named_register_alias(id),
        named_indirect_target(canonical),
    ];
    spellings.sort();
    spellings.dedup();
    spellings
}

pub(super) fn named_register_alias(n: usize) -> String {
    match n {
        30 => "returnAddress".to_string(),
        29 => "framePointer".to_string(),
        _ => format!("reg{n}"),
    }
}

pub(super) fn local_name(off: i64) -> String {
    if off < 0 {
        format!("local_m{}", -off)
    } else if off > 0 {
        format!("local_p{}", off)
    } else {
        "local_0".to_string()
    }
}
