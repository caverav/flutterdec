pub(super) fn parse_int(token: &str) -> Option<i64> {
    let t = token.trim().trim_start_matches('#');
    if let Some(hex) = t.strip_prefix("-0x") {
        return i64::from_str_radix(hex, 16).ok().map(|v| -v);
    }
    if let Some(hex) = t.strip_prefix("0x") {
        return i64::from_str_radix(hex, 16).ok();
    }
    t.parse::<i64>().ok()
}

pub(super) fn parse_expr_int(expr: &str) -> Option<i64> {
    let t = expr.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        return parse_expr_int(inner);
    }
    parse_int(t)
}

/// A double as Dart writes it.
pub(super) fn fmt_double(v: f64) -> String {
    if v.is_nan() {
        "double.nan".to_string()
    } else if v.is_infinite() {
        let name = if v > 0.0 {
            "infinity"
        } else {
            "negativeInfinity"
        };
        format!("double.{name}")
    } else {
        format!("{v:?}")
    }
}

pub(super) fn fmt_int(v: i64) -> String {
    if v < 0 {
        // `-v` overflows for `i64::MIN`, which is reachable: a `movk` into the
        // top lane produces exactly that value, and a panic in a formatter is a
        // worse failure than a wide literal.
        let mag = v.unsigned_abs();
        if mag >= 10 {
            format!("-0x{mag:x}")
        } else {
            format!("-{mag}")
        }
    } else if v >= 10 {
        format!("0x{v:x}")
    } else {
        v.to_string()
    }
}

pub(super) fn parse_base_offset_expr(expr: &str) -> Option<(String, i64)> {
    let mut t = expr.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        t = inner.trim();
    }

    let bytes = t.as_bytes();
    let mut depth = 0i32;
    let mut op_idx = None;
    let mut op_ch = '+';
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        let c = bytes[i] as char;
        if c == '(' {
            depth += 1;
        } else if c == ')' {
            depth -= 1;
        } else if depth == 0
            && bytes[i] == b' '
            && (bytes[i + 1] == b'+' || bytes[i + 1] == b'-')
            && bytes[i + 2] == b' '
        {
            op_idx = Some(i);
            op_ch = bytes[i + 1] as char;
            break;
        }
        i += 1;
    }

    let idx = op_idx?;
    let lhs = t[..idx].trim();
    let rhs = t[idx + 3..].trim();
    if lhs.is_empty() {
        return None;
    }
    let off = parse_expr_int(rhs)?;
    let signed_off = if op_ch == '-' { -off } else { off };
    Some((lhs.to_string(), signed_off))
}

/// The stack address an expression names, as the base and its offset.
///
/// An address and a slot's contents are different things and are spelled
/// differently: this reads `sp` and `(sp - 0x10)`, while `sp[-0x10]` is the
/// value that slot holds. Accepting the bracket form here as well is what let a
/// loaded value fold as an address: `ldr x0, [x15]; ldur x4, [x0, #-1]` took the
/// load's value as a base and the `-1` as an offset from it, which names a slot
/// no store reaches. All 17 `classId(sp[N])` reads on the LocalSend 1.17.0
/// sample carry an odd offset for exactly that reason.
pub(super) fn parse_stack_base_offset(expr: &str) -> Option<(String, i64)> {
    let t = expr.trim();
    if t.is_empty() {
        return None;
    }
    if t == "sp" || t == "stack" {
        return Some((t.to_string(), 0));
    }
    if let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        if let Some((base, off)) = parse_stack_base_offset(inner) {
            return Some((base, off));
        }
    }
    if let Some((base, off)) = parse_base_offset_expr(t) {
        if let Some((stack_base, stack_off)) = parse_stack_base_offset(&base) {
            return Some((stack_base, stack_off + off));
        }
    }
    None
}

/// Whether two SPREG bindings name one address.
///
/// A spelling difference is not a disagreement: `(sp - 0x10)` reaches a join
/// from one path and the same address spelled through a different fold from
/// another, and dropping the binding over that would lose a slot name that is
/// known. `sp[N]` never parses here - it is a slot's contents, not an address -
/// so a loaded value can never agree with an address.
pub(super) fn same_stack_address(a: &str, b: &str) -> bool {
    a == b || parse_stack_base_offset(a).is_some_and(|k| parse_stack_base_offset(b) == Some(k))
}

pub(super) fn simplify_bin_expr(lhs: String, op: &str, rhs: String) -> String {
    let lt = lhs.trim();
    let rt = rhs.trim();
    let l_int = parse_expr_int(lt);
    let r_int = parse_expr_int(rt);

    match op {
        "+" => {
            if lt == "null" {
                if let Some(v) = r_int {
                    return fmt_int(v);
                }
            }
            if rt == "null" {
                if let Some(v) = l_int {
                    return fmt_int(v);
                }
            }
            if l_int == Some(0) {
                return rt.to_string();
            }
            if r_int == Some(0) {
                return lt.to_string();
            }
            // ARM64 arithmetic wraps, so folding wraps too. Plain `+` panics in
            // debug on overflow, which `movk` made reachable by binding full
            // 64-bit constants, and a checked fold that bailed would silently
            // drop a constant that is genuinely known.
            if let (Some(a), Some(b)) = (l_int, r_int) {
                return fmt_int(a.wrapping_add(b));
            }
            if let (Some((base, off)), Some(delta)) = (parse_base_offset_expr(lt), r_int) {
                let sum = off.wrapping_add(delta);
                if sum == 0 {
                    return base;
                }
                if sum > 0 {
                    return format!("({base} + {})", fmt_int(sum));
                }
                return format!("({base} - {})", fmt_int(sum.wrapping_neg()));
            }
        }
        "-" => {
            if r_int == Some(0) {
                return lt.to_string();
            }
            if let (Some(a), Some(b)) = (l_int, r_int) {
                return fmt_int(a.wrapping_sub(b));
            }
            if let (Some((base, off)), Some(delta)) = (parse_base_offset_expr(lt), r_int) {
                let sum = off.wrapping_sub(delta);
                if sum == 0 {
                    return base;
                }
                if sum > 0 {
                    return format!("({base} + {})", fmt_int(sum));
                }
                return format!("({base} - {})", fmt_int(sum.wrapping_neg()));
            }
        }
        // A shift of a literal by a literal is a literal. Folding it here lets a
        // shifted-immediate address like `add rd, pool, #0x2c, lsl #12` become
        // `(pool + 0x2c000)` through the `+` arm above, which is the same shape
        // an unshifted pool address already takes. Without this the shifted form
        // needs its own recogniser downstream.
        "<<" => {
            if let (Some(a), Some(b)) = (l_int, r_int) {
                if let Some(v) = u32::try_from(b).ok().filter(|b| *b < 64).and_then(|b| {
                    // Shifting out of range is not a fold, it is a misparse.
                    a.checked_shl(b)
                }) {
                    return fmt_int(v);
                }
            }
        }
        _ => {}
    }

    format!("({lt} {op} {rt})")
}

fn skip_ascii_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn parse_non_negative_i64_token(token: &str) -> Option<u64> {
    let parsed = parse_int(token)?;
    (parsed >= 0).then_some(parsed as u64)
}

/// Recognise `((pool + <displacement>)).f<offset>` and return the PP-relative
/// byte displacement it reads.
///
/// This is the residual path for pool loads the disassembler's register tracker
/// could not follow. It has no pool geometry, so it can only report the
/// displacement, never an entry index.
///
/// `simplify_bin_expr` folds a literal shift, so a shifted-immediate page
/// address arrives here already added in.
fn try_parse_pool_page_field(bytes: &[u8], start: usize) -> Option<(usize, u64)> {
    let mut i = start;
    let mut opens = 0usize;
    while i < bytes.len() && bytes[i] == b'(' {
        opens += 1;
        i += 1;
    }
    if opens < 2 {
        return None;
    }
    i = skip_ascii_ws(bytes, i);
    if i + 4 > bytes.len() || &bytes[i..i + 4] != b"pool" {
        return None;
    }
    i += 4;
    i = skip_ascii_ws(bytes, i);
    if i >= bytes.len() || bytes[i] != b'+' {
        return None;
    }
    i += 1;
    i = skip_ascii_ws(bytes, i);

    let disp_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b')' {
        i += 1;
    }
    if i == disp_start {
        return None;
    }
    let displacement =
        parse_non_negative_i64_token(std::str::from_utf8(&bytes[disp_start..i]).ok()?)?;
    i = skip_ascii_ws(bytes, i);

    // Close every parenthesis this match opened, so replacing the span cannot
    // leave an unbalanced one behind.
    for _ in 0..opens {
        if i >= bytes.len() || bytes[i] != b')' {
            return None;
        }
        i += 1;
    }
    if i + 2 > bytes.len() || bytes[i] != b'.' || bytes[i + 1] != b'f' {
        return None;
    }
    i += 2;

    let off_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == off_start {
        return None;
    }
    let offset = std::str::from_utf8(&bytes[off_start..i])
        .ok()?
        .parse::<u64>()
        .ok()?;

    let total = displacement.checked_add(offset)?;
    if !total.is_multiple_of(8) {
        return None;
    }

    Some((i, total))
}

pub(super) fn normalize_pool_page_field_exprs(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some((end, displacement)) = try_parse_pool_page_field(bytes, i) {
            out.extend_from_slice(format!("poolOff[{displacement}]").as_bytes());
            i = end;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn collect_pool_indices(expr: &str) -> Vec<u64> {
    let normalized = normalize_pool_page_field_exprs(expr);
    let bytes = normalized.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 5 <= bytes.len() {
        if let Some(len) = crate::FuncEmitter::recovered_text_len(bytes, i) {
            i += len;
            continue;
        }
        if &bytes[i..i + 5] == b"pool[" {
            let mut j = i + 5;
            let mut idx = 0u64;
            let mut has_digit = false;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                has_digit = true;
                idx = idx
                    .saturating_mul(10)
                    .saturating_add((bytes[j] - b'0') as u64);
                j += 1;
            }
            if has_digit && j < bytes.len() && bytes[j] == b']' {
                out.push(idx);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Whether `expr` reads `place`, which is a rendered place or the tail of one,
/// such as `.f8`. `slot0.f80` does not read `slot0.f8`, and neither does a string
/// that spells it.
pub(super) fn mentions_place(expr: &str, place: &str) -> bool {
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let bounded = |inner: Option<char>, outer: Option<char>| {
        !(inner.is_some_and(is_ident) && outer.is_some_and(is_ident))
    };
    let mut i = 0usize;
    while i < expr.len() {
        if expr.as_bytes()[i..].starts_with(place.as_bytes())
            && bounded(place.chars().next(), expr[..i].chars().next_back())
            && bounded(
                place.chars().next_back(),
                expr[i + place.len()..].chars().next(),
            )
        {
            return true;
        }
        i += crate::FuncEmitter::recovered_text_len(expr.as_bytes(), i).unwrap_or(1);
    }
    false
}
