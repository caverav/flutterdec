pub(super) fn canonical_reg(token: &str) -> Option<String> {
    let t = token.trim().trim_end_matches('!').to_ascii_lowercase();
    if t.len() < 2 {
        return None;
    }
    let mut chars = t.chars();
    let first = chars.next()?;
    if first != 'x' && first != 'w' {
        return None;
    }
    let rest = chars.as_str();
    if rest.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("x{rest}"));
    }
    None
}

pub(super) fn is_zero_reg(token: &str) -> bool {
    matches!(
        token
            .trim()
            .trim_end_matches('!')
            .to_ascii_lowercase()
            .as_str(),
        "xzr" | "wzr"
    )
}

/// Whether the token names a 32-bit view of a register. `canonical_reg` folds
/// `w3` and `x3` onto one key because they are one machine register, but the
/// width still decides what the register holds: a `w` form computes in 32 bits
/// and zero-extends, so the high half is cleared rather than carried.
pub(super) fn is_w_register(token: &str) -> bool {
    let t = token.trim().trim_end_matches('!').to_ascii_lowercase();
    let Some(rest) = t.strip_prefix('w') else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// Bytes one register of a load or store pair occupies.
///
/// The second register of a pair sits one register width past the first, and
/// the width is in the register's own name: 4 for `w`/`s`, 8 for `x`/`d`, 16 for
/// `q`. Reading it as 8 unless the name starts with `w` was wrong for the `q`
/// and `s` forms, which hold 16 and 4 bytes.
pub(super) fn pair_stride(first: &str) -> i64 {
    match first.trim().chars().next() {
        Some('w' | 's') => 4,
        Some('q') => 16,
        _ => 8,
    }
}
