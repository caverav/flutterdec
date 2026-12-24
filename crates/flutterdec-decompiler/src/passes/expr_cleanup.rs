impl<'a> FuncEmitter<'a> {
    fn is_simple_member_expr(expr: &str) -> bool {
        let t = expr.trim();
        !t.is_empty()
            && t.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || c == '_'
                    || c == '$'
                    || c == '.'
                    || c == '['
                    || c == ']'
                    || c == '('
                    || c == ')'
            })
    }

    /// Length of the string literal starting at `i`, including both quotes.
    ///
    /// Recovered pool strings are real program data and frequently contain the same
    /// punctuation these rewrites look for. `"... collected (nullptr). This is ..."` reads
    /// as a parenthesised member access to a byte scanner, and simplifying it silently
    /// edits a string that came out of the binary. Scanners copy literals verbatim.
    fn string_literal_len(bytes: &[u8], i: usize) -> Option<usize> {
        if bytes.get(i) != Some(&b'"') {
            return None;
        }
        let mut j = i + 1;
        while j < bytes.len() {
            match bytes[j] {
                b'\\' => j += 2,
                b'"' => return Some(j + 1 - i),
                _ => j += 1,
            }
        }
        None
    }

    /// What opens the annotation that names the field a pool entry holds.
    pub(crate) const FIELD_ANNOTATION_OPEN: &'static str = "/* field: ";

    /// Length of the field annotation that `bytes` starts with. The emitter prints
    /// no field name that contains `*/`.
    fn field_annotation_len(bytes: &[u8]) -> Option<usize> {
        if !bytes.starts_with(Self::FIELD_ANNOTATION_OPEN.as_bytes()) {
            return None;
        }
        bytes.windows(2).position(|w| w == b"*/").map(|end| end + 2)
    }

    /// Length of the text read from the binary that starts at `i`: a string literal
    /// or a field name. An identifier inside it is not one of this function.
    pub(crate) fn recovered_text_len(bytes: &[u8], i: usize) -> Option<usize> {
        Self::string_literal_len(bytes, i).or_else(|| Self::field_annotation_len(&bytes[i..]))
    }

    /// Start and end of every identifier on `line` that begins with a letter,
    /// outside the text read from the binary.
    pub(crate) fn code_identifiers(line: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
        let bytes = line.as_bytes();
        let mut index = 0usize;
        std::iter::from_fn(move || {
            while index < bytes.len() {
                if let Some(len) = Self::recovered_text_len(bytes, index) {
                    index += len;
                    continue;
                }
                let start = index;
                index += 1;
                if !bytes[start].is_ascii_alphabetic() {
                    continue;
                }
                while index < bytes.len() && Self::is_ident_char(bytes[index] as char) {
                    index += 1;
                }
                if start == 0 || !Self::is_ident_char(bytes[start - 1] as char) {
                    return Some((start, index));
                }
            }
            None
        })
    }

    /// Net `{` minus `}` on `line`, counting only code. A brace inside a string
    /// literal or a comment is text: a recovered pool string such as `"^\\s{0,"`
    /// opened a block that never closed, so every block finder that counted it ran
    /// to the end of the function.
    pub(crate) fn brace_delta(line: &str) -> i32 {
        let bytes = line.as_bytes();
        let mut delta = 0i32;
        let mut i = 0usize;
        while i < bytes.len() {
            if let Some(len) = Self::string_literal_len(bytes, i) {
                i += len;
                continue;
            }
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'/') => break,
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    // Pool hints nest a literal in a comment (`pool[7 /* "a" */]`).
                    i += 2;
                    while i < bytes.len() && !bytes[i..].starts_with(b"*/") {
                        i += Self::string_literal_len(bytes, i).unwrap_or(1);
                    }
                    i += 2;
                    continue;
                }
                b'{' => delta += 1,
                b'}' => delta -= 1,
                _ => {}
            }
            i += 1;
        }
        delta
    }

    fn simplify_wrapped_member_access_once(input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
        let mut i = 0usize;
        while i < bytes.len() {
            if let Some(len) = Self::string_literal_len(bytes, i) {
                out.extend_from_slice(&bytes[i..i + len]);
                i += len;
                continue;
            }
            if i + 3 < bytes.len() && bytes[i] == b'(' && bytes[i + 1] == b'(' {
                let mut depth = 0i32;
                let mut j = i;
                while j < bytes.len() {
                    if bytes[j] == b'(' {
                        depth += 1;
                    } else if bytes[j] == b')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    j += 1;
                }
                if j < bytes.len()
                    && j + 1 < bytes.len()
                    && bytes[j + 1] == b'.'
                    && j >= i + 3
                    && bytes[j - 1] == b')'
                {
                    if let Ok(inner_raw) = std::str::from_utf8(&bytes[i + 2..j - 1]) {
                        let inner = inner_raw.trim();
                        if Self::is_simple_member_expr(inner) {
                            out.push(b'(');
                            out.extend_from_slice(inner.as_bytes());
                            out.push(b')');
                            i = j + 1;
                            continue;
                        }
                    }
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8(out).unwrap_or_else(|_| input.to_string())
    }

    fn simplify_parenthesized_member_access_once(input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
        let mut i = 0usize;
        while i < bytes.len() {
            if let Some(len) = Self::string_literal_len(bytes, i) {
                out.extend_from_slice(&bytes[i..i + len]);
                i += len;
                continue;
            }
            if bytes[i] == b'(' {
                let mut depth = 0i32;
                let mut j = i;
                while j < bytes.len() {
                    if bytes[j] == b'(' {
                        depth += 1;
                    } else if bytes[j] == b')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    j += 1;
                }
                if j < bytes.len() && j + 1 < bytes.len() && bytes[j + 1] == b'.' {
                    if let Ok(inner_raw) = std::str::from_utf8(&bytes[i + 1..j]) {
                        let inner = inner_raw.trim();
                        if Self::is_simple_member_expr(inner) {
                            out.extend_from_slice(inner.as_bytes());
                            i = j + 1;
                            continue;
                        }
                    }
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8(out).unwrap_or_else(|_| input.to_string())
    }

    fn simplify_wrapped_member_accesses(input: &str) -> String {
        let mut cur = input.to_string();
        for _ in 0..8 {
            let next = Self::simplify_parenthesized_member_access_once(
                &Self::simplify_wrapped_member_access_once(&cur),
            );
            if next == cur {
                break;
            }
            cur = next;
        }
        cur
    }

    /// A stack base is an address, so folding an offset onto it names the slot
    /// that address reaches. A value loaded from a slot does not parse here:
    /// `sp[-0x28]` is contents, and folding onto it produced a slot no store
    /// touches.
    pub(super) fn field_expr(base: &str, off: i64) -> String {
        if let Some((stack_base, stack_off)) = parse_stack_base_offset(base) {
            return format!("{stack_base}[{}]", fmt_int(stack_off + off));
        }

        let b = if base
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            base.to_string()
        } else {
            format!("({base})")
        };

        if off == -1 {
            return format!("{b}._tag");
        }
        if off < 0 {
            return format!("{b}.m{}", -off);
        }
        // Dart object pointers carry `kHeapObjectTag`, so a field load reads
        // `[obj + offset - 1]`. Field offsets are 4-aligned, so a displacement of
        // 3 mod 4 is exactly a tag-adjusted one and identifies itself: no
        // knowledge of the base is needed, and THR or pool displacements, which
        // are aligned and untagged, never match. Measured on a real binary,
        // 262439 of 272805 object-base displacements are 3 or 7 mod 8, and every
        // THR displacement is 0 mod 8.
        //
        // Reporting the real offset makes the number readable without knowing the
        // tagging scheme, and joinable by equality to a recovered class field
        // table, which is keyed the same way.
        if off % 4 == 3 {
            format!("{b}.f{}", off + 1)
        } else {
            format!("{b}.f{off}")
        }
    }

    pub(super) fn rewrite_bitfield_classid(input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
        let mut i = 0usize;

        while i < bytes.len() {
            if bytes[i..].starts_with(b"bitField(") {
                let start = i + "bitField(".len();
                let mut j = start;
                let mut depth = 1i32;
                while j < bytes.len() {
                    if bytes[j] == b'(' {
                        depth += 1;
                    } else if bytes[j] == b')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    j += 1;
                }
                if j < bytes.len() {
                    if let Ok(inside_raw) = std::str::from_utf8(&bytes[start..j]) {
                        let inside = inside_raw.trim();
                        if let Some(prefix) = inside.strip_suffix(", 0xc, 0x14") {
                            let base = prefix.trim().strip_suffix("._tag").unwrap_or(prefix.trim());
                            out.extend_from_slice(format!("classId({})", base).as_bytes());
                            i = j + 1;
                            continue;
                        }
                    }
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8(out).unwrap_or_else(|_| input.to_string())
    }

    pub(super) fn rewrite_negated_comparisons(input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
        let mut i = 0usize;

        while i < bytes.len() {
            if let Some(len) = Self::string_literal_len(bytes, i) {
                out.extend_from_slice(&bytes[i..i + len]);
                i += len;
                continue;
            }
            if bytes[i..].starts_with(b"!(") {
                if let Some(end) = Self::match_paren(input, i + 1) {
                    if let Some(opposite) = Self::opposite_comparison(&input[i + 1..=end]) {
                        out.extend_from_slice(opposite.as_bytes());
                        i = end + 1;
                        continue;
                    }
                }
            }
            out.push(bytes[i]);
            i += 1;
        }

        String::from_utf8(out).unwrap_or_else(|_| input.to_string())
    }

    /// The negation of a parenthesised `==`, `!=`, unsigned comparison or `!(...)`. `None`
    /// when the comparison is only part of an operand, since flipping it there
    /// negates something else, and for `<`, `<=`, `>` and `>=`: their operands may
    /// be doubles, and `!(a < b)` holds for a NaN where `a >= b` does not.
    fn opposite_comparison(wrapped: &str) -> Option<String> {
        let inner = Self::strip_outer_parens_once(wrapped)?;
        if let Some(opposite) = Self::opposite_comparison(inner) {
            return Some(format!("({opposite})"));
        }
        if let Some(negated) = inner.strip_prefix('!') {
            if Self::strip_outer_parens_once(negated).is_some() {
                return Some(negated.to_string());
            }
        }
        if let Some(name_len) = inner.find('(') {
            let (name, operands) = inner.split_at(name_len);
            let opposite = match name {
                "unsignedLess" => Some("unsignedGreaterOrEqual"),
                "unsignedLessOrEqual" => Some("unsignedGreater"),
                "unsignedGreater" => Some("unsignedLessOrEqual"),
                "unsignedGreaterOrEqual" => Some("unsignedLess"),
                _ => None,
            };
            if let Some(opposite) = opposite {
                if Self::match_paren(inner, name_len)? + 1 == inner.len() {
                    return Some(format!("{opposite}{operands}"));
                }
            }
        }

        let bytes = inner.as_bytes();
        let mut depth = 0i32;
        let mut equality = None;
        let mut i = 0usize;
        while i < bytes.len() {
            if let Some(len) = Self::recovered_text_len(bytes, i) {
                i += len;
                continue;
            }
            match bytes[i] {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b' ' if depth == 0 => match bytes.get(i..i + 4) {
                    Some(b" && " | b" || ") => return None,
                    Some(b" == " | b" != ") => {
                        if equality.replace(i).is_some() {
                            return None;
                        }
                    }
                    _ if bytes[i..].starts_with(b" ? ") => return None,
                    _ => {}
                },
                _ => {}
            }
            i += 1;
        }

        let (lhs, rest) = inner.split_at(equality?);
        let (operator, rhs) = rest.split_at(4);
        let flipped = if operator == " == " { " != " } else { " == " };
        Some(format!("({lhs}{flipped}{rhs})"))
    }

    pub(super) fn strip_outer_parens_once(expr: &str) -> Option<&str> {
        let t = expr.trim();
        if !t.starts_with('(') || Self::match_paren(t, 0)? + 1 != t.len() {
            return None;
        }
        Some(&t[1..t.len() - 1])
    }

    pub(super) fn simplify_wrapped_if_condition(line: &str) -> String {
        let indent = line.chars().take_while(|c| c.is_whitespace()).count();
        let t = line.trim();
        let Some(cond) = t.strip_prefix("if (").and_then(|s| s.strip_suffix(") {")) else {
            return line.to_string();
        };

        let mut cur = cond.trim().to_string();
        while let Some(inner) = Self::strip_outer_parens_once(&cur) {
            cur = inner.trim().to_string();
        }
        format!("{}if ({}) {{", " ".repeat(indent), cur)
    }

    pub(super) fn clean_expr(expr: String) -> String {
        let mut s = expr;
        s = Self::rewrite_negated_comparisons(&s);
        s = Self::rewrite_bitfield_classid(&s);
        s = normalize_pool_page_field_exprs(&s);
        s = Self::simplify_wrapped_member_accesses(&s);
        s = Self::simplify_wrapped_if_condition(&s);
        s
    }
}

#[cfg(test)]
mod expr_cleanup_utf8_tests {
    use super::*;

    #[test]
    fn rewrite_negated_comparisons_handles_utf8_text() {
        let input = r#"final s = "Možete"; if (!((a != b))) { return s; }"#;
        let out = FuncEmitter::rewrite_negated_comparisons(input);
        assert!(out.contains(r#""Možete""#));
        assert!(out.contains("(a == b)"));
    }

    #[test]
    fn rewrite_bitfield_classid_handles_utf8_text() {
        let input = r#"final s = "pronaći"; final x = bitField(obj._tag, 0xc, 0x14);"#;
        let out = FuncEmitter::rewrite_bitfield_classid(input);
        assert!(out.contains(r#""pronaći""#));
        assert!(out.contains("classId(obj)"));
    }

    #[test]
    fn clean_expr_normalizes_shifted_pool_field_access() {
        // The simplifier folds the shift, so `add rD, pool, #0x8, lsl #12`
        // reaches here already added.
        let input = "((pool + 0x8000)).f3640".to_string();
        let out = FuncEmitter::clean_expr(input);
        // (8 << 12) + 3640 == 36408 bytes from PP. Converting that to an entry index
        // needs the pool's entries_offset/word_size, which this layer does not have.
        assert_eq!(out, "poolOff[36408]");
    }

    #[test]
    fn clean_expr_normalizes_nested_shifted_pool_field_access() {
        let input = "((((pool + 0x8000)).f816).f7)".to_string();
        let out = FuncEmitter::clean_expr(input);
        assert_eq!(out, "(poolOff[33584].f7)");
    }

    /// A Dart object pointer carries `kHeapObjectTag`, so a field load reads one
    /// byte below the field. Field offsets are 4-aligned, so a displacement of 3
    /// mod 4 is exactly a tag-adjusted one and identifies itself; everything else
    /// is already in the untagged space and must not shift.
    #[test]
    fn field_offsets_are_reported_untagged() {
        // Tagged: the load was `[obj + 0x10 - 1]`.
        assert_eq!(FuncEmitter::field_expr("obj", 15), "obj.f16");
        assert_eq!(FuncEmitter::field_expr("obj", 7), "obj.f8");
        // Compressed slots are 4 bytes, so 3 mod 4 also covers `[obj + 4 - 1]`.
        assert_eq!(FuncEmitter::field_expr("obj", 3), "obj.f4");
        // Already aligned, so untagged: an object pool or THR displacement.
        assert_eq!(FuncEmitter::field_expr("obj", 16), "obj.f16");
        assert_eq!(FuncEmitter::field_expr("thread", 72), "thread.f72");
        assert_eq!(FuncEmitter::field_expr("thread", 0x38), "thread.f56");
        // The header sits below the tag and is named, not numbered.
        assert_eq!(FuncEmitter::field_expr("obj", -1), "obj._tag");
        assert_eq!(FuncEmitter::field_expr("obj", -8), "obj.m8");
    }
}

#[cfg(test)]
mod non_ascii_text_tests {
    use super::FuncEmitter;
    use crate::helpers::normalize_pool_page_field_exprs;
    use crate::strip_join_annotation_span;

    const LINE: &str = r#"tmp1 = "Možete 日本 ↩" /* pool[7] */; // ↩"#;

    /// Every byte scanner copied kept bytes as Latin-1 chars, so each multi-byte
    /// character came out as several wrong ones. `strip_join_annotation_span` did
    /// it only outside string literals, hence the trailing comment.
    #[test]
    fn byte_scanners_keep_non_ascii_text() {
        assert_eq!(normalize_pool_page_field_exprs(LINE), LINE);
        assert_eq!(strip_join_annotation_span(LINE), LINE);
        assert_eq!(FuncEmitter::clean_expr(LINE.to_string()), LINE);
    }
}

#[cfg(test)]
mod brace_delta_tests {
    use super::FuncEmitter;

    #[test]
    fn braces_in_strings_and_comments_are_not_code() {
        for (line, want) in [
            ("if (x) {", 1),
            ("}", -1),
            ("} else {", 0),
            (r#"if (s == "}" /* pool[3] */) {"#, 1),
            (r#"tmp1 = "^\\s{0," /* pool[9] */;"#, 0),
            (r#"tmp1 = "say \"{\" twice";"#, 0),
            ("foo(); // {", 0),
            ("/* { */ }", -1),
            (r#"if (pool[7 /* "*/ //" */] == x) {"#, 1),
            (r#"if (u == "http://x/*{") {"#, 1),
        ] {
            assert_eq!(FuncEmitter::brace_delta(line), want, "{line}");
        }
    }

    /// A brace in a recovered string made the block finder stop at the opening
    /// line, so callers treated an `if` with a body as empty.
    #[test]
    fn a_brace_in_a_string_does_not_end_the_block() {
        let lines: Vec<String> = [r#"if (s == "}" /* pool[3] */) {"#, r#"  foo("{");"#, "}"]
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert_eq!(FuncEmitter::find_block_end(&lines, 0), Some(2));
    }
}

#[cfg(test)]
mod code_identifier_tests {
    use super::FuncEmitter;

    #[test]
    fn identifiers_in_recovered_text_are_skipped() {
        let line = r#"_x1 = f("x2 \" x3", pool[7 /* field: Line.x4 */], x5.f8 /* cond */, 9x6);"#;
        let found: Vec<&str> = FuncEmitter::code_identifiers(line)
            .map(|(start, end)| &line[start..end])
            .collect();
        assert_eq!(found, ["f", "pool", "x5", "f8", "cond"]);
    }
}
