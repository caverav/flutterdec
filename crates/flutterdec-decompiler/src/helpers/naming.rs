/// Identifiers the emitter renders that are not locals and never get renamed.
///
/// One definition, because two consumers need it and a duplicated list is the
/// drift hazard `VAL-BOUNDARY-005` exists to prevent: the naming pass seeds its
/// used-name set from this so a local can never collide with one, and the
/// annotation filter treats them as always in scope so a candidate naming
/// `thread` or `pool` is not mistaken for one naming a dead local.
pub(crate) const RESERVED_EMITTER_IDENTIFIERS: [&str; 6] =
    ["thread", "pool", "sp", "null", "flags", "dynamic"];

/// The name the Dart VM gives the class that owns a library's top-level
/// functions and fields.
///
/// Evidence: on the LocalSend 1.17.0 fixture the model carries 1,447 classes with
/// exactly this name, and the functions they own are the library's top-level
/// functions (`main`, `preInit`, extension members). No user class can be named
/// this, because `::` is not a Dart identifier, so an exact comparison cannot
/// match a real class.
pub const LIBRARY_TOP_LEVEL_CLASS: &str = "::";

/// Whether `class_name` is [`LIBRARY_TOP_LEVEL_CLASS`], so a function it owns
/// belongs to no class a reader could write before its name.
///
/// Every place that composes an owner into a display name asks this one question
/// instead of relying on a sanitiser happening to reduce `::` to nothing: that
/// reduction is an accident of the sanitiser, and a different sanitiser prints
/// `__main` for it. Exact match only, on purpose: `<anonymous closure>` and every
/// other synthetic owner keep their mechanical sanitisation.
pub fn is_library_top_level_class(class_name: &str) -> bool {
    class_name == LIBRARY_TOP_LEVEL_CLASS
}

/// What follows the `;` of a tail call that has a name. The emitter writes it
/// and the terminal-statement test strips it, so the two cannot drift apart.
pub(crate) const TAIL_CALL_MARKER: &str = " // tail call";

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

/// The text of a pool string as it sits between the quotes of a one-line
/// literal.
///
/// The string comes from the binary, so everything that could end the literal
/// or the line is escaped: the quote, the backslash, every control character
/// and the two Unicode line separators. `\n`, `\r` and `\t` keep their short
/// forms, the rest print as `\u{..}`. The pseudocode and the Ghidra and IDA
/// comments both call this, so the two print the same literal.
pub fn escape_pool_string_text(value: &str) -> String {
    let mut escaped = String::new();
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                escaped.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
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
    let Some(id) = reg.strip_prefix('x').and_then(|id| id.parse::<usize>().ok()) else {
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
