include!("control_flow/expression_lift.rs");
include!("control_flow/graph.rs");
include!("control_flow/emit.rs");
include!("control_flow/regions.rs");
include!("control_flow/structured.rs");

mod merge_variables;
pub(crate) use merge_variables::{is_float_merge_variable, MergeVariables, MAX_MERGE_ROUNDS};
use merge_variables::{is_own_merge_variable, MergeGraph, Rendering, FUNCTION_ENTRY};

#[cfg(test)]
mod annotate_pool_refs_utf8_tests {
    use super::*;

    /// The pool-hint annotator copied each kept byte as a Latin-1 char, so an
    /// operand holding non-ASCII text came out re-encoded next to the hint.
    #[test]
    fn annotate_pool_refs_keeps_non_ascii_text() {
        let ir = FunctionIr {
            function_id: 1,
            name: "f".to_string(),
            entry_va: 0,
            blocks: Vec::new(),
        };
        let symbols = HashMap::new();
        let mut emitter = FuncEmitter::new(&ir, &symbols);
        emitter
            .pool_value_hints
            .to_mut()
            .insert(7, "日本".to_string());
        assert_eq!(
            emitter.annotate_pool_refs(r#"f("é", pool[7])"#),
            r#"f("é", pool[7 /* "日本" */])"#
        );
    }

    /// A pool string is the string's raw text: the emitter adds the quotes and
    /// escapes the text once, including control characters other than the
    /// common whitespace ones.
    #[test]
    fn pool_string_hints_render_raw_text_escaped_once() {
        let ir = FunctionIr {
            function_id: 1,
            name: "f".to_string(),
            entry_va: 0,
            blocks: Vec::new(),
        };
        let symbols = HashMap::new();
        let mut emitter = FuncEmitter::new(&ir, &symbols);
        for (idx, value) in [
            (1u64, "SHA-256"),
            (2, "\"quoted\""),
            (3, ""),
            (4, "a\u{0}b\u{1f}c\u{7f}d\ne"),
        ] {
            emitter
                .pool_value_hints
                .to_mut()
                .insert(idx, value.to_string());
        }
        assert_eq!(
            emitter.render_pool_value_hint("pool[1]"),
            r#""SHA-256" /* pool[1] */"#
        );
        assert_eq!(
            emitter.render_pool_value_hint("pool[2]"),
            r#""\"quoted\"" /* pool[2] */"#
        );
        assert_eq!(
            emitter.render_pool_value_hint("pool[3]"),
            r#""" /* pool[3] */"#
        );
        assert_eq!(
            emitter.render_pool_value_hint("pool[4]"),
            r#""a\u{0}b\u{1f}c\u{7f}d\ne" /* pool[4] */"#
        );
    }

    /// Neither kind is a control character to `char::is_control`, but the first ends a
    /// line in many tools and the second reorders the text that follows it.
    #[test]
    fn pool_string_hints_escape_line_separators_and_bidirectional_controls() {
        for c in [
            '\u{2028}', '\u{2029}', '\u{61c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202e}',
            '\u{2066}', '\u{2069}',
        ] {
            assert_eq!(
                crate::escape_pool_string_text(&format!("a{c}b")),
                format!("a\\u{{{:x}}}b", c as u32)
            );
        }
        assert_eq!(
            crate::escape_pool_string_text("\u{200d}\u{e9}"),
            "\u{200d}\u{e9}"
        );
    }

    /// Inside a larger expression the literal is printed in a comment. A string
    /// that holds a comment delimiter must not end that comment or nest one.
    #[test]
    fn a_pool_string_in_a_comment_cannot_close_or_nest_it() {
        let ir = FunctionIr {
            function_id: 1,
            name: "f".to_string(),
            entry_va: 0,
            blocks: Vec::new(),
        };
        let symbols = HashMap::new();
        let mut emitter = FuncEmitter::new(&ir, &symbols);
        emitter
            .pool_value_hints
            .to_mut()
            .insert(7, "*/?> /* x".to_string());
        let out = emitter.annotate_pool_refs("f(a, pool[7])");
        assert_eq!(out, r#"f(a, pool[7 /* "*\/?> /\* x" */])"#);
        assert_eq!(out.matches("*/").count(), 1, "{out}");
        assert_eq!(out.matches("/*").count(), 1, "{out}");
        // As a whole operand it is a plain literal: nothing to guard.
        assert_eq!(
            emitter.render_pool_value_hint("pool[7]"),
            r#""*/?> /* x" /* pool[7] */"#
        );
    }
}

#[cfg(test)]
mod live_identifier_tests {
    use super::*;

    #[test]
    fn a_name_inside_recovered_text_is_not_live() {
        let body = [r#"  _a = f("tmp1", pool[7 /* field: Line.tmp2 */], tmp3);"#.to_string()];
        let live = live_identifier_tokens(&body);
        assert_eq!(
            live,
            HashSet::from(["_a", "f", "pool", "tmp3"].map(str::to_string))
        );
    }
}
