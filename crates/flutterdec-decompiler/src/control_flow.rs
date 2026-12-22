include!("control_flow/expression_lift.rs");
include!("control_flow/graph.rs");
include!("control_flow/emit.rs");
include!("control_flow/regions.rs");
include!("control_flow/structured.rs");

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
